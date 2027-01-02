//! The open turn ([ActiveTurn]), held wake frames and the session state's token usage.

use super::*;

impl ExecuteGrants {
    pub(super) fn allows(&self, turn: Option<&str>) -> bool {
        self.session || (turn.is_some() && self.turn.as_deref() == turn)
    }
}

pub(super) fn respond_terminal(
    responder: ValueResponder,
    result: Result<Value, crate::client_terminals::TerminalError>,
) {
    let _ = match result {
        Ok(value) => responder.respond(value),
        Err((code, message)) => {
            responder.respond_with_error(agent_client_protocol::Error::new(code, message))
        }
    };
}

/// How the agent answered a prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PromptAnswer {
    Succeeded,
    /// With a stop reason such as cancelled.
    Unfinished,
    /// With an error.
    Refused,
}

impl ActiveTurn {
    pub(super) fn abort_prompts(&mut self) {
        for (_, abort) in self.prompt_aborts.drain(..) {
            abort.abort();
        }
    }

    pub(super) fn register_prompt_rpc_id(&mut self, rpc_id: String, prompt_seq: u64) {
        if !rpc_id.is_empty() {
            self.prompt_rpc_ids.insert(rpc_id, prompt_seq);
        }
    }

    /// Notes the answers in the order the agent wrote them. The tasks that settle them run in any order, so a refused
    /// newest prompt gives the turn back to the open one before it here.
    pub(super) fn note_prompt_response_by_rpc_id(&mut self, rpc_id: &str, answer: PromptAnswer) {
        if let Some(prompt_seq) = self.prompt_rpc_ids.remove(rpc_id) {
            self.in_flight_prompts.remove(&prompt_seq);
            if answer == PromptAnswer::Succeeded {
                self.succeeded_prompts.insert(prompt_seq);
            }
            if answer == PromptAnswer::Refused
                && self.prompt_seq == prompt_seq
                && self.prompt_settled.is_none()
                && let Some(open) = (self.open_prompt_before(prompt_seq))
                    .or_else(|| self.answered_prompt_before(prompt_seq))
            {
                self.prompt_seq = open;
            }
            self.steps
                .answered_at_text_seq
                .insert(prompt_seq, self.projector.assistant_text_seq());
        }
    }

    pub(super) fn note_prompt_finished(&mut self, prompt_seq: u64, succeeded: bool) {
        self.in_flight_prompts.remove(&prompt_seq);
        self.active_prompts.remove(&prompt_seq);
        if succeeded {
            self.succeeded_prompts.insert(prompt_seq);
        } else {
            self.succeeded_prompts.remove(&prompt_seq);
        }
        self.prompt_rpc_ids.retain(|_, seq| *seq != prompt_seq);
        self.prompt_aborts.retain(|(seq, _)| *seq != prompt_seq);
    }

    pub(super) fn add_pending_steer(&mut self, prompt_seq: u64, input_ids: Vec<InputId>) {
        self.in_flight_prompts.insert(prompt_seq);
        self.active_prompts.insert(prompt_seq);
        if !input_ids.is_empty() {
            self.steered_inputs.push(PendingSteer {
                prompt_seq,
                input_ids,
                sent: false,
                had_unresolved_decline: false,
                step_ended_after_send: false,
                needs_step_end: false,
                eligible_step: 0,
            });
        }
    }

    /// The steer of `prompt_seq` was written to the agent. On an agent whose `usage_update` ends
    /// each step, a steer written while an LLM step is open is read only by a later step
    /// ([PendingSteer::needs_step_end]); the dispatched steer itself starts inference, so the step
    /// is open from here.
    pub(super) fn mark_steer_sent(&mut self, prompt_seq: u64) {
        let mut updated = false;
        let mut sent_at_step = self.steps.step_index;
        let mut needs_step_end = false;
        for steer in &mut self.steered_inputs {
            if steer.prompt_seq == prompt_seq && !steer.sent {
                if !updated {
                    let (step, needs) = self.steps.on_steer_sent();
                    sent_at_step = step;
                    needs_step_end = needs;
                    updated = true;
                }
                steer.sent = true;
                steer.needs_step_end = needs_step_end;
                steer.eligible_step = if needs_step_end {
                    sent_at_step.saturating_add(1)
                } else {
                    sent_at_step
                };
            }
        }
    }

    pub(super) fn remove_pending_steer(&mut self, prompt_seq: u64) {
        self.in_flight_prompts.remove(&prompt_seq);
        self.active_prompts.remove(&prompt_seq);
        self.prompt_rpc_ids.retain(|_, seq| *seq != prompt_seq);
        self.steered_inputs
            .retain(|steer| steer.prompt_seq != prompt_seq);
    }

    pub(super) fn has_earlier_in_flight_prompt(&self) -> bool {
        self.in_flight_prompts
            .first()
            .copied()
            .is_some_and(|first| first < self.prompt_seq)
    }

    /// The latest prompt before `prompt_seq` that the agent has not answered, in wire order.
    pub(super) fn open_prompt_before(&self, prompt_seq: u64) -> Option<u64> {
        self.in_flight_prompts
            .range(..prompt_seq)
            .next_back()
            .copied()
    }

    /// Without an open prompt before a refused one: whose answer ends the turn. All that is not settled is answered then,
    /// also other refused ones.
    fn answered_prompt_before(&self, prompt_seq: u64) -> Option<u64> {
        let mut unsettled = self.active_prompts.range(..prompt_seq);
        let first = unsettled.clone().next();
        unsettled
            .rfind(|seq| self.succeeded_prompts.contains(seq))
            .or(first)
            .copied()
    }

    /// Highest prompt sequence strictly older than `prompt_seq` that has not yet passed
    /// `note_prompt_finished` (registered before `tokio::spawn` and never cleared early by the
    /// stdout RPC probe).
    pub(super) fn max_prior_active_prompt(&self, prompt_seq: u64) -> Option<u64> {
        self.active_prompts.range(..prompt_seq).next_back().copied()
    }

    /// The agent refused the newest prompt while an earlier one is open: the turn goes on under that one.
    pub(super) fn roll_back_refused(&mut self, prompt_seq: u64) {
        if self.prompt_seq == prompt_seq
            && let Some(prior) = self.max_prior_active_prompt(prompt_seq)
        {
            self.prompt_seq = prior;
        }
    }

    /// Drains unsettled steers proven to have been answered by an assistant reply: no earlier
    /// prompt (`< steer.prompt_seq`) remains in flight, the steer was sent, its own prompt has
    /// not already failed/cancelled, and any steer tainted by an unresolved permission decline is
    /// cleared only if that steer's own prompt is still open (never cleared retroactively by a
    /// later steer's reply). A steer written mid-step ([PendingSteer::needs_step_end]) is read
    /// only by a reply after that step ended. Reasoning or tool calls alone never prove a steer
    /// read: it waits for a reply or its prompt's clean end.
    pub(super) fn take_steers_consumed_by_reply(&mut self) -> Vec<InputId> {
        let mut taken = Vec::new();
        let earliest_in_flight = self.in_flight_prompts.first().copied();
        let current_seq = self.prompt_seq;
        self.steered_inputs.retain_mut(|steer| {
            let no_earlier_in_flight = earliest_in_flight.is_none_or(|seq| seq >= steer.prompt_seq);
            let prompt_open = self.in_flight_prompts.contains(&steer.prompt_seq);
            let prompt_not_failed =
                prompt_open || self.succeeded_prompts.contains(&steer.prompt_seq);
            let still_open_if_tainted = !steer.had_unresolved_decline || prompt_open;
            let ready = steer.sent
                && (!steer.needs_step_end || steer.step_ended_after_send)
                && steer.prompt_seq <= current_seq
                && no_earlier_in_flight
                && prompt_not_failed
                && still_open_if_tainted;
            if ready {
                steer.had_unresolved_decline = false;
                taken.append(&mut steer.input_ids);
                false
            } else {
                true
            }
        });
        taken
    }

    /// Drains unsettled steers proven read by a completed post-steer tool-only model step
    /// (`completed_step_index`): every newly started root non-schedule tool in that step finished
    /// with `completed` (zero failures, zero still running), no permission request is open, no
    /// earlier prompt is in flight, and tainted steers are NEVER cleared without an assistant
    /// reply (`STEER-01`).
    pub(super) fn take_steers_consumed_by_tool_step(
        &mut self,
        completed_step_index: u64,
    ) -> Vec<InputId> {
        let mut taken = Vec::new();
        let earliest_in_flight = self.in_flight_prompts.first().copied();
        let current_seq = self.prompt_seq;
        self.steered_inputs.retain_mut(|steer| {
            let no_earlier_in_flight = earliest_in_flight.is_none_or(|seq| seq >= steer.prompt_seq);
            let prompt_open = self.in_flight_prompts.contains(&steer.prompt_seq);
            let prompt_not_failed =
                prompt_open || self.succeeded_prompts.contains(&steer.prompt_seq);
            let ready = steer.sent
                && !steer.had_unresolved_decline
                && steer.eligible_step <= completed_step_index
                && steer.prompt_seq <= current_seq
                && no_earlier_in_flight
                && prompt_not_failed;
            if ready {
                taken.append(&mut steer.input_ids);
                false
            } else {
                true
            }
        });
        taken
    }

    /// Before a root-session update is projected: visible assistant text and reasoning keep the
    /// current model step open (root tools are tracked by [SteerSteps::on_root_tool_update] once
    /// projected so updates to pre-steer tools never open a new step), and reasoning closes the
    /// open reply with the turn's turn-holding timers ignored
    /// ([TurnProjector::close_assistant_for_thought]). An image is output too, but only the projector knows
    /// whether it can be shown: it counts once projected.
    pub(super) fn before_root_update(
        &mut self,
        kind: &str,
        update: &Value,
        out: &mut Vec<EngineEvent>,
    ) {
        let visible = || {
            crate::items::content_text(update.get("content"))
                .is_some_and(|text| !text.trim().is_empty())
        };
        let (saw_text, saw_thought) = match kind {
            "agent_message_chunk" | "agent_message" => (visible(), false),
            "agent_thought_chunk" | "agent_thought" => (false, visible()),
            _ => (false, false),
        };
        if saw_text || saw_thought {
            self.steps.on_root_output(saw_text, saw_thought, false);
        }
        self.projector.set_turn_timers(&self.schedule_tool_calls);
        if saw_thought {
            self.projector
                .close_assistant_for_thought(&self.schedule_tool_calls, out);
        }
    }

    /// A `usage_update` arrived. Only on an agent whose `usage_update` ends each model step
    /// ([SteerSteps::usage_update_ends_steps]) is it a step end: a reply after it may read every
    /// steer already written ([PendingSteer::step_ended_after_send]), a completed post-steer
    /// tool-only step returns its `step_index` so the caller may settle eligible steers, and in a
    /// turn with a steer a step that ended on a finished reply closes it as `FinalAnswer`. Never
    /// activity: the deferred-finalize generation stays.
    pub(super) fn end_model_step(&mut self, out: &mut Vec<EngineEvent>) -> Option<u64> {
        if !self.steps.usage_update_ends_steps {
            return None;
        }
        let completed_tool_step = self.steps.on_usage_update();
        if self.interrupted {
            return None;
        }
        for steer in &mut self.steered_inputs {
            if steer.sent {
                steer.step_ended_after_send = true;
            }
        }
        if self.steps.steer_sent || !self.steered_inputs.is_empty() {
            self.projector
                .close_reply_at_step_end(&self.schedule_tool_calls, out);
        }
        completed_tool_step
    }

    /// When a superseded prompt finishes cleanly: whether no assistant text arrived after its
    /// answer was read off the wire, so closing the open reply at this boundary splits nothing
    /// that belongs to a newer prompt. Unknown (no wire record) counts as clean.
    pub(super) fn superseded_prompt_boundary_is_clean(&mut self, prompt_seq: u64) -> bool {
        self.steps
            .answered_at_text_seq
            .remove(&prompt_seq)
            .is_none_or(|seq| seq == self.projector.assistant_text_seq())
    }

    /// Drains unsettled steers belonging to a specific `prompt_seq` that finished cleanly,
    /// skipping any steer that suffered an unresolved permission decline (`STEER-01`). Never
    /// completes an earlier steer whose own prompt RPC is still in flight.
    pub(super) fn take_clean_steers_for_finished_prompt(
        &mut self,
        prompt_seq: u64,
    ) -> Vec<InputId> {
        let mut taken = Vec::new();
        self.steered_inputs.retain_mut(|steer| {
            let ready =
                steer.sent && steer.prompt_seq == prompt_seq && !steer.had_unresolved_decline;
            if ready {
                taken.append(&mut steer.input_ids);
                false
            } else {
                true
            }
        });
        taken
    }

    /// Drains unsettled steers belonging to a specific `prompt_seq` whose RPC errored, was
    /// cancelled, or stopped unfinished so they settle immediately as `SteerStatus::Cancelled`.
    pub(super) fn take_steers_for_failed_prompt(&mut self, prompt_seq: u64) -> Vec<InputId> {
        let mut taken = Vec::new();
        self.steered_inputs.retain_mut(|steer| {
            if steer.prompt_seq == prompt_seq {
                taken.append(&mut steer.input_ids);
                false
            } else {
                true
            }
        });
        taken
    }
    /// Reset prompt-echo tracking for a newly sent prompt (initial turn or steer).
    pub(super) fn set_outgoing_prompt(&mut self, outgoing_prompt: Option<Vec<Value>>) {
        self.outgoing_prompt = outgoing_prompt;
        self.consumed_prompt_message_id = None;
        self.consumed_prompt_without_id = false;
        self.accept_fresh_message_id = false;
    }

    pub(super) fn record_permission_decline(&mut self, refusal_reason: Option<String>) {
        self.permission_decline = Some(PermissionDeclineState {
            assistant_seq_at_decline: self.projector.assistant_text_seq(),
            refusal_reason,
        });
        let current_seq = self.prompt_seq;
        for steer in &mut self.steered_inputs {
            if steer.prompt_seq == current_seq {
                steer.had_unresolved_decline = true;
            }
        }
    }

    pub(super) fn permission_decline_without_reply(&self) -> Option<&PermissionDeclineState> {
        self.permission_decline.as_ref().filter(|decline| {
            self.projector.assistant_text_seq() <= decline.assistant_seq_at_decline
        })
    }

    pub(super) fn resolve_done_outcome(&self) -> (TurnOutcome, TurnItemStatus) {
        match self.permission_decline_without_reply() {
            Some(PermissionDeclineState {
                refusal_reason: Some(reason),
                ..
            }) => (
                TurnOutcome::Failed {
                    reason: format!(
                        "Turn ended after tool permission was refused without a final response: {reason}."
                    ),
                },
                TurnItemStatus::Failed,
            ),
            Some(PermissionDeclineState {
                refusal_reason: None,
                ..
            }) => (TurnOutcome::Interrupted, TurnItemStatus::Interrupted),
            None => (TurnOutcome::Done, TurnItemStatus::Completed),
        }
    }

    /// v1 adapter.ts:3911-3929: on negotiated ACP v2, correlate one echoed user prompt by content
    /// and drop its `user_message` / `user_message_chunk` updates so they never feed
    /// injected-user-text handlers. When a retried prompt's `idempotencyKey` was forgotten across
    /// restart (`accept_fresh_message_id`), a fresh `messageId` matching the retried content is
    /// accepted and replaces the prior consumed ID.
    pub(super) fn consumes_echoed_prompt(&mut self, kind: &str, update: &Value) -> bool {
        if !matches!(kind, "user_message" | "user_message_chunk") {
            return false;
        }
        let message_id = str_field(update, "messageId").filter(|id| !id.is_empty());
        if let Some(consumed) = self.consumed_prompt_message_id.as_deref() {
            if message_id == Some(consumed) {
                return true;
            }
            // If the retried prompt's idempotencyKey was forgotten across restart, the agent
            // assigns a fresh messageId; accept it if it matches the outgoing prompt content.
            if !self.accept_fresh_message_id || message_id.is_none() {
                return false;
            }
        }
        if self.consumed_prompt_without_id {
            return false;
        }
        let Some(outgoing) = self.outgoing_prompt.as_mut() else {
            return false;
        };
        match kind {
            "user_message" => {
                if update
                    .get("content")
                    .and_then(Value::as_array)
                    .is_some_and(|content| content.as_slice() == outgoing.as_slice())
                {
                    if let Some(id) = message_id {
                        self.consumed_prompt_message_id = Some(id.to_owned());
                        self.accept_fresh_message_id = false;
                    } else {
                        self.consumed_prompt_without_id = true;
                    }
                    return true;
                }
                false
            }
            "user_message_chunk" => {
                if outgoing
                    .first()
                    .is_some_and(|first| update.get("content") == Some(first))
                {
                    if let Some(id) = message_id {
                        self.consumed_prompt_message_id = Some(id.to_owned());
                        self.accept_fresh_message_id = false;
                    } else {
                        outgoing.remove(0);
                        if outgoing.is_empty() {
                            self.consumed_prompt_without_id = true;
                        }
                    }
                    return true;
                }
                false
            }
            _ => false,
        }
    }
}

pub(super) fn outgoing_v2_prompt(
    init: Option<&InitializeInfo>,
    blocks: &[ContentBlock],
) -> Option<Vec<Value>> {
    if init.is_none_or(|i| i.protocol_version != 2) {
        return None;
    }
    blocks
        .iter()
        .map(serde_json::to_value)
        .collect::<Result<Vec<_>, _>>()
        .ok()
}

// A slow response can pause for seconds between chunks; require a longer silence before
// treating subsequent registry output as another wake. Explicit provider wakes have their own ID.
pub(super) const GENERIC_WAKE_QUIET: Duration = Duration::from_secs(30);
pub(super) const MAX_GENERIC_WAKE_REPLACEMENTS: u8 = 2;

impl HeldWake {
    pub(super) fn note_generic_frame(&mut self, now: std::time::Instant, quiet: Duration) {
        if self
            .last_generic_frame
            .is_some_and(|last| now.duration_since(last) >= quiet)
        {
            self.new_generic_cycle = true;
        }
        self.last_generic_frame = Some(now);
    }
}

pub(super) fn monotonic_opt_u64(prev: Option<u64>, curr: Option<u64>) -> Option<u64> {
    match (prev, curr) {
        (Some(p), Some(c)) => Some(p.max(c)),
        (Some(p), None) => Some(p),
        (None, Some(c)) => Some(c),
        (None, None) => None,
    }
}

/// Enforce a monotonic non-decreasing floor for cumulative token usage fields across turns in the
/// same session while keeping `used_tokens` (the live context-fill gauge, which can drop after a
/// compaction) and `last_*` fields at the latest step's actual values.
pub(super) fn merge_monotonic_token_usage(
    prev: Option<&ThreadTokenUsageSnapshot>,
    mut curr: ThreadTokenUsageSnapshot,
) -> ThreadTokenUsageSnapshot {
    if let Some(prev) = prev {
        curr.total_processed_tokens =
            monotonic_opt_u64(prev.total_processed_tokens, curr.total_processed_tokens);
        curr.input_tokens = monotonic_opt_u64(prev.input_tokens, curr.input_tokens);
        curr.cached_input_tokens =
            monotonic_opt_u64(prev.cached_input_tokens, curr.cached_input_tokens);
        curr.output_tokens = monotonic_opt_u64(prev.output_tokens, curr.output_tokens);
        curr.reasoning_output_tokens =
            monotonic_opt_u64(prev.reasoning_output_tokens, curr.reasoning_output_tokens);
    }
    curr
}

impl State {
    /// The turn of a caller that has just checked that one is active.
    #[track_caller]
    pub(super) fn active_turn(&self) -> &ActiveTurn {
        self.turn.as_ref().expect("turn")
    }

    #[track_caller]
    pub(super) fn active_turn_mut(&mut self) -> &mut ActiveTurn {
        self.turn.as_mut().expect("turn")
    }

    /// Process-bound work tracked inside [State] that stopping this session would interrupt.
    pub(super) fn has_pending_work(&mut self, now: std::time::Instant, hold: Duration) -> bool {
        self.turn.is_some()
            || self.starting
            || !self.pending.is_empty()
            || self.wake.is_some()
            || self.subagents.has_running()
            || self.outliving_commands.any_live(now, hold)
    }

    /// Emit `EngineEvent::TokenUsage` at most once for the active turn, clamping cumulative
    /// counters against `self.last_token_usage` so tail truncation can never make totals regress.
    pub(super) fn emit_turn_token_usage(
        &mut self,
        turn_id: &str,
        override_usage: Option<ThreadTokenUsageSnapshot>,
        out: &mut Vec<EngineEvent>,
    ) {
        let Some(turn) = self.turn.as_mut() else {
            return;
        };
        if turn.token_usage_emitted {
            return;
        }
        let Some(usage) = override_usage.or_else(|| turn.pending_token_usage.take()) else {
            return;
        };
        turn.token_usage_emitted = true;
        let mut usage = merge_monotonic_token_usage(self.last_token_usage.as_ref(), usage);
        crate::context_limits::apply(
            &mut usage,
            self.context_size,
            self.model_selection.as_ref().map(|s| s.model.as_str()),
        );
        self.last_token_usage = Some(usage.clone());
        out.push(EngineEvent::TokenUsage {
            turn_id: Some(turn_id.to_owned()),
            usage,
        });
    }
}

/// Settles the steers still pending when the turn ends. On `Done`, a steer whose prompt finished
/// cleanly completes, unless a permission, elicitation or question was still open
/// (`open_request`): its answer is unknown, so the steer is cancelled (and the host requeues it)
/// rather than claimed read.
pub(super) fn emit_remaining_steers(
    turn_id: &str,
    turn: &mut ActiveTurn,
    outcome: &TurnOutcome,
    open_request: bool,
    out: &mut Vec<EngineEvent>,
) {
    let remaining = std::mem::take(&mut turn.steered_inputs);
    if remaining.is_empty() {
        return;
    }
    match outcome {
        TurnOutcome::Done => {
            let mut completed = Vec::new();
            let mut declined = Vec::new();
            let mut unfinished = Vec::new();
            let mut unanswered = Vec::new();
            for mut steer in remaining {
                if steer.had_unresolved_decline {
                    declined.append(&mut steer.input_ids);
                } else if !steer.sent || !turn.succeeded_prompts.contains(&steer.prompt_seq) {
                    unfinished.append(&mut steer.input_ids);
                } else if open_request {
                    unanswered.append(&mut steer.input_ids);
                } else {
                    completed.append(&mut steer.input_ids);
                }
            }
            if !completed.is_empty() {
                out.push(EngineEvent::SteerUpdated {
                    turn_id: turn_id.to_owned(),
                    input_ids: completed,
                    status: SteerStatus::Completed,
                });
            }
            if !declined.is_empty() {
                out.push(EngineEvent::SteerUpdated {
                    turn_id: turn_id.to_owned(),
                    input_ids: declined,
                    status: SteerStatus::Cancelled {
                        reason:
                            "steered prompt ended after tool permission was refused without a reply"
                                .into(),
                    },
                });
            }
            if !unfinished.is_empty() {
                out.push(EngineEvent::SteerUpdated {
                    turn_id: turn_id.to_owned(),
                    input_ids: unfinished,
                    status: SteerStatus::Cancelled {
                        reason: "turn ended before steered prompt finished".into(),
                    },
                });
            }
            if !unanswered.is_empty() {
                out.push(EngineEvent::SteerUpdated {
                    turn_id: turn_id.to_owned(),
                    input_ids: unanswered,
                    status: SteerStatus::Cancelled {
                        reason: "turn ended while a permission or question request was still open"
                            .into(),
                    },
                });
            }
        }
        TurnOutcome::Interrupted => {
            let input_ids: Vec<InputId> = remaining.into_iter().flat_map(|s| s.input_ids).collect();
            if !input_ids.is_empty() {
                out.push(EngineEvent::SteerUpdated {
                    turn_id: turn_id.to_owned(),
                    input_ids,
                    status: SteerStatus::Cancelled {
                        reason: "turn interrupted before steered prompt finished".into(),
                    },
                });
            }
        }
        TurnOutcome::Failed { reason } => {
            let input_ids: Vec<InputId> = remaining.into_iter().flat_map(|s| s.input_ids).collect();
            if !input_ids.is_empty() {
                out.push(EngineEvent::SteerUpdated {
                    turn_id: turn_id.to_owned(),
                    input_ids,
                    status: SteerStatus::Cancelled {
                        reason: reason.clone(),
                    },
                });
            }
        }
    }
}
