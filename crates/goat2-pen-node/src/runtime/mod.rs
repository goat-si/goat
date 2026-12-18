//! The daemon runtime: options, start, run and stop, `daemon.lock`, the D7a refusal and the saved PQ policy applied
//! before any lock, write or socket, the D7a fail-closed state (only `status` with the reason, `stop` and
//! `impl.yield` stay; a `signout.pending` request leads there until P2-G), the event bus for merge, revoke, link
//! change and shutdown (so network waits never hold a view lock), log capping, the awake clock, and the start check
//! of `config.json` (`ConfigError`, `CheckConfig`, which `up` runs too).
//!
//! The contracts lanes P2-B to P2-F build on are here: [`Core`] (shared state and its lock rules),
//! [`Core::commit_mesh`] (the single mesh writer with the D7a transition check), the admission gate
//! ([`Core::admit`], [`Live`]), the [`bus`], the [`ports`] and the [`Lane`] / [`Install`] attachment.
//!
//! Ports: `pen/internal/daemon/daemon.go`, `logcap.go`, `awake_unix.go`, `awake_windows.go`, `shared.go`,
//! `signout.go` (the request check), `reach.go` (the gate). P2-A is the one accountable owner of `shared.go` and keeps
//! `ConfigError` and `CheckConfig` here; it delegates the other symbols: the install and login commands and
//! `CompromisedNextSteps` to P2-B (`membership`), the relay list rules to P2-C (`links`; `CheckConfig` calls the proto
//! crate's `valid_relay_list` directly), `ApproveQuestion`, `NormalizeFingerprint` and `MatchPending` to P2-G
//! (`account`).
//!
//! Owner: lane P2-A (runtime + control).

pub mod awake;
pub mod bus;
pub mod closes;
mod core;
mod daemon;
pub mod direct;
mod failclosed;
pub mod hub;
mod install;
pub mod logcap;
mod mesh;
pub mod options;
pub mod ports;
mod reach;
pub mod relays;
pub mod start;

pub use self::core::{Core, LsExtras, NodeKeys, Settings};
pub use self::daemon::{DAEMON_JSON, Daemon, DaemonError, ERR_NO_IDENTITY, SOCKET_FILE};
pub use self::failclosed::SIGNOUT_REASON;
pub use self::hub::{AdmitError, CloseWhy, Live, LiveKey, Seen};
pub use self::install::{Install, Lane, TaskFuture, TaskStart};
pub(crate) use self::mesh::watch_line as watch_line_of;
pub use self::mesh::{CommitError, Committed};
pub use self::options::{ControlLimits, Options, VERSION};
pub use self::reach::SavedInvites;
pub use self::start::{ConfigError, channel_preflight, check_config, preflight};
pub use bus::{Bus, Event, StopReason, StopSignal};
