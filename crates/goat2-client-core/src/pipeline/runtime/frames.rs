//! Inbound [`ParsedPipelineFrame`] routing and state transitions for [`NativeClientRuntime`].

use std::collections::{BTreeMap, BTreeSet};

use crate::cursor::utf16_len;
use crate::text_util::truncate_utf8;

use super::super::types::{
    ParsedPipelineFrame, ParsedShellCard, PersistDeltaDirective, PipelineChange, PipelineDecision,
    PipelineThreadMeta, SHELL_SNAPSHOT_NAMESPACE, ShellPersistAction, StreamLifecycleAction,
    ThreadLifecycleEvent, VisibleDeltaEmit,
};
use super::{
    MAX_PREVIEW_BYTES, NativeClientRuntime, OFFSCREEN_META_SYNC_INTERVAL_MS, ThreadPipelineState,
    append_preview,
};

impl NativeClientRuntime {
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
                machine_id,
                has_left,
                cards,
                ..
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
                if self.keeps_saved_cards_on_reset
                    && self.paging_hosts.contains(environment_id)
                    && !has_left
                    && normalized.is_empty()
                {
                    return PipelineDecision::empty();
                }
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
}
