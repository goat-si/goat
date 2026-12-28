//! Sends kept deliveries to Hubs that are back.
//!
//! Each route's deliveries go one after the other, oldest first, and the next one waits until the Hub settled the last.
//! A few routes are served at a time and each only for a batch, so a long backlog neither floods a Hub nor keeps the
//! others waiting. A delivery whose answer got lost is sent again with the same id, and the Hub answers it is a duplicate.
//! When the Hub can not tell that any more, it says so, and the delivery is set aside for the next one to go on.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use std::time::Duration;

use goat2_pen_proto::webhook::{AckReason, EdgeAck};
use tokio::task::JoinSet;
use tokio::time::Instant;

use super::super::edge::{UplinkState, WebhookIngress};
use super::super::link::HubReply;
use super::super::registry::RouteState;
use super::OfflineBuffer;

/// Routes served at the same time.
const MAX_DRAINING: usize = 4;
/// Deliveries of one route before others get their turn.
const BATCH: usize = 32;
/// The pause after each delivery.
const PACE: Duration = Duration::from_millis(50);
const FIRST_RETRY: Duration = Duration::from_secs(1);
const LAST_RETRY: Duration = Duration::from_secs(60);
/// How often expired deliveries are looked for.
const SWEEP_EVERY: Duration = Duration::from_secs(60);
/// How often waiting routes are looked at when nothing wakes the task.
const LOOK_EVERY: Duration = Duration::from_secs(2);

/// Whether the Hub is done with a delivery. A 429 or 503, an offline Hub and an epoch it does not hold any more are
/// not about the delivery: it stays and is sent again.
fn is_settled(ack: EdgeAck) -> bool {
    matches!(
        ack,
        EdgeAck::Stored | EdgeAck::Duplicate | EdgeAck::Rejected(400 | 401 | 404 | 409 | 413)
    )
}

enum Turn {
    /// The route has nothing left, or it is another's turn.
    Done,
    /// The Hub did not take the oldest delivery.
    Refused,
}

struct Wait {
    next: Instant,
    pause: Duration,
}

/// Drains and sweeps until the listener is gone.
pub(in crate::webhook_ingress) async fn run(ingress: Weak<WebhookIngress>) {
    let mut waits: HashMap<String, Wait> = HashMap::new();
    let mut serving: HashSet<String> = HashSet::new();
    let mut turns: JoinSet<(String, Turn)> = JoinSet::new();
    let mut next_sweep = Instant::now();
    let mut hubs_ready = 0;
    loop {
        let Some(me) = ingress.upgrade() else {
            return;
        };
        if Instant::now() >= next_sweep {
            next_sweep = Instant::now() + SWEEP_EVERY;
            let me = Arc::clone(&me);
            let _ = tokio::task::spawn_blocking(move || me.table().sweep(me.now_ms())).await;
        }
        let buffer = Arc::clone(me.table().offline());
        let ready = buffer.hubs_ready.load(Ordering::SeqCst);
        if ready != hubs_ready {
            hubs_ready = ready;
            waits.clear();
        }
        let waiting = buffer.waiting_routes();
        waits.retain(|token, _| waiting.contains(token));
        let idle = waiting.is_empty();
        for token in waiting {
            if serving.len() >= MAX_DRAINING {
                break;
            }
            if serving.contains(&token)
                || waits.get(&token).is_some_and(|w| w.next > Instant::now())
                || !me.can_drain(&token)
            {
                continue;
            }
            serving.insert(token.clone());
            let me = Arc::clone(&me);
            turns.spawn(async move {
                let turn = me.drain(&token).await;
                (token, turn)
            });
        }
        drop(me);
        let pause = if idle { SWEEP_EVERY } else { LOOK_EVERY };
        tokio::select! {
            () = buffer.wake.notified() => {}
            () = tokio::time::sleep(pause) => {}
            Some(ended) = turns.join_next(), if !turns.is_empty() => {
                let Ok((token, turn)) = ended else {
                    // A turn that panicked: every token gets a new chance.
                    serving.clear();
                    turns.abort_all();
                    continue;
                };
                serving.remove(&token);
                match turn {
                    Turn::Done => {
                        waits.remove(&token);
                    }
                    Turn::Refused => {
                        let pause = waits
                            .get(&token)
                            .map_or(FIRST_RETRY, |w| (w.pause * 2).min(LAST_RETRY));
                        let next = Instant::now() + pause;
                        waits.insert(token, Wait { next, pause });
                    }
                }
            }
        }
    }
}

impl WebhookIngress {
    /// Whether the Hub of a route takes kept deliveries now.
    fn can_drain(&self, token: &str) -> bool {
        self.table().lookup_kept(token).is_some_and(|route| {
            route.state == RouteState::Active
                && self.uplink().state(&route) == UplinkState::Online
                && self.uplink().takes_kept(&route)
        })
    }

    async fn drain(self: &Arc<Self>, token: &str) -> Turn {
        for _ in 0..BATCH {
            // Read again each time: the route may have moved, been held or been revoked meanwhile.
            if !self.can_drain(token) {
                return Turn::Done;
            }
            let (me, of) = (Arc::clone(self), token.to_owned());
            let next = move || me.table().offline().next(&of, me.now_ms());
            let Ok(Some(next)) = tokio::task::spawn_blocking(next).await else {
                // Nothing left, or a file that can not be read right now.
                return if self.table().offline().has_waiting(token) {
                    Turn::Refused
                } else {
                    Turn::Done
                };
            };
            let Some(route) = self.table().lookup_kept(token) else {
                return Turn::Done;
            };
            // The Hub that holds the route now answers, which after a move is another one at a later epoch.
            let mut delivery = next.delivery;
            delivery.webhook_id.clone_from(&route.webhook_id);
            delivery.hub_epoch = route.hub_epoch;
            let stored = self.uplink().store(route, delivery, Some(next.id.clone()));
            let reply = tokio::time::timeout(self.store_deadline(), stored).await;
            let done = match reply {
                Ok(Ok(HubReply { ack, .. })) if is_settled(ack) => OfflineBuffer::settled,
                Ok(Ok(HubReply {
                    reason: Some(AckReason::MayHaveRun),
                    ..
                })) => OfflineBuffer::may_have_run,
                _ => return Turn::Refused,
            };
            let (me, of) = (Arc::clone(self), token.to_owned());
            let _ = tokio::task::spawn_blocking(move || done(me.table().offline(), &of, &next.id))
                .await;
            tokio::time::sleep(PACE).await;
        }
        Turn::Done
    }
}
