//! Monotonic revisioned change queue with byte-budgeted pull-drain (`64 KiB` default)
//! and adjacent streaming text-delta coalescing.

use crate::contracts::DEFAULT_DRAIN_BATCH_BYTES;
use crate::cursor::utf16_len;
use crate::workspace::types::{WorkspaceChange, WorkspaceChangeBatch};
use std::collections::VecDeque;

/// Bounded FIFO change queue powering the wake-signal pull-drain FFI contract.
#[derive(Debug, Clone, Default)]
pub struct WorkspaceChangeQueue {
    pending: VecDeque<WorkspaceChange>,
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

    /// Advance and return the next monotonic revision without enqueueing a visible change
    /// (used when state updates under a frozen/hidden tab).
    pub fn bump_revision(&mut self) -> u64 {
        self.revision = self.revision.saturating_add(1);
        self.revision
    }

    /// Enqueue a change whose revision was already allocated via [`Self::bump_revision`].
    /// Adjacent contiguous `SessionTextDelta` changes for the same `(key, item_id, base)`
    /// coalesce into a single event.
    pub fn push(&mut self, change: WorkspaceChange) {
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
            if !*prev_final
                && prev_key == next_key
                && prev_item == next_item
                && *prev_base == *next_base
                && prev_end == *next_offset
            {
                prev_text.push_str(next_text);
                *prev_final = *next_final;
                *prev_rev = *next_rev;
                return;
            }
        }
        self.pending.push_back(change);
    }

    /// Drain queued changes in FIFO order up to `byte_budget` bytes (`0` defaults to
    /// [`DEFAULT_DRAIN_BATCH_BYTES`] = 64 KiB). Always emits at least one change if the queue
    /// is non-empty so a single oversized record never stalls draining.
    pub fn drain(&mut self, byte_budget: u64) -> WorkspaceChangeBatch {
        let budget = if byte_budget == 0 {
            DEFAULT_DRAIN_BATCH_BYTES
        } else {
            byte_budget
        };
        let from_revision = self.delivered_revision;
        let mut changes = Vec::new();
        let mut used_bytes = 0u64;

        while let Some(front) = self.pending.front() {
            let cost = front.estimated_bytes();
            if !changes.is_empty() && used_bytes.saturating_add(cost) > budget {
                break;
            }
            if let Some(popped) = self.pending.pop_front() {
                used_bytes = used_bytes.saturating_add(cost);
                changes.push(popped);
            }
        }

        let batch_revision = changes
            .last()
            .map(WorkspaceChange::revision)
            .unwrap_or(self.delivered_revision);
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
