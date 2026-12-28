//! Idle settlement: when an open turn may settle after the agent goes quiet, and plan mode.

use super::*;

/// v1 `hasAcpDeferredBackgroundWork` (deferredBackground.ts:13-43): background tasks the turn
/// waits for, subagents it started that still run, or native background commands that have not
/// reported yet (GOAT 1 #3822).
/// A native background command the turn can still be told has ended (one with a named task).
pub(super) fn awaits_background_command_report(turn: &ActiveTurn) -> bool {
    turn.background_command_tasks
        .iter()
        .any(|task| !turn.unnamed_background_command_tasks.contains(task))
}

pub(super) fn deferred_work(state: &State, turn: &ActiveTurn) -> bool {
    turn.projector.has_deferred_background_work()
        || awaits_background_command_report(turn)
        || if turn.background_only_deferral {
            state.subagents.batch_blocks_turn(&turn.turn_id)
                || (state.solo_child_hold.as_deref() == Some(&turn.turn_id)
                    && state.subagents.bound_child_blocks_turn(&turn.turn_id))
        } else {
            state.subagents.blocks_turn(&turn.turn_id)
        }
}

/// A step end is not a turn end. Keep the prompt and its children alive, and tell the
/// person how to send a queued message now without silently converting it into a steer.
pub(super) fn surface_background_hold(state: &mut State, out: &mut Vec<EngineEvent>) {
    let Some(turn) = state.turn.as_ref() else {
        return;
    };
    if turn.steps.followup_notice_sent
        || !turn.steps.usage_update_ends_steps
        || turn.steps.is_step_open()
        || turn.interrupted
        || turn.prompt_settled.is_some()
        || !turn.steered_inputs.is_empty()
        || !state.pending.is_empty()
        || state.url_completions.holds(&turn.turn_id)
        || turn.projector.has_open_reasoning()
        || turn.projector.has_unfinished_markdown()
        || !deferred_work(state, turn)
        || turn
            .projector
            .has_running_tools_except(&turn.schedule_tool_calls)
    {
        return;
    }
    if let Some(turn) = state.turn.as_mut() {
        turn.steps.followup_notice_sent = true;
        turn.projector.notice_preserving_segments(
            "Antigravity still has background work running. Queued follow-ups wait until this turn ends. To send a message now, choose Steer on the queued message if available.".into(),
            false,
            out,
        );
    }
}

pub(super) fn format_silence_window(delay: Duration) -> String {
    if delay.as_secs() >= 60 && delay.as_secs().is_multiple_of(60) {
        let mins = delay.as_secs() / 60;
        if mins == 1 {
            "1 minute".to_owned()
        } else {
            format!("{mins} minutes")
        }
    } else if delay.as_secs() >= 1 && delay.subsec_millis() == 0 {
        let secs = delay.as_secs();
        if secs == 1 {
            "1 second".to_owned()
        } else {
            format!("{secs} seconds")
        }
    } else {
        format!("{} ms", delay.as_millis())
    }
}

pub(super) fn silence_timeout_message(driver: &str, delay: Duration) -> String {
    let label = if driver == "antigravity" {
        "Antigravity"
    } else {
        driver
    };
    let window = format_silence_window(delay);
    format!(
        "{label} sent nothing for {window}, so GOAT stopped the turn and restarted the agent. Send a message to continue."
    )
}

/// Quiet window before settling a turn whose `session/prompt` stays open, or `None` when the turn
/// is still waiting on foreground tools, subagents, deferred background work, or pending client
/// requests.
///
/// Tier 1 (`after_schedule`): when the turn invoked a non-failed native turn-holding `schedule`
/// call (which `agy` leaves `in_progress` until the timer fires, with or without trailing text),
/// settle as `Done` after the short schedule window once no other foreground tools, open
/// reasoning, unfinished markdown, or non-daemon background commands remain.
///
/// Tier 2 (`after_silence`): when no foreground tools, subagents, deferred background work, or
/// pending requests are open, bound silence (including lingering non-daemon background commands)
/// by `after_silence` (15 minutes for Antigravity, matching GOAT 1 `AntigravityAdapterV2.ts:319`)
/// and fail the turn with an explicit warning notice rather than silently claiming `Done`.
pub(super) fn idle_settlement_plan(
    policy: Option<IdleTurnSettlement>,
    state: &State,
    turn: &ActiveTurn,
) -> Option<IdlePlan> {
    let policy = policy?;
    if turn.interrupted
        || turn.prompt_settled.is_some()
        || !state.pending.is_empty()
        || state.url_completions.holds(&turn.turn_id)
        || state.subagents.blocks_turn(&turn.turn_id)
        || turn.projector.has_deferred_background_work()
        || turn
            .projector
            .has_running_tools_except(&turn.schedule_tool_calls)
    {
        return None;
    }
    if turn.schedule_settle_ready
        && !turn.schedule_tool_calls.is_empty()
        && !turn.projector.has_unfinished_markdown()
        && !turn.projector.has_open_reasoning()
        && turn.background_command_tasks.is_empty()
    {
        return Some(IdlePlan {
            delay: policy.after_schedule,
            outcome: IdleOutcome::Done,
        });
    }
    Some(IdlePlan {
        delay: policy.after_silence,
        outcome: IdleOutcome::SilenceTimeout(policy.after_silence),
    })
}

/// Returns the fast-`DONE` transcript settlement policy when the active turn is completely clear
/// of in-flight foreground tools, active native `schedule` calls, pending client requests,
/// blocking subagents, deferred background work, tracked background command tasks, open
/// reasoning, and unfinished markdown.
pub(super) fn can_fast_settle_from_transcript(
    policy: Option<TranscriptSettlementPolicy>,
    state: &State,
    turn: &ActiveTurn,
) -> Option<TranscriptSettlementPolicy> {
    let policy = policy?;
    let _ = turn.transcript_baseline?;
    if !turn.transcript_settle_armed
        || turn.interrupted
        || turn.prompt_settled.is_some()
        || turn.has_earlier_in_flight_prompt()
        || !state.pending.is_empty()
        || state.url_completions.holds(&turn.turn_id)
        || state.subagents.blocks_turn(&turn.turn_id)
        || turn.projector.has_deferred_background_work()
        || !turn.schedule_tool_calls.is_empty()
        || !turn.background_command_tasks.is_empty()
        || turn
            .projector
            .has_running_tools_except(&turn.schedule_tool_calls)
        || turn.projector.has_open_reasoning()
        || turn.projector.has_unfinished_markdown()
    {
        return None;
    }
    Some(policy)
}

pub(super) fn mode_key_is_plan(text: &str) -> bool {
    let key: String = text
        .rsplit(['#', '/'])
        .next()
        .unwrap_or_default()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    key.contains("plan")
}

pub(super) fn is_plan_session_mode(modes: Option<&ModeState>, config_options: &[Value]) -> bool {
    let (choices, current) = crate::registry::modes::mode_choices(modes, config_options);
    let Some(current_id) = current.as_deref() else {
        return false;
    };
    if mode_key_is_plan(current_id) {
        return true;
    }
    choices
        .iter()
        .find(|(id, _)| id == current_id)
        .is_some_and(|(_, name)| mode_key_is_plan(name))
}
