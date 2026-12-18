//! This node's account state, the entitlement the uplinks present and its refresh, status, logout and sign-out.
//!
//! Ports: `pen/internal/daemon/account.go` (local state, entitlement, deletion hold, status, early access, logout,
//! push revocation), `entitlement_refresh.go`, `signout.go`, `wallsleep.go`, `lockout.go`.
//!
//! What other parts call is on `impl Account` in this folder: [`LocalAccountState`] and
//! `set_local_account_state(_guarded)`, `sync_local_account_from_binding`, `entitlement_token`,
//! `set_entitlement_token`, `account_status`, `mesh_join_status` / `set_mesh_join_status` /
//! `update_mesh_join_status`, `account_logout`, the deletion hold (`deletion_holds`, `set_deletion_hold`,
//! `begin_account_deletion`, `lift_deletion_hold`), the delete intent (`load_delete_intent`, `save_delete_intent`,
//! `remove_delete_intent`), the push revocation helpers, `node_name`, `poke_entitlement_refresh`,
//! `cache_entitlement_counts`, `honour_sign_out_request`; and the free functions [`resolve_login_url`],
//! [`valid_push_gateway_url`] and `reject_remote_self_lockout`. Calls into the other parts go through `seams.rs`.
//!
//! Owner: lane P2-G (account), part `local`.

mod claims;
mod entitlement;
mod logout;
mod ops;
mod seams;
mod signin;
mod signout;
mod state;
mod status;
mod wallsleep;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use goat2_pen_proto::control::answers::AccountMeshJoinStatus;

// The API the other parts and the integrator use; `account/mod.rs` (the lead's) keeps this module private until then.
#[allow(unused_imports)]
pub use claims::{
    EntitlementTiming, compute_entitlement_refresh_delay, decode_entitlement_early_access,
    decode_entitlement_timing, entitlement_allows_relay, entitlement_refuses_relay,
};
#[allow(unused_imports)]
pub use entitlement::{EntitlementCell, REFRESH_LEAD, REFRESH_MAX_BACKOFF, REFRESH_MIN_BACKOFF};
#[allow(unused_imports)]
pub use logout::{
    PUSH_REVOKE_TIMEOUT, PushRevoker, new_http_push_revoker, push_revoke_context,
    valid_push_device_id,
};
#[allow(unused_imports)]
pub use ops::OPS;
#[allow(unused_imports)]
pub use signin::{ERR_LOGIN_FLIGHT_FORGOTTEN, SetStateError, StateGuard};
#[allow(unused_imports)]
pub(crate) use signout::reject_remote_self_lockout;
#[allow(unused_imports)]
pub use signout::{
    ERR_REMOTE_SELF_LOCKOUT_BLOCKED, SIGN_OUT_EVERY, SIGN_OUT_PUSH_WAIT, request_sign_out,
    sign_out_pending,
};
#[allow(unused_imports)]
pub use state::{
    ACCOUNT_DELETED_HOLD_FILE, ACCOUNT_SIGNED_OUT_FILE, ACCOUNT_STATE_FILE,
    DELETE_ACCOUNT_CONFIRM_PHRASE, DELETE_INTENT_FILE, DeleteIntent, ENTITLEMENT_TOKEN_FILE,
    LocalAccountState, load_entitlement_token, zero_secret_bytes,
};
#[allow(unused_imports)]
pub use status::{login_env, resolve_login_url, resolve_login_url_with, valid_push_gateway_url};
#[allow(unused_imports)]
pub use wallsleep::{WALL_SLEEP_SLICE, WallWait, go_duration, wait_until_wall};

use super::Account;
use crate::runtime::{Core, Install};

/// `Options.OnEntitlementRefresh`: told every refresh outcome (the error text, or none).
#[derive(Clone)]
pub struct RefreshHook(pub Arc<dyn Fn(Option<String>) + Send + Sync>);

impl std::fmt::Debug for RefreshHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RefreshHook")
    }
}

/// This part's settings (Go's daemon `Options` fields of this part).
#[derive(Debug, Clone)]
pub struct Options {
    /// `EntitlementRefreshMinBackoff` (zero: 10 s).
    pub refresh_min_backoff: Duration,
    /// `EntitlementRefreshMaxBackoff` (zero: 5 min).
    pub refresh_max_backoff: Duration,
    /// `EntitlementRefreshLead` (zero: 5 min).
    pub refresh_lead: Duration,
    /// `OnEntitlementRefresh`.
    pub on_entitlement_refresh: Option<RefreshHook>,
    /// `OnPushRevoke` (the CLI builds it from `GOAT2_PEN_PUSH_URL` with [`new_http_push_revoker`]).
    pub on_push_revoke: Option<PushRevoker>,
    /// `wallSleepSlice`.
    pub wall_sleep_slice: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            refresh_min_backoff: REFRESH_MIN_BACKOFF,
            refresh_max_backoff: REFRESH_MAX_BACKOFF,
            refresh_lead: REFRESH_LEAD,
            on_entitlement_refresh: None,
            on_push_revoke: None,
            wall_sleep_slice: WALL_SLEEP_SLICE,
        }
    }
}

/// This part's state.
pub(crate) struct Part {
    /// The account state (Go's `localAcct` under `d.mu`) and the entitlement the uplinks present.
    pub(crate) cell: Arc<EntitlementCell>,
    /// `deletionHold`.
    pub(crate) deletion_hold: AtomicBool,
    /// `acctJoin.status` (the joiner sets it).
    pub(crate) mesh_join: Mutex<Option<AccountMeshJoinStatus>>,
    /// Go's `runCtx != nil`: the daemon runs (this part's task started and has not stopped).
    pub(crate) running: AtomicBool,
    /// `signOutChecks`.
    pub(crate) sign_out_checks: AtomicU64,
    /// Unit tests: seams answer as Go does with the other parts' state empty.
    #[cfg(test)]
    pub(crate) test_empty_parts: AtomicBool,
}

impl std::fmt::Debug for Part {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Part")
            .field("deletion_hold", &self.deletion_hold.load(Ordering::SeqCst))
            .field("running", &self.running.load(Ordering::SeqCst))
            .finish_non_exhaustive()
    }
}

impl Part {
    /// Loads the deletion hold (fail closed: a hold file this cannot rule out holds) and the account state
    /// (`daemon.go:596-603`).
    pub(crate) fn new(
        core: &Arc<Core>,
        _opts: &Options,
        cell: Arc<EntitlementCell>,
    ) -> Result<Self, String> {
        cell.set_log(Arc::clone(&core.settings().log));
        let hold = match std::fs::metadata(core.home().path(ACCOUNT_DELETED_HOLD_FILE)) {
            Ok(_) => true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(e) => {
                core.log(&format!(
                    "{ACCOUNT_DELETED_HOLD_FILE}: {e} (holding the relay uplinks)"
                ));
                true
            }
        };
        let (st, logs) = state::load_local_account_state(core.home());
        for l in logs {
            core.log(&l);
        }
        cell.with(|i| i.local_acct = st);
        Ok(Part {
            cell,
            deletion_hold: AtomicBool::new(hold),
            mesh_join: Mutex::new(None),
            running: AtomicBool::new(false),
            sign_out_checks: AtomicU64::new(0),
            #[cfg(test)]
            test_empty_parts: AtomicBool::new(false),
        })
    }
}

impl Account {
    /// `acctSave`.
    pub(crate) fn acct_save(&self) -> MutexGuard<'_, ()> {
        self.shared
            .acct_save
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }
}

/// Registers the ops, the signed-in reach policy and the entitlement refresh loop.
pub(crate) fn install(acct: &Arc<Account>, at: &mut Install<'_>) -> Result<(), String> {
    ops::register(acct, at)?;
    status::install_reach(acct, at);
    let a = Arc::clone(acct);
    at.task(Box::new(move |_core, stop| {
        Box::pin(async move {
            a.local.running.store(true, Ordering::SeqCst);
            Arc::clone(&a).entitlement_refresh_loop(stop).await;
            a.local.running.store(false, Ordering::SeqCst);
        })
    }));
    Ok(())
}

#[cfg(test)]
mod tests;
