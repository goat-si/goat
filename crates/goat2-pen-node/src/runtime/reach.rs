//! The zero-relay gate (`allowRelayUplinks`, `meantToBeReached`) and the uplink start that follows it.
//!
//! Without the account lane (D7a refuses every signed-in home and every entitlement) a node is always signed out: with
//! `StrictRelayEntitlement` it never opens an uplink, with `ZeroRelayAnonymous` off it always may, and otherwise it
//! may only when it is meant to be reached: it is a member of its view and the view has another member, or a
//! [`ReachPolicy`] says so (the invite book, registrations, phones). When the gate opens with configured relays, the
//! uplinks need P2-C's [`LinkDriver`]; without one the start is refused (never a fake `connecting`).
//!
//! With the account lane's [`AccountGate`] installed (P2-G hand-off 7), the start follows its decision in Go's order
//! (the gate, which reads the sign-in and the entitlement, then the deletion hold), and the reach loop runs Go's
//! `reconcileAccountUplinks(false)` through it.
//!
//! Owner: lane P2-A (runtime + control). Ports `pen/internal/daemon/account.go:956-968`, `reach.go:19-33,80-110` and
//! `daemon.go:821-870` (`startUplinks`).
//!
//! [`ReachPolicy`]: super::ports::ReachPolicy
//! [`LinkDriver`]: super::ports::LinkDriver
//! [`AccountGate`]: super::ports::AccountGate

use std::sync::Arc;
use std::time::Duration;

use goat2_pen_store::offers::Offers;

use super::Core;
use super::bus::StopSignal;
use super::ports::{ReachPolicy, RelayPlan, RelayStartDecision};
use super::relays::{Slot, UPLINK_STANDBY, halt};

/// How long a gate change that halts the uplinks waits for the close frames of the sessions the same view change
/// closed (see [`super::closes`]).
pub const CLOSES_BEFORE_HALT: Duration = Duration::from_secs(1);

/// The default invite book: the live invites of the `offers.json` the daemon loaded (`AnyLive`). P2-B replaces it
/// with its in-memory book.
#[derive(Debug, Clone, Default)]
pub struct SavedInvites(pub Offers);

impl ReachPolicy for SavedInvites {
    fn meant_to_be_reached(&self, core: &Core) -> bool {
        let now = core.now_ms();
        self.0
            .by_id
            .iter()
            .any(|x| x.state.is_empty() && x.expires_at > now)
    }
}

impl Core {
    /// `meantToBeReached`.
    pub fn meant_to_be_reached(&self) -> bool {
        let v = self.view();
        if !v.members.contains_key(&self.keys().sign_pub) {
            return false;
        }
        if v.members.len() > 1 {
            return true;
        }
        let ports = self.ports();
        ports
            .invites
            .iter()
            .chain(ports.reach.iter())
            .any(|p| p.meant_to_be_reached(self))
    }

    /// `allowRelayUplinks` for a signed-out node.
    pub fn allow_relay_uplinks(&self) -> bool {
        let s = self.settings();
        if s.strict_relay_entitlement {
            return false;
        }
        !s.zero_relay_anonymous || self.meant_to_be_reached()
    }

    /// The decision of one uplink start: the account gate's on a node that honours account state
    /// ([`Core::account_gate`]), else the signed-out policy ([`Core::allow_relay_uplinks`]).
    pub fn relay_start_decision(&self) -> RelayStartDecision {
        match self.account_gate() {
            Some(gate) => gate.relay_start(self),
            None if self.allow_relay_uplinks() => RelayStartDecision::Open,
            None => RelayStartDecision::Anonymous,
        }
    }

    /// Why this start cannot run without P2-C, if it cannot: the gate is open, relays are configured and no driver.
    pub fn uplinks_unsupported(&self) -> Option<String> {
        if self.ports().links.is_some() || self.relay_start_decision() != RelayStartDecision::Open {
            return None;
        }
        let n = self.config().relay_list().len();
        if n == 0 {
            return None;
        }
        let why = if self.settings().zero_relay_anonymous {
            "this node is meant to be reached (its mesh has another member, or it holds a live invite)"
        } else {
            "--zero-relay-anonymous is off"
        };
        Some(format!(
            "goat2-pen-rust cannot open relay uplinks yet, and {why}, so it would need its {n} relay(s); run the Go goat2-pen on this home"
        ))
    }

    /// `startUplinks`: holds the gate as `anonymous` (listing the configured relays), or opens a slot per relay
    /// and starts P2-C's driver. With the gate open, relays and no driver the node fails closed (a start checks
    /// [`Core::uplinks_unsupported`] first, so this happens only when the gate opens while running). The board and
    /// the driver change under the link lifecycle lock, so no start follows a stop that halted the board.
    pub fn start_uplinks(self: &Arc<Self>) {
        let unsupported = {
            let _links = self.links_lock();
            if self.fail_closed().is_some() {
                return;
            }
            let configured = self.config().relay_list();
            let ports = self.ports();
            match self.relay_start_decision() {
                RelayStartDecision::Open => {}
                RelayStartDecision::Anonymous => {
                    if self.account_gate().is_some() {
                        // Go keeps a halt already set (a sign-out, a deletion): `if d.halted == ""`
                        self.relays().hold_if_open(halt::ANONYMOUS);
                    } else {
                        self.relays().hold(halt::ANONYMOUS);
                    }
                    self.publish_relays();
                    if let Some(links) = ports.links {
                        links.stop(self, halt::ANONYMOUS);
                    }
                    return;
                }
                RelayStartDecision::AccountDeleted => {
                    self.relays().hold(halt::ACCOUNT_DELETED);
                    self.publish_relays();
                    if let Some(links) = ports.links {
                        links.stop(self, halt::ACCOUNT_DELETED);
                    }
                    return;
                }
            }
            match self.uplinks_unsupported() {
                Some(why) => why,
                None => {
                    let slots = configured
                        .iter()
                        .map(|u| Slot {
                            url: u.clone(),
                            uplink: if self.stands_by(u) {
                                UPLINK_STANDBY.into()
                            } else {
                                "connecting".into()
                            },
                            ..Slot::default()
                        })
                        .collect();
                    let Some(generation) = self.relays().open(slots) else {
                        return;
                    };
                    self.publish_relays();
                    if let Some(links) = ports.links {
                        links.start(
                            self,
                            &RelayPlan {
                                configured,
                                generation,
                            },
                        );
                    }
                    return;
                }
            }
        };
        self.enter_fail_closed(&unsupported);
    }

    /// `stopUplinks` on shutdown: the board halts as `why`, the link driver and the direct listener stop, under the
    /// lifecycle lock.
    pub(crate) fn stop_uplinks(self: &Arc<Self>, why: &str) {
        let _links = self.links_lock();
        self.relays().halt(why);
        let ports = self.ports();
        if let Some(links) = ports.links {
            links.stop(self, why);
        }
        if let Some(direct) = ports.direct {
            direct.stop(self);
        }
    }

    /// `startDirect`: P2-F's driver, or P2-A's `failed` report, under the lifecycle lock; skipped once the node
    /// failed closed or is stopping (their stop already ran under the same lock).
    pub(crate) fn start_direct(self: &Arc<Self>) {
        let _links = self.links_lock();
        {
            let st = self.hub.lock();
            if st.fail_closed.is_some() || st.stopping {
                return;
            }
        }
        match self.ports().direct {
            Some(direct) => direct.start(self, self.direct_request()),
            None => self.direct().start(self.direct_request()),
        }
    }

    /// Whether the gate's decision differs from what the board shows.
    fn gate_changed(&self) -> bool {
        let held = self.relays().halted() == halt::ANONYMOUS;
        held == self.allow_relay_uplinks()
    }
}

/// `reachLoop`: rechecks the gate on every poke and every `every`.
pub(crate) async fn reach_loop(core: Arc<Core>, every: Duration, mut stop: StopSignal) {
    if core.honours_accounts() && !core.settings().zero_relay_anonymous {
        // Go's reach loop runs only for a gated node (`reach.go:94-97`); the account lane reconciles on its own changes
        return;
    }
    let mut t = tokio::time::interval(every);
    t.tick().await;
    loop {
        tokio::select! {
            _ = t.tick() => {}
            _ = core.reach_poke.notified() => {}
            _ = stop.stopped() => return,
        }
        let halted = core.relays().halted();
        let settled =
            halted == halt::STOPPED || halted == halt::LEFT || halted == halt::FAIL_CLOSED;
        if let Some(gate) = core.account_gate() {
            if settled {
                continue;
            }
            if halted.is_empty() && core.relay_start_decision() != RelayStartDecision::Open {
                // the sessions this change closed tell their peers why (4401) before the relay drops them (4404)
                core.wire_closes().settled(CLOSES_BEFORE_HALT).await;
            }
            gate.reconcile_uplinks();
            continue;
        }
        if !settled && core.gate_changed() {
            if !core.allow_relay_uplinks() {
                // the sessions this change closed tell their peers why (4401) before the relay drops them (4404)
                core.wire_closes().settled(CLOSES_BEFORE_HALT).await;
            }
            core.start_uplinks();
        }
    }
}
