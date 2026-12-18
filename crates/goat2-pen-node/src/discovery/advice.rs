//! This run's advice for connections on this network (`lanAdvice` in `status` and snapshots; the host stores the first
//! advice it sees as the person's setting): "off" as soon as a configured relay uplink was up during this run; after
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

/// `relayUsableLocked`: a configured uplink up now, or usable within `window`.
fn usable(core: &Core, window: Duration) -> bool {
    let r = core.relays();
    if r.last_up().is_some_and(|t| t.elapsed() < window) {
        return true;
    }
    let configured = core.config().relay_list();
    r.states(&configured)
        .iter()
        .any(|s| s.source.is_empty() && s.uplink == "up")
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
            let advice = decide(core.relays().reached_up(), window_over, reached);
            if !advice.is_empty() {
                core.set_lan_advice(advice);
                core.log(&format!(
                    "direct: advice for connections on this network: {advice}"
                ));
                decided = true;
            }
        } else {
            let reached = core.meant_to_be_reached();
            let advice = if !usable(&core, window) && reached {
                "lan"
            } else {
                "off"
            };
            if advice != core.lan_advice() {
                core.set_lan_advice(advice);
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
