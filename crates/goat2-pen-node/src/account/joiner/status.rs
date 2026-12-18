//! The account join's status and controller (`account_join.go:21-308`), the solo-mesh blocker that keeps a join from
//! overwriting anything but a fresh solo mesh, and `AccountJoinQRRefresh` (`account_qr.go:525-583`).
//!
//! Raw JWTs, assertions, room keys and device codes are never kept in the status.
//!
//! Owner: lane P2-G (account), part `joiner`.

use std::time::Duration;

use base64::Engine as _;
use goat2_pen_net::clock::Cancel;
use goat2_pen_proto::control::gojson::{self, Value};
use goat2_pen_proto::identity::valid_node_id;
use goat2_pen_proto::mesh::b64::decode_key;
use serde::Serialize;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::seams::{AccountOutcome, AccountStatusView, LoginErr, OfferedMember};
use crate::account::Account;

/// `defaultAccountJoinRetry`.
pub const DEFAULT_ACCOUNT_JOIN_RETRY: Duration = Duration::from_secs(5);
/// `defaultAccountJoinPatience`.
pub const DEFAULT_ACCOUNT_JOIN_PATIENCE: Duration = Duration::from_secs(30 * 60);
/// `defaultAccountJoinInitialWait`.
pub const DEFAULT_ACCOUNT_JOIN_INITIAL_WAIT: Duration = Duration::from_secs(8);
/// `accountJoinSyncTimeout`.
pub const ACCOUNT_JOIN_SYNC_TIMEOUT: Duration = Duration::from_secs(2 * 60);
/// `login.FleetResetHelpURL` (login/login.go:32).
pub const FLEET_RESET_HELP_URL: &str = "https://trygoat.ai/privacy-policy/#operator";

fn is_false(b: &bool) -> bool {
    !*b
}
fn is_zero(n: &i64) -> bool {
    *n == 0
}
fn is_zero_usize(n: &usize) -> bool {
    *n == 0
}

/// `AccountMeshJoinStatus`: the non-secret progress of joining an account's existing mesh, encoded as Go encodes it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct AccountMeshJoinStatus {
    pub state: String,
    #[serde(rename = "meshId", skip_serializing_if = "String::is_empty")]
    pub mesh_id: String,
    #[serde(rename = "targetMeshId", skip_serializing_if = "String::is_empty")]
    pub target_mesh_id: String,
    #[serde(rename = "requestId", skip_serializing_if = "String::is_empty")]
    pub request_id: String,
    #[serde(rename = "queuedBy", skip_serializing_if = "String::is_empty")]
    pub queued_by: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub fingerprint: String,
    #[serde(rename = "expiresAt", skip_serializing_if = "is_zero")]
    pub expires_at: i64,
    #[serde(rename = "memberCount", skip_serializing_if = "is_zero_usize")]
    pub member_count: usize,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub reason: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub blocker: String,
    #[serde(rename = "canRetry", skip_serializing_if = "is_false")]
    pub can_retry: bool,
    #[serde(rename = "requiresSignIn", skip_serializing_if = "is_false")]
    pub requires_sign_in: bool,
    #[serde(rename = "registrationPending", skip_serializing_if = "is_false")]
    pub registration_pending: bool,
    #[serde(rename = "qrRequestId", skip_serializing_if = "String::is_empty")]
    pub qr_request_id: String,
    #[serde(rename = "qrChallenge", skip_serializing_if = "String::is_empty")]
    pub qr_challenge: String,
    #[serde(rename = "qrExpiresAt", skip_serializing_if = "is_zero")]
    pub qr_expires_at: i64,
    #[serde(rename = "qrApproverNodeId", skip_serializing_if = "String::is_empty")]
    pub qr_approver_node_id: String,
    #[serde(rename = "qrPubKeyHash", skip_serializing_if = "String::is_empty")]
    pub qr_pub_key_hash: String,
    #[serde(rename = "qrVerifyCode", skip_serializing_if = "String::is_empty")]
    pub qr_verify_code: String,
}

impl AccountMeshJoinStatus {
    /// A status in `state` for the join from `mesh_id` to `target` by the node with fingerprint `fp`.
    pub(crate) fn new(state: &str, mesh_id: &str, target: &str, fp: &str) -> Self {
        AccountMeshJoinStatus {
            state: state.into(),
            mesh_id: mesh_id.into(),
            target_mesh_id: target.into(),
            fingerprint: fp.into(),
            ..Self::default()
        }
    }
}

/// `accountJoinController`.
#[derive(Default)]
pub(crate) struct JoinCtl {
    pub(crate) join_gen: u64,
    cancel: Option<Cancel>,
    status: Option<AccountMeshJoinStatus>,
    queued_member: Option<OfferedMember>,
    queued_ent: Zeroizing<String>,
}

/// `withApproverOf`: on the joined status that completes a pending request to the same mesh, keep the member that
/// queued and admitted this machine (its name and its node id, goat-si/goat#5551). Nothing else carries over.
pub(crate) fn with_approver_of(
    prev: Option<&AccountMeshJoinStatus>,
    next: Option<AccountMeshJoinStatus>,
) -> Option<AccountMeshJoinStatus> {
    let (Some(prev), Some(mut out)) = (prev, next.clone()) else {
        return next;
    };
    if out.state != "joined"
        || prev.state != "pending_approval"
        || prev.target_mesh_id.is_empty()
        || prev.target_mesh_id != out.target_mesh_id
    {
        return next;
    }
    if out.queued_by.is_empty() {
        out.queued_by.clone_from(&prev.queued_by);
    }
    if out.qr_approver_node_id.is_empty() {
        out.qr_approver_node_id
            .clone_from(&prev.qr_approver_node_id);
    }
    Some(out)
}

/// `sanitizeAccountJoinError`: at most 240 bytes, never a raw JWT or signed JSON assertion body.
pub(crate) fn sanitize_account_join_error(msg: &str) -> String {
    const GENERIC: &str = "Could not join the account mesh.";
    let msg = msg.trim();
    if msg.is_empty() || (msg.contains("eyJ") && msg.matches('.').count() >= 2) {
        return GENERIC.into();
    }
    // Go slices bytes; each byte of a character cut in two becomes one U+FFFD, as Go's encoder writes it.
    if msg.len() > 240 {
        let cut = &msg.as_bytes()[..240];
        let valid = match std::str::from_utf8(cut) {
            Ok(s) => return s.to_owned(),
            Err(e) => e.valid_up_to(),
        };
        let mut out = String::from_utf8_lossy(&cut[..valid]).into_owned();
        out.extend(std::iter::repeat_n('\u{FFFD}', cut.len() - valid));
        return out;
    }
    msg.to_owned()
}

/// `soloMeshBlockerMessage`: the conflict's reason (at most 240 characters, as the host keeps).
pub fn solo_mesh_blocker_message(blocker: &str, target_mesh: &str) -> String {
    match blocker {
        "multi_member_mesh" => format!(
            "Your account holds another fleet ({target_mesh}). Leave this fleet to join it, or keep it: email GOAT support ({FLEET_RESET_HELP_URL}) to reset the account's fleet, then sign in again."
        ),
        "multi_member_mesh_bound" => "This machine's fleet has several machines and is bound to an account. Nothing was changed. To join another account's fleet, leave this fleet first.".into(),
        "prior_mesh_history" => "This machine's mesh has prior membership history and was preserved rather than overwritten.".into(),
        "already_account_bound" => "This machine's mesh is already bound to an account. Unbind or leave it before joining another fleet.".into(),
        "active_join_invite" => "This machine has an active machine invite. Cancel or finish it before joining another fleet.".into(),
        "paired_devices_or_active_pairing" | "paired_devices" => "This machine already has paired devices or an active pairing session. Remove paired devices before joining another fleet.".into(),
        "active_code_join" => "A six-digit code join is currently active on this machine.".into(),
        "mesh_changed" => "This machine's mesh changed while joining; nothing was overwritten.".into(),
        _ => "This machine is not an unbound solo mesh and was not overwritten.".into(),
    }
}

/// What `soloMeshBlocker` reads about this node (so the order of its checks is testable on its own).
#[derive(Debug, Clone, Default)]
pub(crate) struct SoloFacts {
    pub mesh_id: String,
    pub members: usize,
    pub revoked: usize,
    pub bound: bool,
    pub live_invite: bool,
    pub services: bool,
    pub code_joins: bool,
    pub phones: bool,
}

/// `soloMeshBlocker`'s order: only a fresh, unbound solo mesh with no history, invites, paired clients, code joins
/// or phones may be replaced by the account's mesh ("" when nothing blocks).
pub(crate) fn solo_blocker_of(f: &SoloFacts, start_mesh: &str) -> &'static str {
    if f.mesh_id.is_empty() {
        return "no_local_mesh";
    }
    if !start_mesh.is_empty() && f.mesh_id != start_mesh {
        return "mesh_changed";
    }
    if f.members > 1 {
        // A bound fleet of several machines gets its own blocker: leaving it is the way on (#6233).
        return if f.bound {
            "multi_member_mesh_bound"
        } else {
            "multi_member_mesh"
        };
    }
    if f.revoked > 0 {
        return "prior_mesh_history";
    }
    if f.bound {
        return "already_account_bound";
    }
    if f.live_invite {
        return "active_join_invite";
    }
    if f.services {
        return "paired_devices_or_active_pairing";
    }
    if f.code_joins {
        return "active_code_join";
    }
    if f.phones {
        return "paired_devices";
    }
    ""
}

/// `siblingHostHasPairedPhones`: a read-only, fail-closed check of `<data_dir>/mesh/phones.json` beside the Pen home.
pub(crate) fn sibling_host_has_paired_phones(pen_dir: &std::path::Path) -> bool {
    if pen_dir.as_os_str().is_empty() {
        return false;
    }
    let Some(parent) = pen_dir.parent() else {
        return true;
    };
    let raw = match std::fs::read(parent.join("mesh").join("phones.json")) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return false,
        Err(_) => return true, // fail closed on an unreadable phones.json
    };
    let Ok(parsed) = gojson::parse(&raw) else {
        return true; // fail closed on a malformed phones.json
    };
    let Value::Object(members) = &parsed else {
        return true; // fail closed on a malformed phones.json
    };
    let mut phones: Option<usize> = None;
    for (k, v) in members {
        if gojson::field_matches(k, "phones") {
            phones = match v {
                Value::Array(list) => Some(list.len()),
                Value::Null => None,
                _ => return true,
            };
        }
    }
    phones.is_none_or(|n| n > 0)
}

/// `login.DevicePubKeyHash` (login/qr_transcript.go:55-66): base64url(SHA-256(signPub || 0x00 || noisePub)).
pub(crate) fn device_pub_key_hash(sign_pub: &[u8; 32], noise_pub: &[u8; 32]) -> String {
    let mut h = Sha256::new();
    h.update(sign_pub);
    h.update([0u8]);
    h.update(noise_pub);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(h.finalize())
}

impl Account {
    fn join_ctl(&self) -> std::sync::MutexGuard<'_, JoinCtl> {
        self.joiner.join.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `cancelAccountJoinNonBlocking`: bumps the join generation and cancels any running join worker without waiting
    /// for it. Safe under `acctSave`.
    pub fn cancel_account_join_non_blocking(&self, clear_status: bool) -> u64 {
        let (join_gen, cancel) = {
            let mut j = self.join_ctl();
            j.join_gen += 1;
            j.queued_member = None;
            j.queued_ent = Zeroizing::default();
            if clear_status {
                j.status = None;
            }
            (j.join_gen, j.cancel.take())
        };
        if let Some(c) = cancel {
            c.cancel();
        }
        join_gen
    }

    /// Claims a fresh generation for a join flow (the `acctJoin` hold of `startAccountJoinFlow`,
    /// account_join.go:504-519): the previous worker is cancelled.
    pub(crate) fn claim_account_join(&self, cancel: Cancel, st: AccountMeshJoinStatus) -> u64 {
        let (join_gen, prev) = {
            let mut j = self.join_ctl();
            j.join_gen += 1;
            let prev = j.cancel.replace(cancel);
            j.status = Some(st);
            (j.join_gen, prev)
        };
        if let Some(p) = prev {
            p.cancel();
        }
        join_gen
    }

    /// `setQueuedTargetForGen`.
    pub(crate) fn set_queued_target_for_gen(&self, join_gen: u64, by: &OfferedMember, ent: &str) {
        let mut j = self.join_ctl();
        if join_gen != 0 && j.join_gen != join_gen {
            return;
        }
        j.queued_member = Some(by.clone());
        j.queued_ent = Zeroizing::new(ent.trim().to_owned());
    }

    /// `pendingApprovalStatus`.
    pub(crate) fn pending_approval_status(
        &self,
        start_mesh: &str,
        target_mesh: &str,
        fp: &str,
        o: &AccountOutcome,
        deadline_ms: i64,
    ) -> AccountMeshJoinStatus {
        AccountMeshJoinStatus {
            request_id: o.queued_id.clone(),
            queued_by: o.queued_by.clone(),
            expires_at: deadline_ms,
            qr_request_id: o.qr_request_id.clone(),
            qr_challenge: o.qr_challenge.clone(),
            qr_expires_at: o.qr_expires_at,
            qr_approver_node_id: o.qr_approver_node_id.clone(),
            qr_pub_key_hash: device_pub_key_hash(self.id.sign_pub(), self.id.noise_pub()),
            qr_verify_code: o.qr_verify_code.clone(),
            ..AccountMeshJoinStatus::new("pending_approval", start_mesh, target_mesh, fp)
        }
    }

    /// `acctJoinGenCurrent`.
    pub(crate) fn acct_join_gen_current(&self, join_gen: u64) -> bool {
        self.join_ctl().join_gen == join_gen
    }

    /// `setAccountJoinStatusForGen`: false when a newer generation replaced `join_gen`.
    pub(crate) fn set_account_join_status_for_gen(
        &self,
        join_gen: u64,
        st: Option<AccountMeshJoinStatus>,
    ) -> bool {
        let mut j = self.join_ctl();
        if join_gen != 0 && j.join_gen != join_gen {
            return false;
        }
        let pending = st.as_ref().is_some_and(|s| s.state == "pending_approval");
        j.status = with_approver_of(j.status.as_ref(), st);
        if !pending {
            j.queued_member = None;
            j.queued_ent = Zeroizing::default();
        }
        true
    }

    /// `setAccountJoinStatus`.
    pub fn set_account_join_status(&self, st: Option<AccountMeshJoinStatus>) {
        self.join_ctl().status = st;
    }

    /// `accountJoinStatus`: what `AccountStatus` reports as `meshJoin`.
    pub fn account_join_status(&self) -> Option<AccountMeshJoinStatus> {
        self.join_ctl().status.clone()
    }

    /// `CancelAccountJoin`: cancels any join worker and clears the join status; the account status after it.
    pub fn cancel_account_join(&self) -> Result<AccountStatusView, String> {
        {
            let _save = self
                .shared
                .acct_save
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            self.cancel_account_join_non_blocking(true);
        }
        self.joiner.seams.account_status(self)
    }

    /// The facts `soloMeshBlocker` reads now. A code-join book this base cannot read counts as an active code join
    /// (fail closed).
    pub(crate) fn solo_facts(&self, has_host_phones: bool) -> SoloFacts {
        let v = self.core.view();
        let now = self.core.now_ms();
        let seams = &self.joiner.seams;
        let check_phones = || {
            has_host_phones
                || self
                    .joiner
                    .opts
                    .has_host_phones
                    .as_ref()
                    .is_some_and(|f| f())
                || sibling_host_has_paired_phones(self.core.home().dir())
        };
        SoloFacts {
            mesh_id: v.mesh_id.clone(),
            members: v.members.len(),
            revoked: v.revoked.len(),
            bound: v.account.is_some(),
            live_invite: seams.invites_any_live(self, now),
            services: seams.services_solo_blocker(self, now),
            code_joins: seams.has_active_code_joins(self).unwrap_or(true),
            phones: check_phones(),
        }
    }

    /// `soloMeshBlocker` (T2 fail closed; see [`solo_blocker_of`]).
    pub fn solo_mesh_blocker(&self, start_mesh: &str, has_host_phones: bool) -> &'static str {
        solo_blocker_of(&self.solo_facts(has_host_phones), start_mesh)
    }

    /// `AccountJoinQRRefresh`: asks the member that queued this machine's request, over a kind 0x04 session, to rotate
    /// its short-lived QR challenge, and updates the status while it is still `pending_approval`.
    pub async fn account_join_qr_refresh(&self) -> Result<AccountMeshJoinStatus, LoginErr> {
        if self.is_account_deleting() {
            return Err(LoginErr::AccountDeleting);
        }
        let (join_gen, st, target, ent) = {
            let j = self.join_ctl();
            (
                j.join_gen,
                j.status.clone(),
                j.queued_member.clone(),
                j.queued_ent.clone(),
            )
        };
        let (Some(st), Some(target)) = (st, target) else {
            return Err(LoginErr::Other(
                "no pending account join request to refresh QR for".into(),
            ));
        };
        if st.state != "pending_approval" {
            return Err(LoginErr::Other(
                "no pending account join request to refresh QR for".into(),
            ));
        }
        let Some(noise) = decode_key(&target.noise_pub).filter(|_| valid_node_id(&target.node_id))
        else {
            return Err(LoginErr::Other("invalid approver member keys".into()));
        };
        let relays = self.account_join_relays();
        if relays.is_empty() {
            return Err(LoginErr::Other(
                "no relays configured to reach your account fleet".into(),
            ));
        }
        let ent = self.account_join_relay_entitlement(&ent);
        let name = self.joiner.seams.node_name(self)?;
        let deadline = tokio::time::Instant::now() + super::race::ACCOUNT_SESSION_TIMEOUT;
        let link = self
            .joiner
            .dialer
            .open_account(
                &self.core,
                &self.joiner.identity,
                &relays,
                ent.as_deref(),
                &target.node_id,
                noise,
                &name,
                &self.joiner.run,
            )
            .await
            .map_err(|e| LoginErr::Other(e.msg))?;
        let out = self
            .joiner
            .seams
            .refresh_account_qr(self, std::sync::Arc::clone(&link), deadline)
            .await;
        link.close(goat2_pen_proto::wire::close_code::NORMAL).await;
        let out = out.map_err(|e| LoginErr::Other(super::race::join_err_text(&e)))?;
        let hash = device_pub_key_hash(self.id.sign_pub(), self.id.noise_pub());
        let mut j = self.join_ctl();
        let current = j.join_gen == join_gen;
        match j.status.as_mut() {
            Some(s) if current && s.state == "pending_approval" => {
                s.qr_request_id = out.qr_request_id;
                s.qr_challenge = out.qr_challenge;
                s.qr_expires_at = out.qr_expires_at;
                s.qr_approver_node_id = out.qr_approver_node_id;
                s.qr_pub_key_hash = hash;
                s.qr_verify_code = out.qr_verify_code;
                Ok(s.clone())
            }
            _ => Err(LoginErr::Other(
                "account join state changed while refreshing QR".into(),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(state: &str, target: &str) -> AccountMeshJoinStatus {
        AccountMeshJoinStatus::new(state, "solo", target, "fp")
    }

    /// TestJoinedStatusKeepsOnlyTheApproverOfThePendingRequestItCompletes (account_join_approver_test.go).
    #[test]
    fn joined_status_keeps_only_the_approver_of_the_pending_request() {
        let mut pending = st("pending_approval", "mesh-b");
        pending.queued_by = "studio".into();
        pending.qr_approver_node_id = "node-a".into();
        pending.request_id = "req".into();
        pending.qr_challenge = "chal".into();
        pending.qr_verify_code = "123".into();
        let joined = with_approver_of(Some(&pending), Some(st("joined", "mesh-b"))).unwrap();
        assert_eq!(joined.queued_by, "studio");
        assert_eq!(joined.qr_approver_node_id, "node-a");
        assert!(joined.request_id.is_empty() && joined.qr_challenge.is_empty());
        assert!(joined.qr_verify_code.is_empty());
        // Another mesh, another state, or no target: nothing carries over.
        let other = with_approver_of(Some(&pending), Some(st("joined", "mesh-c"))).unwrap();
        assert!(other.queued_by.is_empty());
        let refused = with_approver_of(Some(&pending), Some(st("refused", "mesh-b"))).unwrap();
        assert!(refused.queued_by.is_empty());
        let mut no_target = pending.clone();
        no_target.target_mesh_id.clear();
        let j = with_approver_of(Some(&no_target), Some(st("joined", ""))).unwrap();
        assert!(j.queued_by.is_empty());
        // A joined status that names its own approver keeps it.
        let mut own = st("joined", "mesh-b");
        own.queued_by = "mini".into();
        assert_eq!(
            with_approver_of(Some(&pending), Some(own))
                .unwrap()
                .queued_by,
            "mini"
        );
        assert!(with_approver_of(Some(&pending), None).is_none());
    }

    #[test]
    fn status_encodes_as_go_with_omitempty() {
        let s = AccountMeshJoinStatus {
            member_count: 2,
            can_retry: true,
            ..st("joined", "m")
        };
        let b = goat2_pen_proto::control::goencode::marshal(&s).unwrap();
        assert_eq!(
            String::from_utf8(b).unwrap(),
            r#"{"state":"joined","meshId":"solo","targetMeshId":"m","fingerprint":"fp","memberCount":2,"canRetry":true}"#
        );
        let empty = goat2_pen_proto::control::goencode::marshal(&AccountMeshJoinStatus::default());
        assert_eq!(empty.unwrap(), br#"{"state":""}"#);
    }

    #[test]
    fn sanitizer_hides_jwts_and_caps_at_240_bytes() {
        assert_eq!(
            sanitize_account_join_error("  "),
            "Could not join the account mesh."
        );
        assert_eq!(
            sanitize_account_join_error("bad token eyJhbGciOi.eyJzdWIi.sig"),
            "Could not join the account mesh."
        );
        assert_eq!(
            sanitize_account_join_error(" eyJ only one."),
            "eyJ only one."
        );
        let long = "x".repeat(300);
        assert_eq!(sanitize_account_join_error(&long).len(), 240);
        // A three-byte character cut after its first two bytes: two replacement characters, as Go writes it.
        let cut = format!("{}€tail", "x".repeat(238));
        assert_eq!(
            sanitize_account_join_error(&cut),
            format!("{}\u{FFFD}\u{FFFD}", "x".repeat(238))
        );
        assert_eq!(sanitize_account_join_error("refused"), "refused");
    }

    #[test]
    fn solo_blocker_order_matches_go() {
        let base = SoloFacts {
            mesh_id: "m".into(),
            members: 1,
            ..SoloFacts::default()
        };
        assert_eq!(solo_blocker_of(&base, "m"), "");
        assert_eq!(solo_blocker_of(&base, ""), "");
        assert_eq!(solo_blocker_of(&SoloFacts::default(), ""), "no_local_mesh");
        assert_eq!(solo_blocker_of(&base, "other"), "mesh_changed");
        let all = SoloFacts {
            members: 2,
            revoked: 1,
            bound: true,
            live_invite: true,
            services: true,
            code_joins: true,
            phones: true,
            ..base.clone()
        };
        assert_eq!(solo_blocker_of(&all, "m"), "multi_member_mesh_bound");
        let f = SoloFacts {
            bound: false,
            ..all
        };
        assert_eq!(solo_blocker_of(&f, "m"), "multi_member_mesh");
        let f = SoloFacts { members: 1, ..f };
        assert_eq!(solo_blocker_of(&f, "m"), "prior_mesh_history");
        let f = SoloFacts {
            revoked: 0,
            bound: true,
            ..f
        };
        assert_eq!(solo_blocker_of(&f, "m"), "already_account_bound");
        let f = SoloFacts { bound: false, ..f };
        assert_eq!(solo_blocker_of(&f, "m"), "active_join_invite");
        let f = SoloFacts {
            live_invite: false,
            ..f
        };
        assert_eq!(solo_blocker_of(&f, "m"), "paired_devices_or_active_pairing");
        let f = SoloFacts {
            services: false,
            ..f
        };
        assert_eq!(solo_blocker_of(&f, "m"), "active_code_join");
        let f = SoloFacts {
            code_joins: false,
            ..f
        };
        assert_eq!(solo_blocker_of(&f, "m"), "paired_devices");
    }

    /// The messages the host shows (TestDaemonSignInToAnAccountWithAnEmptyFleetNamesTheReset and the fleet reset tests
    /// read them): each fits in 240 characters.
    #[test]
    fn blocker_messages_fit_the_host_and_name_the_reset() {
        let m = solo_mesh_blocker_message("multi_member_mesh", "mesh-123");
        assert!(m.contains("mesh-123") && m.contains(FLEET_RESET_HELP_URL));
        for b in [
            "multi_member_mesh",
            "multi_member_mesh_bound",
            "prior_mesh_history",
            "already_account_bound",
            "active_join_invite",
            "paired_devices",
            "active_code_join",
            "mesh_changed",
            "other",
        ] {
            assert!(
                solo_mesh_blocker_message(b, "mesh-123").chars().count() <= 240,
                "{b}"
            );
        }
        assert!(
            solo_mesh_blocker_message("multi_member_mesh_bound", "x")
                .contains("leave this fleet first")
        );
    }

    #[test]
    fn sibling_phones_check_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        let pen = dir.path().join("pen");
        std::fs::create_dir_all(&pen).unwrap();
        assert!(!sibling_host_has_paired_phones(&pen));
        std::fs::create_dir_all(dir.path().join("mesh")).unwrap();
        let phones = dir.path().join("mesh").join("phones.json");
        for (body, want) in [
            (&br#"{"phones":[]}"#[..], false),
            (br#"{"Phones":[{"id":1}]}"#, true),
            (br#"{"phones":null}"#, true),
            (br#"{}"#, true),
            (br#"[1]"#, true),
            (br#"{"phones":{}}"#, true),
            (b"{bad", true),
        ] {
            std::fs::write(&phones, body).unwrap();
            assert_eq!(
                sibling_host_has_paired_phones(&pen),
                want,
                "{}",
                String::from_utf8_lossy(body)
            );
        }
    }

    #[test]
    fn device_pub_key_hash_is_base64url_sha256() {
        let h = device_pub_key_hash(&[1; 32], &[2; 32]);
        let mut buf = vec![1u8; 32];
        buf.push(0);
        buf.extend([2u8; 32]);
        let want = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(&buf));
        assert_eq!(h, want);
        assert_eq!(h.len(), 43);
    }
}
