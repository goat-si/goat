//! A sign-out no control call delivered (`signout.pending`, left by `goat2-pen logout`), and the refusal of a remote
//! caller's self-lockout.
//!
//! Ports `pen/internal/daemon/signout.go` (`RequestSignOut`, `SignOutPending`, `signOutLoop`, `honourSignOutRequest`,
//! `dropSignOutRequest`, `signInEndsRequestLocked`) and `lockout.go` (`rejectRemoteSelfLockout`).
//!
//! The integrator routes P2-A's check (`runtime/failclosed.rs`, which fails the node closed while D7a stands) to
//! [`Account::honour_sign_out_request`] and replaces P2-A's loop with [`Account::sign_out_loop`] once D7a is lifted.
//!
//! Owner: lane P2-G (account), part `local`.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use goat2_pen_proto::control::Request;
use goat2_pen_store::Home;
use goat2_pen_store::account_state::SIGNOUT_PENDING_FILE;

use super::super::Account;
use super::super::client::Ctx;
use crate::runtime::StopSignal;

/// `signOutPushWait`: bounds the push revocation of a requested sign-out.
pub const SIGN_OUT_PUSH_WAIT: Duration = Duration::from_secs(5);
/// `signOutEvery`.
#[allow(dead_code)] // reason: the integrator runs sign_out_loop with it
pub const SIGN_OUT_EVERY: Duration = Duration::from_secs(1);
/// `ErrRemoteSelfLockoutBlocked`.
pub const ERR_REMOTE_SELF_LOCKOUT_BLOCKED: &str = "remote_self_lockout_blocked";

/// `RequestSignOut`: records a sign-out for the daemon to honour.
#[allow(dead_code)] // reason: the logout verb (goat2-pen-cli) writes the request with it
pub fn request_sign_out(home: &Home) -> Result<(), String> {
    home.write_atomic(SIGNOUT_PENDING_FILE, b"1\n", 0o600)
        .map_err(|e| e.to_string())
}

/// `SignOutPending`: anything but a definite "does not exist" counts.
pub fn sign_out_pending(home: &Home) -> bool {
    !matches!(
        std::fs::metadata(home.path(SIGNOUT_PENDING_FILE)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound
    )
}

/// `rejectRemoteSelfLockout`: a remote caller cannot log this node out, unbind it or switch its account.
pub(crate) fn reject_remote_self_lockout(req: &Request) -> Result<(), String> {
    if req.caller == "remote" {
        return Err(ERR_REMOTE_SELF_LOCKOUT_BLOCKED.into());
    }
    Ok(())
}

impl Account {
    /// `signOutLoop`: every `every` (the first check one period after the start), honours a pending request.
    pub async fn sign_out_loop(self: Arc<Self>, every: Duration, mut stop: StopSignal) {
        let mut t = tokio::time::interval(every);
        t.tick().await;
        loop {
            tokio::select! {
                _ = stop.stopped() => return,
                _ = t.tick() => {
                    self.honour_sign_out_request().await;
                    self.local.sign_out_checks.fetch_add(1, Ordering::SeqCst);
                }
            }
        }
    }

    /// How many checks [`Account::sign_out_loop`] made (tests wait on it instead of sleeping).
    pub fn sign_out_checks(&self) -> u64 {
        self.local.sign_out_checks.load(Ordering::SeqCst)
    }

    /// `honourSignOutRequest`: runs a pending sign-out (push revocation included, bounded by
    /// [`SIGN_OUT_PUSH_WAIT`]); on failure the request stays for the next check.
    pub async fn honour_sign_out_request(&self) {
        if !sign_out_pending(self.core.home()) {
            return;
        }
        let ctx = Ctx::background().with_timeout(SIGN_OUT_PUSH_WAIT);
        if let (Err(e), _) = self.account_logout(&ctx, true).await {
            self.core.log(&format!(
                "pending sign-out: {e} (asked again at the next check)"
            ));
        }
    }

    /// `dropSignOutRequest`: callers hold `acct_save`.
    pub(crate) fn drop_sign_out_request(&self) {
        if let Err(e) = self.core.home().remove(SIGNOUT_PENDING_FILE) {
            self.core.log(&format!("{SIGNOUT_PENDING_FILE}: {e}"));
        }
    }

    /// `signInEndsRequestLocked`: a node signed in now counts a sign-in and ends a request written before it.
    /// Callers hold `acct_save`.
    pub(crate) fn sign_in_ends_request_locked(&self) {
        if !self.signed_in() {
            return;
        }
        self.bump_acct_gen_locked();
        self.drop_sign_out_request();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_callers_cannot_lock_this_node_out() {
        let mut req = Request::default();
        assert!(reject_remote_self_lockout(&req).is_ok());
        req.caller = "local".into();
        assert!(reject_remote_self_lockout(&req).is_ok());
        req.caller = "remote".into();
        assert_eq!(
            reject_remote_self_lockout(&req).unwrap_err(),
            "remote_self_lockout_blocked"
        );
    }
}
