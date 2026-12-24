//! A member's decisions on queued requests (approve, deny), the mesh's account binding (bind, unbind) and the
//! registry forgets a view's revokes start; plus what the other parts of the lane call on the books.
//!
//! Owner: lane P2-G (account), part `admission`. Ports `pen/internal/daemon/account.go:206-379,403-434`
//! (`ApproveResult`, `beforeAccountAdmit`, `approve`, `deny`, `requireV11`, `bindAccount`, `bindAccountAndApply`,
//! `forgetRevoked`) and the `ls` fields of `control.go:650-675` this part feeds (`pending`, `unforgotten`).

use std::future::Future;
use std::sync::Arc;

use goat2_pen_proto::control::answers::PushResult;
use goat2_pen_proto::control::reply::Unforgotten;
use goat2_pen_proto::mesh::record::{Account as MeshAccount, RecordFields, TYPE_ACCOUNT};
use goat2_pen_proto::mesh::view::{Member, View};
use goat2_pen_store::forgets::PendingForget;
use goat2_pen_store::pending::Pending;

use super::assertion::binding;
use super::desk::Counted;
use super::pending::DenySubject;
use super::protocol::{AdmitError, Claim, admit_account};
use super::qr::same_pending_binding;
use super::store::{AccountStore, CoreStore};
use crate::account::Account;
use crate::runtime::CommitError;

/// The refusal of an admission while this node joins another mesh.
pub(crate) const JOINING_APPROVE: &str =
    "this node is joining another mesh; approve after that ends";
const JOINING_BIND: &str = "this node is joining another mesh; bind after that ends";
pub(crate) const DELETING: &str = "account deletion is in progress";
pub(crate) const OLDER_PEN: &str = "this request was queued by an older pen and does not say which login service and key it signed in with; on the new machine run goat2-pen login again, then approve the new request";

/// `ApproveResult`: the admitted member and the pushes after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ApproveResult {
    pub member: Member,
    pub results: Option<Vec<PushResult>>,
}

impl Account {
    /// Whether an outgoing join runs (P2-B's joining-out flag; none without membership).
    pub(crate) fn joining_out(&self) -> bool {
        self.hooks.membership().is_some_and(|m| m.joining_out())
    }

    /// `pushAll` (none without membership: nobody to push to).
    pub(crate) async fn push_all(&self) -> Option<Vec<PushResult>> {
        match self.hooks.membership() {
            Some(m) => m.push_all().await,
            None => None,
        }
    }

    /// `pushTo`.
    pub(crate) async fn push_to(&self, members: Vec<Member>) -> Option<Vec<PushResult>> {
        match self.hooks.membership() {
            Some(m) => m.push_to(members).await,
            None => None,
        }
    }

    /// What `ls` shows from this part (`pending`, `unforgotten`): Go reads both at each `ls`; the node keeps them
    /// current on every change of the books and refreshes the pending count as requests expire.
    pub(crate) fn refresh_ls_extras(&self) {
        let pending = self.admission.pending.all(self.core.now_ms()).len();
        let unforgotten: Vec<Unforgotten> = self
            .admission
            .forgets
            .refused_list()
            .into_iter()
            .map(|f| Unforgotten {
                node_id: f.node_id,
                name: String::new(),
                login_url: f.login_url,
            })
            .collect();
        self.core.update_ls_extras(|x| {
            x.pending = i64::try_from(pending).unwrap_or(i64::MAX);
            x.unforgotten = unforgotten;
        });
    }

    /// `approve`: admits a queued request (by full fingerprint, or an id one request matches).
    pub(crate) async fn approve(self: &Arc<Self>, arg: &str) -> Result<ApproveResult, String> {
        if self.is_account_deleting() {
            return Err(DELETING.into());
        }
        // An approval admits: never while an outgoing join runs, and counted so one that starts meanwhile waits.
        if self.joining_out() {
            return Err(JOINING_APPROVE.into());
        }
        let _counted = Counted::new(&self.shared.admissions);
        if self.joining_out() {
            return Err(JOINING_APPROVE.into());
        }
        let now = self.core.now_ms();
        let p = self.admission.pending.find(arg, now)?;
        if p.issuer.is_empty() || p.kid.is_empty() {
            return Err(OLDER_PEN.into());
        }
        let v = self.core.view();
        same_pending_binding(&v, &p)?;
        if v.revoked.contains_key(&p.sign_pub) {
            return Err("this key was revoked".into());
        }
        if let Some(hook) = &self.opts.admission.before_account_admit {
            hook();
        }
        // The binding is checked again with the signature, under the store's lock: an unbind or a rebind to another
        // account, login service or key merged since the request was queued refuses it.
        let member = self.admit_pending(&p, now).map_err(|e| match e {
            AdmitError::NotMember => "this machine is not a member of the mesh, so its approval would not count; approve on a current member (goat2-pen ls there shows the request once the joiner asks it)".to_owned(),
            e => e.to_string(),
        })?;
        self.admission.pending.remove(&p, false, now)?;
        self.refresh_ls_extras();
        Ok(ApproveResult {
            member,
            results: self.push_all().await,
        })
    }

    /// `AdmitAccount` of queued request `p` with the approvals' decision (deletion, the same binding, not revoked).
    pub(crate) fn admit_pending(&self, p: &Pending, now: i64) -> Result<Member, AdmitError> {
        let Some(card) = &p.card else {
            return Err(AdmitError::Failed("pending card invalid".into()));
        };
        let claim = Claim {
            sign_pub: p.sign_pub.clone(),
            noise_pub: card.c.noise_pub.clone(),
            email: p.email.clone(),
            hash: p.assertion.clone(),
            ..Claim::default()
        };
        let mut decide = |v: &View| -> Result<(), String> {
            if self.is_account_deleting() {
                return Err(DELETING.into());
            }
            same_pending_binding(v, p)?;
            if v.revoked.contains_key(&p.sign_pub) {
                return Err("this key was revoked".into());
            }
            Ok(())
        };
        admit_account(
            &self.id,
            self.mesh_store().as_ref(),
            card,
            &claim,
            now,
            Some(&mut decide),
        )
        .map(|a| a.member)
    }

    /// The mesh admissions sign through: the core's single writer.
    pub(crate) fn mesh_store(&self) -> Arc<dyn AccountStore> {
        #[cfg(test)]
        if let Some(s) = self.admission.test_store.get() {
            return Arc::clone(s);
        }
        Arc::new(CoreStore(Arc::clone(&self.core)))
    }

    /// `deny`: drops a queued request and refuses its key for a while, longer each time within a day.
    pub(crate) fn deny(&self, arg: &str) -> Result<Pending, String> {
        let now = self.core.now_ms();
        let p = self.admission.pending.find(arg, now)?;
        let res = self.admission.pending.remove(&p, true, now);
        self.refresh_ls_extras();
        res.map(|()| p)
    }

    /// `requireV11`: syncs with every member and refuses unless each announced pen 1.1 (without membership no member
    /// has announced anything, so a mesh of more than this node is refused).
    pub(crate) async fn require_v11(&self, what: &str) -> Result<(), String> {
        if let Some(m) = self.hooks.membership() {
            return m.require_v11(what).await;
        }
        let v = self.core.view();
        let me = &self.core.keys().node_id;
        let missing: Vec<String> = v
            .sorted_members()
            .into_iter()
            .filter(|m| &m.node_id != me)
            .map(|m| m.name)
            .collect();
        if missing.is_empty() {
            return Ok(());
        }
        Err(format!(
            "every member must run pen 1.1 before {what}; these have not announced 1.1 (older, or never online since joining): {}",
            missing.join(", ")
        ))
    }

    /// `bindAccount`: signs an account record (`None` unbinds) and pushes it, once every member runs pen 1.1.
    pub(crate) async fn bind_account(
        self: &Arc<Self>,
        acct: Option<MeshAccount>,
    ) -> Result<Option<Vec<PushResult>>, String> {
        self.bind_account_and_apply(acct, None::<fn() -> std::future::Ready<Result<(), String>>>)
            .await
    }

    /// `bindAccountAndApply`: `bindAccount` that runs `apply_local` (the joiner's `setLocalAccountState`) in place of
    /// `syncLocalAccountFromBinding`, so the uplinks start with the new entitlement on their first dial.
    pub(crate) async fn bind_account_and_apply<F, Fut>(
        self: &Arc<Self>,
        acct: Option<MeshAccount>,
        apply_local: Option<F>,
    ) -> Result<Option<Vec<PushResult>>, String>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<(), String>>,
    {
        let cur = self.core.view().account.clone();
        if acct == cur {
            if let Some(f) = apply_local {
                f().await?;
            } else if let Some(a) = &acct {
                self.sync_local(a);
            }
            return Ok(None);
        }
        self.require_v11("the mesh's account binding changes")
            .await?;
        // A binding lets account joins in: never while an outgoing code join may replace this mesh, and never between
        // its last solo check and its adoption (the admission lock; the record is signed locally).
        if self.joining_out() {
            return Err(JOINING_BIND.into());
        }
        let admit = match self.hooks.membership() {
            Some(m) => Some(m.admit.lock().await),
            None => None,
        };
        if self.joining_out() {
            return Err(JOINING_BIND.into());
        }
        let signed = self.append_own(
            TYPE_ACCOUNT,
            &RecordFields {
                bind: acct.clone(),
                ..RecordFields::default()
            },
        );
        drop(admit);
        signed?;
        if let Some(f) = apply_local {
            f().await?;
        } else if let Some(a) = &acct {
            self.sync_local(a);
        }
        let switched = match (&acct, &cur) {
            (None, _) => true,
            (Some(a), Some(c)) => c.account_id != a.account_id || c.sub != a.sub,
            (Some(_), None) => false,
        };
        if switched {
            {
                let _save = self
                    .shared
                    .acct_save
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                self.bump_acct_gen_locked();
                let _ = self.admission.pending.clear_qr_challenges();
                if let Some(c) = self.hooks.clients()
                    && let Err(e) = c.revoke_all_temp_web(self.core.now_ms())
                {
                    self.core
                        .log(&format!("bindAccount revoke temp web sessions: {e}"));
                }
            }
            if let Some(c) = self.hooks.clients() {
                c.close_account_verified_clients();
                if let Some(old) = cur.as_ref().filter(|c| !c.sub.is_empty())
                    && acct.as_ref().is_none_or(|a| a.sub != old.sub)
                {
                    c.release_owner_lineage(&old.sub);
                }
            }
        }
        Ok(self.push_all().await)
    }

    /// The local part's `syncLocalAccountFromBinding`: this node's own bind is a sign-in.
    fn sync_local(&self, a: &MeshAccount) {
        self.sync_local_account_from_binding(Some(a));
    }

    /// `d.mesh().Append(d.id, typ, now, f)` through the single writer (Go returns a failed save as the error).
    pub(crate) fn append_own(&self, typ: &str, f: &RecordFields) -> Result<(), String> {
        let at = self.core.now_ms();
        let res = self
            .core
            .commit_mesh(|m| m.set.append(&self.id, typ, at, f).map_err(|e| e.0));
        match res {
            Ok(c) => c.save_error.map_or(Ok(()), Err),
            Err(CommitError::Rejected(e)) => Err(e),
            Err(e) => Err(e.to_string()),
        }
    }

    /// `forgetRevoked`: tells the login service to drop the keys view `v` revokes that `old` did not; a compromised
    /// revoke of the binding's signer drops the binding itself, so the old one is used then.
    pub(crate) fn forget_revoked(&self, old: &View, v: &View) {
        let Some(b) = binding(v).or_else(|| binding(old)) else {
            return;
        };
        let me = &self.core.keys().node_id;
        // This node's own revoke is a leave, which forgets it in line before the keys go.
        let fs: Vec<PendingForget> = v
            .revoked
            .iter()
            .filter(|(k, m)| {
                !old.revoked.contains_key(*k) && !m.node_id.is_empty() && &m.node_id != me
            })
            .map(|(_, m)| PendingForget {
                node_id: m.node_id.clone(),
                login_url: b.login_url.clone(),
            })
            .collect();
        if fs.is_empty() {
            return;
        }
        if let Err(e) = self.admission.forgets.add(&fs) {
            self.core.log(&format!("forgets.json: {e}"));
        }
        self.refresh_ls_extras();
    }

    // What the other parts of the lane call (the joiner's vouch, leave and account deletion; the local part's
    // sign-out).

    /// `closeAllAccountSessions`: closes every kind 0x04 session this member serves (an account deletion).
    pub(crate) async fn close_all_account_sessions(&self) -> usize {
        self.admission.slots.close_all().await
    }

    /// `d.forgets.add(fs)`.
    pub(crate) fn forgets_add(&self, fs: &[PendingForget]) -> Result<(), String> {
        let res = self.admission.forgets.add(fs);
        self.refresh_ls_extras();
        res
    }

    /// `d.forgets.clearAll()`.
    pub(crate) fn forgets_clear_all(&self) -> Result<usize, String> {
        let res = self.admission.forgets.clear_all();
        self.refresh_ls_extras();
        res
    }

    /// `d.pending.clearAll()`.
    pub(crate) fn pending_clear_all(&self) -> Result<usize, String> {
        let res = self.admission.pending.clear_all();
        self.refresh_ls_extras();
        res
    }

    /// `d.pending.clearQRChallenges()`.
    pub(crate) fn pending_clear_qr_challenges(&self) -> Result<(), String> {
        self.admission.pending.clear_qr_challenges()
    }

    /// `d.pending.denyKey(signPub, denySubject, d.now())`: the denial of a phone, which has no pending entry
    /// (`phone_account_admit.go`). It is listed under the id its fingerprint gives, like a machine's.
    pub fn pending_deny_key(
        &self,
        sign_pub: &str,
        fingerprint: &str,
        name: &str,
        noise_pub: &str,
    ) -> Result<(), String> {
        let who = DenySubject {
            id: fingerprint.get(..9).unwrap_or(fingerprint).to_owned(),
            fingerprint: fingerprint.to_owned(),
            name: name.to_owned(),
            noise_pub: noise_pub.to_owned(),
        };
        self.admission
            .pending
            .deny_key(sign_pub, who, self.core.now_ms())
    }

    /// `d.pending.isDenied(signPub, d.now())`: lane P2-H's phone account admissions and client checks call it
    /// (`phone_account_admit.go:336,399`, `clients.go:152`).
    pub fn pending_is_denied(&self, sign_pub: &str) -> bool {
        self.admission
            .pending
            .is_denied(sign_pub, self.core.now_ms())
    }
}
