//! Turn bookkeeping: items, text, messages, steers, wakes and lifecycle frames.

use super::*;

/// Maximum frames buffered for a single unclaimed background wake before dropping older
/// intermediate frames (preserving any terminal `"result"` frame so wake replay stays sound).
const MAX_WAKE_FRAMES: usize = 512;

/// A background wake: Claude's own turn after background work finished (v1 wake turns,
/// ClaudeAdapterV2.ts:2543-2610), buffered while no GOAT turn runs.
#[derive(Debug)]
pub(super) struct Wake {
    /// The continuation key offered to the host.
    pub(super) key: String,
    /// Its frames so far, replayed into the GOAT turn that runs it.
    pub(super) frames: Vec<Value>,
}

impl Inner {
    pub(super) fn item(
        &self,
        state: &mut State,
        turn_id: &str,
        id: &str,
        native_id: Option<&str>,
        status: TurnItemStatus,
        body: TurnItemBody,
    ) -> TurnItem {
        let now = util::now_rfc3339();
        state.ordinal += 1;
        TurnItem {
            id: ItemId::from(id),
            thread_id: self.thread_id.clone(),
            run_id: None,
            provider_thread_id: Some(state.session_id.clone()),
            provider_turn_id: Some(turn_id.to_string()),
            native_item_ref: Some(NativeItemRef {
                driver: DRIVER.to_string(),
                native_id: native_id.map(str::to_owned),
                strength: NativeRefStrength::Strong,
                fingerprint: None,
                ordinal: None,
                auto_review: None,
            }),
            parent_item_id: None,
            ordinal: state.ordinal,
            status,
            title: None,
            started_at: None,
            completed_at: Some(now.clone()),
            updated_at: now,
            body,
        }
    }

    pub(super) fn complete(
        &self,
        state: &mut State,
        turn_id: &str,
        item: TurnItem,
        native: Option<&str>,
    ) {
        let locator = native.map(|native| EngineItemLocator {
            turn_id: turn_id.to_string(),
            item_id: native.to_string(),
        });
        self.emit(EngineEvent::ItemCompleted {
            turn_id: turn_id.to_string(),
            item: Box::new(item),
            locator,
        });
        let _ = state;
    }

    /// Emit the held assistant text with this phase.
    pub(super) fn flush_text(&self, state: &mut State, phase: AssistantMessagePhase) {
        let Some(turn) = state.turn.as_mut() else {
            return;
        };
        let Some((id, text)) = turn.held_text.take() else {
            return;
        };
        let turn_id = turn.id.clone();
        let item = self.item(
            state,
            &turn_id,
            &id,
            Some(&id),
            TurnItemStatus::Completed,
            TurnItemBody::AssistantMessage {
                phase: Some(phase),
                delivery: None,
                message_id: MessageId::from(id.as_str()),
                text,
                attachments: None,
                streaming: false,
            },
        );
        self.complete(state, &turn_id, item, Some(&id));
    }

    pub(super) fn on_message(&self, state: &mut State, message: &Value) {
        let kind = message.get("type").and_then(Value::as_str).unwrap_or("");
        // A lifecycle-capable CLI answers the root prompt with `command_lifecycle` before anything
        // else (2.1.332 capture: queued, started, then system:init). Any other first frame after a
        // prompt means this CLI never reports it; steers then are declined (see `steer`).
        // Only frames of the turn itself decide it: a late background-task notification or control
        // traffic from before the prompt was read says nothing about lifecycle support.
        if state.lifecycle == Lifecycle::Unknown && state.turn.is_some() && !state.replaying {
            let subtype = message.get("subtype").and_then(Value::as_str);
            let decided = match kind {
                "command_lifecycle" => Some(Lifecycle::Reported),
                "system" if subtype == Some("init") => Some(Lifecycle::Absent),
                "assistant" | "stream_event" | "result"
                    if protocol::parent_tool_use_id(message).is_none() =>
                {
                    Some(Lifecycle::Absent)
                }
                _ => None,
            };
            if let Some(decided) = decided {
                state.lifecycle = decided;
                self.lifecycle_known.notify_waiters();
            }
        }
        if let Some(session_id) = message.get("session_id").and_then(Value::as_str)
            && !session_id.is_empty()
            && kind == "system"
        {
            state.session_id = session_id.to_string();
        }
        if kind == "system"
            && !state.replaying
            && message.get("subtype").and_then(Value::as_str) == Some("init")
        {
            state.cli_facts = ClaudeCliFacts::from_init(message);
        }
        if state.turn.is_none() && self.buffer_wake(state, kind, message) {
            return;
        }
        if Self::is_turn_frame(state, kind, message) {
            self.report_turn_started(state);
        }
        // A uuid echo of the turn's own prompt shows Claude started it.
        if let Some(turn) = state.turn.as_mut()
            && let Some(prompt) = turn.prompt_uuid.as_deref()
            && protocol::echoed_prompt_uuids(message)
                .iter()
                .any(|u| u == prompt)
        {
            turn.prompt_started = true;
        }
        match kind {
            "system" => self.on_system(state, message),
            "command_lifecycle" => self.on_lifecycle(state, message),
            "stream_event" if protocol::parent_tool_use_id(message).is_none() => {
                self.on_stream_event(state, message)
            }
            "assistant" if protocol::parent_tool_use_id(message).is_none() => {
                self.on_assistant(state, message)
            }
            "assistant" => {
                if let Some(parent_id) = protocol::parent_tool_use_id(message) {
                    self.on_subagent_assistant(state, parent_id, message);
                }
            }
            "user" if protocol::parent_tool_use_id(message).is_none() => {
                self.on_user(state, message)
            }
            "user" => {
                if let Some(parent_id) = protocol::parent_tool_use_id(message) {
                    self.on_subagent_user(state, parent_id, message);
                }
            }
            "result" if self.is_wake_result(state, message) => {
                // A background wake Claude ran inside this turn (before its queued prompt, or as a
                // task notification): its reply shows here as commentary and the turn waits for its
                // own result.
                state.wake_lease = None;
                state.wake_trigger = None;
                self.flush_text(state, AssistantMessagePhase::Commentary);
            }
            "result" => {
                let held = self.hold_for_interrupt(state, message);
                if !held {
                    self.on_result(state, message)
                }
            }
            // Claude's predicted next prompt, sent after a turn's result; it names no turn, so
            // SuggestionTurn decides which finished turn it belongs to, or drops it while busy.
            "prompt_suggestion" if self.prompt_suggestions => {
                let busy = state.turn.is_some() || state.wake.is_some();
                if let (Some(turn_id), Some(text)) = (
                    state.suggestion_turn.arrived(busy),
                    message.get("suggestion").and_then(Value::as_str),
                ) {
                    self.emit(EngineEvent::PromptSuggestion {
                        turn_id,
                        text: text.to_owned(),
                    });
                }
            }
            "rate_limit_event" => {
                if let Some(info) = message.get("rate_limit_info") {
                    let rejected = info.get("status").and_then(Value::as_str) == Some("rejected");
                    let direct_reset_at = info
                        .get("resetsAt")
                        .or_else(|| info.get("resets_at"))
                        .and_then(|value| match value {
                            Value::Number(num) => {
                                let secs = num.as_f64()?;
                                (secs.is_finite() && secs > 0.0)
                                    .then(|| util::rfc3339_ms((secs * 1000.0).round() as i64))
                            }
                            Value::String(text) => util::normalize_rfc3339(text),
                            _ => None,
                        });
                    let bucket = self.limit_bucket(info);
                    let merged_windows = self.usage_cache.lock().ok().and_then(|mut cache| {
                        let entry = cache.entry(self.provider_instance_id.clone()).or_default();
                        let window = usage::claude_rate_limit_event_to_window(info, &entry.names);
                        // An event without a percentage still says whether its limit is used up. The
                        // cached percentage would otherwise pass for a fresh one in the next reading.
                        if window.is_none()
                            && let Some(held) = entry
                                .windows
                                .iter_mut()
                                .find(|w| Some(w.id.as_str()) == bucket.as_deref())
                        {
                            held.exhausted = rejected.then_some(true);
                            if direct_reset_at.is_some() {
                                held.resets_at.clone_from(&direct_reset_at);
                            }
                        }
                        let window = window?;
                        usage::merge_usage_window(&mut entry.windows, window);
                        entry.last_live_ms = Some(util::now_ms());
                        Some(entry.windows.clone())
                    });
                    if let Some(windows) = merged_windows {
                        self.emit(EngineEvent::ProviderUsage {
                            usage: ProviderUsageSnapshot {
                                provider_instance_id: ProviderInstanceId::new(
                                    self.provider_instance_id.clone(),
                                ),
                                account_id: None,
                                checked_at: util::now_rfc3339(),
                                windows,
                                status: None,
                                status_detail: None,
                                credits: None,
                                reset_credits: None,
                            },
                        });
                    }
                    if rejected {
                        let limit_reset = direct_reset_at
                            .clone()
                            .or_else(|| bucket.as_deref().and_then(|id| self.window_reset_at(id)));
                        let signal = self.with_account_window(
                            goat2_engine_api::AccountSignal::usage_limit(limit_reset.as_deref())
                                .with_bucket(bucket.as_deref()),
                        );
                        let reset_at =
                            direct_reset_at.or_else(|| self.cached_usage_limit_reset_at());
                        let turn_id = if let Some(turn) = state.turn.as_mut() {
                            turn.usage_limit = true;
                            if reset_at.is_some() {
                                turn.usage_limit_reset_at = reset_at.clone();
                            }
                            turn.usage_limit_emitted = true;
                            Some(turn.id.clone())
                        } else {
                            None
                        };
                        self.emit(EngineEvent::UsageLimited {
                            turn_id,
                            message: "Claude API rate limit reached. Try again later.".to_string(),
                            reset_at,
                        });
                        self.emit(EngineEvent::AccountSignal { signal });
                    }
                }
            }
            _ => {}
        }
        // Any frame echoing a steer's uuid shows Claude read it.
        let echoed = protocol::echoed_prompt_uuids(message);
        if !echoed.is_empty() {
            for uuid in echoed {
                self.mark_steer(state, &uuid, SteerPhase::Consumed);
            }
        }
    }

    /// The limit a rejected rate_limit_event names. The one Claude calls "overage included" is the weekly
    /// limit of one model, which the last usage check named.
    fn limit_bucket(&self, info: &Value) -> Option<String> {
        let kind = info
            .get("rateLimitType")
            .or_else(|| info.get("rate_limit_type"))
            .and_then(Value::as_str)?;
        if kind == "seven_day_overage_included"
            && let Ok(cache) = self.usage_cache.lock()
            && let Some(name) = cache
                .get(&self.provider_instance_id)
                .and_then(|entry| entry.names.overage_included.as_deref())
        {
            return Some(usage::scoped_window_id(name));
        }
        Some(kind.to_owned())
    }

    /// Claude's verdict on a steer reached the driver. A steer whose `steer` call still waits is
    /// accepted here, in frame order, so its later outcome always goes out before its turn ends.
    pub(super) fn mark_steer(&self, state: &mut State, uuid: &str, phase: SteerPhase) {
        let waiting = state.steer_waiters.contains_key(uuid);
        let Some(turn) = state.turn.as_mut() else {
            return;
        };
        let turn_id = turn.id.clone();
        let Some(steer) = turn.steers.get_mut(uuid) else {
            return;
        };
        if steer.phase == SteerPhase::Consumed {
            return;
        }
        if waiting {
            steer.accepted = true;
        }
        if phase == SteerPhase::Consumed {
            self.consume_steer(&turn_id, steer);
        } else {
            steer.phase = phase;
        }
        if let Some(waiter) = state.steer_waiters.remove(uuid) {
            let _ = waiter.send(Ok(()));
        }
    }

    /// Claude read the steer; an accepted one reports `Completed` once. Read is final.
    pub(super) fn consume_steer(&self, turn_id: &str, steer: &mut Steer) {
        steer.phase = SteerPhase::Consumed;
        if steer.accepted && !steer.completed_sent {
            steer.completed_sent = true;
            self.emit(EngineEvent::SteerUpdated {
                turn_id: turn_id.to_string(),
                input_ids: steer.input_ids.clone(),
                status: SteerStatus::Completed,
            });
        }
    }

    /// Claude dropped a steer it had not read. An accepted one reports `Cancelled` (the host
    /// requeues its inputs); an unaccepted one is declined by its waiting `steer` call. A steer
    /// Claude already read stays read. True when an unread steer was dropped.
    pub(super) fn drop_steer(&self, state: &mut State, uuid: &str, reason: &str) -> bool {
        let Some(turn) = state.turn.as_mut() else {
            return false;
        };
        let turn_id = turn.id.clone();
        if turn
            .steers
            .get(uuid)
            .is_none_or(|steer| steer.phase == SteerPhase::Consumed)
        {
            return false;
        }
        let Some(steer) = turn.steers.remove(uuid) else {
            return false;
        };
        if steer.accepted {
            self.emit(EngineEvent::SteerUpdated {
                turn_id,
                input_ids: steer.input_ids,
                status: SteerStatus::Cancelled {
                    reason: reason.to_string(),
                },
            });
        }
        true
    }

    /// The turn ended (v1 finalizeActiveTurn, ClaudeAdapterV2.ts:5296-5305): an accepted steer
    /// Claude has not read reports `Cancelled` (the host requeues it); a steer whose `steer` call
    /// still waits for a verdict is released without one (Unknown).
    pub(super) fn end_steers(
        &self,
        turn_id: &str,
        steers: HashMap<String, Steer>,
        waiters: &mut HashMap<String, oneshot::Sender<Result<(), String>>>,
        reason: &str,
    ) {
        let mut steers: Vec<(String, Steer)> = steers.into_iter().collect();
        steers.sort_by(|a, b| a.0.cmp(&b.0));
        let why = format!("The turn ended before Claude read the message: {reason}");
        for (uuid, steer) in steers {
            if steer.accepted {
                if steer.phase != SteerPhase::Consumed {
                    let status = SteerStatus::Cancelled {
                        reason: why.clone(),
                    };
                    self.emit(EngineEvent::SteerUpdated {
                        turn_id: turn_id.to_string(),
                        input_ids: steer.input_ids,
                        status,
                    });
                }
            } else {
                // No verdict yet and Claude is still running: it has the message (or will once
                // the write lands) and may run it as its own prompt, so its `steer` call answers
                // Unknown. (An exit declines waiting steers before this, as nothing will run.)
                waiters.remove(&uuid);
            }
        }
    }

    /// `EngineEvent::TurnStarted` for the active turn, once, before any other event of it, when
    /// the host gave it a run and GOAT is not stopping it.
    pub(super) fn report_turn_started(&self, state: &mut State) {
        let Some(turn) = state.turn.as_mut() else {
            return;
        };
        if turn.started_reported || turn.interrupted {
            return;
        }
        let Some(run_id) = turn.run_id.clone() else {
            return;
        };
        turn.started_reported = true;
        self.emit(EngineEvent::TurnStarted {
            run_id,
            turn: goat2_contracts::EngineTurnRef {
                driver: EngineDriver::ClaudeAgent,
                id: turn.id.clone(),
            },
        });
    }

    /// A frame of the active turn itself: its prompt's lifecycle, `system:init`, or a root
    /// assistant, stream, user or result frame (not background-task traffic of earlier turns).
    pub(super) fn is_turn_frame(state: &State, kind: &str, message: &Value) -> bool {
        let Some(turn) = state.turn.as_ref() else {
            return false;
        };
        let root = protocol::parent_tool_use_id(message).is_none();
        match kind {
            "command_lifecycle" => message
                .get("command_uuid")
                .and_then(Value::as_str)
                .is_some_and(|uuid| {
                    turn.prompt_uuid.as_deref() == Some(uuid)
                        || turn.empty.wrote(uuid)
                        || turn.resumption.wrote(uuid)
                }),
            "system" => message.get("subtype").and_then(Value::as_str) == Some("init"),
            "assistant" | "stream_event" | "user" | "result" => root,
            _ => false,
        }
    }

    /// A root frame while no GOAT turn runs: Claude began a turn of its own after background work
    /// finished (v1 wake turns). Its frames are held and offered to the host as a continuation;
    /// true when the frame was taken.
    pub(super) fn buffer_wake(&self, state: &mut State, kind: &str, message: &Value) -> bool {
        if protocol::parent_tool_use_id(message).is_some() {
            return false;
        }
        let subtype = message.get("subtype").and_then(Value::as_str);
        let starts = matches!(kind, "assistant" | "stream_event")
            || (kind == "system" && subtype == Some("init"));
        let part = starts
            || kind == "result"
            || (kind == "system" && subtype == Some("compact_boundary"))
            || (kind == "user" && message.get("isReplay").and_then(Value::as_bool) != Some(true))
            || (kind == "rate_limit_event" && state.wake.is_some());
        if !part || state.exited || state.shutting_down {
            return false;
        }
        if state.wake.is_none() {
            if !starts {
                return false;
            }
            let key = format!("wake:{}", util::uuid());
            self.emit(EngineEvent::ContinuationRequested {
                key: key.clone(),
                text: WAKE_TEXT.to_string(),
                trigger: state.take_wake_trigger(),
            });
            state.suggestion_turn.clear();
            // The turn the lease waited for.
            state.wake_lease = None;
            state.wake = Some(Wake {
                key,
                frames: Vec::new(),
            });
        }
        if let Some(wake) = state.wake.as_mut() {
            if wake.frames.len() >= MAX_WAKE_FRAMES {
                if let Some(drop_idx) = wake
                    .frames
                    .iter()
                    .position(|f| f.get("type").and_then(Value::as_str) != Some("result"))
                {
                    wake.frames.remove(drop_idx);
                } else {
                    wake.frames.remove(0);
                }
            }
            wake.frames.push(message.clone());
        }
        true
    }

    /// Replays a held wake into the current turn. Folded into a turn GOAT started (`fold`), its
    /// result is left out: Claude runs that turn's prompt after it.
    pub(super) fn replay_wake(&self, state: &mut State, wake: Wake, fold: bool) {
        state.replaying = true;
        for frame in &wake.frames {
            if fold && frame.get("type").and_then(Value::as_str) == Some("result") {
                continue;
            }
            self.on_message(state, frame);
        }
        state.replaying = false;
        if fold {
            self.flush_text(state, AssistantMessagePhase::Commentary);
        }
    }

    /// A result that belongs to a wake Claude ran inside this turn, on positive evidence only (v1
    /// isClaudeResultForOtherTurn, ClaudeAdapterV2.ts:1606-1621): it echoes prompt uuids none of
    /// which are this turn's prompt or steers, or, with no echo, its origin is not a person
    /// (`task-notification`). Only on a CLI that reports `command_lifecycle` (v1: prompt echo
    /// mode known).
    pub(super) fn is_wake_result(&self, state: &State, message: &Value) -> bool {
        if state.lifecycle != Lifecycle::Reported {
            return false;
        }
        let Some(turn) = state.turn.as_ref() else {
            return false;
        };
        let Some(prompt) = turn.prompt_uuid.as_deref() else {
            return false;
        };
        if turn.interrupted {
            return false;
        }
        let echoed = protocol::echoed_prompt_uuids(message);
        if !echoed.is_empty() {
            return !echoed.iter().any(|uuid| {
                uuid == prompt
                    || turn.empty.wrote(uuid)
                    || turn.resumption.wrote(uuid)
                    || turn.steers.contains_key(uuid)
            });
        }
        message
            .get("origin")
            .and_then(|origin| origin.get("kind"))
            .and_then(Value::as_str)
            .is_some_and(|kind| kind != "human")
    }

    pub(super) fn on_lifecycle(&self, state: &mut State, message: &Value) {
        state.lifecycle = Lifecycle::Reported;
        let (Some(uuid), Some(phase)) = (
            message.get("command_uuid").and_then(Value::as_str),
            message.get("state").and_then(Value::as_str),
        ) else {
            return;
        };
        match phase {
            "queued" => self.mark_steer(state, uuid, SteerPhase::Queued),
            // v1 markSteersAccepted (ClaudeAdapterV2.ts:5241-5249): completed alone is no proof,
            // Claude also completes prompts it never started.
            "started" => {
                if let Some(turn) = state.turn.as_mut()
                    && turn.prompt_uuid.as_deref() == Some(uuid)
                {
                    turn.prompt_started = true;
                }
                self.mark_steer(state, uuid, SteerPhase::Consumed)
            }
            "completed" | "cancelled" | "discarded" | "refused"
                if self.drop_resumption(state, uuid) || self.drop_follow_up(state, uuid) => {}
            // v1 (ClaudeAdapterV2.ts:8154-8168): Claude completed this turn's prompt without ever
            // starting a turn for it (a prompt uuid it had recorded before); the turn fails rather
            // than waiting for a result that never comes.
            "completed"
                if state.turn.as_ref().is_some_and(|t| {
                    t.prompt_uuid.as_deref() == Some(uuid) && !t.prompt_started
                }) =>
            {
                let failure = json!({
                    "type": "result",
                    "subtype": "error_during_execution",
                    "is_error": true,
                    "errors": ["Claude acknowledged the message but never started a turn for it."],
                });
                self.finish(state, &failure);
            }
            "cancelled" | "discarded" | "refused" => {
                // v1 dropUnreadSteer: the steer never reached Claude.
                let dropped = self.drop_steer(state, uuid, &format!("Claude {phase} the message"));
                if dropped && let Some(waiter) = state.steer_waiters.remove(uuid) {
                    let _ = waiter.send(Err(format!("Claude {phase} the message")));
                }
                if dropped {
                    self.release_held_result_if_idle(state);
                }
            }
            _ => {}
        }
    }

    pub(super) fn release_held_result_if_idle(&self, state: &mut State) {
        let release = state
            .turn
            .as_ref()
            .is_some_and(|turn| turn.held_result.is_some() && !Self::steers_outstanding(turn));
        if release
            && let Some(result) = state.turn.as_mut().and_then(|t| t.held_result.take())
            && !self.hold_for_interrupt(state, &result)
        {
            self.finish(state, &result);
        }
    }

    /// While an interrupt of the active turn waits for Claude's answer, a result (new, or one held
    /// for a steer) waits for that answer too. True when it was held.
    pub(super) fn hold_for_interrupt(&self, state: &mut State, result: &Value) -> bool {
        let awaiting = matches!(
            (&state.interrupt_request, state.turn.as_ref()),
            (Some((_, stopping)), Some(turn)) if *stopping == turn.id
        );
        if awaiting && let Some(turn) = state.turn.as_mut() {
            turn.held_for_interrupt = Some(result.clone());
        }
        awaiting
    }

    pub(super) fn steers_outstanding(turn: &Turn) -> bool {
        turn.steers
            .values()
            .any(|steer| steer.phase != SteerPhase::Consumed)
    }
}
