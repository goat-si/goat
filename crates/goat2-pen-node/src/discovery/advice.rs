//! This run's advice for connections on this network (`lanAdvice` in `status` and snapshots; the host stores the first
//! advice it sees as the person's setting): "off" as soon as a relay uplink was up during this run; after
//! the window (3 min) with none up, "lan" when something reaches this node directly (another member, a live invite,
//! a paired phone or a pairing code: [`Core::meant_to_be_reached`]) and "off" otherwise. A transient "connecting"
//! decides nothing and nothing is kept across runs. Once decided, the advice follows the node: "off" while an uplink
//! is up or was up within the window, "lan" when none was and something reaches the node.
//!
//! Deletion holds (P2-G) keep every uplink down; until P2-G a Rust node never holds one, so none counts here.
//!
//! Owner: lane P2-F (discovery). Ports `pen/internal/daemon/lanadvice.go`. The latch of a configured uplink that was
//! up (`relayReachedUp`, `relayLastUp`) is the relay board's, set at each transition (`RelayBoard::reached_up`,
//! `RelayBoard::last_up`), so an up that drops between two looks still counts.
//!
//! [`Core::meant_to_be_reached`]: crate::runtime::Core::meant_to_be_reached

use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::broadcast::error::RecvError;

use crate::runtime::Core;

/// `relayUsableLocked`: an uplink of the current plan up now, or usable within `window`.
fn usable(core: &Core, window: Duration) -> bool {
    let r = core.relays();
    r.last_up().is_some_and(|t| t.elapsed() < window) || r.uplink_state() == "up"
}

/// Decides and publishes in one step under the hub's lock (Go does both under `relaysMu`, `lanadvice.go:50-64`).
/// A relay transition latches on the board before its own publication takes the hub, so either this decision sees it,
/// or the advice is published before the relay change is: the host never reads an advice older than a relay state it
/// already saw. Reachability is read before the lock (it takes the hub itself), as Go reads it before `relaysMu`.
/// Returns the advice ("" while undecided) and whether it changed.
fn decide_and_publish(core: &Core, f: impl FnOnce(&Core) -> &'static str) -> (&'static str, bool) {
    let mut st = core.hub.lock();
    let advice = f(core);
    if advice.is_empty() || st.lan_advice == advice {
        return (advice, false);
    }
    advice.clone_into(&mut st.lan_advice);
    st.publish_snapshot(|s| core.snapshot_line(s));
    (advice, true)
}

/// `lanAdviceLocked`: "" while undecided.
fn decide(reached_up: bool, window_over: bool, reached: bool) -> &'static str {
    if reached_up {
        "off"
    } else if !window_over {
        ""
    } else if reached {
        "lan"
    } else {
        "off"
    }
}

/// `lanAdviceLoop` until the daemon stops: decides, publishes, then follows; it looks on every tick and every bus
/// event (a link change among them).
pub(crate) async fn advice_loop(core: Arc<Core>, window: Duration) {
    let mut stop = core.stop_signal();
    let mut events = core.bus().subscribe();
    let every = (window / 10).clamp(Duration::from_millis(10), Duration::from_secs(5));
    let start = Instant::now();
    let mut t = tokio::time::interval(every);
    t.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut decided = false;
    loop {
        if !decided {
            let window_over = start.elapsed() >= window;
            let reached = window_over && core.meant_to_be_reached();
            let (advice, _) = decide_and_publish(&core, |c| {
                decide(c.relays().reached_up(), window_over, reached)
            });
            if !advice.is_empty() {
                core.log(&format!(
                    "direct: advice for connections on this network: {advice}"
                ));
                decided = true;
            }
        } else {
            let reached = core.meant_to_be_reached();
            let (advice, changed) = decide_and_publish(&core, |c| {
                if !usable(c, window) && reached {
                    "lan"
                } else {
                    "off"
                }
            });
            if changed {
                core.log(&format!(
                    "direct: advice for connections on this network is now {advice}"
                ));
            }
        }
        tokio::select! {
            _ = t.tick() => {}
            e = events.recv() => if let Err(RecvError::Closed) = e {
                return;
            },
            _ = stop.stopped() => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::decide;

    #[test]
    fn an_uplink_that_was_up_decides_off_at_once() {
        assert_eq!(decide(true, false, true), "off");
        assert_eq!(decide(false, false, true), "");
        assert_eq!(decide(false, true, true), "lan");
        assert_eq!(decide(false, true, false), "off");
    }
}
