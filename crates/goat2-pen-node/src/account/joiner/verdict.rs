//! What a join error means for the flow, the machines that refused this one, and the sign-in a join flow keeps for an
//! invite join on the same machine (`pen/internal/daemon/join_verdict.go`).
//!
//! Owner: lane P2-G (account), part `joiner`.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use goat2_pen_net::clock::Cancel;
use goat2_pen_proto::login::ASSERTION_SKEW_SECS;

use super::join_flow::{Flow, TokenCopy};
use super::race::JoinFail;
use super::status::{AccountMeshJoinStatus, count};
use crate::account::Account;
use crate::account::admission::{
    binding, bound_account_id_from_view, check_assertion, deny_ttl_ms,
};
use crate::account::client::{OfferedMember, Token};

/// The refusal codes of `AccountMeshJoinStatus::refusal_code`. They are for display: nothing here or in the app decides
/// on them, since a member's text is behind some of them.
pub(crate) const REFUSAL_DENIED: &str = "denied_by_member";
pub(crate) const REFUSAL_REVOKED: &str = "revoked";
pub(crate) const REFUSAL_NOT_MEMBER: &str = "not_member";
pub(crate) const REFUSAL_BINDING_MISMATCH: &str = "binding_mismatch";
pub(crate) const REFUSAL_ACCOUNT_DELETING: &str = "account_deleting";
pub(crate) const REFUSAL_OTHER: &str = "other";

/// `joinVerdict`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// Try again: a machine that went away, a relay that dropped the session or a close without an explained refusal
    /// says nothing about whether this machine may join.
    Again,
    /// The mesh admitted this machine already.
    AlreadyMember,
    /// Final; `denied_until_ms` is when a denial ends (0: not a denial, or the member did not say).
    Refused {
        code: &'static str,
        denied_until_ms: i64,
    },
}

/// `judgeJoin`: only a member's explained refusal or a result that cannot change is a refusal.
pub(crate) fn judge_join(e: &JoinFail, now_ms: i64) -> Verdict {
    let (reason, not_member, until) = match e {
        JoinFail::Own { code, .. } => {
            return Verdict::Refused {
                code,
                denied_until_ms: 0,
            };
        }
        JoinFail::Mismatch(_) => {
            return Verdict::Refused {
                code: REFUSAL_OTHER,
                denied_until_ms: 0,
            };
        }
        JoinFail::Refused {
            reason,
            not_member,
            denied_until_ms,
        } => (reason.as_str(), *not_member, *denied_until_ms),
        _ => return Verdict::Again,
    };
    if reason == "already a member" {
        return Verdict::AlreadyMember;
    }
    if reason.starts_with("qr_rate_limited") {
        return Verdict::Again; // an older member that queues nothing past its QR limit
    }
    let code = refusal_code_of(reason, not_member);
    Verdict::Refused {
        code,
        denied_until_ms: if code == REFUSAL_DENIED {
            clamp_denied_until(until, now_ms)
        } else {
            0
        },
    }
}

/// `clampDeniedUntil`: keeps a member's word on when its denial ends within the longest denial there is.
pub(crate) fn clamp_denied_until(until: i64, now_ms: i64) -> i64 {
    if until <= now_ms {
        return 0;
    }
    until.min(now_ms.saturating_add(deny_ttl_ms(3)))
}

fn refusal_code_of(reason: &str, not_member: bool) -> &'static str {
    let has = |parts: &[&str]| parts.iter().any(|p| reason.contains(p));
    if not_member {
        REFUSAL_NOT_MEMBER
    } else if reason.starts_with("a member denied this machine") {
        REFUSAL_DENIED
    } else if has(&["this key was revoked"]) {
        REFUSAL_REVOKED
    } else if has(&["account deletion is in progress"]) {
        REFUSAL_ACCOUNT_DELETING
    } else if has(&[
        "not bound to",
        "for another account",
        "another Google account",
        "another login service",
        "not signed by this login key",
    ]) {
        REFUSAL_BINDING_MISMATCH
    } else {
        REFUSAL_OTHER
    }
}

/// `refuserSet`: the machines that refused this one during a join flow, by node id. A machine that refuses may hold a
/// revoke the admitting member left out, so the join is adopted only once every one of them took part again: a refuser
/// that goes offline must not make its refusal disappear.
#[derive(Debug, Default)]
pub(crate) struct RefuserSet(Mutex<BTreeMap<String, String>>);

impl RefuserSet {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<String, String>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(crate) fn add(&self, node_id: &str, name: &str) {
        self.lock().insert(node_id.to_owned(), name.to_owned());
    }
    pub(crate) fn accepted(&self, node_id: &str) {
        self.lock().remove(node_id);
    }
    pub(crate) fn names(&self) -> Vec<String> {
        let mut out: Vec<String> = self.lock().values().cloned().collect();
        out.sort();
        out
    }
}

/// `joinFacts`: what every status of one join flow carries, and the flow's refusers.
#[derive(Clone, Debug, Default)]
pub(crate) struct JoinFacts {
    pub listed_hosts: usize,
    pub fleet_reset: bool,
    pub refusers: Arc<RefuserSet>,
}

impl JoinFacts {
    pub(crate) fn of(tok: &Token, me: &str) -> Self {
        let members = tok
            .mesh
            .as_ref()
            .and_then(|m| m.members.as_deref())
            .unwrap_or(&[]);
        JoinFacts {
            listed_hosts: listed_host_count(members, me),
            fleet_reset: tok.capabilities.fleet_reset,
            refusers: Arc::default(),
        }
    }
    pub(crate) fn stamp(&self, st: &mut AccountMeshJoinStatus) {
        st.listed_host_count = Some(count(self.listed_hosts));
        st.fleet_reset_supported = self.fleet_reset;
    }
}

/// `listedHostCount`: the machines the login service lists for the account besides this one.
pub(crate) fn listed_host_count(members: &[OfferedMember], me: &str) -> usize {
    members
        .iter()
        .filter(|m| m.is_host() && m.node_id != me)
        .count()
}

/// `heldSignIn`: the sign-in a join flow keeps while its assertion lives, so that an invite join on the same machine can
/// finish it. The join controller owns it and drops it (which wipes its secrets) when the flow ends signed in, is
/// cancelled or replaced, or the assertion expires.
pub(crate) struct HeldSignIn {
    pub tok: TokenCopy,
    pub prov: String,
    pub login_url: String,
    /// The started device code (`login_start_key`) of a fleet reset sign-in, `None` for an ordinary one, and that the
    /// service already made this mesh the account's. Such a sign-in finishes nothing but its reset.
    pub reset: Option<[u8; 32]>,
    pub accepted: bool,
    /// Which sign-in this is, for the expiry that must end only its own.
    id: u64,
    expiry: Option<tokio::task::AbortHandle>,
}

impl HeldSignIn {
    fn take_token(&mut self) -> TokenCopy {
        TokenCopy(std::mem::take(&mut self.tok.0))
    }
}

impl Drop for HeldSignIn {
    fn drop(&mut self) {
        if let Some(t) = self.expiry.take() {
            t.abort();
        }
    }
}

impl std::fmt::Debug for HeldSignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeldSignIn").finish_non_exhaustive()
    }
}

impl Account {
    /// `holdSignInLocked`: makes `tok` the one sign-in join generation `join_gen` keeps until its assertion expires;
    /// false when the generation is over or the token has no assertion.
    pub(crate) fn hold_sign_in(
        &self,
        join_gen: u64,
        tok: &Token,
        prov: &str,
        login_url: &str,
        reset: Option<[u8; 32]>,
    ) -> bool {
        let Some(exp) = tok.assertion.as_ref().map(|a| a.claims.exp) else {
            return false;
        };
        let mut held = HeldSignIn {
            tok: TokenCopy(tok.clone()),
            prov: prov.to_owned(),
            login_url: login_url.to_owned(),
            reset,
            accepted: false,
            id: 0,
            expiry: None,
        };
        let mut j = self.join_ctl();
        if j.join_gen != join_gen {
            return false;
        }
        j.next_held += 1;
        held.id = j.next_held;
        if let Some(me) = self.joiner.me() {
            let (id, me) = (held.id, Arc::downgrade(&me));
            let left = exp
                .saturating_add(ASSERTION_SKEW_SECS)
                .saturating_mul(1000)
                .saturating_sub(self.now_ms());
            let left = Duration::from_millis(u64::try_from(left).unwrap_or(0));
            let expire = async move {
                tokio::time::sleep(left).await;
                if let Some(a) = me.upgrade() {
                    let mut j = a.join_ctl();
                    if j.held.as_ref().is_some_and(|h| h.id == id) {
                        j.held = None;
                    }
                }
            };
            held.expiry = Some(tokio::spawn(expire).abort_handle());
        }
        j.held = Some(held);
        true
    }

    /// `takeAccountJoin`: ends the account join like `cancel_account_join_non_blocking(true)` and hands its sign-in to
    /// the caller. The generation is the one the cancel produced: whatever the caller does with the sign-in stops being
    /// valid when a sign-out, a deletion or a newer sign-in moves it on.
    pub(crate) fn take_account_join(&self) -> (u64, Option<HeldSignIn>) {
        let held = self.join_ctl().held.take();
        (self.cancel_account_join_non_blocking(true), held)
    }

    /// The last step of an invite join (`Daemon.join` after the swap): the sign-in the account join held, when it is
    /// for the joined mesh's account, finishes here under the generation that ended that join, so a sign-out or a newer
    /// sign-in meanwhile stops it. Whether the person still has to sign in on this machine.
    pub(crate) async fn finish_invite_join(
        &self,
        taken: Option<(u64, Option<HeldSignIn>)>,
    ) -> bool {
        let v = self.core.view();
        if let Some((join_gen, Some(mut held))) = taken
            && held.reset.is_none()
            // The account may have another fleet by now (a reset), while this mesh still carries its binding: the service
            // would not register this machine here.
            && held.tok.0.mesh.as_ref().is_none_or(|m| m.mesh_id == v.mesh_id)
            && let Some(b) = binding(&v)
            && let Some(a) = held.tok.0.assertion.as_ref()
            && check_assertion(a, &b, self.now_ms()).is_ok()
        {
            let ctx = self.joiner.run.child();
            if self.own_account_join(join_gen, ctx.clone()) {
                let flow = Flow {
                    join_gen,
                    start_mesh: v.mesh_id.clone(),
                    has_host_phones: false,
                    prov: std::mem::take(&mut held.prov),
                    login_url: std::mem::take(&mut held.login_url),
                    tok: held.take_token(),
                    deletions: self.deletion_epoch(),
                };
                let done = self
                    .finalize_joined_account(&ctx, &flow, &v.mesh_id, v.members.len())
                    .await;
                ctx.cancel();
                match done {
                    Ok(()) => return false,
                    Err(e) => self.core.log(&format!(
                        "invite join: the waiting sign-in could not be finished: {e}"
                    )),
                }
            }
        }
        // Signed in to the joined mesh's account already: nothing is left to do.
        let st = self.joiner.seams.account_status(self);
        !(st.signed_in && v.account.is_some() && st.account_id == bound_account_id_from_view(&v))
    }

    /// `ownAccountJoin`: lets a step that goes on after [`Account::take_account_join`] be cancelled like a join worker;
    /// false when generation `join_gen` is over.
    pub(crate) fn own_account_join(&self, join_gen: u64, cancel: Cancel) -> bool {
        let mut j = self.join_ctl();
        if j.join_gen != join_gen {
            return false;
        }
        j.cancel = Some(cancel);
        true
    }

    /// `joinRefusers`: the refuser set of join generation `join_gen`, none when the flow is over (its next check ends
    /// it).
    pub(crate) fn join_refusers(&self, join_gen: u64) -> Option<Arc<RefuserSet>> {
        let j = self.join_ctl();
        if j.join_gen != join_gen {
            return None;
        }
        j.facts.as_ref().map(|f| Arc::clone(&f.refusers))
    }

    /// `joinEnded`: the flow reached a state no retry changes.
    pub(crate) fn join_ended(&self) -> bool {
        self.account_join_status()
            .is_some_and(|s| s.state == "conflict_non_solo" || s.state == "refused")
    }
}
