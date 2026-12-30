//! Pure deterministic [`NativeClientRuntime`] zero-ping-pong router (`M1-INT`).
//!
//! Decodes inbound host frames, tracks all thread states in Rust, enforces active-vs-offscreen
//! visibility gating (suppressing offscreen text floods before they cross FFI), and feeds the
//! unified `64 KiB` byte-budgeted pull-drain queue.

use std::collections::{BTreeMap, BTreeSet};

use crate::contracts::ClientSurface;
use crate::domains::thread_groups::ZERO_IDLE_CAPABILITY;

use super::queue::PipelineChangeQueue;
use super::types::{
    InboxPartInfo, ParsedShellCard, PipelineChange, PipelineChangeBatch, PipelineTelemetry,
    PipelineThreadMeta,
};

mod frames;
#[cfg(test)]
mod tests;

/// Maximum preview length retained per thread card inside Rust.
const MAX_PREVIEW_BYTES: usize = 160;

/// Hard upper bound on tracked threads in [`NativeClientRuntime`] (`R-P2-2`).
pub const MAX_RUNTIME_THREADS: usize = 4_096;

/// Minimum interval between offscreen `TextAppend` Workspace/Inbox metadata syncs for a single
/// thread when its `(is_running, needs_you)` state did not change (`R-P0-1`).
pub const OFFSCREEN_META_SYNC_INTERVAL_MS: u64 = 500;

const MAX_COMPLETED_ITEMS_PER_THREAD: usize = 128;
const MAX_OPEN_REQUESTS_PER_THREAD: usize = 64;
const MAX_PENDING_INBOX_SNAPSHOTS: usize = 32;
const MAX_PENDING_INBOX_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone)]
struct PendingInboxSnapshot {
    snapshot_id: String,
    next_index: u32,
    items_json: Vec<String>,
    total_bytes: usize,
}

#[derive(Debug, Clone)]
struct ThreadPipelineState {
    meta: PipelineThreadMeta,
    seq: u64,
    active_run_id: Option<String>,
    highest_lifecycle_seq: Option<u64>,
    /// Items completed in the current run (`item.completed`), fencing late `TextAppend` (`R-P1-14`).
    completed_items: BTreeSet<String>,
    /// Latched on `run.finished` / idle `thread_caught_up` until a new run starts (`R-P1-14`).
    run_finished_fence: bool,
    /// Open human request IDs tracked via `request.opened` / `request.resolved` (`R-P1-14`).
    open_request_ids: BTreeSet<String>,
    /// True once a `proposed_plan` arrived in the active turn (`R-P1-14`).
    has_actionable_proposed_plan: bool,
    /// Last timestamp when Workspace/Inbox metadata was synced for this thread (`R-P0-1`).
    last_meta_sync_ms: Option<u64>,
    /// Last `(is_running, needs_you)` state synced to Workspace/Inbox (`R-P0-1`).
    last_synced_flags: Option<(bool, bool)>,
    /// Remote Pen machine node ID when streaming a relayed thread (`P0-08`).
    machine_node_id: Option<String>,
}

impl ThreadPipelineState {
    fn new(meta: PipelineThreadMeta) -> Self {
        Self {
            meta,
            seq: 0,
            active_run_id: None,
            highest_lifecycle_seq: None,
            completed_items: BTreeSet::new(),
            run_finished_fence: false,
            open_request_ids: BTreeSet::new(),
            has_actionable_proposed_plan: false,
            last_meta_sync_ms: None,
            last_synced_flags: None,
            machine_node_id: None,
        }
    }

    fn record_completed_item(&mut self, item_id: String) {
        if self.completed_items.len() >= MAX_COMPLETED_ITEMS_PER_THREAD
            && !self.completed_items.contains(&item_id)
            && let Some(first) = self.completed_items.iter().next().cloned()
        {
            self.completed_items.remove(&first);
        }
        self.completed_items.insert(item_id);
    }

    fn record_open_request(&mut self, request_id: String) {
        if self.open_request_ids.len() >= MAX_OPEN_REQUESTS_PER_THREAD
            && !self.open_request_ids.contains(&request_id)
            && let Some(first) = self.open_request_ids.iter().next().cloned()
        {
            self.open_request_ids.remove(&first);
        }
        self.open_request_ids.insert(request_id);
    }
}

/// Pure, deterministic, WASM-safe core coordinator for the Megazord zero-ping-pong pipeline.
#[derive(Debug)]
pub struct NativeClientRuntime {
    active_surface: ClientSurface,
    is_foreground: bool,
    threads: BTreeMap<(String, String), ThreadPipelineState>,
    queue: PipelineChangeQueue,
    /// Deduplication cache for `InboxSummaryUpdated` (`R-P0-1`): suppresses redundant wakes when
    /// the `(needs_you, running, unread_done, total_unread)` 4-tuple did not change.
    last_emitted_inbox_summary: Option<(u32, u32, u32, u32)>,
    pending_inbox_parts: BTreeMap<(String, String), PendingInboxSnapshot>,
    rust_internal_events_total: u64,
    offscreen_suppressed_events_total: u64,
    visible_deltas_queued_total: u64,
    keeps_saved_cards_on_reset: bool,
    /// Hosts whose last hello said that they count and page the threads they do not send.
    paging_hosts: BTreeSet<String>,
}

impl Default for NativeClientRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl NativeClientRuntime {
    pub fn new() -> Self {
        Self {
            active_surface: ClientSurface::Workspace,
            is_foreground: true,
            threads: BTreeMap::new(),
            queue: PipelineChangeQueue::new(),
            last_emitted_inbox_summary: None,
            pending_inbox_parts: BTreeMap::new(),
            rust_internal_events_total: 0,
            offscreen_suppressed_events_total: 0,
            visible_deltas_queued_total: 0,
            keeps_saved_cards_on_reset: false,
            paging_hosts: BTreeSet::new(),
        }
    }

    /// For an app that removes saved threads itself, once a host's answer and pages did not have them. Only hosts that
    /// page their threads say that, so a reset of any other host still clears them.
    pub fn set_keeps_saved_cards_on_reset(&mut self, keeps: bool) {
        self.keeps_saved_cards_on_reset = keeps;
    }

    /// Notes what a host can do from its `phone_hello`.
    pub fn note_host_hello(&mut self, environment_id: &str, capabilities: &[String]) {
        if capabilities.iter().any(|c| c == ZERO_IDLE_CAPABILITY) {
            self.paging_hosts.insert(environment_id.to_owned());
        } else {
            self.paging_hosts.remove(environment_id);
        }
    }

    pub fn active_surface(&self) -> &ClientSurface {
        &self.active_surface
    }

    pub fn is_foreground(&self) -> bool {
        self.is_foreground
    }

    pub fn set_active_surface(&mut self, surface: ClientSurface) {
        self.is_foreground = !matches!(surface, ClientSurface::Background);
        self.active_surface = surface;
    }

    pub fn set_foreground(&mut self, foreground: bool) {
        self.is_foreground = foreground;
    }

    pub fn is_thread_visible(&self, environment_id: &str, thread_id: &str) -> bool {
        if !self.is_foreground {
            return false;
        }
        match &self.active_surface {
            ClientSurface::Thread {
                environment_id: env,
                thread_id: thr,
            }
            | ClientSurface::Review {
                environment_id: env,
                thread_id: thr,
            }
            | ClientSurface::Terminal {
                environment_id: env,
                thread_id: thr,
                ..
            } => env == environment_id && thr == thread_id,
            ClientSurface::Bot {
                environment_id: env,
                bot_id,
            } => env == environment_id && bot_id == thread_id,
            ClientSurface::Workspace | ClientSurface::Background => false,
        }
    }

    /// The machine of the thread on the screen while a turn runs in it.
    pub fn visible_turn_machine(&self) -> Option<&str> {
        self.threads
            .iter()
            .find(|((env, thread_id), state)| {
                state.meta.is_running && self.is_thread_visible(env, thread_id)
            })
            .map(|((env, _), _)| env.as_str())
    }

    /// Whether this thread is on the screen and a turn runs in it.
    pub fn is_visible_turn(&self, environment_id: &str, thread_id: &str) -> bool {
        self.is_thread_visible(environment_id, thread_id)
            && self
                .thread_meta(environment_id, thread_id)
                .is_some_and(|meta| meta.is_running)
    }

    pub fn thread_meta(
        &self,
        environment_id: &str,
        thread_id: &str,
    ) -> Option<&PipelineThreadMeta> {
        self.threads
            .get(&(environment_id.to_owned(), thread_id.to_owned()))
            .map(|state| &state.meta)
    }

    /// Returns the remote `machine_node_id` recorded for `(environment_id, thread_id)` when
    /// streaming a relayed remote-machine thread (`P0-08`).
    pub fn machine_node_id_for(&self, environment_id: &str, thread_id: &str) -> Option<&str> {
        self.threads
            .get(&(environment_id.to_owned(), thread_id.to_owned()))
            .and_then(|state| state.machine_node_id.as_deref())
    }

    pub fn pending_changes(&self) -> u64 {
        self.queue.len() as u64
    }

    pub fn revision(&self) -> u64 {
        self.queue.revision()
    }

    pub fn telemetry(&self) -> PipelineTelemetry {
        PipelineTelemetry {
            rust_internal_events_total: self.rust_internal_events_total,
            offscreen_suppressed_events_total: self.offscreen_suppressed_events_total,
            visible_deltas_queued_total: self.visible_deltas_queued_total,
            coalesced_batches_total: self.queue.coalesced_batches_total(),
            pending_changes: self.queue.len() as u64,
            revision: self.queue.revision(),
            tracked_threads: self.threads.len() as u64,
        }
    }

    pub fn reset_telemetry(&mut self) {
        self.rust_internal_events_total = 0;
        self.offscreen_suppressed_events_total = 0;
        self.visible_deltas_queued_total = 0;
    }

    /// Clear transient run-lifecycle state (`is_running`, `active_run_id`, `highest_lifecycle_seq`,
    /// run fences, and incomplete multipart inbox buffers) for every tracked thread in
    /// `environment_id` when its active socket closes so reconnects never carry stale run guards
    /// or stuck `Working` status.
    pub fn clear_environment_run_state(&mut self, environment_id: &str) {
        for ((env, _), state) in &mut self.threads {
            if env == environment_id {
                state.active_run_id = None;
                state.highest_lifecycle_seq = None;
                state.completed_items.clear();
                state.run_finished_fence = false;
                state.meta.is_running = false;
                state.meta.is_final = true;
            }
        }
        self.pending_inbox_parts
            .retain(|(env, _), _| env != environment_id);
    }

    /// Enforces [`MAX_RUNTIME_THREADS`] (`R-P2-2`) before inserting a new `(env, thread)` key,
    /// evicting the oldest non-visible, non-running thread by `last_activity_ms`.
    fn ensure_thread_capacity(&mut self, incoming_key: &(String, String)) {
        if self.threads.contains_key(incoming_key) || self.threads.len() < MAX_RUNTIME_THREADS {
            return;
        }
        // Prefer evicting the oldest non-visible, non-running thread.
        let candidate = self
            .threads
            .iter()
            .filter(|((env, thr), state)| {
                !state.meta.is_running && !self.is_thread_visible(env, thr)
            })
            .min_by_key(|(k, state)| (state.meta.last_activity_ms, (*k).clone()))
            .map(|(k, _)| k.clone())
            .or_else(|| {
                // Pathological fallback when all tracked threads are running: evict oldest non-visible.
                self.threads
                    .iter()
                    .filter(|((env, thr), _)| !self.is_thread_visible(env, thr))
                    .min_by_key(|(k, state)| (state.meta.last_activity_ms, (*k).clone()))
                    .map(|(k, _)| k.clone())
            });
        if let Some(evict_key) = candidate {
            self.threads.remove(&evict_key);
        }
    }

    fn apply_card_to_thread_state(
        &mut self,
        effective_env: &str,
        card: &ParsedShellCard,
        now_ms: u64,
    ) {
        let key = (effective_env.to_owned(), card.thread_id.clone());
        self.ensure_thread_capacity(&key);
        let sort_ms = card
            .sort_ts_ms
            .and_then(|v| u64::try_from(v).ok())
            .unwrap_or(now_ms);
        let entry = self.threads.entry(key).or_insert_with(|| {
            ThreadPipelineState::new(PipelineThreadMeta {
                environment_id: effective_env.to_owned(),
                thread_id: card.thread_id.clone(),
                title: card.title.clone(),
                title_explicit: !card.title.is_empty(),
                preview: truncate_utf8(&card.subtitle, MAX_PREVIEW_BYTES),
                is_running: card.is_running,
                needs_you: card.needs_you,
                last_activity_ms: sort_ms,
                total_utf16_len: 0,
                is_final: !card.is_running,
            })
        });
        if !card.title.is_empty() {
            entry.meta.title = card.title.clone();
            entry.meta.title_explicit = true;
        }
        if !card.subtitle.is_empty() {
            entry.meta.preview = truncate_utf8(&card.subtitle, MAX_PREVIEW_BYTES);
        }
        entry.meta.is_running = card.is_running;
        entry.meta.is_final = !card.is_running;
        entry.meta.needs_you = card.needs_you;
        entry.meta.last_activity_ms = entry.meta.last_activity_ms.max(sort_ms);
        // Never latch `run_finished_fence = true` from `subscribe_cards` updates (which race
        // independently of `subscribe_thread` and may report `needs_you` without `activeRunId`);
        // only clear the fence when a card explicitly reports an active run.
        if card.is_running {
            entry.run_finished_fence = false;
        }
    }

    fn assemble_inbox_payload(
        &mut self,
        environment_id: &str,
        sub_id: Option<String>,
        part: Option<InboxPartInfo>,
        items_json: Vec<String>,
        unreadable_json: Option<String>,
        raw_json: String,
    ) -> Option<String> {
        let Some(info) = part else {
            // Unpartitioned snapshot supersedes any stale multipart buffer for this subscription.
            let buf_key = (environment_id.to_owned(), sub_id.unwrap_or_default());
            self.pending_inbox_parts.remove(&buf_key);
            return Some(raw_json);
        };

        let buf_key = (environment_id.to_owned(), sub_id.unwrap_or_default());
        // C5-31: a non-last part carrying `unreadable` is a host protocol error; drop snapshot.
        if !info.last && unreadable_json.is_some() {
            self.pending_inbox_parts.remove(&buf_key);
            return None;
        }
        let chunk_bytes: usize = items_json.iter().map(String::len).sum();
        if chunk_bytes > MAX_PENDING_INBOX_BYTES {
            self.pending_inbox_parts.remove(&buf_key);
            return None;
        }

        let format_complete = |items: &[String], unreadable: Option<&str>| -> String {
            match unreadable {
                Some(u) => format!(
                    "{{\"type\":\"inbox\",\"items\":[{}],\"unreadable\":{u}}}",
                    items.join(",")
                ),
                None => format!("{{\"type\":\"inbox\",\"items\":[{}]}}", items.join(",")),
            }
        };

        if info.index == 0 {
            if !self.pending_inbox_parts.contains_key(&buf_key)
                && self.pending_inbox_parts.len() >= MAX_PENDING_INBOX_SNAPSHOTS
                && let Some(oldest) = self.pending_inbox_parts.keys().next().cloned()
            {
                self.pending_inbox_parts.remove(&oldest);
            }
            if info.last {
                self.pending_inbox_parts.remove(&buf_key);
                return Some(format_complete(&items_json, unreadable_json.as_deref()));
            }
            self.pending_inbox_parts.insert(
                buf_key,
                PendingInboxSnapshot {
                    snapshot_id: info.snapshot_id,
                    next_index: 1,
                    items_json,
                    total_bytes: chunk_bytes,
                },
            );
            return None;
        }

        let pending = self.pending_inbox_parts.get_mut(&buf_key)?;
        if pending.snapshot_id != info.snapshot_id || pending.next_index != info.index {
            self.pending_inbox_parts.remove(&buf_key);
            return None;
        }
        if pending.total_bytes.saturating_add(chunk_bytes) > MAX_PENDING_INBOX_BYTES {
            self.pending_inbox_parts.remove(&buf_key);
            return None;
        }
        pending.total_bytes = pending.total_bytes.saturating_add(chunk_bytes);
        pending.items_json.extend(items_json);
        pending.next_index = pending.next_index.saturating_add(1);

        if info.last {
            let finished = self.pending_inbox_parts.remove(&buf_key)?;
            Some(format_complete(
                &finished.items_json,
                unreadable_json.as_deref(),
            ))
        } else {
            None
        }
    }

    /// Queue a coalesced visible thread delta (post-OPT-7 coalescer) into the pull-drain queue.
    pub fn push_visible_delta(
        &mut self,
        environment_id: String,
        thread_id: String,
        item_id: String,
        offset_utf16: u64,
        text: String,
        is_final: bool,
    ) {
        self.push_visible_delta_tagged(
            environment_id,
            thread_id,
            item_id,
            offset_utf16,
            text,
            is_final,
            None,
            false,
            None,
        );
    }

    /// Queue a coalesced visible thread delta carrying full `stream_kind`, `replace`, and
    /// `machine_node_id` metadata (`P0-08`).
    #[allow(clippy::too_many_arguments)] // discipline-allow: suppression-reason Preserves flat WASM-pure FFI delta fields without extra wrapper allocation.
    pub fn push_visible_delta_tagged(
        &mut self,
        environment_id: String,
        thread_id: String,
        item_id: String,
        offset_utf16: u64,
        text: String,
        is_final: bool,
        stream_kind: Option<String>,
        replace: bool,
        machine_node_id: Option<String>,
    ) {
        let revision = self.queue.next_revision();
        self.visible_deltas_queued_total = self.visible_deltas_queued_total.saturating_add(1);
        self.queue.push(PipelineChange::VisibleThreadDelta {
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
        });
    }

    /// Queue an `InboxSummaryUpdated` change ONLY when the 4-tuple actually changed (`R-P0-1`).
    pub fn push_inbox_summary(
        &mut self,
        needs_you_count: u32,
        running_count: u32,
        unread_done_count: u32,
        total_unread_count: u32,
    ) {
        let next = (
            needs_you_count,
            running_count,
            unread_done_count,
            total_unread_count,
        );
        if self.last_emitted_inbox_summary == Some(next) {
            return;
        }
        self.last_emitted_inbox_summary = Some(next);
        let revision = self.queue.next_revision();
        self.queue.push(PipelineChange::InboxSummaryUpdated {
            needs_you_count,
            running_count,
            unread_done_count,
            total_unread_count,
            revision,
        });
    }

    pub fn push_workspace_invalidated(&mut self, environment_id: String) {
        let revision = self.queue.next_revision();
        self.queue.push(PipelineChange::WorkspaceInvalidated {
            environment_id,
            revision,
        });
    }

    pub fn push_socket_state(
        &mut self,
        environment_id: String,
        socket_id: String,
        connected: bool,
        attachment_epoch: u64,
        close_code: Option<u16>,
    ) {
        let revision = self.queue.next_revision();
        self.queue.push(PipelineChange::SocketStateChanged {
            environment_id,
            socket_id,
            connected,
            attachment_epoch,
            close_code,
            revision,
        });
    }

    #[allow(clippy::too_many_arguments)] // discipline-allow: suppression-reason Preserves flat WASM-pure FFI RPC response fields without extra wrapper allocation.
    pub fn push_rpc_response(
        &mut self,
        environment_id: String,
        request_id: String,
        method: String,
        ok: bool,
        result_json: Option<String>,
        error_code: Option<String>,
        error_message: Option<String>,
    ) {
        let revision = self.queue.next_revision();
        self.queue.push(PipelineChange::RpcResponseReceived {
            environment_id,
            request_id,
            method,
            ok,
            result_json,
            error_code,
            error_message,
            revision,
        });
    }

    pub fn push_rpc_progress(
        &mut self,
        environment_id: String,
        request_id: String,
        method: String,
        frame_type: String,
    ) {
        let revision = self.queue.next_revision();
        self.queue.push(PipelineChange::RpcProgressReceived {
            environment_id,
            request_id,
            method,
            frame_type,
            revision,
        });
    }

    pub fn push_resync_requested(&mut self, sub_id: String, thread_id: String, item_id: String) {
        let revision = self.queue.next_revision();
        self.queue.push(PipelineChange::ResyncRequested {
            sub_id,
            thread_id,
            item_id,
            revision,
        });
    }

    pub fn drain_changes(&mut self, byte_budget: u64) -> PipelineChangeBatch {
        self.queue.drain(byte_budget)
    }

    pub fn shrink_to_fit(&mut self) {
        self.queue.shrink_to_fit();
    }
}

fn append_preview(preview: &mut String, chunk: &str) {
    if preview.len() >= MAX_PREVIEW_BYTES {
        return;
    }
    let remaining = MAX_PREVIEW_BYTES.saturating_sub(preview.len());
    preview.push_str(&truncate_utf8(chunk, remaining));
}

fn truncate_utf8(input: &str, max_bytes: usize) -> String {
    if input.len() <= max_bytes {
        return input.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    input[..end].to_owned()
}
