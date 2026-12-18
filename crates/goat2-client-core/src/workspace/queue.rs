//! Monotonic revisioned change queue with byte-budgeted pull-drain (`64 KiB` default),
//! UTF-16-safe `SessionTextDelta` splitting, and bounded backlog compaction.

use crate::changes::CHANGE_OVERHEAD_BYTES;
use crate::contracts::DEFAULT_DRAIN_BATCH_BYTES;
use crate::cursor::utf16_len;
use crate::workspace::session_types::ThreadSessionKey;
use crate::workspace::types::{WorkspaceChange, WorkspaceChangeBatch};
use std::collections::{BTreeMap, VecDeque};

/// Upper bound on queued changes before compacting into resnapshot invalidations.
pub const MAX_PENDING_CHANGES: usize = 4_096;
/// Upper bound on queued estimated bytes (`4 MiB`) before compacting into resnapshot invalidations.
pub const MAX_PENDING_BYTES: u64 = 4 * 1024 * 1024;

/// Bounded FIFO change queue powering the wake-signal pull-drain FFI contract.
#[derive(Debug, Clone, Default)]
pub struct WorkspaceChangeQueue {
    pending: VecDeque<WorkspaceChange>,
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

    /// Advance and return the next monotonic revision without enqueueing a visible change
    /// (used when state updates under a frozen/hidden tab).
    pub fn bump_revision(&mut self) -> u64 {
        self.revision = self.revision.saturating_add(1);
        self.revision
    }

    /// Enqueue a change whose revision was already allocated via [`Self::bump_revision`].
    /// Adjacent contiguous `SessionTextDelta` changes for the same `(key, item_id, base)` coalesce
    /// while staying within `DEFAULT_DRAIN_BATCH_BYTES`. If backlog limits are exceeded, queued
    /// events compact into resnapshot invalidations so RAM stays strictly bounded.
    pub fn push(&mut self, change: WorkspaceChange) {
        self.push_with_session_bases(change, |_| None);
    }

    /// Same as [`Self::push`], with a lookup for authoritative session `base_revision` values
    /// when compacting an overflowing backlog into `SessionInvalidated` / `SessionRemoved`.
    pub fn push_with_session_bases(
        &mut self,
        change: WorkspaceChange,
        session_base: impl Fn(&ThreadSessionKey) -> Option<u64>,
    ) {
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
                    self.compact_backlog(session_base);
                }
                return;
            }
        }

        let cost = change.estimated_bytes();
        self.pending.push_back(change);
        self.pending_bytes = self.pending_bytes.saturating_add(cost);
        if self.pending.len() > MAX_PENDING_CHANGES || self.pending_bytes > MAX_PENDING_BYTES {
            self.compact_backlog(session_base);
        }
    }

    /// Compact an overflowing backlog into minimal resnapshot invalidations (`ListInvalidated` +
    /// one `SessionInvalidated`/`SessionRemoved` per affected session key).
    fn compact_backlog(&mut self, session_base: impl Fn(&ThreadSessionKey) -> Option<u64>) {
        let mut list_dirty = false;
        let mut list_rev = 0u64;
        let mut dirty_sessions: BTreeMap<ThreadSessionKey, (u64, Option<u64>)> = BTreeMap::new();

        for item in self.pending.drain(..) {
            let rev = item.revision();
            match item {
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
        let mut compacted: Vec<WorkspaceChange> = Vec::new();
        if list_dirty {
            compacted.push(WorkspaceChange::ListInvalidated { revision: list_rev });
        }
        for (key, (rev, fallback_base)) in dirty_sessions {
            let change = match session_base(&key).or(fallback_base) {
                Some(base_revision) => WorkspaceChange::SessionInvalidated {
                    revision: rev,
                    key,
                    base_revision,
                },
                None => WorkspaceChange::SessionRemoved { revision: rev, key },
            };
            compacted.push(change);
        }
        compacted.sort_by_key(WorkspaceChange::revision);
        for change in compacted {
            self.pending_bytes = self.pending_bytes.saturating_add(change.estimated_bytes());
            self.pending.push_back(change);
        }
    }

    /// Drain queued changes in FIFO order up to `byte_budget` bytes (`0` defaults to
    /// [`DEFAULT_DRAIN_BATCH_BYTES`] = 64 KiB). Oversized `SessionTextDelta` entries are split
    /// cleanly at UTF-8 character boundaries while preserving UTF-16 offsets, `is_final`, and
    /// monotonic revision delivery.
    pub fn drain(&mut self, byte_budget: u64) -> WorkspaceChangeBatch {
        let budget = if byte_budget == 0 {
            DEFAULT_DRAIN_BATCH_BYTES
        } else {
            byte_budget
        };
        let from_revision = self.delivered_revision;
        let mut changes = Vec::new();
        let mut used_bytes = 0u64;

        while let Some(front) = self.pending.front_mut() {
            let cost = front.estimated_bytes();
            if used_bytes.saturating_add(cost) <= budget {
                if let Some(popped) = self.pending.pop_front() {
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
                    self.pending_bytes = self.pending_bytes.saturating_sub(cost);
                    used_bytes = used_bytes.saturating_add(cost);
                    changes.push(popped);
                }
            }
            break;
        }

        let batch_revision = match changes.last() {
            None => self.delivered_revision,
            Some(last) => {
                let last_rev = last.revision();
                // If the front remaining change shares `last_rev` (split text delta), do not mark
                // `last_rev` fully delivered until its final piece drains.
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

fn text_delta_overhead(key: &ThreadSessionKey, item_id: &str) -> u64 {
    (key.environment_id.len() + key.thread_id.len() + item_id.len()) as u64 + CHANGE_OVERHEAD_BYTES
}

/// Split the front `SessionTextDelta` at a UTF-8 char boundary so the returned piece fits within
/// `budget` bytes (taking at least one Unicode scalar value to guarantee forward progress).
/// Returns `(emitted_head, bytes_removed_from_remaining_text)`.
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
    let room = budget.saturating_sub(overhead);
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
    if cut == 0 {
        cut = text.chars().next().map_or(0, char::len_utf8);
    }
    (cut > 0 && cut < text.len()).then_some(cut)
}
