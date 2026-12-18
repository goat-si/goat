//! This run's advice for connections on this network (`lanAdvice` in `status` and snapshots; the host stores the first
//! advice it sees as the person's setting): "off" as soon as a configured relay uplink was up during this run; after
//! the window (3 min) with none up, "lan" when something reaches this node directly (another member, a live invite,
//! a paired phone or a pairing code: [`Core::meant_to_be_reached`]) and "off" otherwise. A transient "connecting"
//! decides nothing and nothing is kept across runs. Once decided, the advice follows the node: "off" while an uplink
//! is up or was up within the window, "lan" when none was and something reaches the node.
//!
//! Deletion holds (P2-G) keep every uplink down; until P2-G a Rust node never holds one, so none counts here.
//!
//! Owner: lane P2-F (discovery). Ports `pen/internal/daemon/lanadvice.go`; the latch of an uplink that was up
//! (`relayReachedUp`, `relayLastUp`) is kept from the relay board's states, read on every link change and tick.
//!
//! [`Core::meant_to_be_reached`]: crate::runtime::Core::meant_to_be_reached

use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::broadcast::error::RecvError;

use crate::runtime::{Core, Event};

/// The latch: whether a configured uplink was up during this run, and when one last was.
#[derive(Debug, Default)]
struct Latch {
    reached_up: bool,
    last_up: Option<Instant>,
}

impl Latch {
    fn look(&mut self, core: &Core) -> bool {
        let configured = core.config().relay_list();
        let up = core
            .relays()
            .states(&configured)
            .iter()
            .any(|s| s.uplink == "up");
        if up {
            self.reached_up = true;
            self.last_up = Some(Instant::now());
        }
        up
    }

    /// `relayUsableLocked`: up now or within `window`.
    fn usable(&mut self, core: &Core, window: Duration) -> bool {
        let up = self.look(core);
        up || self.last_up.is_some_and(|t| t.elapsed() < window)
    }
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

/// `lanAdviceLoop` until `stop`: decides, publishes, then follows.
pub(crate) async fn advice_loop(core: Arc<Core>, window: Duration) {
    let mut stop = core.stop_signal();
    let mut events = core.bus().subscribe();
    let every = (window / 10).clamp(Duration::from_millis(10), Duration::from_secs(5));
    let start = Instant::now();
    let mut t = tokio::time::interval(every);
    t.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut latch = Latch::default();
    let mut decided = false;
    loop {
        if !decided {
            latch.look(&core);
            let window_over = start.elapsed() >= window;
            let reached = window_over && core.meant_to_be_reached();
            let advice = decide(latch.reached_up, window_over, reached);
            if !advice.is_empty() {
                core.set_lan_advice(advice);
                core.log(&format!(
                    "direct: advice for connections on this network: {advice}"
                ));
                decided = true;
            }
        } else {
            let reached = core.meant_to_be_reached();
            let advice = if !latch.usable(&core, window) && reached {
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
            e = events.recv() => match e {
                Ok(Event::LinkChanged) | Err(RecvError::Lagged(_)) => {}
                Ok(_) => {}
                Err(RecvError::Closed) => return,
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
