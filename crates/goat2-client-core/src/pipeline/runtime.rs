//! Pure deterministic [`NativeClientRuntime`] zero-ping-pong router (`M1-INT`).
//!
//! Decodes inbound host frames, tracks all thread states in Rust, enforces active-vs-offscreen
//! visibility gating (suppressing offscreen text floods before they cross FFI), and feeds the
//! unified `64 KiB` byte-budgeted pull-drain queue.

use std::collections::{BTreeMap, BTreeSet};

use crate::contracts::ClientSurface;
use crate::cursor::utf16_len;

use super::queue::PipelineChangeQueue;
use super::types::{
    InboxPartInfo, ParsedPipelineFrame, ParsedShellCard, PersistDeltaDirective, PipelineChange,
    PipelineChangeBatch, PipelineDecision, PipelineTelemetry, PipelineThreadMeta,
    SHELL_SNAPSHOT_NAMESPACE, ShellPersistAction, StreamLifecycleAction, ThreadLifecycleEvent,
    VisibleDeltaEmit,
};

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

    /// Process one parsed host frame inside Rust.
    ///
    /// - Updates per-thread state for ALL threads (visible and offscreen).
    /// - Emits a [`VisibleDeltaEmit`] ONLY for the active visible thread; offscreen text deltas
    ///   are suppressed from FFI and counted in `offscreen_suppressed_events_total`.
    /// - Decodes shell snapshot/card frames into [`ShellPersistAction`] directives for atomic
    ///   per-environment persistence into `shell-store.sqlite`.
    pub fn process_parsed_frame(
        &mut self,
        environment_id: &str,
        parsed: ParsedPipelineFrame,
        now_ms: u64,
    ) -> PipelineDecision {
        self.rust_internal_events_total = self.rust_internal_events_total.saturating_add(1);
        let now_i64 = i64::try_from(now_ms).unwrap_or(i64::MAX);

        match parsed {
            ParsedPipelineFrame::TextAppend {
                thread_id,
                item_id,
                offset,
                text,
                stream_kind,
                is_final,
                replace,
                title,
                needs_you,
                machine_node_id,
            } => {
                // Strictly scope relayed remote frames to their owning machine node ID so a remote
                // thread with a colliding threadId can never steal a local visible thread.
                let effective_env = machine_node_id.as_deref().unwrap_or(environment_id);
                let is_visible = self.is_thread_visible(effective_env, &thread_id);
                let key = (effective_env.to_owned(), thread_id.clone());

                // R-P1-14: Fence late TextAppend against completed_items / RunFinished BEFORE
                // setting `is_running = true` so a stale token can never resurrect stuck Working.
                if let Some(existing) = self.threads.get(&key)
                    && (existing.run_finished_fence || existing.completed_items.contains(&item_id))
                {
                    let suppressed = !is_visible;
                    if suppressed {
                        self.offscreen_suppressed_events_total =
                            self.offscreen_suppressed_events_total.saturating_add(1);
                    }
                    return PipelineDecision {
                        is_visible_thread: is_visible,
                        suppressed_offscreen: suppressed,
                        ..PipelineDecision::empty()
                    };
                }

                self.ensure_thread_capacity(&key);
                let explicit_title = title.as_ref().is_some_and(|t| !t.is_empty());
                let entry = self.threads.entry(key).or_insert_with(|| {
                    ThreadPipelineState::new(PipelineThreadMeta {
                        environment_id: effective_env.to_owned(),
                        thread_id: thread_id.clone(),
                        title: title.clone().unwrap_or_else(|| thread_id.clone()),
                        title_explicit: explicit_title,
                        preview: String::new(),
                        is_running: true,
                        needs_you: false,
                        last_activity_ms: now_ms,
                        total_utf16_len: 0,
                        is_final: false,
                    })
                });
                if let Some(ref node_id) = machine_node_id {
                    entry.machine_node_id = Some(node_id.clone());
                }

                entry.seq = entry.seq.saturating_add(1);
                let seq = entry.seq;
                if let Some(t) = title
                    && !t.is_empty()
                {
                    entry.meta.title = t;
                    entry.meta.title_explicit = true;
                }
                if let Some(flag) = needs_you {
                    entry.meta.needs_you = flag;
                }
                entry.meta.is_running = !is_final;
                entry.meta.is_final = is_final;
                entry.meta.last_activity_ms = now_ms;
                let added_u16 = utf16_len(&text);
                entry.meta.total_utf16_len = offset
                    .saturating_add(added_u16)
                    .max(entry.meta.total_utf16_len);
                append_preview(&mut entry.meta.preview, &text);

                // R-P0-1: Throttle offscreen Workspace/Inbox metadata syncs to state changes,
                // final chunks, or >= 500ms intervals per (environment_id, thread_id).
                let current_flags = (entry.meta.is_running, entry.meta.needs_you);
                let sync_thread_metadata = if is_visible {
                    true
                } else {
                    let flags_changed = entry.last_synced_flags != Some(current_flags);
                    let elapsed_due = entry.last_meta_sync_ms.is_none_or(|prev| {
                        now_ms.saturating_sub(prev) >= OFFSCREEN_META_SYNC_INTERVAL_MS
                    });
                    flags_changed || is_final || elapsed_due
                };
                if sync_thread_metadata {
                    entry.last_meta_sync_ms = Some(now_ms);
                    entry.last_synced_flags = Some(current_flags);
                }

                let meta = entry.meta.clone();

                let persist = PersistDeltaDirective {
                    scope_key: format!("{effective_env}:{thread_id}"),
                    thread_id: thread_id.clone(),
                    item_id: item_id.clone(),
                    seq,
                    payload_json: serde_json::json!({
                        "itemId": item_id,
                        "offset": offset,
                        "text": text,
                        "isFinal": is_final,
                        "replace": replace,
                    })
                    .to_string(),
                };

                if is_visible {
                    PipelineDecision {
                        is_visible_thread: true,
                        suppressed_offscreen: false,
                        thread_meta: Some(meta),
                        sync_thread_metadata,
                        has_actionable_proposed_plan: None,
                        visible_delta: Some(VisibleDeltaEmit {
                            environment_id: effective_env.to_owned(),
                            thread_id,
                            item_id,
                            offset_utf16: offset,
                            text,
                            stream_kind,
                            is_final,
                            replace,
                            machine_node_id,
                        }),
                        outbox_ack_client_request_id: None,
                        persist_delta_text: Some(persist),
                        stream_actions: Vec::new(),
                        shell_persist_actions: Vec::new(),
                    }
                } else {
                    self.offscreen_suppressed_events_total =
                        self.offscreen_suppressed_events_total.saturating_add(1);
                    PipelineDecision {
                        is_visible_thread: false,
                        suppressed_offscreen: true,
                        thread_meta: Some(meta),
                        sync_thread_metadata,
                        has_actionable_proposed_plan: None,
                        visible_delta: None,
                        outbox_ack_client_request_id: None,
                        persist_delta_text: Some(persist),
                        stream_actions: Vec::new(),
                        shell_persist_actions: Vec::new(),
                    }
                }
            }
            ParsedPipelineFrame::ThreadStatus {
                thread_id,
                title,
                preview,
                is_running,
                needs_you,
            } => {
                let is_visible = self.is_thread_visible(environment_id, &thread_id);
                let key = (environment_id.to_owned(), thread_id.clone());
                self.ensure_thread_capacity(&key);
                let explicit_title = title.as_ref().is_some_and(|t| !t.is_empty());
                let initial_running = is_running.unwrap_or(false);
                let initial_needs_you = needs_you.unwrap_or(false);
                let entry = self.threads.entry(key).or_insert_with(|| {
                    ThreadPipelineState::new(PipelineThreadMeta {
                        environment_id: environment_id.to_owned(),
                        thread_id: thread_id.clone(),
                        title: title.clone().unwrap_or_else(|| thread_id.clone()),
                        title_explicit: explicit_title,
                        preview: String::new(),
                        is_running: initial_running,
                        needs_you: initial_needs_you,
                        last_activity_ms: now_ms,
                        total_utf16_len: 0,
                        is_final: !initial_running,
                    })
                });
                if let Some(t) = title
                    && !t.is_empty()
                {
                    entry.meta.title = t;
                    entry.meta.title_explicit = true;
                }
                if let Some(p) = preview {
                    entry.meta.preview = truncate_utf8(&p, MAX_PREVIEW_BYTES);
                }
                if let Some(flag) = needs_you {
                    entry.meta.needs_you = flag;
                }
                let mut stream_actions = Vec::new();
                if let Some(running) = is_running {
                    entry.meta.is_running = running;
                    entry.meta.is_final = !running;
                    if running {
                        entry.run_finished_fence = false;
                    } else {
                        entry.active_run_id = None;
                        stream_actions.push(StreamLifecycleAction::FinishRun {
                            environment_id: environment_id.to_owned(),
                            thread_id,
                        });
                    }
                }
                entry.meta.last_activity_ms = now_ms;
                entry.last_meta_sync_ms = Some(now_ms);
                entry.last_synced_flags = Some((entry.meta.is_running, entry.meta.needs_you));
                let meta = entry.meta.clone();

                let suppressed = !is_visible;
                if suppressed {
                    self.offscreen_suppressed_events_total =
                        self.offscreen_suppressed_events_total.saturating_add(1);
                }
                PipelineDecision {
                    is_visible_thread: is_visible,
                    suppressed_offscreen: suppressed,
                    thread_meta: Some(meta),
                    sync_thread_metadata: true,
                    has_actionable_proposed_plan: None,
                    visible_delta: None,
                    outbox_ack_client_request_id: None,
                    persist_delta_text: None,
                    stream_actions,
                    shell_persist_actions: Vec::new(),
                }
            }
            ParsedPipelineFrame::ThreadLifecycle {
                thread_id,
                machine_node_id,
                events,
            } => {
                let target_env = machine_node_id.as_deref().unwrap_or(environment_id);
                let is_visible = self.is_thread_visible(target_env, &thread_id);
                let key = (target_env.to_owned(), thread_id.clone());
                self.ensure_thread_capacity(&key);
                let entry = self.threads.entry(key).or_insert_with(|| {
                    ThreadPipelineState::new(PipelineThreadMeta {
                        environment_id: target_env.to_owned(),
                        thread_id: thread_id.clone(),
                        title: thread_id.clone(),
                        title_explicit: false,
                        preview: String::new(),
                        is_running: false,
                        needs_you: false,
                        last_activity_ms: now_ms,
                        total_utf16_len: 0,
                        is_final: true,
                    })
                });
                if let Some(ref node_id) = machine_node_id {
                    entry.machine_node_id = Some(node_id.clone());
                }

                let mut meta_changed = false;
                let mut proposed_plan_update: Option<bool> = None;
                let mut stream_actions = Vec::new();

                for ev in events {
                    match ev {
                        ThreadLifecycleEvent::RunStarted { run_id, seq } => {
                            if let (Some(incoming_seq), Some(highest_seq)) =
                                (seq, entry.highest_lifecycle_seq)
                                && incoming_seq <= highest_seq
                            {
                                continue;
                            }
                            if let Some(incoming_seq) = seq {
                                entry.highest_lifecycle_seq = Some(incoming_seq);
                            }
                            entry.active_run_id = run_id;
                            entry.completed_items.clear();
                            entry.run_finished_fence = false;
                            if entry.has_actionable_proposed_plan {
                                entry.has_actionable_proposed_plan = false;
                                proposed_plan_update = Some(false);
                            }
                            entry.meta.is_running = true;
                            entry.meta.is_final = false;
                            entry.meta.last_activity_ms = now_ms;
                            meta_changed = true;
                            stream_actions.push(StreamLifecycleAction::ResetStream {
                                environment_id: target_env.to_owned(),
                                thread_id: thread_id.clone(),
                            });
                        }
                        ThreadLifecycleEvent::ItemCompleted {
                            run_id,
                            item_id,
                            item_type,
                            seq,
                        } => {
                            if let (Some(incoming_seq), Some(highest_seq)) =
                                (seq, entry.highest_lifecycle_seq)
                                && incoming_seq <= highest_seq
                            {
                                continue;
                            }
                            let matches_current = entry
                                .active_run_id
                                .as_deref()
                                .is_none_or(|cur| run_id.as_deref().is_none_or(|r| r == cur));
                            if !matches_current {
                                continue;
                            }
                            if let Some(incoming_seq) = seq {
                                entry.highest_lifecycle_seq = Some(incoming_seq);
                            }
                            entry.record_completed_item(item_id.clone());
                            entry.meta.last_activity_ms = now_ms;
                            if item_type.as_deref() == Some("proposed_plan") {
                                entry.has_actionable_proposed_plan = true;
                                entry.meta.needs_you = true;
                                proposed_plan_update = Some(true);
                                meta_changed = true;
                            }
                            let is_assistant_message =
                                item_type.as_deref() == Some("assistant_message");
                            stream_actions.push(StreamLifecycleAction::FinishItem {
                                environment_id: target_env.to_owned(),
                                thread_id: thread_id.clone(),
                                item_id,
                                is_assistant_message,
                            });
                        }
                        ThreadLifecycleEvent::RunFinished { run_id, seq, .. } => {
                            if let (Some(incoming_seq), Some(highest_seq)) =
                                (seq, entry.highest_lifecycle_seq)
                                && incoming_seq <= highest_seq
                            {
                                continue;
                            }
                            let matches_current = entry
                                .active_run_id
                                .as_deref()
                                .is_none_or(|cur| run_id.as_deref().is_none_or(|r| r == cur));
                            if !matches_current {
                                continue;
                            }
                            if let Some(incoming_seq) = seq {
                                entry.highest_lifecycle_seq = Some(incoming_seq);
                            }
                            entry.active_run_id = None;
                            entry.run_finished_fence = true;
                            entry.meta.is_running = false;
                            entry.meta.is_final = true;
                            entry.meta.last_activity_ms = now_ms;
                            meta_changed = true;
                            stream_actions.push(StreamLifecycleAction::FinishRun {
                                environment_id: target_env.to_owned(),
                                thread_id: thread_id.clone(),
                            });
                        }
                        ThreadLifecycleEvent::RequestOpened {
                            request_id, seq, ..
                        } => {
                            if let (Some(incoming_seq), Some(highest_seq)) =
                                (seq, entry.highest_lifecycle_seq)
                                && incoming_seq <= highest_seq
                            {
                                continue;
                            }
                            if let Some(incoming_seq) = seq {
                                entry.highest_lifecycle_seq = Some(incoming_seq);
                            }
                            entry.record_open_request(request_id);
                            entry.meta.needs_you = true;
                            entry.meta.last_activity_ms = now_ms;
                            meta_changed = true;
                        }
                        ThreadLifecycleEvent::RequestResolved {
                            request_id, seq, ..
                        } => {
                            if let (Some(incoming_seq), Some(highest_seq)) =
                                (seq, entry.highest_lifecycle_seq)
                                && incoming_seq <= highest_seq
                            {
                                continue;
                            }
                            if let Some(incoming_seq) = seq {
                                entry.highest_lifecycle_seq = Some(incoming_seq);
                            }
                            entry.open_request_ids.remove(&request_id);
                            if entry.open_request_ids.is_empty()
                                && !entry.has_actionable_proposed_plan
                            {
                                entry.meta.needs_you = false;
                            }
                            entry.meta.last_activity_ms = now_ms;
                            meta_changed = true;
                        }
                        ThreadLifecycleEvent::ProposedPlan { seq, .. } => {
                            if let (Some(incoming_seq), Some(highest_seq)) =
                                (seq, entry.highest_lifecycle_seq)
                                && incoming_seq <= highest_seq
                            {
                                continue;
                            }
                            if let Some(incoming_seq) = seq {
                                entry.highest_lifecycle_seq = Some(incoming_seq);
                            }
                            entry.has_actionable_proposed_plan = true;
                            entry.meta.needs_you = true;
                            entry.meta.last_activity_ms = now_ms;
                            proposed_plan_update = Some(true);
                            meta_changed = true;
                        }
                    }
                }

                if meta_changed {
                    entry.last_meta_sync_ms = Some(now_ms);
                    entry.last_synced_flags = Some((entry.meta.is_running, entry.meta.needs_you));
                }
                let thread_meta = meta_changed.then(|| entry.meta.clone());
                let suppressed = !is_visible;
                if suppressed {
                    self.offscreen_suppressed_events_total =
                        self.offscreen_suppressed_events_total.saturating_add(1);
                }
                PipelineDecision {
                    is_visible_thread: is_visible,
                    suppressed_offscreen: suppressed,
                    thread_meta,
                    sync_thread_metadata: meta_changed,
                    has_actionable_proposed_plan: proposed_plan_update,
                    visible_delta: None,
                    outbox_ack_client_request_id: None,
                    persist_delta_text: None,
                    stream_actions,
                    shell_persist_actions: Vec::new(),
                }
            }
            ParsedPipelineFrame::ThreadReset {
                thread_id,
                machine_node_id,
                ..
            } => {
                let target_env = machine_node_id.as_deref().unwrap_or(environment_id);
                let is_visible = self.is_thread_visible(target_env, &thread_id);
                let key = (target_env.to_owned(), thread_id.clone());
                let thread_meta = if let Some(entry) = self.threads.get_mut(&key) {
                    entry.active_run_id = None;
                    entry.highest_lifecycle_seq = None;
                    entry.completed_items.clear();
                    entry.run_finished_fence = false;
                    entry.open_request_ids.clear();
                    entry.has_actionable_proposed_plan = false;
                    entry.meta.is_running = false;
                    entry.meta.is_final = true;
                    entry.meta.last_activity_ms = now_ms;
                    entry.last_meta_sync_ms = Some(now_ms);
                    entry.last_synced_flags = Some((entry.meta.is_running, entry.meta.needs_you));
                    Some(entry.meta.clone())
                } else {
                    None
                };
                let suppressed = !is_visible;
                if suppressed {
                    self.offscreen_suppressed_events_total =
                        self.offscreen_suppressed_events_total.saturating_add(1);
                }
                PipelineDecision {
                    is_visible_thread: is_visible,
                    suppressed_offscreen: suppressed,
                    sync_thread_metadata: thread_meta.is_some(),
                    thread_meta,
                    has_actionable_proposed_plan: Some(false),
                    visible_delta: None,
                    outbox_ack_client_request_id: None,
                    persist_delta_text: None,
                    stream_actions: vec![StreamLifecycleAction::ResetStream {
                        environment_id: target_env.to_owned(),
                        thread_id,
                    }],
                    shell_persist_actions: Vec::new(),
                }
            }
            ParsedPipelineFrame::ThreadCaughtUp {
                thread_id,
                machine_id,
                active_run_id,
                has_open_requests,
                open_request_ids,
                has_fold,
                card,
            } => {
                let target_env = machine_id.unwrap_or_else(|| environment_id.to_owned());
                let is_visible = self.is_thread_visible(&target_env, &thread_id);
                let mut stream_actions = Vec::new();
                let mut shell_persist_actions = Vec::new();
                let mut thread_meta = None;

                if has_fold || card.is_some() {
                    let key = (target_env.clone(), thread_id.clone());
                    self.ensure_thread_capacity(&key);
                    let now_running = active_run_id.is_some()
                        || (!has_fold && card.as_ref().is_some_and(|c| c.is_running));
                    let entry = self.threads.entry(key).or_insert_with(|| {
                        ThreadPipelineState::new(PipelineThreadMeta {
                            environment_id: target_env.clone(),
                            thread_id: thread_id.clone(),
                            title: card
                                .as_ref()
                                .map(|c| c.title.clone())
                                .filter(|t| !t.is_empty())
                                .unwrap_or_else(|| thread_id.clone()),
                            title_explicit: card.as_ref().is_some_and(|c| !c.title.is_empty()),
                            preview: card
                                .as_ref()
                                .map(|c| truncate_utf8(&c.subtitle, MAX_PREVIEW_BYTES))
                                .unwrap_or_default(),
                            is_running: now_running,
                            needs_you: false,
                            last_activity_ms: now_ms,
                            total_utf16_len: 0,
                            is_final: !now_running,
                        })
                    });

                    if let Some(ref c) = card {
                        if !c.title.is_empty() {
                            entry.meta.title = c.title.clone();
                            entry.meta.title_explicit = true;
                        }
                        if !c.subtitle.is_empty() {
                            entry.meta.preview = truncate_utf8(&c.subtitle, MAX_PREVIEW_BYTES);
                        }
                    }

                    entry.active_run_id = active_run_id;
                    entry.meta.is_running = now_running;
                    entry.meta.is_final = !now_running;
                    // Only latch `run_finished_fence` when authoritative `fold` proves no active run.
                    if has_fold {
                        entry.run_finished_fence = !now_running;
                    } else if now_running {
                        entry.run_finished_fence = false;
                    }
                    if !now_running {
                        stream_actions.push(StreamLifecycleAction::FinishRun {
                            environment_id: target_env.clone(),
                            thread_id: thread_id.clone(),
                        });
                    }

                    if let Some(has_open) = has_open_requests {
                        entry.open_request_ids.clear();
                        if has_open {
                            for req_id in open_request_ids {
                                entry.record_open_request(req_id);
                            }
                        }
                        entry.meta.needs_you = has_open || entry.has_actionable_proposed_plan;
                    } else if let Some(ref c) = card {
                        entry.meta.needs_you = c.needs_you || entry.has_actionable_proposed_plan;
                    }

                    entry.meta.last_activity_ms = now_ms;
                    entry.last_meta_sync_ms = Some(now_ms);
                    entry.last_synced_flags = Some((entry.meta.is_running, entry.meta.needs_you));
                    thread_meta = Some(entry.meta.clone());

                    if let Some(mut c) = card {
                        if c.environment_id.is_none() {
                            c.environment_id = Some(target_env);
                        }
                        shell_persist_actions
                            .push(ShellPersistAction::UpsertCards { cards: vec![c] });
                    }
                }

                let suppressed = !is_visible;
                if suppressed {
                    self.offscreen_suppressed_events_total =
                        self.offscreen_suppressed_events_total.saturating_add(1);
                }
                PipelineDecision {
                    is_visible_thread: is_visible,
                    suppressed_offscreen: suppressed,
                    sync_thread_metadata: thread_meta.is_some(),
                    thread_meta,
                    has_actionable_proposed_plan: None,
                    visible_delta: None,
                    outbox_ack_client_request_id: None,
                    persist_delta_text: None,
                    stream_actions,
                    shell_persist_actions,
                }
            }
            ParsedPipelineFrame::OutboxAck { client_request_id } => {
                let revision = self.queue.next_revision();
                self.queue.push(PipelineChange::OutboxDelivered {
                    client_request_id: client_request_id.clone(),
                    revision,
                });
                PipelineDecision {
                    outbox_ack_client_request_id: Some(client_request_id),
                    ..PipelineDecision::empty()
                }
            }
            ParsedPipelineFrame::CardsSnapshot { machine_id, cards } => {
                let default_env = machine_id.unwrap_or_else(|| environment_id.to_owned());
                let mut grouped: BTreeMap<String, Vec<ParsedShellCard>> = BTreeMap::new();
                for mut card in cards {
                    let eff_env = card
                        .environment_id
                        .clone()
                        .unwrap_or_else(|| default_env.clone());
                    card.environment_id = Some(eff_env.clone());
                    self.apply_card_to_thread_state(&eff_env, &card, now_ms);
                    grouped.entry(eff_env).or_default().push(card);
                }
                if grouped.is_empty() {
                    grouped.insert(default_env.clone(), Vec::new());
                }

                let mut shell_persist_actions = Vec::with_capacity(grouped.len());
                for (env, env_cards) in grouped {
                    self.push_workspace_invalidated(env.clone());
                    shell_persist_actions.push(ShellPersistAction::SyncEnvironmentCards {
                        environment_id: env,
                        kind_filter: Some("thread".to_owned()),
                        cards: env_cards,
                    });
                }

                PipelineDecision {
                    shell_persist_actions,
                    ..PipelineDecision::empty()
                }
            }
            ParsedPipelineFrame::CardsChanged { cards } => {
                let mut normalized = Vec::with_capacity(cards.len());
                let mut touched_envs = BTreeSet::new();
                for mut card in cards {
                    let eff_env = card
                        .environment_id
                        .clone()
                        .unwrap_or_else(|| environment_id.to_owned());
                    card.environment_id = Some(eff_env.clone());
                    self.apply_card_to_thread_state(&eff_env, &card, now_ms);
                    touched_envs.insert(eff_env);
                    normalized.push(card);
                }
                for env in touched_envs {
                    self.push_workspace_invalidated(env);
                }
                let mut shell_persist_actions = Vec::new();
                if !normalized.is_empty() {
                    shell_persist_actions
                        .push(ShellPersistAction::UpsertCards { cards: normalized });
                }
                PipelineDecision {
                    shell_persist_actions,
                    ..PipelineDecision::empty()
                }
            }
            ParsedPipelineFrame::CardRemoved {
                machine_id,
                thread_id,
            } => {
                let target_env = machine_id.unwrap_or_else(|| environment_id.to_owned());
                self.threads
                    .remove(&(target_env.clone(), thread_id.clone()));
                self.push_workspace_invalidated(target_env.clone());
                PipelineDecision {
                    shell_persist_actions: vec![ShellPersistAction::DeleteCard {
                        environment_id: target_env,
                        thread_id,
                    }],
                    ..PipelineDecision::empty()
                }
            }
            ParsedPipelineFrame::CardsReset {
                machine_id, cards, ..
            } => {
                let target_env = machine_id.unwrap_or_else(|| environment_id.to_owned());
                // Drop tracked threads ONLY for target_env, never touching other offline envs.
                self.threads.retain(|(env, _), _| env != &target_env);
                let mut normalized = Vec::with_capacity(cards.len());
                for mut card in cards {
                    card.environment_id = Some(target_env.clone());
                    self.apply_card_to_thread_state(&target_env, &card, now_ms);
                    normalized.push(card);
                }
                self.push_workspace_invalidated(target_env.clone());
                PipelineDecision {
                    shell_persist_actions: vec![ShellPersistAction::SyncEnvironmentCards {
                        environment_id: target_env,
                        kind_filter: Some("thread".to_owned()),
                        cards: normalized,
                    }],
                    ..PipelineDecision::empty()
                }
            }
            ParsedPipelineFrame::InboxSnapshot {
                sub_id,
                part,
                items_json,
                unreadable_json,
                raw_json,
            } => {
                let mut shell_persist_actions = Vec::new();
                if let Some(complete_json) = self.assemble_inbox_payload(
                    environment_id,
                    sub_id,
                    part,
                    items_json,
                    unreadable_json,
                    raw_json,
                ) {
                    shell_persist_actions.push(ShellPersistAction::PutKv {
                        namespace: SHELL_SNAPSHOT_NAMESPACE.to_owned(),
                        key: format!("inbox:{environment_id}"),
                        value: complete_json,
                        updated_at_ms: now_i64,
                    });
                }
                PipelineDecision {
                    shell_persist_actions,
                    ..PipelineDecision::empty()
                }
            }
            ParsedPipelineFrame::ProjectsSnapshot { raw_json } => {
                self.push_workspace_invalidated(environment_id.to_owned());
                PipelineDecision {
                    shell_persist_actions: vec![ShellPersistAction::PutKv {
                        namespace: SHELL_SNAPSHOT_NAMESPACE.to_owned(),
                        key: format!("projects:{environment_id}"),
                        value: raw_json,
                        updated_at_ms: now_i64,
                    }],
                    ..PipelineDecision::empty()
                }
            }
            ParsedPipelineFrame::FleetSnapshot {
                is_summary,
                raw_json,
            } => {
                let key = if is_summary {
                    format!("fleet_summary:{environment_id}")
                } else {
                    format!("fleet:{environment_id}")
                };
                PipelineDecision {
                    shell_persist_actions: vec![ShellPersistAction::PutKv {
                        namespace: SHELL_SNAPSHOT_NAMESPACE.to_owned(),
                        key,
                        value: raw_json,
                        updated_at_ms: now_i64,
                    }],
                    ..PipelineDecision::empty()
                }
            }
            ParsedPipelineFrame::HostStatusSnapshot { raw_json } => PipelineDecision {
                shell_persist_actions: vec![ShellPersistAction::PutKv {
                    namespace: SHELL_SNAPSHOT_NAMESPACE.to_owned(),
                    key: format!("host_status:{environment_id}"),
                    value: raw_json,
                    updated_at_ms: now_i64,
                }],
                ..PipelineDecision::empty()
            },
            ParsedPipelineFrame::BotRosterSnapshot {
                machine_id,
                bots,
                raw_json,
            } => {
                let target_env = machine_id.unwrap_or_else(|| environment_id.to_owned());
                let normalized: Vec<ParsedShellCard> = bots
                    .into_iter()
                    .filter(|b| !b.is_archived)
                    .map(|mut b| {
                        b.environment_id = Some(target_env.clone());
                        b
                    })
                    .collect();
                self.push_workspace_invalidated(target_env.clone());
                PipelineDecision {
                    shell_persist_actions: vec![
                        ShellPersistAction::SyncEnvironmentCards {
                            environment_id: target_env.clone(),
                            kind_filter: Some("bot".to_owned()),
                            cards: normalized,
                        },
                        ShellPersistAction::PutKv {
                            namespace: SHELL_SNAPSHOT_NAMESPACE.to_owned(),
                            key: format!("bot_roster:{target_env}"),
                            value: raw_json,
                            updated_at_ms: now_i64,
                        },
                    ],
                    ..PipelineDecision::empty()
                }
            }
            ParsedPipelineFrame::BotChanged {
                machine_id,
                mut bot,
                archived,
            } => {
                let target_env = bot
                    .environment_id
                    .clone()
                    .or(machine_id)
                    .unwrap_or_else(|| environment_id.to_owned());
                bot.environment_id = Some(target_env.clone());
                self.push_workspace_invalidated(target_env.clone());
                let action = if archived {
                    ShellPersistAction::DeleteCard {
                        environment_id: target_env,
                        thread_id: bot.thread_id,
                    }
                } else {
                    ShellPersistAction::UpsertCards { cards: vec![bot] }
                };
                PipelineDecision {
                    shell_persist_actions: vec![action],
                    ..PipelineDecision::empty()
                }
            }
            ParsedPipelineFrame::BotRemoved { machine_id, bot_id } => {
                let target_env = machine_id.unwrap_or_else(|| environment_id.to_owned());
                let thread_id = if bot_id.starts_with("bot:") {
                    bot_id
                } else {
                    format!("bot:{bot_id}")
                };
                self.push_workspace_invalidated(target_env.clone());
                PipelineDecision {
                    shell_persist_actions: vec![ShellPersistAction::DeleteCard {
                        environment_id: target_env,
                        thread_id,
                    }],
                    ..PipelineDecision::empty()
                }
            }
            ParsedPipelineFrame::UsageSnapshot { raw_json } => PipelineDecision {
                shell_persist_actions: vec![ShellPersistAction::PutKv {
                    namespace: SHELL_SNAPSHOT_NAMESPACE.to_owned(),
                    key: format!("usage:{environment_id}"),
                    value: raw_json,
                    updated_at_ms: now_i64,
                }],
                ..PipelineDecision::empty()
            },
            ParsedPipelineFrame::SettingsSnapshot {
                machine_id,
                raw_json,
            } => {
                let target_env = machine_id.unwrap_or_else(|| environment_id.to_owned());
                PipelineDecision {
                    shell_persist_actions: vec![ShellPersistAction::PutKv {
                        namespace: SHELL_SNAPSHOT_NAMESPACE.to_owned(),
                        key: format!("settings:{target_env}"),
                        value: raw_json,
                        updated_at_ms: now_i64,
                    }],
                    ..PipelineDecision::empty()
                }
            }
            ParsedPipelineFrame::Other { .. } => PipelineDecision::empty(),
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

#[cfg(test)]
mod audit3_and_shell_runtime_tests {
    use super::{MAX_RUNTIME_THREADS, NativeClientRuntime, OFFSCREEN_META_SYNC_INTERVAL_MS};
    use crate::contracts::ClientSurface;
    use crate::pipeline::parser::parse_pipeline_frame;
    use crate::pipeline::types::{
        SHELL_SNAPSHOT_NAMESPACE, ShellPersistAction, StreamLifecycleAction,
    };

    #[test]
    fn r_p0_1_dedupes_unchanged_inbox_summary_and_throttles_offscreen_text_append() {
        let mut rt = NativeClientRuntime::new();
        rt.push_inbox_summary(1, 2, 0, 3);
        assert_eq!(rt.pending_changes(), 1);
        let first = rt.drain_changes(0);
        assert_eq!(first.changes.len(), 1);

        // Identical 4-tuple after drain emits ZERO changes and does not bump revision.
        let rev_before = rt.revision();
        rt.push_inbox_summary(1, 2, 0, 3);
        assert_eq!(rt.pending_changes(), 0);
        assert_eq!(rt.revision(), rev_before);

        // Changing any field emits immediately.
        rt.push_inbox_summary(2, 2, 0, 4);
        assert_eq!(rt.pending_changes(), 1);

        // Offscreen TextAppend throttling: first chunk syncs (state change), rapid chunks within
        // 500ms skip metadata sync, chunk at >= 500ms syncs again, and is_final syncs immediately.
        rt.set_active_surface(ClientSurface::Workspace);
        let f1 = parse_pipeline_frame(
            r#"{"type":"text_append","threadId":"bg-1","itemId":"i1","offset":0,"text":"a"}"#,
        );
        let d1 = rt.process_parsed_frame("env-1", f1, 1_000);
        assert!(
            d1.sync_thread_metadata,
            "initial state transition must sync"
        );

        let f2 = parse_pipeline_frame(
            r#"{"type":"text_append","threadId":"bg-1","itemId":"i1","offset":1,"text":"b"}"#,
        );
        let d2 = rt.process_parsed_frame("env-1", f2, 1_100);
        assert!(
            !d2.sync_thread_metadata,
            "offscreen token within 500ms with unchanged flags must be throttled"
        );

        let f3 = parse_pipeline_frame(
            r#"{"type":"text_append","threadId":"bg-1","itemId":"i1","offset":2,"text":"c"}"#,
        );
        let d3 = rt.process_parsed_frame("env-1", f3, 1_000 + OFFSCREEN_META_SYNC_INTERVAL_MS);
        assert!(
            d3.sync_thread_metadata,
            "offscreen token at >= 500ms must sync"
        );

        let f4 = parse_pipeline_frame(
            r#"{"type":"text_append","threadId":"bg-1","itemId":"i1","offset":3,"text":"d","isFinal":true}"#,
        );
        let d4 = rt.process_parsed_frame("env-1", f4, 1_510);
        assert!(d4.sync_thread_metadata, "is_final token must always sync");
    }

    #[test]
    fn r_p1_14_fences_late_text_append_and_reconciles_caught_up_requests_and_proposed_plan() {
        let mut rt = NativeClientRuntime::new();
        rt.set_active_surface(ClientSurface::Thread {
            environment_id: "env-1".into(),
            thread_id: "thr-1".into(),
        });

        // 1. run.started -> text_append -> item.completed(i1) -> late text_append(i1) must be fenced!
        let _ = rt.process_parsed_frame(
            "env-1",
            parse_pipeline_frame(
                r#"{"type":"thread_event","threadId":"thr-1","line":{"seq":1,"type":"run.started","runId":"r1"}}"#,
            ),
            100,
        );
        let _ = rt.process_parsed_frame(
            "env-1",
            parse_pipeline_frame(
                r#"{"type":"thread_event","threadId":"thr-1","line":{"seq":2,"type":"item.completed","runId":"r1","item":{"id":"i1","type":"assistant_message"}}}"#,
            ),
            110,
        );
        let late_item = rt.process_parsed_frame(
            "env-1",
            parse_pipeline_frame(
                r#"{"type":"text_append","threadId":"thr-1","itemId":"i1","offset":0,"text":"late"}"#,
            ),
            120,
        );
        assert!(
            late_item.visible_delta.is_none(),
            "late text_append for completed item must be fenced"
        );

        // 2. run.finished -> late text_append(i2) must NEVER resurrect is_running = true!
        let _ = rt.process_parsed_frame(
            "env-1",
            parse_pipeline_frame(
                r#"{"type":"thread_event","threadId":"thr-1","line":{"seq":3,"type":"run.finished","runId":"r1","outcome":"completed"}}"#,
            ),
            130,
        );
        assert_eq!(
            rt.thread_meta("env-1", "thr-1").map(|m| m.is_running),
            Some(false)
        );

        let late_after_finish = rt.process_parsed_frame(
            "env-1",
            parse_pipeline_frame(
                r#"{"type":"text_append","threadId":"thr-1","itemId":"i2","offset":0,"text":"ghost"}"#,
            ),
            140,
        );
        assert!(late_after_finish.visible_delta.is_none());
        assert_eq!(
            rt.thread_meta("env-1", "thr-1").map(|m| m.is_running),
            Some(false),
            "late text_append after run.finished must never set is_running=true"
        );

        // 3. request.opened -> needs_you=true; request.resolved -> needs_you=false.
        let _ = rt.process_parsed_frame(
            "env-1",
            parse_pipeline_frame(
                r#"{"type":"thread_event","threadId":"thr-1","line":{"seq":4,"type":"request.opened","requestId":"req-1","kind":"approval"}}"#,
            ),
            150,
        );
        assert_eq!(
            rt.thread_meta("env-1", "thr-1").map(|m| m.needs_you),
            Some(true)
        );

        let _ = rt.process_parsed_frame(
            "env-1",
            parse_pipeline_frame(
                r#"{"type":"thread_event","threadId":"thr-1","line":{"seq":5,"type":"request.resolved","requestId":"req-1","outcome":"approved"}}"#,
            ),
            160,
        );
        assert_eq!(
            rt.thread_meta("env-1", "thr-1").map(|m| m.needs_you),
            Some(false)
        );

        // 4. proposed_plan sets actionable plan & needs_you=true.
        let d_plan = rt.process_parsed_frame(
            "env-1",
            parse_pipeline_frame(
                r#"{"type":"thread_event","threadId":"thr-1","line":{"seq":6,"type":"proposed_plan","itemId":"plan-1"}}"#,
            ),
            170,
        );
        assert_eq!(d_plan.has_actionable_proposed_plan, Some(true));
        assert_eq!(
            rt.thread_meta("env-1", "thr-1").map(|m| m.needs_you),
            Some(true)
        );

        // 5. thread_caught_up with activeRunId: null clears stuck Working and emits FinishRun!
        let _ = rt.process_parsed_frame(
            "env-1",
            parse_pipeline_frame(
                r#"{"type":"thread_event","threadId":"thr-1","line":{"seq":7,"type":"run.started","runId":"r2"}}"#,
            ),
            180,
        );
        assert_eq!(
            rt.thread_meta("env-1", "thr-1").map(|m| m.is_running),
            Some(true)
        );
        let d_caught = rt.process_parsed_frame(
            "env-1",
            parse_pipeline_frame(
                r#"{"type":"thread_caught_up","threadId":"thr-1","cursor":{"epoch":"e1","seq":9},"fold":{"activeRunId":null,"openRequests":[]}}"#,
            ),
            190,
        );
        assert_eq!(
            rt.thread_meta("env-1", "thr-1").map(|m| m.is_running),
            Some(false)
        );
        assert!(
            d_caught
                .stream_actions
                .contains(&StreamLifecycleAction::FinishRun {
                    environment_id: "env-1".into(),
                    thread_id: "thr-1".into(),
                })
        );
    }

    #[test]
    fn r_p2_2_runtime_threads_map_is_bounded_and_preserves_visible_and_running_threads() {
        let mut rt = NativeClientRuntime::new();
        rt.set_active_surface(ClientSurface::Thread {
            environment_id: "env-1".into(),
            thread_id: "thr-visible".into(),
        });

        // Seed visible thread (oldest timestamp, must NEVER be evicted).
        let _ = rt.process_parsed_frame(
            "env-1",
            parse_pipeline_frame(
                r#"{"type":"thread_status","threadId":"thr-visible","isRunning":false}"#,
            ),
            1,
        );
        // Seed running thread (old timestamp, must NEVER be evicted while idle candidates exist).
        let _ = rt.process_parsed_frame(
            "env-1",
            parse_pipeline_frame(
                r#"{"type":"thread_status","threadId":"thr-running","isRunning":true}"#,
            ),
            2,
        );

        // Insert MAX_RUNTIME_THREADS + 25 idle offscreen threads.
        for i in 0..(MAX_RUNTIME_THREADS + 25) {
            let frame =
                format!(r#"{{"type":"thread_status","threadId":"idle-{i}","isRunning":false}}"#);
            let _ = rt.process_parsed_frame("env-1", parse_pipeline_frame(&frame), 10 + i as u64);
        }

        assert_eq!(rt.telemetry().tracked_threads as usize, MAX_RUNTIME_THREADS);
        assert!(
            rt.thread_meta("env-1", "thr-visible").is_some(),
            "visible thread must never be evicted"
        );
        assert!(
            rt.thread_meta("env-1", "thr-running").is_some(),
            "running thread must never be evicted when idle threads exist"
        );
        assert!(
            rt.thread_meta("env-1", "idle-0").is_none(),
            "oldest idle offscreen thread must be evicted first"
        );
    }

    #[test]
    fn multipart_inbox_buffers_until_last_part_and_emits_single_kv_put() {
        let mut rt = NativeClientRuntime::new();
        let p0 = rt.process_parsed_frame(
            "env-1",
            parse_pipeline_frame(
                r#"{"type":"inbox","subId":"s1","items":[{"id":"d1"}],"part":{"snapshotId":"snap-1","index":0,"last":false}}"#,
            ),
            500,
        );
        assert!(
            p0.shell_persist_actions.is_empty(),
            "non-last inbox part must not overwrite persisted snapshot"
        );

        let p1 = rt.process_parsed_frame(
            "env-1",
            parse_pipeline_frame(
                r#"{"type":"inbox","subId":"s1","items":[{"id":"d2"}],"part":{"snapshotId":"snap-1","index":1,"last":true}}"#,
            ),
            501,
        );
        assert_eq!(p1.shell_persist_actions.len(), 1);
        match &p1.shell_persist_actions[0] {
            ShellPersistAction::PutKv {
                namespace,
                key,
                value,
                ..
            } => {
                assert_eq!(namespace, SHELL_SNAPSHOT_NAMESPACE);
                assert_eq!(key, "inbox:env-1");
                assert!(value.contains("\"d1\"") && value.contains("\"d2\""));
            }
            other => panic!("expected PutKv, got {other:?}"),
        }
    }

    #[test]
    fn card_changed_idle_never_fences_live_text_append_and_remote_machine_never_steals_local_thread()
     {
        let mut rt = NativeClientRuntime::new();
        rt.set_active_surface(ClientSurface::Thread {
            environment_id: "env-hub".into(),
            thread_id: "thr-1".into(),
        });

        // P1-2: A delayed/coalesced `card_changed` with `status: "needs_you"` and absent
        // `activeRunId` MUST NOT latch `run_finished_fence` and drop live `TextAppend` tokens!
        let _ = rt.process_parsed_frame(
            "env-hub",
            parse_pipeline_frame(
                r#"{"type":"card_changed","subId":"s1","card":{"id":"thr-1","title":"Local","status":"needs_you","updatedAt":"2026-12-20T00:00:00Z"}}"#,
            ),
            100,
        );
        let live_local = rt.process_parsed_frame(
            "env-hub",
            parse_pipeline_frame(
                r#"{"type":"text_append","threadId":"thr-1","itemId":"a1","offset":0,"text":"still streaming"}"#,
            ),
            110,
        );
        assert!(
            live_local.visible_delta.is_some(),
            "card_changed(needs_you/idle) must never drop subsequent live TextAppend"
        );

        // P1-7: A relayed remote frame on socket `env-hub` with `machine.nodeId = "node-remote"`
        // and colliding `threadId = "thr-1"` MUST NOT steal the local visible thread!
        let remote_frame = rt.process_parsed_frame(
            "env-hub",
            parse_pipeline_frame(
                r#"{"type":"text_append","machine":{"nodeId":"node-remote"},"threadId":"thr-1","itemId":"r1","offset":0,"text":"remote secret"}"#,
            ),
            120,
        );
        assert!(
            !remote_frame.is_visible_thread && remote_frame.visible_delta.is_none(),
            "relayed remote frame must never route into local visible thread on colliding threadId"
        );
        assert_eq!(
            rt.machine_node_id_for("env-hub", "thr-1"),
            None,
            "local thread machine_node_id must not be overwritten by remote frame"
        );
        assert_eq!(
            rt.machine_node_id_for("node-remote", "thr-1"),
            Some("node-remote")
        );
    }
}
