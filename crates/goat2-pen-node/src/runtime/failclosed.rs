//! The D7a fail-closed state. A transition that would bring account binding or a lock into the mesh, or a sign-out
//! request (`signout.pending`) the node cannot honour before P2-G, puts the node here: it stops relay and direct
//! admission and every live session (through the admission gate, synchronously), ends every watch stream, stops the
//! uplinks, and from then on the control socket serves only `status` (with the reason), `stop` and `impl.yield`,
//! so the operator can roll back to Go. The state is one-way: only a restart (after the home is fixed) leaves it.
//!
//! Owner: lane P2-A (runtime + control). Ports the blueprint's D7a fail-closed rule and the request check of
//! `pen/internal/daemon/signout.go:12-46` (`SignOutPending`, `signOutLoop`, the check before the first uplink).

use std::sync::Arc;

use goat2_pen_store::account_state::SIGNOUT_PENDING_FILE;

use super::Core;
use super::bus::{Event, StopSignal};
use super::hub::{CloseWhy, Live};
use super::relays::halt;

/// The reason a pending sign-out gives.
pub const SIGNOUT_REASON: &str = "signout.pending: a sign-out was requested; goat2-pen-rust cannot honour it yet, run the Go goat2-pen on this home";

impl Core {
    /// Enters the fail-closed state with `reason` (once; later calls change nothing). It waits for a commit in
    /// progress, so no commit publishes after it: commits check the state under the same writer lock.
    pub fn enter_fail_closed(self: &Arc<Self>, reason: &str) {
        let writer = self.mesh.lock().unwrap_or_else(|e| e.into_inner());
        let lives = self.close_admission(reason);
        drop(writer);
        if let Some(lives) = lives {
            self.finish_fail_closed(reason, lives);
        }
    }

    /// The part of the transition under the hub's lock (the caller holds the mesh writer): marks the node failed
    /// closed, takes every admitted handle and ends every watcher, so nothing can register after it. None when the
    /// node already failed closed.
    pub(crate) fn close_admission(&self, reason: &str) -> Option<Vec<Live>> {
        let mut st = self.hub.lock();
        if st.fail_closed.is_some() {
            return None;
        }
        st.fail_closed = Some(reason.to_owned());
        self.hub.mark_fail_closed();
        Some(st.take_all())
    }

    /// The rest, with no core lock held: uplinks and the direct listener stop, the taken handles close, then the bus
    /// announces it.
    pub(crate) fn finish_fail_closed(self: &Arc<Self>, reason: &str, lives: Vec<Live>) {
        {
            let _links = self.links_lock();
            self.relays().halt(halt::FAIL_CLOSED);
            let ports = self.ports();
            if let Some(links) = ports.links {
                links.stop(self, halt::FAIL_CLOSED);
            }
            if let Some(direct) = ports.direct {
                direct.stop(self);
            }
        }
        for l in lives {
            (l.close)(CloseWhy::FailClosed(reason.to_owned()));
        }
        self.log(&format!(
            "failed closed: {reason}; only status, stop and impl.yield are served"
        ));
        self.publish_relays();
        self.bus().emit(Event::FailClosed {
            reason: reason.to_owned(),
        });
    }

    /// `SignOutPending`: anything but a definite "does not exist" counts.
    pub fn signout_pending(&self) -> bool {
        !matches!(
            std::fs::metadata(self.home().path(SIGNOUT_PENDING_FILE)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound
        )
    }

    /// The check before the first uplink and every [`super::Options::signout_every`]: with the account lane's gate the
    /// request is the account lane's to honour (it signs out); without it a request fails the node closed.
    pub(crate) async fn honour_signout_request(self: &Arc<Self>) {
        if let Some(gate) = self.account_gate() {
            gate.honour_sign_out().await;
            return;
        }
        if self.signout_pending() {
            self.enter_fail_closed(SIGNOUT_REASON);
        }
    }
}

/// `signOutLoop`.
pub(crate) async fn signout_loop(
    core: Arc<Core>,
    every: std::time::Duration,
    mut stop: StopSignal,
) {
    let mut t = tokio::time::interval(every);
    t.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    t.tick().await;
    loop {
        tokio::select! {
            _ = t.tick() => core.honour_signout_request().await,
            _ = stop.stopped() => return,
        }
    }
}
