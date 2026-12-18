//! How lanes P2-B to P2-I attach to the daemon without editing P2-A's files.
//!
//! A lane implements [`Lane`] in its own folder (for example `membership::Membership`), and the integrator calls
//! [`super::Daemon::install`] with it before [`super::Daemon::run`] (`crate::install_lanes` in `lib.rs` holds that
//! list; adding a lane there is the one line of integration). Through [`Install`] a lane registers its control ops,
//! its ports, the features `status` advertises once they work (D9), and its tasks. A task starts once the control
//! socket is up (Go spawns its loops after `serveControl`), gets the core and a stop signal, and must return soon
//! after the stop; shutdown waits for it up to the drain bound and then ends it.
//!
//! Owner: lane P2-A (runtime + control).

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use crate::control::registry::{OpHandler, Registry};

use super::Core;
use super::bus::StopSignal;
use super::ports::{
    AccountGate, DirectDriver, LinkDriver, ReachPolicy, SessionSource, TrafficSource,
};

/// A lane's task future.
pub type TaskFuture = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;
/// Starts a lane's task once the daemon runs.
pub type TaskStart = Box<dyn FnOnce(Arc<Core>, StopSignal) -> TaskFuture + Send>;

/// One lane's attachment.
pub trait Lane {
    /// The lane's name in errors (`membership`, `links`, ...).
    fn name(&self) -> &'static str;
    /// Registers what the lane serves; an error refuses the daemon's start.
    fn install(&self, at: &mut Install<'_>) -> Result<(), String>;
}

/// What a lane may attach.
pub struct Install<'a> {
    pub(crate) core: &'a Arc<Core>,
    pub(crate) registry: &'a mut Registry,
    pub(crate) tasks: &'a mut Vec<(&'static str, TaskStart)>,
    pub(crate) lane: &'static str,
}

fn once<T: ?Sized>(slot: &mut Option<Arc<T>>, v: Arc<T>, what: &str) -> Result<(), String> {
    if slot.is_some() {
        return Err(format!("{what} is already installed"));
    }
    *slot = Some(v);
    Ok(())
}

impl Install<'_> {
    /// The core.
    pub fn core(&self) -> &Arc<Core> {
        self.core
    }

    /// Serves control op `op`. P2-A's own ops and an op another lane registered are refused.
    pub fn op(&mut self, op: &str, handler: Arc<dyn OpHandler>) -> Result<(), String> {
        self.registry
            .register(op, handler)
            .map_err(|e| format!("{}: {e}", self.lane))
    }

    /// Serves the bound-invite lines (`subject`, `mintId`, `expiresAt`, `invite.cancel`, `invite.status`,
    /// `invite.ack`; P2-G).
    pub fn bound(&mut self, handler: Arc<dyn OpHandler>) -> Result<(), String> {
        self.registry
            .set_bound(handler)
            .map_err(|e| format!("{}: {e}", self.lane))
    }

    fn ports<R>(&self, f: impl FnOnce(&mut super::ports::Ports) -> R) -> R {
        f(&mut self.core.ports.write().unwrap_or_else(|e| e.into_inner()))
    }

    /// P2-C's uplinks.
    pub fn links(&mut self, driver: Arc<dyn LinkDriver>) -> Result<(), String> {
        self.ports(|p| once(&mut p.links, driver, "a link driver"))
    }

    /// P2-F's direct listener (replaces P2-A's `failed` report).
    pub fn direct(&mut self, driver: Arc<dyn DirectDriver>) -> Result<(), String> {
        self.ports(|p| once(&mut p.direct, driver, "a direct driver"))
    }

    /// P2-B's invite book (replaces the saved `offers.json` reading).
    pub fn invites(&mut self, book: Arc<dyn ReachPolicy>) {
        self.ports(|p| p.invites = Some(book));
    }

    /// One more reason the node is meant to be reached.
    pub fn reach(&mut self, policy: Arc<dyn ReachPolicy>) {
        self.ports(|p| p.reach.push(policy));
    }

    /// P2-D's traffic window.
    pub fn traffic(&mut self, source: Arc<dyn TrafficSource>) -> Result<(), String> {
        self.ports(|p| once(&mut p.traffic, source, "a traffic source"))
    }

    /// P2-D's session meters.
    pub fn sessions(&mut self, source: Arc<dyn SessionSource>) -> Result<(), String> {
        self.ports(|p| once(&mut p.sessions, source, "a session source"))
    }

    /// P2-G's account gate (relay start decision, reach reconcile, pending sign-out).
    pub fn accounts(&mut self, gate: Arc<dyn AccountGate>) -> Result<(), String> {
        self.ports(|p| once(&mut p.accounts, gate, "an account gate"))
    }

    /// Advertises `feature` in `status` (only for what the lane serves, D9).
    pub fn advertise(&mut self, feature: &str) {
        self.core.add_feature(feature);
    }

    /// Runs `start` as a task once the daemon serves.
    pub fn task(&mut self, start: TaskStart) {
        self.tasks.push((self.lane, start));
    }
}
