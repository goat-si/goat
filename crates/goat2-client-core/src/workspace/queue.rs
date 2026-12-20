//! Monotonic revisioned change queue with byte-budgeted pull-drain (`64 KiB` default),
//! UTF-16-safe `SessionTextDelta` splitting, oversized-event invalidation downgrade, and
//! strictly bounded backlog compaction (`FullResyncRequired` cap).

use crate::changes::CHANGE_OVERHEAD_BYTES;
use crate::contracts::DEFAULT_DRAIN_BATCH_BYTES;
use crate::cursor::utf16_len;
use crate::workspace::session_types::ThreadSessionKey;
use crate::workspace::types::{WorkspaceChange, WorkspaceChangeBatch};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Upper bound on queued changes before compacting into resnapshot invalidations.
pub const MAX_PENDING_CHANGES: usize = 4_096;
/// Upper bound on queued estimated bytes (`4 MiB`) before compacting into resnapshot invalidations.
pub const MAX_PENDING_BYTES: u64 = 4 * 1024 * 1024;

/// Authoritative session existence state used during queue compaction & oversized-event downgrade.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionBaseLookup {
    /// Session is currently open at this authoritative `base_revision`.
    Open(u64),
    /// Session is authoritatively closed/absent (must emit `SessionRemoved`, never `SessionInvalidated`).
    Closed,
    /// Standalone queue without a session table; may fall back to a previously queued base.
    Unknown,
}

/// Bounded FIFO change queue powering the wake-signal pull-drain FFI contract.
#[derive(Debug, Clone, Default)]
pub struct WorkspaceChangeQueue {
    pending: VecDeque<WorkspaceChange>,
    pending_thread_upserts: BTreeSet<ThreadSessionKey>,
    pending_bytes: u64,
    revision: u64,
    delivered_revision: u64,
}

impl WorkspaceChangeQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    pub fn pending_bytes(&self) -> u64 {
        self.pending_bytes
    }

    /// Advance and return the next monotonic revision without enqueueing a visible change.
    pub fn bump_revision(&mut self) -> u64 {
        self.revision = self.revision.saturating_add(1);
        self.revision
    }

    /// Enqueue a change using `SessionBaseLookup::Unknown`.
    pub fn push(&mut self, change: WorkspaceChange) {
        self.push_with_session_lookup(change, |_| SessionBaseLookup::Unknown);
    }

    /// Enqueue a change with authoritative session lookup for compaction.
    /// Guarantees `self.pending.len() <= MAX_PENDING_CHANGES` and `self.pending_bytes <= MAX_PENDING_BYTES`
    /// after every push (collapsing to a single `FullResyncRequired` in O(1) once saturated).
    pub fn push_with_session_lookup(
        &mut self,
        change: WorkspaceChange,
        session_lookup: impl Fn(&ThreadSessionKey) -> SessionBaseLookup,
    ) {
        // Once a global full-resync marker is queued, absorb all subsequent mutations in O(1)
        // until the consumer drains and re-snapshots.
        if self.pending.len() == 1
            && let Some(WorkspaceChange::FullResyncRequired { revision }) = self.pending.front_mut()
        {
            *revision = (*revision).max(change.revision());
            return;
        }

        if let (
            Some(WorkspaceChange::SessionTextDelta {
                revision: prev_rev,
                key: prev_key,
                item_id: prev_item,
                base: prev_base,
                offset_utf16: prev_offset,
                text: prev_text,
                is_final: prev_final,
            }),
            WorkspaceChange::SessionTextDelta {
                revision: next_rev,
                key: next_key,
                item_id: next_item,
                base: next_base,
                offset_utf16: next_offset,
                text: next_text,
                is_final: next_final,
            },
        ) = (self.pending.back_mut(), &change)
        {
            let prev_end = prev_offset.saturating_add(utf16_len(prev_text));
            let combined_cost = text_delta_overhead(prev_key, prev_item)
                .saturating_add(prev_text.len() as u64)
                .saturating_add(next_text.len() as u64);
            if !*prev_final
                && prev_key == next_key
                && prev_item == next_item
                && *prev_base == *next_base
                && prev_end == *next_offset
                && combined_cost <= DEFAULT_DRAIN_BATCH_BYTES
            {
                let added_bytes = next_text.len() as u64;
                prev_text.push_str(next_text);
                *prev_final = *next_final;
                *prev_rev = *next_rev;
                self.pending_bytes = self.pending_bytes.saturating_add(added_bytes);
                if self.pending_bytes > MAX_PENDING_BYTES {
                    self.compact_backlog(session_lookup);
                }
                return;
            }
        }

        // Coalesce pending `ThreadUpserted` changes by `(environment_id, thread_id)`, removing any
        // superseded earlier upsert and appending the latest state at the tail so revisions stay
        // strictly monotonic and repeated upserts never inflate the queue or trigger compaction.
        if let WorkspaceChange::ThreadUpserted { ref thread, .. } = change {
            let key = thread.key();
            if self.pending_thread_upserts.contains(&key) {
                if let Some(pos) = self.pending.iter().rposition(|existing| {
                    matches!(
                        existing,
                        WorkspaceChange::ThreadUpserted { thread: prev, .. }
                            if prev.environment_id == key.environment_id
                                && prev.thread_id == key.thread_id
                    )
                }) && let Some(removed) = self.pending.remove(pos)
                {
                    self.pending_bytes =
                        self.pending_bytes.saturating_sub(removed.estimated_bytes());
                }
            } else {
                self.pending_thread_upserts.insert(key);
            }
        }

        let cost = change.estimated_bytes();
        self.pending.push_back(change);
        self.pending_bytes = self.pending_bytes.saturating_add(cost);
        if self.pending.len() > MAX_PENDING_CHANGES || self.pending_bytes > MAX_PENDING_BYTES {
            self.compact_backlog(session_lookup);
        }
    }

    /// Compact an overflowing backlog into minimal per-scope invalidations, or collapse into a
    /// single fixed-size `FullResyncRequired` if per-scope invalidations would still exceed
    /// `MAX_PENDING_CHANGES` or `MAX_PENDING_BYTES`.
    fn compact_backlog(&mut self, session_lookup: impl Fn(&ThreadSessionKey) -> SessionBaseLookup) {
        let mut max_rev = self.revision;
        let mut saw_full_resync = false;
        let mut list_dirty = false;
        let mut list_rev = 0u64;
        let mut dirty_sessions: BTreeMap<ThreadSessionKey, (u64, Option<u64>)> = BTreeMap::new();

        for item in self.pending.drain(..) {
            let rev = item.revision();
            max_rev = max_rev.max(rev);
            if saw_full_resync {
                continue;
            }
            match item {
                WorkspaceChange::FullResyncRequired { .. } => {
                    saw_full_resync = true;
                }
                WorkspaceChange::WorkspaceReset { .. }
                | WorkspaceChange::ListInvalidated { .. }
                | WorkspaceChange::ProjectUpserted { .. }
                | WorkspaceChange::ProjectRemoved { .. }
                | WorkspaceChange::ThreadUpserted { .. }
                | WorkspaceChange::ThreadRemoved { .. } => {
                    list_dirty = true;
                    list_rev = list_rev.max(rev);
                }
                WorkspaceChange::SessionReset {
                    key, base_revision, ..
                }
                | WorkspaceChange::SessionInvalidated {
                    key, base_revision, ..
                } => {
                    let entry = dirty_sessions
                        .entry(key)
                        .or_insert((rev, Some(base_revision)));
                    entry.0 = entry.0.max(rev);
                    entry.1 = Some(base_revision);
                }
                WorkspaceChange::SessionRemoved { key, .. } => {
                    let entry = dirty_sessions.entry(key).or_insert((rev, None));
                    entry.0 = entry.0.max(rev);
                    entry.1 = None;
                }
                WorkspaceChange::SessionTextDelta { key, base, .. } => {
                    let entry = dirty_sessions.entry(key).or_insert((rev, Some(base)));
                    entry.0 = entry.0.max(rev);
                    entry.1 = Some(base);
                }
                WorkspaceChange::SessionItemUpserted { key, .. }
                | WorkspaceChange::SessionItemRemoved { key, .. }
                | WorkspaceChange::SessionTurnUpdated { key, .. }
                | WorkspaceChange::SessionApprovalUpserted { key, .. }
                | WorkspaceChange::SessionApprovalResolved { key, .. }
                | WorkspaceChange::SessionAskUpserted { key, .. }
                | WorkspaceChange::SessionAskResolved { key, .. } => {
                    let entry = dirty_sessions.entry(key).or_insert((rev, None));
                    entry.0 = entry.0.max(rev);
                }
            }
        }

        self.pending_bytes = 0;
        self.pending_thread_upserts.clear();
        if saw_full_resync {
            let full = WorkspaceChange::FullResyncRequired { revision: max_rev };
            self.pending_bytes = full.estimated_bytes();
            self.pending.push_back(full);
            return;
        }
        let mut compacted: Vec<WorkspaceChange> = Vec::new();
        let mut total_bytes = 0u64;
        if list_dirty {
            let change = WorkspaceChange::ListInvalidated { revision: list_rev };
            total_bytes = total_bytes.saturating_add(change.estimated_bytes());
            compacted.push(change);
        }
        for (key, (rev, fallback_base)) in dirty_sessions {
            let change = match session_lookup(&key) {
                SessionBaseLookup::Open(base_revision) => WorkspaceChange::SessionInvalidated {
                    revision: rev,
                    key,
                    base_revision,
                },
                SessionBaseLookup::Closed => WorkspaceChange::SessionRemoved { revision: rev, key },
                SessionBaseLookup::Unknown => match fallback_base {
                    Some(base_revision) => WorkspaceChange::SessionInvalidated {
                        revision: rev,
                        key,
                        base_revision,
                    },
                    None => WorkspaceChange::SessionRemoved { revision: rev, key },
                },
            };
            total_bytes = total_bytes.saturating_add(change.estimated_bytes());
            compacted.push(change);
            if compacted.len() > MAX_PENDING_CHANGES || total_bytes > MAX_PENDING_BYTES {
                let full = WorkspaceChange::FullResyncRequired { revision: max_rev };
                self.pending_bytes = full.estimated_bytes();
                self.pending.push_back(full);
                return;
            }
        }
        compacted.sort_by_key(WorkspaceChange::revision);
        for change in compacted {
            self.pending_bytes = self.pending_bytes.saturating_add(change.estimated_bytes());
            self.pending.push_back(change);
        }
    }

    /// Drain queued changes using `SessionBaseLookup::Unknown`.
    pub fn drain(&mut self, byte_budget: u64) -> WorkspaceChangeBatch {
        self.drain_with_session_lookup(byte_budget, |_| SessionBaseLookup::Unknown)
    }

    /// Drain queued changes in FIFO order strictly within `byte_budget` bytes (`0` defaults to
    /// [`DEFAULT_DRAIN_BATCH_BYTES`] = 64 KiB; minimum effective budget is [`CHANGE_OVERHEAD_BYTES`]).
    ///
    /// - Oversized `SessionTextDelta` entries split at UTF-8 char boundaries preserving UTF-16
    ///   offsets, `is_final`, and monotonic revision delivery (or downgrade if key/item overhead
    ///   alone exceeds budget).
    /// - Oversized indivisible events downgrade cleanly into a bounded invalidation
    ///   (`ListInvalidated` / `SessionInvalidated` / `SessionRemoved` / `FullResyncRequired`)
    ///   so no drained batch ever exceeds `byte_budget`.
    pub fn drain_with_session_lookup(
        &mut self,
        byte_budget: u64,
        session_lookup: impl Fn(&ThreadSessionKey) -> SessionBaseLookup,
    ) -> WorkspaceChangeBatch {
        let budget = if byte_budget == 0 {
            DEFAULT_DRAIN_BATCH_BYTES
        } else {
            byte_budget.max(CHANGE_OVERHEAD_BYTES)
        };
        let from_revision = self.delivered_revision;
        let mut changes = Vec::new();
        let mut used_bytes = 0u64;

        while let Some(front) = self.pending.front_mut() {
            let cost = front.estimated_bytes();
            if used_bytes.saturating_add(cost) <= budget {
                if let Some(popped) = self.pending.pop_front() {
                    if let WorkspaceChange::ThreadUpserted { ref thread, .. } = popped {
                        self.pending_thread_upserts.remove(&thread.key());
                    }
                    self.pending_bytes = self.pending_bytes.saturating_sub(cost);
                    used_bytes = used_bytes.saturating_add(cost);
                    changes.push(popped);
                }
                continue;
            }
            if changes.is_empty() {
                if let Some((piece, removed_bytes)) = split_front_text_delta(front, budget) {
                    self.pending_bytes = self.pending_bytes.saturating_sub(removed_bytes);
                    used_bytes = used_bytes.saturating_add(piece.estimated_bytes());
                    changes.push(piece);
                } else if let Some(popped) = self.pending.pop_front() {
                    if let WorkspaceChange::ThreadUpserted { ref thread, .. } = popped {
                        self.pending_thread_upserts.remove(&thread.key());
                    }
                    self.pending_bytes = self.pending_bytes.saturating_sub(cost);
                    let bounded = downgrade_oversized(popped, budget, &session_lookup);
                    used_bytes = used_bytes.saturating_add(bounded.estimated_bytes());
                    changes.push(bounded);
                }
            }
            break;
        }

        let batch_revision = match changes.last() {
            None => self.delivered_revision,
            Some(last) => {
                let last_rev = last.revision();
                if self
                    .pending
                    .front()
                    .is_some_and(|next| next.revision() == last_rev)
                {
                    self.delivered_revision
                } else {
                    last_rev
                }
            }
        };
        self.delivered_revision = self.delivered_revision.max(batch_revision);

        WorkspaceChangeBatch {
            from_revision,
            revision: self.delivered_revision,
            changes,
            has_more: !self.pending.is_empty(),
            estimated_bytes: used_bytes,
        }
    }
}

fn downgrade_oversized(
    change: WorkspaceChange,
    budget: u64,
    session_lookup: &impl Fn(&ThreadSessionKey) -> SessionBaseLookup,
) -> WorkspaceChange {
    let revision = change.revision();
    let candidate = match change {
        WorkspaceChange::FullResyncRequired { .. } => {
            WorkspaceChange::FullResyncRequired { revision }
        }
        WorkspaceChange::WorkspaceReset { .. }
        | WorkspaceChange::ListInvalidated { .. }
        | WorkspaceChange::ProjectUpserted { .. }
        | WorkspaceChange::ProjectRemoved { .. }
        | WorkspaceChange::ThreadUpserted { .. }
        | WorkspaceChange::ThreadRemoved { .. } => WorkspaceChange::ListInvalidated { revision },
        WorkspaceChange::SessionReset {
            key, base_revision, ..
        }
        | WorkspaceChange::SessionInvalidated {
            key, base_revision, ..
        } => match session_lookup(&key) {
            SessionBaseLookup::Open(base) => WorkspaceChange::SessionInvalidated {
                revision,
                key,
                base_revision: base,
            },
            SessionBaseLookup::Closed => WorkspaceChange::SessionRemoved { revision, key },
            SessionBaseLookup::Unknown => WorkspaceChange::SessionInvalidated {
                revision,
                key,
                base_revision,
            },
        },
        WorkspaceChange::SessionTextDelta { key, base, .. } => match session_lookup(&key) {
            SessionBaseLookup::Open(b) => WorkspaceChange::SessionInvalidated {
                revision,
                key,
                base_revision: b,
            },
            SessionBaseLookup::Closed => WorkspaceChange::SessionRemoved { revision, key },
            SessionBaseLookup::Unknown => WorkspaceChange::SessionInvalidated {
                revision,
                key,
                base_revision: base,
            },
        },
        WorkspaceChange::SessionRemoved { key, .. }
        | WorkspaceChange::SessionItemUpserted { key, .. }
        | WorkspaceChange::SessionItemRemoved { key, .. }
        | WorkspaceChange::SessionTurnUpdated { key, .. }
        | WorkspaceChange::SessionApprovalUpserted { key, .. }
        | WorkspaceChange::SessionApprovalResolved { key, .. }
        | WorkspaceChange::SessionAskUpserted { key, .. }
        | WorkspaceChange::SessionAskResolved { key, .. } => match session_lookup(&key) {
            SessionBaseLookup::Open(base_revision) => WorkspaceChange::SessionInvalidated {
                revision,
                key,
                base_revision,
            },
            SessionBaseLookup::Closed | SessionBaseLookup::Unknown => {
                WorkspaceChange::SessionRemoved { revision, key }
            }
        },
    };
    if candidate.estimated_bytes() <= budget {
        candidate
    } else {
        WorkspaceChange::FullResyncRequired { revision }
    }
}

fn text_delta_overhead(key: &ThreadSessionKey, item_id: &str) -> u64 {
    (key.environment_id.len() + key.thread_id.len() + item_id.len()) as u64 + CHANGE_OVERHEAD_BYTES
}

/// Split the front `SessionTextDelta` at a UTF-8 char boundary so the returned piece fits strictly
/// within `budget` bytes. Returns `None` if even overhead + first character exceeds `budget` (the
/// caller then downgrades to a bounded invalidation).
fn split_front_text_delta(
    front: &mut WorkspaceChange,
    budget: u64,
) -> Option<(WorkspaceChange, u64)> {
    let WorkspaceChange::SessionTextDelta {
        revision,
        key,
        item_id,
        base,
        offset_utf16,
        text,
        ..
    } = front
    else {
        return None;
    };
    let overhead = text_delta_overhead(key, item_id);
    if overhead >= budget {
        return None;
    }
    let room = budget - overhead;
    let first_char_len = text.chars().next().map_or(0, char::len_utf8) as u64;
    if first_char_len == 0 || first_char_len > room {
        return None;
    }
    let cut = split_point(text, room)?;
    let head: String = text.drain(..cut).collect();
    let head_units = utf16_len(&head);
    let piece = WorkspaceChange::SessionTextDelta {
        revision: *revision,
        key: key.clone(),
        item_id: item_id.clone(),
        base: *base,
        offset_utf16: *offset_utf16,
        text: head,
        is_final: false,
    };
    *offset_utf16 = offset_utf16.saturating_add(head_units);
    Some((piece, cut as u64))
}

fn split_point(text: &str, room: u64) -> Option<usize> {
    let mut cut = (room as usize).min(text.len());
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    (cut > 0 && cut < text.len()).then_some(cut)
}
