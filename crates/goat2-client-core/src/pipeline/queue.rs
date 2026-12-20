//! Bounded `64 KiB` byte-budgeted pull-drain queue with coalescing for [`super::NativeClientRuntime`].

use std::collections::VecDeque;

use crate::changes::CHANGE_OVERHEAD_BYTES;
use crate::contracts::DEFAULT_DRAIN_BATCH_BYTES;
use crate::cursor::utf16_len;

use super::types::{PipelineChange, PipelineChangeBatch};

/// Maximum drain budget accepted by a single pull-drain call (`4 MiB`).
pub const MAX_PIPELINE_DRAIN_BYTES: u64 = 4 * 1024 * 1024;

/// Hard cap on queued changes held in memory before older coalescable notifications are compacted.
pub const MAX_PIPELINE_QUEUE_CHANGES: usize = 8_192;

/// Maximum merged text bytes inside a single coalesced [`PipelineChange::VisibleThreadDelta`]
/// so one item never exceeds the `64 KiB` FFI drain budget.
pub const MAX_COALESCED_DELTA_BYTES: usize = 32 * 1024;

/// Bounded, coalescing pull-drain queue for unified Megazord UI changes.
#[derive(Debug, Default)]
pub struct PipelineChangeQueue {
    revision: u64,
    changes: VecDeque<PipelineChange>,
    coalesced_batches_total: u64,
}

impl PipelineChangeQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn len(&self) -> usize {
        self.changes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    pub fn coalesced_batches_total(&self) -> u64 {
        self.coalesced_batches_total
    }

    pub fn next_revision(&mut self) -> u64 {
        self.revision = self.revision.saturating_add(1);
        self.revision
    }

    /// Enqueue a change while coalescing redundant summary/invalidation updates and merging
    /// adjacent visible deltas for the same `(environment_id, thread_id, item_id)` within
    /// [`MAX_COALESCED_DELTA_BYTES`].
    pub fn push(&mut self, change: PipelineChange) {
        match &change {
            PipelineChange::InboxSummaryUpdated { .. } => {
                // Keep at most one pending InboxSummaryUpdated in the queue (latest badge state wins).
                if let Some(slot) =
                    self.changes.iter_mut().rev().find(|existing| {
                        matches!(existing, PipelineChange::InboxSummaryUpdated { .. })
                    })
                {
                    *slot = change;
                    return;
                }
            }
            PipelineChange::WorkspaceInvalidated { environment_id, .. } => {
                if let Some(slot) = self.changes.iter_mut().rev().find(|existing| {
                    matches!(
                        existing,
                        PipelineChange::WorkspaceInvalidated { environment_id: env, .. }
                            if env == environment_id
                    )
                }) {
                    *slot = change;
                    return;
                }
            }
            PipelineChange::VisibleThreadDelta {
                environment_id,
                thread_id,
                item_id,
                offset_utf16,
                text,
                is_final,
                revision,
                stream_kind,
                replace,
                machine_node_id,
            } => {
                if !*replace
                    && let Some(PipelineChange::VisibleThreadDelta {
                        environment_id: prev_env,
                        thread_id: prev_thr,
                        item_id: prev_item,
                        offset_utf16: prev_offset,
                        text: prev_text,
                        is_final: prev_final,
                        revision: prev_rev,
                        stream_kind: prev_stream_kind,
                        replace: prev_replace,
                        machine_node_id: prev_machine_node_id,
                    }) = self.changes.back_mut()
                    && !*prev_replace
                    && prev_env == environment_id
                    && prev_thr == thread_id
                    && prev_item == item_id
                    && prev_stream_kind == stream_kind
                    && prev_machine_node_id == machine_node_id
                    && !*prev_final
                    && prev_offset.saturating_add(utf16_len(prev_text)) == *offset_utf16
                    && prev_text.len().saturating_add(text.len()) <= MAX_COALESCED_DELTA_BYTES
                {
                    prev_text.push_str(text);
                    *prev_final = *is_final;
                    *prev_rev = *revision;
                    return;
                }
            }
            _ => {}
        }

        if self.changes.len() >= MAX_PIPELINE_QUEUE_CHANGES {
            // Drop the oldest non-visible notification first to preserve visible stream fidelity.
            if let Some(pos) = self.changes.iter().position(|c| {
                matches!(
                    c,
                    PipelineChange::InboxSummaryUpdated { .. }
                        | PipelineChange::WorkspaceInvalidated { .. }
                )
            }) {
                let _ = self.changes.remove(pos);
            } else {
                let _ = self.changes.pop_front();
            }
        }
        self.changes.push_back(change);
    }

    /// Drain queued changes strictly within `byte_budget` (`0` uses `DEFAULT_DRAIN_BATCH_BYTES` = 64 KiB).
    /// Always returns at least one item when non-empty so a single oversized event never wedges the queue.
    pub fn drain(&mut self, byte_budget: u64) -> PipelineChangeBatch {
        let budget = if byte_budget == 0 {
            DEFAULT_DRAIN_BATCH_BYTES
        } else {
            byte_budget.clamp(CHANGE_OVERHEAD_BYTES, MAX_PIPELINE_DRAIN_BYTES)
        };

        let mut out = Vec::new();
        let mut approx_bytes = 0u64;

        while let Some(front) = self.changes.front() {
            let cost = front.estimated_bytes();
            if !out.is_empty() && approx_bytes.saturating_add(cost) > budget {
                break;
            }
            if let Some(item) = self.changes.pop_front() {
                approx_bytes = approx_bytes.saturating_add(cost);
                out.push(item);
            }
        }

        if !out.is_empty() {
            self.coalesced_batches_total = self.coalesced_batches_total.saturating_add(1);
        }

        PipelineChangeBatch {
            revision: self.revision,
            changes: out,
            has_more: !self.changes.is_empty(),
            approx_bytes,
        }
    }

    pub fn shrink_to_fit(&mut self) {
        self.changes.shrink_to_fit();
    }
}
