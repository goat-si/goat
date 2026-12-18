//! Sessions: admission and the responder over `goat2-pen-proto`'s `responder`, the outgoing path race over
//! `goat2-pen-net`'s `pathrace`, the session meter and the traffic window, and the TCP, mesh and join dispatch.
//!
//! Ports: `pen/internal/daemon/accept.go`, `race.go`, `sessionmeter.go`, `traffic.go`.
//!
//! How the lane attaches (P2-A's [`crate::runtime::Lane`]): the integrator builds one [`SessionsLane`] and calls
//! `daemon.install(&lane)`. The install loads this node's identity, gives the daemon the session meter
//! (`status.sessions`) and the traffic window (`ls`), and starts the accept loop. Every link an uplink (P2-C) or the
//! direct listener (P2-F) hands to [`Sessions::accept_queue`] is then answered here:
//!
//! - every link is held at the admission gate ([`crate::runtime::Core::admit`]) from the moment it is accepted, and a
//!   member's session in its own place once it confirms, so a revoke closes the session with 4401, and the D7a
//!   fail-closed state or the shutdown closes every session and handshake with 4404, synchronously, before the bus
//!   announces the change. No network wait holds a core lock: admission reads an `Arc` of the view;
//! - admission follows Go's order (`goat2_pen_proto::responder::route`), with this node's PQ policy (prefer, require,
//!   off) and Go's explained refusals; a member's `tcp` stream is served here, and every other path by the
//!   [`desk::Desk`] of the lane that owns it (P2-B mesh and join, P2-E services, P2-F addrs, P2-G accounts and code
//!   joins, P2-H clients), with Go's answer for a node that serves nothing there when none is installed;
//! - [`Sessions::open_member`] races a session to a member over its direct candidates and relays.
//!
//! Owner: lane P2-D (sessions).

mod accept;
pub mod desk;
mod lane;
pub mod live;
pub mod members;
pub mod meter;
pub mod race;
mod respond;
pub mod secure;
mod tcp;
pub mod traffic;

pub use desk::{Decision, Desk, DeskPath, Offer, Served, Signals, Ticket};
pub use lane::{Opened, Paths, SESSION_DRAIN, Sessions, SessionsLane};
pub use live::Held;
pub use race::{Target, control_stream};
pub use respond::Ended;
pub use secure::{Secure, Usage};
pub use tcp::TCP_DIAL_TIMEOUT;
pub use traffic::{ReportError, TrafficBook};
