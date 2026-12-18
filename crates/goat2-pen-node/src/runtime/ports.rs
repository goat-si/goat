//! The ports later lanes plug into before the daemon runs: relay uplinks (P2-C), the reasons a signed-out node is
//! meant to be reached (P2-B invites, P2-E registrations, P2-G/P2-H phones and pairing), traffic totals and session
//! meters (P2-D). A missing port is the honest P2-A answer: no uplinks, nobody to reach beyond the mesh and the saved
//! invite book, no traffic, no sessions. Lanes set ports through [`super::Install`].
//!
//! Owner: lane P2-A (runtime + control). Ports the seams of `pen/internal/daemon/daemon.go` (`startUplinks`,
//! `stopUplinks`), `reach.go` (`meantToBeReached`), `traffic.go:118` (`trafficTotals`) and `sessionmeter.go:72`
//! (`sessionMeters`).

use std::collections::HashMap;
use std::sync::Arc;

use goat2_pen_proto::control::reply::{MemberTraffic, RelayTraffic, SessionMeter};

use super::Core;
use super::direct::DirectRequest;

/// The relays an uplink start opens, in Go's `relayPlan` order (configured first), and the board generation the
/// driver reports them under.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RelayPlan {
    /// config.json's relays.
    pub configured: Vec<String>,
    /// Pass it to [`Core::set_uplink`] and [`Core::set_rtt`]; a report of a retired plan is ignored.
    pub generation: u64,
}

/// P2-C's uplinks. `start` replaces every running uplink with the plan's; the board already lists the plan's
/// slots as `connecting`, and the driver reports each slot through [`Core::set_uplink`] and [`Core::set_rtt`].
/// `stop` ends every uplink; the board's halt reason is already set. Starts and stops are serialized with each other
/// and with the board (so no start follows a terminal or fail-closed stop); they run under that lifecycle lock with no
/// other core lock held, so they must not block (spawn the network work) and must not start or stop uplinks again.
pub trait LinkDriver: Send + Sync {
    fn start(&self, core: &Arc<Core>, plan: &RelayPlan);
    fn stop(&self, core: &Arc<Core>, why: &str);
}

/// P2-F's direct listener. `start` gets what `GOAT2_PEN_DIRECT` asked for and reports through [`Core::direct`] and
/// [`Core::publish_snapshot`]; without a driver P2-A reports Go's `failed` state. `stop` runs on shutdown and in the
/// fail-closed state. Both run under the link lifecycle lock, and no `start` follows a `stop`; neither may block.
pub trait DirectDriver: Send + Sync {
    fn start(&self, core: &Arc<Core>, request: &DirectRequest);
    fn stop(&self, core: &Arc<Core>);
}

/// One reason a signed-out node is meant to be reached over a relay (`meantToBeReached`, reach.go). Asked only
/// when this node is a member of its view; any one answering true opens the zero-relay gate. Called under the link
/// lifecycle lock only (it may read the view and take its own book's lock), so it must not block on the network or
/// start and stop uplinks.
pub trait ReachPolicy: Send + Sync {
    fn meant_to_be_reached(&self, core: &Core) -> bool;
}

/// Stream bytes of the last 24 hours (`trafficTotals`): per member node id, per relay, and the window start (ms).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrafficTotals {
    pub members: HashMap<String, MemberTraffic>,
    pub relays: Vec<RelayTraffic>,
    pub since: i64,
}

/// P2-D's traffic window.
pub trait TrafficSource: Send + Sync {
    fn totals(&self) -> TrafficTotals;
}

/// P2-D's session meters for `status` (`sessionMeters`).
pub trait SessionSource: Send + Sync {
    fn meters(&self) -> Vec<SessionMeter>;
}

/// Every port.
#[derive(Clone, Default)]
pub struct Ports {
    pub links: Option<Arc<dyn LinkDriver>>,
    pub direct: Option<Arc<dyn DirectDriver>>,
    /// The live invite book (P2-B replaces the default, which reads `offers.json` from disk).
    pub invites: Option<Arc<dyn ReachPolicy>>,
    /// Further reasons (P2-E registrations, P2-G/P2-H phones and pairing).
    pub reach: Vec<Arc<dyn ReachPolicy>>,
    pub traffic: Option<Arc<dyn TrafficSource>>,
    pub sessions: Option<Arc<dyn SessionSource>>,
}

impl std::fmt::Debug for Ports {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ports")
            .field("links", &self.links.is_some())
            .field("direct", &self.direct.is_some())
            .field("invites", &self.invites.is_some())
            .field("reach", &self.reach.len())
            .field("traffic", &self.traffic.is_some())
            .field("sessions", &self.sessions.is_some())
            .finish()
    }
}
