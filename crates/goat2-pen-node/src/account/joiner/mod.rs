//! The joining node's side: device login and its flights, the account join controller and its workers, vouch and
//! account deletion.
//!
//! Ports: `pen/internal/daemon/account.go` (435-718 `AccountJoin` .. `checkListed`; 1418-1778 login; 1914-2420
//! deletion), `account_join.go`, `login_flight.go`, `vouch.go` and `account_qr.go:525-583` (`AccountJoinQRRefresh`).
//! Ops `account.login`, `account.login.complete`, `account.join.cancel`, `account.join.qr.refresh`,
//! `account.delete`; task: the vouch loop.
//!
//! Every call into the other parts goes through [`seams::Seams`]; the dials to the account's members through
//! [`dial::AccountDialer`].
//!
//! Owner: lane P2-G (account), part `joiner`.

mod delete;
mod dial;
mod fleet_reset;
mod flights;
mod join_flow;
mod login;
mod meshsync;
mod ops;
mod race;
pub(crate) mod seams;
mod status;
#[cfg(test)]
#[path = "tests/testkit.rs"]
mod testkit;
#[cfg(test)]
#[path = "tests/tests_delete.rs"]
mod tests_delete;
#[cfg(test)]
#[path = "tests/tests_flights.rs"]
mod tests_flights;
#[cfg(test)]
#[path = "tests/tests_join.rs"]
mod tests_join;
#[cfg(test)]
#[path = "tests/tests_recovery.rs"]
mod tests_recovery;
#[cfg(test)]
#[path = "tests/tests_vouch.rs"]
mod tests_vouch;
mod verdict;
mod vouch;
mod workers;

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use goat2_pen_net::clock::Cancel;

// The API the other parts of the lane and the integrator call.
pub use delete::{
    DELETE_ACCOUNT_CONFIRM_PHRASE, DeleteAccountOptions, DeleteAccountResult, DeleteAccountStep,
};
pub use dial::{AccountDialer, DialCtx, NetAccountDialer};
pub use fleet_reset::FleetResetRequest;
pub use login::AccountLoginResult;
pub use meshsync::check_joined;
pub use race::{
    ERR_NO_MEMBER_ONLINE, ERR_NOT_APPROVED, JoinCtx, JoinFail, RaceHook, Reach, account_join_error,
};
pub use seams::{LoginErr, Seams};
pub use status::{AccountMeshJoinStatus, solo_mesh_blocker_message};
pub(crate) use verdict::HeldSignIn;

use super::Account;
use crate::runtime::{Core, Install};

/// A test hook with no argument.
pub type Hook = Arc<dyn Fn() + Send + Sync>;

/// This part's settings (`Default`: Go's production values).
#[derive(Clone, Default)]
pub struct Options {
    /// `AccountJoinRetry` (zero: 5 s).
    pub account_join_retry: Duration,
    /// `AccountJoinPatience` (zero: 30 min).
    pub account_join_patience: Duration,
    /// `AccountJoinInitialWait` (zero: 8 s).
    pub account_join_initial_wait: Duration,
    /// `AccountCheckPending`: how often a waiting machine asks what became of its request (zero: 10 s).
    pub account_check_pending: Duration,
    /// `FleetResetConfirmWait`: how long one fleet reset request waits for the person's confirmation (zero: 100 s).
    pub fleet_reset_confirm: Duration,
    /// `HasHostPhones`: the host's live phones check.
    pub has_host_phones: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    /// `raceHooks` (tests): before and after each machine's dial in an account join race.
    pub race_hooks: (Option<RaceHook>, Option<RaceHook>),
    /// `afterVouch` (tests): between a registry answer and the membership recheck.
    pub after_vouch: Option<RaceHook>,
    /// `testHooks.deleteBeforeUplinks` (tests).
    pub delete_before_uplinks: Option<Hook>,
    /// The view the vouch pass reads instead of the node's (tests: D7a keeps a bound view out of a scratch home).
    pub test_view: Option<Arc<dyn Fn() -> Arc<goat2_pen_proto::mesh::view::View> + Send + Sync>>,
    /// The seams (tests); none: [`seams::Lanes`].
    pub seams: Option<Arc<dyn Seams>>,
    /// The dialer (tests); none: [`NetAccountDialer`].
    pub dialer: Option<Arc<dyn AccountDialer>>,
}

impl std::fmt::Debug for Options {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Options")
            .field("account_join_retry", &self.account_join_retry)
            .field("account_join_patience", &self.account_join_patience)
            .field("account_join_initial_wait", &self.account_join_initial_wait)
            .field("seams", &self.seams.is_some())
            .field("dialer", &self.dialer.is_some())
            .finish_non_exhaustive()
    }
}

fn or(d: Duration, default: Duration) -> Duration {
    if d.is_zero() { default } else { d }
}

impl Options {
    /// `accountJoinRetryInterval`.
    pub fn retry(&self) -> Duration {
        or(self.account_join_retry, status::DEFAULT_ACCOUNT_JOIN_RETRY)
    }
    /// `accountJoinPatience`.
    pub fn patience(&self) -> Duration {
        or(
            self.account_join_patience,
            status::DEFAULT_ACCOUNT_JOIN_PATIENCE,
        )
    }
    /// `accountJoinInitialWait`.
    pub fn initial_wait(&self) -> Duration {
        or(
            self.account_join_initial_wait,
            status::DEFAULT_ACCOUNT_JOIN_INITIAL_WAIT,
        )
    }
    /// `accountCheckPendingInterval`.
    pub fn check_pending(&self) -> Duration {
        or(
            self.account_check_pending,
            status::DEFAULT_ACCOUNT_CHECK_PENDING,
        )
    }
    /// `fleetResetConfirmWait`.
    pub fn fleet_reset_confirm(&self) -> Duration {
        or(
            self.fleet_reset_confirm,
            status::DEFAULT_FLEET_RESET_CONFIRM,
        )
    }
}

/// This part's state.
pub(crate) struct Part {
    pub(crate) opts: Options,
    pub(crate) seams: Arc<dyn Seams>,
    pub(crate) dialer: Arc<dyn AccountDialer>,
    /// This node's identity, shared with the dials.
    pub(crate) identity: Arc<goat2_pen_proto::identity::PenIdentity>,
    /// `loginFlights` (the start fence and the flights, one lock).
    pub(crate) flights: flights::Flights,
    /// `fleetResets` / `displaced`.
    pub(crate) fleet: fleet_reset::FleetState,
    /// `acctJoinMu` / `acctJoin`.
    pub(crate) join: Mutex<status::JoinCtl>,
    /// `d.runContext()`: ends when the daemon stops.
    pub(crate) run: Cancel,
    /// This node, for the workers it spawns (set at install).
    me: OnceLock<Weak<Account>>,
    /// `vouchMu` / `vouchState` / `vouchLoaded`.
    pub(crate) vouch: Mutex<vouch::VouchBook>,
    /// `vouchRun`.
    pub(crate) vouch_run: tokio::sync::Mutex<()>,
    /// `vouchPoke`.
    pub(crate) vouch_poke: tokio::sync::Notify,
    /// `vouchViewChanged`.
    pub(crate) vouch_changed: AtomicBool,
    /// Vouch passes started (tests count them).
    pub(crate) vouch_passes: std::sync::atomic::AtomicU64,
}

impl std::fmt::Debug for Part {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Part")
            .field("opts", &self.opts)
            .field("flights", &self.flights)
            .finish_non_exhaustive()
    }
}

impl Part {
    pub(crate) fn new(
        core: &Arc<Core>,
        opts: &Options,
        id: &goat2_pen_proto::identity::PenIdentity,
    ) -> Result<Self, String> {
        let log = |m: &str| core.log(m);
        let identity =
            goat2_pen_proto::identity::PenIdentity::from_seeds(*id.sign_seed(), *id.noise_priv())
                .map_err(|e| e.to_string())?;
        Ok(Part {
            identity: Arc::new(identity),
            seams: seams::chosen(opts.seams.as_ref()),
            dialer: opts
                .dialer
                .clone()
                .unwrap_or_else(|| Arc::new(NetAccountDialer::new(core.standby().clone()))),
            flights: flights::Flights::load(Some(core.home().clone()), core.now_ms(), &log),
            fleet: fleet_reset::FleetState::load(core.home()),
            join: Mutex::new(status::JoinCtl::default()),
            run: Cancel::new(),
            me: OnceLock::new(),
            vouch: Mutex::new(vouch::VouchBook::default()),
            vouch_run: tokio::sync::Mutex::new(()),
            vouch_poke: tokio::sync::Notify::new(),
            vouch_changed: AtomicBool::new(false),
            vouch_passes: std::sync::atomic::AtomicU64::new(0),
            opts: opts.clone(),
        })
    }

    /// This node (none before install, or once it is gone).
    pub(crate) fn me(&self) -> Option<Arc<Account>> {
        self.me.get().and_then(Weak::upgrade)
    }
}

/// Registers this part's ops and the vouch loop; the loop also ends the part's run context when the daemon stops.
pub(crate) fn install(acct: &Arc<Account>, at: &mut Install<'_>) -> Result<(), String> {
    let _ = acct.joiner.me.set(Arc::downgrade(acct));
    ops::register(acct, at)?;
    let acct = Arc::clone(acct);
    at.task(Box::new(move |_core, stop| {
        Box::pin(async move {
            let mut s = stop.clone();
            let run = acct.joiner.run.clone();
            tokio::join!(
                async move {
                    s.stopped().await;
                    run.cancel();
                },
                acct.mesh_vouch_loop(stop),
            );
        })
    }));
    Ok(())
}

impl Account {
    /// `fenceNow`: snapshot the sign-in fence before requesting a code (login_flight.go:118-123).
    pub fn login_start_fence_now(&self) -> u64 {
        self.joiner.flights.fence_now()
    }

    /// `noteStart`: record a start against its fence (login_flight.go:125-154).
    pub fn note_login_start(
        &self,
        code: &str,
        fence: u64,
        expires_ms: i64,
        now_ms: i64,
    ) -> Result<(), LoginErr> {
        self.joiner
            .flights
            .note_start(code, fence, expires_ms, now_ms)
    }

    /// Whether `code` was started since the last fence and has not expired. Diagnostics only: a completion's check
    /// and its flight's start are one step under the flights' lock.
    pub fn login_start_is_valid(&self, code: &str, now_ms: i64) -> bool {
        self.joiner.flights.started(code, now_ms)
    }

    /// `loginFlights.forget()`: the fence of a sign-out or an account deletion. It ends every code started so far,
    /// on disk first, and marks and cancels every device login still polling, in one hold of the flights' lock
    /// (login_flight.go:251-287).
    pub fn forget_login_starts(&self) -> Result<(), String> {
        self.joiner.flights.forget()
    }
}
