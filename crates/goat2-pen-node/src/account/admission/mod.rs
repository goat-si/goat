//! A member's side of account joins: the kind 0x04 protocol, the pending book, approvals and denials, QR inspect and
//! approve, the mesh's account binding (`login-bind` / `account-unbind`) and the registry forgets.
//!
//! Layout: `protocol` (the member side of `mesh/account.go` and `check.go`) and `join` (the joiner side, for the joiner
//! part) over `store` (the mesh they sign through and the line I/O); `assertion` (Go's login checks and the QR
//! transcript); `pending` and `forgets` (the books and the forget loop); `desk` (the `account` session desk and its
//! slots); `approve` (approve, deny, bind, forgetRevoked, and what other parts call); `qr` (`account_qr.go`); `ops` (the
//! control ops). Calls into the other parts of the lane go straight to their owners (`local`'s sign-in, sign-out and
//! self-lockout refusal, the login client's `Forget`).
//!
//! What install attaches: the ops of [`ops::OPS`], the desk for [`DeskPath::Account`] on the sessions lane (when the
//! integrator set it), and one task: the forget loop, the feed of view changes into `forgetRevoked` and the refresh of
//! what `ls` shows. No `status` feature belongs to this part (Go's `Features` name none of it).
//!
//! Ports: `pen/internal/mesh/account.go`, `pen/internal/mesh/check.go` (`serveCheck`), `pen/internal/daemon/account.go`
//! (admission, approve, deny, bind, forgetRevoked), `account_qr.go` (but `AccountJoinQRRefresh`), `pending.go`,
//! `forgets.go`, `lockout.go` (as a seam), the `shared.go` pending helpers and `account_join.go:1158-1181`.
//!
//! Owner: lane P2-G (account), part `admission`.

use std::sync::Arc;
use std::time::Duration;

use futures_util::future::BoxFuture;
use tokio::sync::broadcast::error::RecvError;

use super::Account;
use super::local::ViewSpan;
use crate::runtime::bus::StopSignal;
use crate::runtime::{Core, Event, Install};
use crate::sessions::DeskPath;

mod approve;
mod assertion;
mod desk;
mod forgets;
mod join;
mod ops;
mod pending;
mod protocol;
mod qr;
mod store;
#[cfg(test)]
mod tests;

pub(crate) use assertion::{binding, check as check_assertion, device_pub_key_hash};
pub(crate) use forgets::{ForgetError, LoginForget};
pub use join::AccountOutcome;
pub(crate) use join::{account_join, check_pending, refresh_account_qr};
pub use pending::PendingStatus;
pub(crate) use pending::{DENIED, deny_ttl_ms};
pub(crate) use qr::bound_account_id_from_view;
pub(crate) use store::StoreError;

/// A test's hook on each registry forget: the node id, the error, and whether it stays queued (Go's `OnForget`).
pub(crate) type OnForget = Arc<dyn Fn(&str, Option<&ForgetError>, bool) + Send + Sync>;
/// A test's wait between forget retries (Go's `RetryAfter`).
pub(crate) type RetryAfter = Arc<dyn Fn(Duration) -> BoxFuture<'static, ()> + Send + Sync>;

/// This part's settings (`Default` is Go's production values).
#[derive(Clone)]
pub struct Options {
    /// `AccountWait`: the wait for a joiner's assertion and for its card (10 s).
    pub account_wait: Duration,
    /// `forgetFirstRetry` and `forgetMaxRetry`: the forget loop's backoff (30 s to 1 h).
    pub forget_first_retry: Duration,
    pub forget_max_retry: Duration,
    /// How often `ls`'s pending count is recounted as requests expire (Go counts at each `ls`).
    pub ls_every: Duration,
    /// Go's `OnForget`.
    pub(crate) on_forget: Option<OnForget>,
    /// Go's `RetryAfter`.
    pub(crate) retry_after: Option<RetryAfter>,
    /// Go's `beforeAccountAdmit` test hook: runs before an approval's admit is signed.
    pub(crate) before_account_admit: Option<Arc<dyn Fn() + Send + Sync>>,
    /// The login service's forget (tests; none is the login client's, [`forgets::ClientForget`]).
    pub(crate) forget: Option<Arc<dyn LoginForget>>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            account_wait: protocol::ACCOUNT_WAIT,
            forget_first_retry: Duration::from_secs(30),
            forget_max_retry: Duration::from_secs(60 * 60),
            ls_every: Duration::from_secs(30),
            on_forget: None,
            retry_after: None,
            before_account_admit: None,
            forget: None,
        }
    }
}

impl std::fmt::Debug for Options {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Options")
            .field("account_wait", &self.account_wait)
            .field("forget_first_retry", &self.forget_first_retry)
            .field("forget_max_retry", &self.forget_max_retry)
            .field("ls_every", &self.ls_every)
            .finish_non_exhaustive()
    }
}

/// This part's state.
pub(crate) struct Part {
    pub(crate) pending: pending::PendingBook,
    pub(crate) forgets: forgets::ForgetBook,
    pub(crate) slots: Arc<desk::Slots>,
    /// Tests: the mesh admits sign through (a record set in memory, since D7a refuses account records on the core).
    #[cfg(test)]
    pub(crate) test_store: std::sync::OnceLock<Arc<dyn store::AccountStore>>,
    /// Tests: the listed approver phone (P2-E's registration list otherwise).
    #[cfg(test)]
    pub(crate) test_phone: std::sync::OnceLock<goat2_pen_proto::control::holder::HolderClient>,
}

impl std::fmt::Debug for Part {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Part")
            .field("pending", &self.pending)
            .field("forgets", &self.forgets)
            .field("slots", &self.slots)
            .finish_non_exhaustive()
    }
}

impl Part {
    /// Loads `pending.json` and `forgets.json` (Go's `loadPending` and `loadForgets` at the daemon's start).
    pub(crate) fn new(core: &Arc<Core>, _opts: &Options) -> Result<Self, String> {
        Ok(Part {
            pending: pending::PendingBook::load(core.home())?,
            forgets: forgets::ForgetBook::load(core.home())?,
            slots: Arc::new(desk::Slots::default()),
            #[cfg(test)]
            test_store: std::sync::OnceLock::new(),
            #[cfg(test)]
            test_phone: std::sync::OnceLock::new(),
        })
    }
}

/// Registers this part's ops, desk and task.
pub(crate) fn install(acct: &Arc<Account>, at: &mut Install<'_>) -> Result<(), String> {
    ops::register(acct, at)?;
    if let Some(s) = acct.hooks().sessions() {
        s.set_desk(
            DeskPath::Account,
            Arc::new(desk::AccountDesk(Arc::downgrade(acct))),
        );
    }
    acct.refresh_ls_extras();
    let a = Arc::clone(acct);
    at.task(Box::new(move |_core, stop| Box::pin(run(a, stop))));
    Ok(())
}

/// The part's task: the forget loop, beside the view feed and the `ls` refresh, until the daemon stops.
async fn run(acct: Arc<Account>, stop: StopSignal) {
    tokio::join!(
        forgets::forget_loop(Arc::clone(&acct), stop.clone()),
        watch_views(Arc::clone(&acct), stop.clone()),
        refresh_ls(acct, stop),
    );
}

/// Feeds each view the hook samples, with the one before it, to the account half of Go's `viewChanged`
/// ([`Account::account_view_changed`]: the logout of a lost binding, `forgetRevoked`, the refresh poke), one
/// transition at a time in publication order, outside every lock. Each sample reads the view with the hub's generation
/// (one hub lock), and the transition carries both generations, so the logout clears only a sign-in applied before
/// the unbinding view was published, however late this hook runs. Like Go's `viewChanged` (daemon.go:1280-1287), which
/// reads the newest view and compares it with `lastView`, views published between two samples are not seen one by one.
async fn watch_views(acct: Arc<Account>, mut stop: StopSignal) {
    let mut events = acct.core.bus().subscribe();
    let (mut last, mut last_gen) = acct.published_view();
    loop {
        let ev = tokio::select! {
            e = events.recv() => e,
            _ = stop.stopped() => return,
        };
        match ev {
            Ok(Event::ViewChanged { .. }) | Err(RecvError::Lagged(_)) => {}
            Ok(_) => continue,
            Err(RecvError::Closed) => return,
        }
        let (v, generation) = acct.published_view();
        if !Arc::ptr_eq(&v, &last) {
            let span = ViewSpan {
                after: last_gen,
                by: generation,
            };
            acct.account_view_changed(&last, &v, span).await;
            last = v;
        }
        // The old view is still the newest at this generation (or the new one now is).
        last_gen = generation;
    }
}

/// Recounts `ls`'s pending requests as they expire.
async fn refresh_ls(acct: Arc<Account>, mut stop: StopSignal) {
    let mut t = tokio::time::interval(acct.opts.admission.ls_every);
    loop {
        tokio::select! {
            _ = t.tick() => acct.refresh_ls_extras(),
            _ = stop.stopped() => return,
        }
    }
}
