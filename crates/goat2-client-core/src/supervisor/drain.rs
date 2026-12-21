//! Bounded wake-signal pull-drain event queue (`64 KiB` batching + overflow resync).

use std::collections::VecDeque;

use crate::contracts::DEFAULT_DRAIN_BATCH_BYTES;

use super::events::{GovernorHostState, SupervisorEvent, SupervisorEventBatch};
use super::types::{
    CatalogHostEntry, MAX_QUEUED_SUPERVISOR_EVENTS, SUPERVISOR_EVENT_OVERHEAD_BYTES,
};

/// Conservative per-hint serialized framing overhead (JSON/UniFFI record metadata + timestamps).
const DIRECT_HINT_SERIALIZED_OVERHEAD_BYTES: usize = 96;
/// Conservative fixed framing overhead for a `CatalogHostEntry` record.
const CATALOG_HOST_SERIALIZED_OVERHEAD_BYTES: usize = 256;

#[derive(Debug)]
struct QueuedEvent {
    revision: u64,
    event: SupervisorEvent,
}

/// Bounded FIFO event ring buffer supporting `64 KiB` pull-drain batching.
///
/// When capacity is exceeded, queued deltas collapse into a single [`SupervisorEvent::FullResyncRequired`]
/// marker so consumers never apply a gapped delta stream.
#[derive(Debug)]
pub struct EventDrainQueue {
    max_events: usize,
    pending: VecDeque<QueuedEvent>,
    revision: u64,
    delivered_revision: u64,
    overflow_dropped: u64,
    overflow_resyncs: u64,
    pending_full_resync: bool,
}

impl Default for EventDrainQueue {
    fn default() -> Self {
        Self::new(MAX_QUEUED_SUPERVISOR_EVENTS)
    }
}

impl EventDrainQueue {
    pub fn new(max_events: usize) -> Self {
        Self {
            max_events: max_events.max(1),
            pending: VecDeque::new(),
            revision: 0,
            delivered_revision: 0,
            overflow_dropped: 0,
            overflow_resyncs: 0,
            pending_full_resync: false,
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn pending_count(&self) -> u64 {
        let resync = u64::from(self.pending_full_resync);
        (self.pending.len() as u64).saturating_add(resync)
    }

    pub fn is_empty(&self) -> bool {
        !self.pending_full_resync && self.pending.is_empty()
    }

    pub fn overflow_resyncs(&self) -> u64 {
        self.overflow_resyncs
    }

    /// Push one supervisor event, incrementing the monotonic revision.
    ///
    /// If the queue is already full, existing queued events are collapsed into a
    /// [`SupervisorEvent::FullResyncRequired`] signal so memory stays strictly bounded.
    pub fn push(&mut self, event: SupervisorEvent) -> u64 {
        self.revision = self.revision.saturating_add(1);
        let rev = self.revision;

        if self.pending_full_resync {
            self.overflow_dropped = self.overflow_dropped.saturating_add(1);
            return rev;
        }

        if self.pending.len() >= self.max_events {
            let dropped = (self.pending.len() as u64).saturating_add(1);
            self.pending.clear();
            self.overflow_dropped = self.overflow_dropped.saturating_add(dropped);
            self.overflow_resyncs = self.overflow_resyncs.saturating_add(1);
            self.pending_full_resync = true;
            return rev;
        }

        self.pending.push_back(QueuedEvent {
            revision: rev,
            event,
        });
        rev
    }

    /// Drain queued events up to `max_bytes` (defaults `0` to [`DEFAULT_DRAIN_BATCH_BYTES`]).
    ///
    /// Always delivers at least one event when the queue is non-empty so callers make forward progress.
    pub fn drain(&mut self, max_bytes: u64) -> SupervisorEventBatch {
        let budget = if max_bytes == 0 {
            DEFAULT_DRAIN_BATCH_BYTES
        } else {
            max_bytes
        };
        let from_revision = self.delivered_revision;

        if self.pending_full_resync {
            let dropped_count = self.overflow_dropped;
            self.overflow_dropped = 0;
            self.pending_full_resync = false;
            self.delivered_revision = self.revision;
            return SupervisorEventBatch {
                from_revision,
                revision: self.revision,
                events: vec![SupervisorEvent::FullResyncRequired {
                    dropped_count,
                    latest_revision: self.revision,
                }],
                has_more: !self.pending.is_empty(),
                full_resync_required: true,
            };
        }

        let mut events = Vec::new();
        let mut used = SUPERVISOR_EVENT_OVERHEAD_BYTES;
        let mut last_rev = from_revision;

        while let Some(front) = self.pending.front() {
            let cost = event_byte_cost(&front.event);
            if !events.is_empty() && used.saturating_add(cost) > budget {
                break;
            }
            if let Some(item) = self.pending.pop_front() {
                used = used.saturating_add(cost);
                last_rev = item.revision;
                events.push(item.event);
            }
        }

        if !events.is_empty() {
            self.delivered_revision = last_rev;
        }

        SupervisorEventBatch {
            from_revision,
            revision: self.delivered_revision,
            events,
            has_more: !self.pending.is_empty(),
            full_resync_required: false,
        }
    }
}

/// Conservative deterministic byte cost estimate for pull-drain budget enforcement.
pub fn event_byte_cost(event: &SupervisorEvent) -> u64 {
    let payload: usize = match event {
        SupervisorEvent::CatalogHostUpserted { host } => catalog_entry_bytes(host),
        SupervisorEvent::CatalogHostRemoved { environment_id } => environment_id.len(),
        SupervisorEvent::HostStateChanged {
            environment_id,
            state,
            ..
        } => environment_id
            .len()
            .saturating_add(state_bytes(state))
            .saturating_add(64),
        SupervisorEvent::RouteWinnerSelected {
            environment_id,
            socket_id,
            route_id,
            ..
        } => environment_id
            .len()
            .saturating_add(socket_id.len())
            .saturating_add(route_id.len())
            .saturating_add(48),
        SupervisorEvent::SocketEvicted {
            environment_id,
            socket_id,
            ..
        } => environment_id
            .len()
            .saturating_add(socket_id.len())
            .saturating_add(32),
        SupervisorEvent::HubFailoverChanged { state } => {
            let standbys: usize = state
                .standby_candidates
                .iter()
                .map(|id| id.len().saturating_add(8))
                .sum();
            state
                .preferred_hub_id
                .as_ref()
                .map_or(0, String::len)
                .saturating_add(state.active_hub_id.as_ref().map_or(0, String::len))
                .saturating_add(state.failback_probe_id.as_ref().map_or(0, String::len))
                .saturating_add(standbys)
                .saturating_add(64)
        }
        SupervisorEvent::SubscriptionsFrozen { .. }
        | SupervisorEvent::SubscriptionsUnfrozen
        | SupervisorEvent::FullResyncRequired { .. } => 32,
    };
    SUPERVISOR_EVENT_OVERHEAD_BYTES.saturating_add(payload as u64)
}

fn catalog_entry_bytes(host: &CatalogHostEntry) -> usize {
    let hints: usize = host
        .direct_addresses
        .iter()
        .map(|h| {
            h.address
                .len()
                .saturating_add(DIRECT_HINT_SERIALIZED_OVERHEAD_BYTES)
        })
        .sum();
    CATALOG_HOST_SERIALIZED_OVERHEAD_BYTES
        .saturating_add(host.environment_id.len())
        .saturating_add(host.display_name.len())
        .saturating_add(host.server_version.as_ref().map_or(0, String::len))
        .saturating_add(hints)
}

fn state_bytes(state: &GovernorHostState) -> usize {
    match state {
        GovernorHostState::Disconnected | GovernorHostState::Suspended { .. } => 32,
        GovernorHostState::Connecting { socket_id, .. } => socket_id.len().saturating_add(48),
        GovernorHostState::Connected {
            socket_id,
            route_id,
            ..
        } => socket_id
            .len()
            .saturating_add(route_id.len())
            .saturating_add(64),
        GovernorHostState::Backoff { last_error, .. } => last_error.len().saturating_add(48),
        GovernorHostState::CircuitOpen { reason, .. } => reason.len().saturating_add(64),
    }
}
