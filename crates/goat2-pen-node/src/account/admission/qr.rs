//! Scenario 1 mobile QR approval on the member: the QR challenge and independent 6-digit verify code minted when a
//! locked mesh queues (or refreshes) a joiner, the phone's `account.qr.inspect`, and `account.qr.approve`, which
//! verifies the trusted phone's Ed25519 signature over a transcript rebuilt from this node's own state and admits.
//!
//! Lock order, as Go's: `acct_save`, then the published view, then the pending book, then the mesh writer (never the
//! admission lock). The pending book is let go before the admit.
//!
//! Owner: lane P2-G (account), part `admission`. Ports `pen/internal/daemon/account_qr.go:19-523` (`qrApprovalMaxSkewMs`,
//! `bumpAcctGenLocked`, `samePendingBinding`, `boundAccountIDFromView`, `queueRequestWithQR`, `refreshPendingQR`,
//! `inspectAccountQR`, `approveAccountQR`). `AccountJoinQRRefresh` is the joiner part's.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use goat2_pen_proto::control::Request;
use goat2_pen_proto::control::answers::AccountQrInspectResult;
use goat2_pen_proto::identity::verify_ed25519;
use goat2_pen_proto::mesh::record::Card;
use goat2_pen_proto::mesh::view::View;
use goat2_pen_store::pending::Pending;

use super::approve::{ApproveResult, DELETING, JOINING_APPROVE, OLDER_PEN};
use super::assertion::{
    JoinApproval, decode_key, decode_key32, device_pub_key_hash, mesh_join_approve_v1, same_secret,
    strict_b64_decode,
};
use super::desk::Counted;
use super::pending::{
    DEFAULT_QR_TTL_MS, random_token128, random_verify_code6, sanitize_device_os, sanitize_ip_region,
};
use super::protocol::{AdmitError, Claim, QueuedQr};
use crate::account::Account;

/// `qrApprovalMaxSkewMs`: how far a phone's `approvedAtMs` may be from this node's clock.
const QR_APPROVAL_MAX_SKEW_MS: i64 = 60_000;

const NOT_BOUND: &str = "this mesh is not bound to an account";
const REBIND: &str = "the mesh is no longer bound to the account, login service and key this request signed in with; on the new machine run goat2-pen login again";

/// `samePendingBinding`: the view is still bound to the account, login service and key request `p` signed in with.
pub(crate) fn same_pending_binding(v: &View, p: &Pending) -> Result<(), String> {
    if p.issuer.is_empty() || p.kid.is_empty() {
        return Err(OLDER_PEN.into());
    }
    let Some(a) = v.account.as_ref() else {
        return Err(REBIND.into());
    };
    if a.login_url != p.issuer || a.login_key.kid != p.kid {
        return Err(REBIND.into());
    }
    if !a.account_id.is_empty() {
        if p.account_id.is_empty() || a.account_id != p.account_id {
            return Err(REBIND.into());
        }
        return Ok(());
    }
    if a.sub != p.sub {
        return Err(REBIND.into());
    }
    Ok(())
}

/// `boundAccountIDFromView`: the binding's account id, else its subject.
pub(crate) fn bound_account_id_from_view(v: &View) -> String {
    match &v.account {
        None => String::new(),
        Some(a) if !a.account_id.is_empty() => a.account_id.clone(),
        Some(a) => a.sub.clone(),
    }
}

fn qr_of(p: &Pending) -> QueuedQr {
    QueuedQr {
        id: p.id.clone(),
        qr_request_id: p.request_id.clone(),
        qr_challenge: p.qr_challenge.clone(),
        qr_expires_at: p.qr_expires_at,
        qr_approver_node_id: p.approver_node_id.clone(),
        qr_verify_code: p.verify_code.clone(),
    }
}

impl Account {
    /// `d.svc.lookupClientByID`: the listed client of the live goat2 registration (none without the services lane).
    fn approver_phone(&self, id: &str) -> Option<goat2_pen_proto::control::holder::HolderClient> {
        #[cfg(test)]
        if let Some(p) = self.admission.test_phone.get() {
            return (p.id == id).then(|| p.clone());
        }
        self.hooks.services().and_then(|s| s.client_by_id(id))
    }

    /// `bumpAcctGenLocked`: the account generation's next value; the caller holds `shared.acct_save`.
    pub(crate) fn bump_acct_gen_locked(&self) -> u64 {
        self.shared.acct_gen.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// `queueRequestWithQR`: queues an account join on a locked mesh with a fresh QR challenge and verify code (sent
    /// only to the joining machine). Runs under the store's lock (`DoAsMember`), so it never takes `acct_save`.
    pub(crate) fn queue_request_with_qr(
        &self,
        card: &Card,
        c: &Claim,
        device_os: &str,
        observed: &str,
    ) -> Result<QueuedQr, String> {
        decode_key(&card.c.noise_pub)?;
        let request_id = random_token128()?;
        let challenge = random_token128()?;
        let verify_code = random_verify_code6()?;
        let now = self.core.now_ms();
        let mut p = self.pending_of(card, c, now)?;
        p.request_id = request_id;
        p.qr_challenge = challenge;
        p.qr_expires_at = now.saturating_add(DEFAULT_QR_TTL_MS);
        p.qr_used = false;
        p.verify_code = verify_code;
        p.device_os = sanitize_device_os(device_os);
        p.observed_remote_addr = sanitize_ip_region(observed);
        p.host_fingerprint = p.fingerprint.clone();
        // The published view's mesh: the writer, which the caller holds, is not taken again.
        p.mesh_id = self.core.view().mesh_id.clone();
        p.approver_node_id = self.core.keys().node_id.clone();
        p.acct_gen = self.shared.acct_gen.load(Ordering::SeqCst);
        self.admission.pending.add_with_qr(p.clone(), now, true)?;
        self.log_queued(&p);
        self.refresh_ls_extras();
        Ok(qr_of(&p))
    }

    /// `refreshPendingQR`: rotates the QR challenge and verify code of the queued machine whose Noise key is
    /// `remote_noise` (the session's key authenticates it). Runs under the store's lock.
    pub(crate) fn refresh_pending_qr(
        &self,
        remote_noise: &str,
        v: &View,
    ) -> Result<QueuedQr, String> {
        if self.is_account_deleting() {
            return Err(DELETING.into());
        }
        if v.account.is_none() {
            return Err(NOT_BOUND.into());
        }
        let p = self.admission.pending.refresh_qr_for_noise(
            remote_noise,
            DEFAULT_QR_TTL_MS,
            self.core.now_ms(),
            self.shared.acct_gen.load(Ordering::SeqCst),
            &v.mesh_id,
            &self.core.keys().node_id,
            |p| {
                same_pending_binding(v, p)?;
                if v.revoked.contains_key(&p.sign_pub) {
                    return Err("this key was revoked".into());
                }
                Ok(())
            },
        )?;
        Ok(qr_of(&p))
    }

    /// The checks `inspectAccountQR` and `approveAccountQR` share once the request is found: challenge, use, expiry,
    /// account generation, binding, mesh, revocation and card, in Go's order. `approve` checks the approver node too.
    fn qr_request_checks(
        &self,
        v: &View,
        p: &Pending,
        challenge: &str,
        now: i64,
        approve: bool,
    ) -> Result<(), String> {
        if !same_secret(challenge, &p.qr_challenge) {
            return Err("qr_challenge_invalid".into());
        }
        if p.qr_used {
            return Err("challenge_burned".into());
        }
        if now >= p.qr_expires_at {
            return Err("qr_challenge_expired".into());
        }
        if p.acct_gen != self.shared.acct_gen.load(Ordering::SeqCst) {
            return Err("account_epoch_changed".into());
        }
        same_pending_binding(v, p)?;
        let me = &self.core.keys().node_id;
        if approve {
            if p.mesh_id != v.mesh_id
                || (!p.approver_node_id.is_empty() && &p.approver_node_id != me)
            {
                return Err("mesh_or_approver_mismatch".into());
            }
        } else if !p.mesh_id.is_empty() && p.mesh_id != v.mesh_id {
            return Err("mesh_mismatch".into());
        }
        if v.revoked.contains_key(&p.sign_pub) {
            return Err("this key was revoked".into());
        }
        let mut card = p
            .card
            .clone()
            .ok_or_else(|| "pending card invalid".to_owned())?;
        card.verify(self.core.channel())
            .map_err(|_| "pending card invalid".to_owned())
    }

    /// `inspectAccountQR`: checks a scanned QR challenge and answers the sanitized metadata a phone shows before it
    /// approves; never the verify code, the card or the assertion.
    pub(crate) fn inspect_account_qr(
        &self,
        req: &Request,
    ) -> Result<AccountQrInspectResult, String> {
        if self.is_account_deleting() {
            return Err(DELETING.into());
        }
        let request_id = req.request_id.trim();
        let challenge = req.join_challenge.trim();
        let hash = req.new_device_pub_key_hash.trim();
        if request_id.is_empty() || challenge.is_empty() || hash.is_empty() {
            return Err("requestId, joinChallenge, and newDevicePubKeyHash are required".into());
        }
        let now = self.core.now_ms();
        let _save = self
            .shared
            .acct_save
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if self.is_account_deleting() {
            return Err(DELETING.into());
        }
        let v = self.core.view();
        if v.account.is_none() {
            return Err(NOT_BOUND.into());
        }
        let p = {
            let mut st = self.admission.pending.lock();
            st.prune(now);
            let p = st
                .list()
                .iter()
                .find(|p| p.request_id == request_id)
                .cloned()
                .ok_or_else(|| "qr_challenge_not_found".to_owned())?;
            if st.denied(&p.sign_pub, now) {
                return Err("device_denied".into());
            }
            p
        };
        self.qr_request_checks(&v, &p, challenge, now, false)?;
        let card = p.card.as_ref().map(|c| c.c.clone()).unwrap_or_default();
        let (Ok(sp), Ok(np)) = (decode_key(&card.sign_pub), decode_key(&card.noise_pub)) else {
            return Err("pending card keys invalid".into());
        };
        let want = device_pub_key_hash(&sp, &np);
        if !same_secret(hash, &want) {
            return Err("qr_pubkey_hash_mismatch".into());
        }
        Ok(AccountQrInspectResult {
            request_id: p.request_id.clone(),
            account_id: bound_account_id_from_view(&v),
            device_name: p.name.clone(),
            device_os: p.device_os.clone(),
            ip_region: p.observed_remote_addr.clone(),
            email: p.email.clone(),
            host_fingerprint: if p.host_fingerprint.is_empty() {
                p.fingerprint.clone()
            } else {
                p.host_fingerprint.clone()
            },
            new_device_pub_key_hash: want,
            new_device_sign_pub: card.sign_pub,
            new_device_noise_pub: card.noise_pub,
            mesh_id: v.mesh_id.clone(),
            approver_node_id: if p.approver_node_id.is_empty() {
                self.core.keys().node_id.clone()
            } else {
                p.approver_node_id.clone()
            },
            qr_expires_at: p.qr_expires_at,
        })
    }

    /// `approveAccountQR`: verifies a trusted phone's signature over `MeshJoinApproveV1` rebuilt from this node's
    /// state, burns the single-use challenge (one wrong verify code burns it too) and admits the machine (via google,
    /// for mixed-version meshes).
    pub(crate) async fn approve_account_qr(
        self: &Arc<Self>,
        req: &Request,
    ) -> Result<ApproveResult, String> {
        if self.is_account_deleting() {
            return Err(DELETING.into());
        }
        // Approve's barrier: never while an outgoing join runs, counted so one that starts meanwhile waits for it.
        if self.joining_out() {
            return Err(JOINING_APPROVE.into());
        }
        let _counted = Counted::new(&self.shared.admissions);
        if self.joining_out() {
            return Err(JOINING_APPROVE.into());
        }
        let member = self.approve_account_qr_locked(req)?;
        Ok(ApproveResult {
            member,
            results: self.push_all().await,
        })
    }

    /// `approveAccountQR` from its field checks to the removal of the request, under `acct_save`.
    fn approve_account_qr_locked(
        &self,
        req: &Request,
    ) -> Result<goat2_pen_proto::mesh::view::Member, String> {
        let request_id = req.request_id.trim();
        let challenge = req.join_challenge.trim();
        let verify_code = req.verify_code.trim();
        let phone_id = req.approver_phone_id.trim();
        let sig_b64 = req.signature.trim();
        if request_id.is_empty()
            || challenge.is_empty()
            || verify_code.is_empty()
            || phone_id.is_empty()
            || sig_b64.is_empty()
            || req.approved_at_ms == 0
        {
            return Err("requestId, joinChallenge, verifyCode, approverPhoneId, approvedAtMs, and signature are required".into());
        }
        if sig_b64.len() != 86 {
            return Err("invalid_signature: signature must be canonical base64url".into());
        }
        let sig = strict_b64_decode(sig_b64)
            .filter(|s| s.len() == 64)
            .ok_or_else(|| "invalid_signature: malformed signature".to_owned())?;
        let now = self.core.now_ms();
        // Go's int64(req.ApprovedAtMs) - nowMs.
        let skew = (req.approved_at_ms as i64).wrapping_sub(now);
        if !(-QR_APPROVAL_MAX_SKEW_MS..=QR_APPROVAL_MAX_SKEW_MS).contains(&skew) {
            return Err("qr_approval_timestamp_skew: approvedAtMs outside +/-60s window".into());
        }
        let save = self
            .shared
            .acct_save
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if self.is_account_deleting() {
            return Err(DELETING.into());
        }
        let v = self.core.view();
        if v.account.is_none() {
            return Err(NOT_BOUND.into());
        }
        let bound = bound_account_id_from_view(&v);
        if bound.is_empty() {
            return Err("bound account id unavailable".into());
        }
        // The phone's signing key from the registration's list, never one the caller names.
        let phone = self
            .approver_phone(phone_id)
            .ok_or_else(|| "approver_phone_not_listed".to_owned())?;
        if phone.sign_pub.is_empty() {
            return Err("approver_phone_sign_key_not_bound".into());
        }
        let pinned = decode_key32(&phone.sign_pub)
            .ok_or_else(|| "approver_phone_sign_key_invalid".to_owned())?;
        if self
            .hooks
            .clients()
            .is_some_and(|c| c.is_phone_revoked(&bound, &v.mesh_id, &phone.noise_pub))
        {
            return Err("approver_phone_revoked".into());
        }
        let p = {
            let mut st = self.admission.pending.lock();
            st.prune(now);
            let idx = st
                .list()
                .iter()
                .position(|p| p.request_id == request_id)
                .ok_or_else(|| "qr_challenge_not_found".to_owned())?;
            let p = st.list()[idx].clone();
            if st.denied(&p.sign_pub, now) {
                return Err("device_denied".into());
            }
            self.qr_request_checks(&v, &p, challenge, now, true)?;
            // One wrong verify code burns the challenge.
            if !same_secret(verify_code, &p.verify_code) {
                st.list_mut()[idx].qr_used = true;
                let _ = self.admission.pending.save(&st);
                return Err("challenge_burned: verification_code_mismatch".into());
            }
            let card = p.card.as_ref().map(|c| &c.c);
            let (Some(Ok(sp)), Some(Ok(np))) = (
                card.map(|c| decode_key(&c.sign_pub)),
                card.map(|c| decode_key(&c.noise_pub)),
            ) else {
                return Err("pending card keys invalid".into());
            };
            let host_fp = if p.host_fingerprint.is_empty() {
                &p.fingerprint
            } else {
                &p.host_fingerprint
            };
            let transcript = mesh_join_approve_v1(&JoinApproval {
                mesh_id: &v.mesh_id,
                account_id: &bound,
                approver_node_id: &self.core.keys().node_id,
                request_id: &p.request_id,
                join_challenge: &p.qr_challenge,
                qr_expires_at_ms: p.qr_expires_at as u64,
                new_device_sign_pub: &sp,
                new_device_noise_pub: &np,
                host_fingerprint: host_fp,
                verify_code: &p.verify_code,
                approver_phone_id: phone_id,
                approver_sign_pub: &pinned,
                approved_at_ms: req.approved_at_ms,
            })
            .map_err(|e| format!("qr transcript: {e}"))?;
            if verify_ed25519(&pinned, &transcript, &sig).is_err() {
                return Err("invalid_signature: ed25519 verification failed".into());
            }
            // The single-use challenge is consumed on disk before the admit.
            st.list_mut()[idx].qr_used = true;
            if let Err(e) = self.admission.pending.save(&st) {
                st.list_mut()[idx].qr_used = false;
                return Err(e);
            }
            p
        };
        if let Some(hook) = &self.opts.admission.before_account_admit {
            hook();
        }
        let member = self.admit_pending(&p, now).map_err(|e| match e {
            AdmitError::NotMember => {
                "this machine is not a member of the mesh, so its approval would not count"
                    .to_owned()
            }
            e => e.to_string(),
        })?;
        self.admission.pending.remove(&p, false, now)?;
        drop(save);
        self.refresh_ls_extras();
        Ok(member)
    }
}
