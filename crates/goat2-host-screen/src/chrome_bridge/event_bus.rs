//! The broker's event fan-out: a bounded broadcast channel plus a ledger of the latest state-bearing
//! event per tab, so a subscriber that fell behind the channel learns exactly which control, detach,
//! removal, dialog and child-session changes it missed instead of skipping them.

use super::broker::{ChromeBridgeEvent, ChromeDetachReason};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

/// Unsolicited events buffered per subscriber before the oldest are dropped.
pub(crate) const EVENT_CHANNEL_CAPACITY: usize = 2048;
/// Tab states remembered (at most one entry per tab and [StateKind]).
const MAX_TAB_STATES: usize = 4096;
/// Child session changes remembered. They are kept apart so that pages which open and close many
/// frames cannot push a tab's control state out.
const MAX_CHILD_SESSIONS: usize = 2048;

/// What a state-bearing event is about; the latest event of a kind replaces the one before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum StateKind {
    /// A person took the tab or handed it back.
    Human,
    /// Each reason has its own entry: a later renderer swap must not hide a user cancel.
    Detach(ChromeDetachReason),
    Updated,
    Removed,
    Dialog,
}

#[derive(Default)]
struct Ledger {
    /// Events sent so far; an event's position is the count including itself.
    sent: u64,
    tabs: HashMap<(String, i64, StateKind), (u64, ChromeBridgeEvent)>,
    children: HashMap<(String, i64, String), (u64, ChromeBridgeEvent)>,
}

impl Ledger {
    fn record(&mut self, event: &ChromeBridgeEvent) {
        self.sent = self.sent.saturating_add(1);
        let (profile, tab, kind) = match event {
            ChromeBridgeEvent::CdpEvent {
                profile_key,
                tab_id,
                method,
                params,
                ..
            } => match method.as_str() {
                "Page.javascriptDialogOpening" | "Page.javascriptDialogClosed" => {
                    (profile_key, *tab_id, StateKind::Dialog)
                }
                "Target.attachedToTarget" | "Target.detachedFromTarget" => {
                    if let Some(child) = params.get("sessionId").and_then(Value::as_str) {
                        self.children.insert(
                            (profile_key.clone(), *tab_id, child.to_owned()),
                            (self.sent, event.clone()),
                        );
                        evict_oldest(&mut self.children, MAX_CHILD_SESSIONS);
                    }
                    return;
                }
                _ => return,
            },
            ChromeBridgeEvent::CdpDetach {
                profile_key,
                tab_id,
                reason,
            } => (profile_key, *tab_id, StateKind::Detach(*reason)),
            ChromeBridgeEvent::HumanYield {
                profile_key,
                tab_id,
                ..
            }
            | ChromeBridgeEvent::HumanResume {
                profile_key,
                tab_id,
            } => (profile_key, *tab_id, StateKind::Human),
            ChromeBridgeEvent::TabUpdated {
                profile_key,
                tab_id,
                ..
            } => (profile_key, *tab_id, StateKind::Updated),
            ChromeBridgeEvent::TabRemoved {
                profile_key,
                tab_id,
            } => {
                self.tabs
                    .retain(|(p, t, _), _| p != profile_key || t != tab_id);
                self.children
                    .retain(|(p, t, _), _| p != profile_key || t != tab_id);
                (profile_key, *tab_id, StateKind::Removed)
            }
            ChromeBridgeEvent::ProfileConnected(_)
            | ChromeBridgeEvent::ProfileDisconnected { .. }
            | ChromeBridgeEvent::DownloadEvent { .. }
            | ChromeBridgeEvent::ActiveTabChanged { .. } => return,
        };
        let key = (profile.clone(), tab, kind);
        let mut latest = event.clone();
        // An update that leaves the window state out must not hide the one before it from a replay.
        if let ChromeBridgeEvent::TabUpdated { minimized, .. } = &mut latest
            && minimized.is_none()
            && let Some((
                _,
                ChromeBridgeEvent::TabUpdated {
                    minimized: known, ..
                },
            )) = self.tabs.get(&key)
        {
            *minimized = *known;
        }
        self.tabs.insert(key, (self.sent, latest));
        evict_oldest(&mut self.tabs, MAX_TAB_STATES);
    }

    /// The latest state of every kind that changed after position `after` up to `through`, in the
    /// order it happened.
    fn changed_between(
        &self,
        profile_key: &str,
        after: u64,
        through: u64,
    ) -> Vec<ChromeBridgeEvent> {
        let missed = |at: u64| at > after && at <= through;
        let mut found: Vec<(u64, &ChromeBridgeEvent)> = self
            .tabs
            .iter()
            .filter(|((profile, _, _), (at, _))| profile == profile_key && missed(*at))
            .map(|(_, (at, event))| (*at, event))
            .chain(
                self.children
                    .iter()
                    .filter(|((profile, _, _), (at, _))| profile == profile_key && missed(*at))
                    .map(|(_, (at, event))| (*at, event)),
            )
            .collect();
        found.sort_unstable_by_key(|(at, _)| *at);
        found.into_iter().map(|(_, event)| event.clone()).collect()
    }
}

/// Drops the oldest quarter once a map passes `max` entries.
fn evict_oldest<K: Eq + std::hash::Hash>(
    map: &mut HashMap<K, (u64, ChromeBridgeEvent)>,
    max: usize,
) {
    if map.len() <= max {
        return;
    }
    let mut positions: Vec<u64> = map.values().map(|(at, _)| *at).collect();
    positions.sort_unstable();
    let cut = positions[positions.len() / 4];
    map.retain(|_, (at, _)| *at > cut);
}

/// Sends events to every subscriber and keeps the ledger they reconcile against.
pub(crate) struct EventBus {
    tx: broadcast::Sender<ChromeBridgeEvent>,
    ledger: Arc<Mutex<Ledger>>,
}

impl EventBus {
    pub(crate) fn new() -> Self {
        Self {
            tx: broadcast::channel(EVENT_CHANNEL_CAPACITY).0,
            ledger: Arc::default(),
        }
    }

    /// Records and sends one event. Both happen under the ledger lock, so an event's position is
    /// the same in the ledger and in every subscriber's channel.
    pub(crate) fn emit(&self, event: ChromeBridgeEvent) {
        let mut ledger = self.ledger.lock().unwrap_or_else(|e| e.into_inner());
        ledger.record(&event);
        // No subscriber is no error: the ledger still knows the state.
        let _ = self.tx.send(event);
    }

    pub(crate) fn subscribe(&self) -> broadcast::Receiver<ChromeBridgeEvent> {
        self.tx.subscribe()
    }

    pub(crate) fn subscribe_reconciled(&self, profile_key: &str) -> ReconciledEvents {
        let ledger = self.ledger.lock().unwrap_or_else(|e| e.into_inner());
        ReconciledEvents {
            rx: self.tx.subscribe(),
            position: ledger.sent,
            profile_key: profile_key.to_owned(),
            ledger: self.ledger.clone(),
        }
    }
}

/// One step of a [ReconciledEvents] subscription.
#[derive(Debug)]
pub enum BridgeDelivery {
    Event(ChromeBridgeEvent),
    /// The subscriber fell behind and `missed` events are gone. `replay` holds the latest missed
    /// state of the subscribed profile's tabs in order; apply it before the next delivery.
    Gap {
        missed: u64,
        replay: Vec<ChromeBridgeEvent>,
    },
}

/// A subscription that turns channel lag into a [BridgeDelivery::Gap].
pub struct ReconciledEvents {
    rx: broadcast::Receiver<ChromeBridgeEvent>,
    /// Position of the last event this subscription received or was told it missed.
    position: u64,
    profile_key: String,
    /// Only the ledger: holding the sender would keep the channel open after the broker is gone.
    ledger: Arc<Mutex<Ledger>>,
}

impl ReconciledEvents {
    /// The next delivery; None once the broker is gone.
    pub async fn next(&mut self) -> Option<BridgeDelivery> {
        match self.rx.recv().await {
            Ok(event) => {
                self.position = self.position.saturating_add(1);
                Some(BridgeDelivery::Event(event))
            }
            Err(broadcast::error::RecvError::Lagged(missed)) => {
                let after = self.position;
                self.position = after.saturating_add(missed);
                let replay = self
                    .ledger
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .changed_between(&self.profile_key, after, self.position);
                Some(BridgeDelivery::Gap { missed, replay })
            }
            Err(broadcast::error::RecvError::Closed) => None,
        }
    }
}

#[cfg(test)]
#[path = "event_bus_tests.rs"]
mod tests;
