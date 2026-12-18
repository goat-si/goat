//! Daemon options (`daemon.go` `Options`): what the runtime and the control socket read. Later lanes keep their own
//! settings in their own types and reach the core through [`super::Install`], never through this struct.
//!
//! Owner: lane P2-A (runtime + control). Ports `pen/internal/daemon/daemon.go:30-221` (the fields P2-A serves) and the
//! test variables of `control.go:200-206` and `servicedial.go:28-43` as [`ControlLimits`].

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use goat2_pen_proto::control::snapshot::{MAX_SNAP_WATCHERS, SNAP_WATCHER_BACKLOG};
use goat2_pen_proto::control::{CONTROL_CONN_CAP, REQUEST_TIMEOUT_MS, WRITE_TIMEOUT_MS};
use goat2_pen_proto::noise::PqMode;
use goat2_pen_store::Home;

use super::direct::DirectRequest;

/// Where the daemon logs one message (Go's `Logf`; the CLI writes `2006/01/02 15:04:05 msg` to stderr).
pub type LogSink = Arc<dyn Fn(&str) + Send + Sync>;
/// The wall clock (Go's `Now`).
pub type Clock = Arc<dyn Fn() -> SystemTime + Send + Sync>;

/// The build version `status` reports (`pen <version>` of `goat2-pen-rust version`; `dev` when unset).
pub const VERSION: &str = match option_env!("GOAT2_PEN_VERSION") {
    Some(v) => v,
    None => "dev",
};

/// `serviceDialCap`: `service.dial*` streams at once, a pool apart from the control slots (servicedial.go:28-43).
pub const SERVICE_DIAL_CAP: usize = 512;

/// The control socket's bounds (Go's package variables, which tests lower).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlLimits {
    /// Control connections open at once (`controlConnCap`, 512).
    pub conn_cap: usize,
    /// `service.dial*` streams at once (`serviceDialCap`, 512).
    pub dial_cap: usize,
    /// Wait for a request line (`controlRequestTimeout`, 10 s).
    pub request_timeout: Duration,
    /// Bound on each reply write (`controlWriteTimeout`, 5 s).
    pub write_timeout: Duration,
    /// `watch.snapshot` streams at once (8).
    pub snapshot_watchers: usize,
    /// Lines a watcher may fall behind before it is closed (16).
    pub watcher_backlog: usize,
    /// How long shutdown waits for running handlers and lane tasks before it ends them.
    pub drain: Duration,
}

impl Default for ControlLimits {
    fn default() -> Self {
        ControlLimits {
            conn_cap: CONTROL_CONN_CAP,
            dial_cap: SERVICE_DIAL_CAP,
            request_timeout: Duration::from_millis(REQUEST_TIMEOUT_MS),
            write_timeout: Duration::from_millis(WRITE_TIMEOUT_MS),
            snapshot_watchers: MAX_SNAP_WATCHERS,
            watcher_backlog: SNAP_WATCHER_BACKLOG,
            drain: Duration::from_secs(5),
        }
    }
}

/// One daemon's options.
pub struct Options {
    /// The opened home (`Store`).
    pub home: Home,
    pub log: LogSink,
    /// Runs once the control socket accepts requests (`Ready`).
    pub ready: Option<Box<dyn FnOnce() + Send>>,
    pub now: Clock,
    /// `ZeroRelayAnonymous`: a signed-out node nobody is meant to reach opens no relay uplink.
    pub zero_relay_anonymous: bool,
    /// `StrictRelayEntitlement`: relay uplinks need an entitlement that permits them.
    pub strict_relay_entitlement: bool,
    /// The node honours account and deletion state (the account lane P2-G and the clients lane P2-H are installed):
    /// D7a's start refusal of account files and its transition check of account binding and lock records are lifted,
    /// and a pending sign-out is the account lane's to honour. Off (the default) keeps P2-A's D7a refusal; a daemon
    /// with it on refuses to run unless a lane installed the account gate ([`super::Install::accounts`]).
    pub honour_accounts: bool,
    /// The PQ policy in force (`up_policy`, with the saved marker applied); sessions (P2-D) read it.
    pub pq_mode: PqMode,
    /// What `GOAT2_PEN_DIRECT` asks for.
    pub direct: DirectRequest,
    pub limits: ControlLimits,
    /// How often a pending sign-out is looked for (`signOutEvery`, 1 s).
    pub signout_every: Duration,
    /// How often a gated node rechecks whether it is meant to be reached (`ReachEvery`, 30 s).
    pub reach_every: Duration,
    /// How often the log is capped and an unsaved mesh retried (`logCapEvery`, 1 min).
    pub housekeeping_every: Duration,
    pub version: String,
}

impl Options {
    /// Production defaults for `home`.
    pub fn new(home: Home) -> Self {
        Options {
            home,
            log: Arc::new(|m: &str| eprintln!("{m}")),
            ready: None,
            now: Arc::new(SystemTime::now),
            zero_relay_anonymous: true,
            strict_relay_entitlement: false,
            honour_accounts: false,
            pq_mode: PqMode::Prefer,
            direct: DirectRequest::Off,
            limits: ControlLimits::default(),
            signout_every: Duration::from_secs(1),
            reach_every: Duration::from_secs(30),
            housekeeping_every: Duration::from_secs(60),
            version: VERSION.to_owned(),
        }
    }
}
