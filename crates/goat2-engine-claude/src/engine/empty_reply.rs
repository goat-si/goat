//! Follow-ups to an empty answer.
//!
//! Claude sometimes ends a turn with neither text nor a tool call, which leaves the person with a
//! blank reply. The driver then asks it to go on, at most [MAX_FOLLOW_UPS] times in one GOAT turn.
//! Nothing is sent again: a turn that called any tool is left alone, so no side effect can repeat.
//! Every condition has to hold, because an empty result is also how Claude ends a local command, a
//! prompt a hook blocked, a background wake or a stopped turn.

use super::*;

pub(super) const MAX_FOLLOW_UPS: u32 = 2;

const FOLLOW_UP: &str = "Your last reply was empty. Continue with my last message.";

const GAVE_UP: &str = "Claude sent an empty reply and stayed empty after 2 automatic follow-ups. Send the message again or rephrase it.";

/// What the active turn shows about an empty answer.
#[derive(Debug, Default)]
pub(super) struct EmptyReply {
    /// The turn's prompt is a message, not a slash command or a skill call.
    pub(super) plain_prompt: bool,
    /// Someone asked this turn to stop, also when Claude refused.
    pub(super) stop_asked: bool,
    /// The model answered the newest prompt.
    answered: bool,
    /// Something other than thinking or blank text came from the model.
    acted: bool,
    /// The model ended for a reason of its own (a refusal, a token limit).
    other_stop: bool,
    /// Prompt uuids of this turn that a follow-up replaced.
    earlier: Vec<String>,
    /// The empty result the pending follow-up answers.
    result: Option<Value>,
}

impl EmptyReply {
    /// Records one root model message. A folded background wake answers no prompt of this turn.
    pub(super) fn observe(&mut self, body: &Value, prompt_started: bool) {
        let blocks = body.get("content").and_then(Value::as_array);
        self.acted |= blocks.into_iter().flatten().any(|block| {
            !matches!(
                block.get("type").and_then(Value::as_str),
                Some("text" | "thinking" | "redacted_thinking")
            )
        });
        self.other_stop |= !ended_normally(body.get("stop_reason"));
        let synthetic = body.get("model").and_then(Value::as_str) == Some("<synthetic>");
        self.answered |= prompt_started && !synthetic;
    }

    /// Whether GOAT wrote the prompt `uuid` earlier in this turn.
    pub(super) fn wrote(&self, uuid: &str) -> bool {
        self.earlier.iter().any(|earlier| earlier == uuid)
    }
}

fn ended_normally(stop_reason: Option<&Value>) -> bool {
    matches!(stop_reason, None | Some(Value::Null))
        || stop_reason.and_then(Value::as_str) == Some("end_turn")
}

/// Whether the CLI reads this content as a message: it runs a command from the last text block.
pub(super) fn is_plain_prompt(content: &Value) -> bool {
    let last = match content {
        Value::String(text) => Some(text.as_str()),
        Value::Array(blocks) => blocks
            .iter()
            .rev()
            .filter(|block| block["type"] == "text")
            .filter_map(|block| block["text"].as_str())
            .find(|text| !text.trim().is_empty()),
        _ => None,
    };
    last.is_some_and(|text| !text.trim().is_empty() && !text.trim_start().starts_with('/'))
}

impl Inner {
    /// Asks Claude to go on when `result` ends the turn with an empty answer. True when the turn
    /// continues.
    pub(super) fn follow_up_empty_reply(&self, state: &mut State, result: &Value) -> bool {
        // A bot (no native subagents) may be told to end without a message.
        let chat = self.subagent_limit != Some(0)
            && self.strict_mcp_only_tools.is_none()
            && !self.bot_api_confined;
        let settled = state.lifecycle == Lifecycle::Reported
            && !(state.exited || state.shutting_down || state.stopping)
            && state.interrupt_request.is_none()
            && state.pending.is_empty();
        if !chat
            || !settled
            || !is_empty_success(result)
            || compaction_taxonomy::is_failed_auto_compaction_result(result)
        {
            return false;
        }
        let Some(turn) = state.turn.as_mut() else {
            return false;
        };
        let empty = &turn.empty;
        let eligible = turn.prompt_started
            && turn.resumption.continuation_count() == 0
            && empty.plain_prompt
            && empty.answered
            && !(empty.acted || empty.other_stop || empty.stop_asked)
            && !(turn.interrupted || turn.steered || turn.saw_text || turn.compaction_failed)
            && !(turn.auth_failure || turn.billing_failure || turn.usage_limit || turn.refused)
            && turn.tools.is_empty();
        let Some(prompt) = turn.prompt_uuid.clone().filter(|_| eligible) else {
            return false;
        };
        let turn_id = turn.id.clone();
        if turn.empty.earlier.len() >= MAX_FOLLOW_UPS as usize {
            self.note_empty_reply(state, &turn_id);
            return false;
        }
        let uuid = util::uuid();
        // Ungated like a steer: the text carries no memory. Written under the state lock, so an
        // interrupt is either seen above or finds this turn still running.
        if !self.write(&protocol::user_message(json!(FOLLOW_UP), Some(&uuid), None)) {
            return false;
        }
        tracing::info!(
            thread = %self.thread_id,
            attempt = turn.empty.earlier.len() + 1,
            "Claude sent an empty reply; asking it to continue"
        );
        turn.empty.earlier.push(prompt);
        turn.empty.answered = false;
        turn.empty.result = Some(result.clone());
        turn.prompt_uuid = Some(uuid);
        turn.prompt_started = false;
        true
    }

    /// Claude will not run the pending follow-up `uuid`: the turn ends with the empty result it had,
    /// after any steer Claude still has to read. False when `uuid` is not a pending follow-up.
    pub(super) fn drop_follow_up(&self, state: &mut State, uuid: &str) -> bool {
        let Some(result) = state
            .turn
            .as_mut()
            .filter(|turn| turn.prompt_uuid.as_deref() == Some(uuid) && !turn.prompt_started)
            .and_then(|turn| turn.empty.result.take())
        else {
            return false;
        };
        if self.hold_for_interrupt(state, &result) {
            return true;
        }
        let steered = state.turn.as_mut().filter(|turn| !turn.steers.is_empty());
        let Some(turn) = steered else {
            self.finish(state, &result);
            return true;
        };
        // A steer still runs and its own result ends the turn; one Claude has not read may yet be
        // dropped too, and then the empty result does. Nothing waits for the follow-up any more.
        turn.prompt_started = true;
        if Self::steers_outstanding(turn) {
            turn.held_result = Some(result);
            turn.absorbed_result = true;
        }
        true
    }

    /// Claude exited before it started a pending follow-up: the turn had already ended.
    pub(super) fn end_unstarted_follow_up(&self, state: &mut State) {
        if let Some(turn) = state.turn.as_mut()
            && !turn.prompt_started
            && !turn.interrupted
            && turn.steers.is_empty()
            && let Some(result) = turn.empty.result.take()
        {
            self.finish(state, &result);
        }
    }

    fn note_empty_reply(&self, state: &mut State, turn_id: &str) {
        let id = format!("{turn_id}:empty-reply");
        let item = self.item(
            state,
            turn_id,
            &id,
            None,
            TurnItemStatus::Completed,
            TurnItemBody::SystemNotice {
                message: GAVE_UP.to_owned(),
                severity: Some(goat2_contracts::NoticeSeverity::Warning),
            },
        );
        self.complete(state, turn_id, item, None);
    }
}

fn is_empty_success(result: &Value) -> bool {
    let text = |key: &str| result.get(key).and_then(Value::as_str);
    let absent = |key: &str| result.get(key).is_none_or(Value::is_null);
    text("subtype") == Some("success")
        && result.get("is_error").and_then(Value::as_bool) != Some(true)
        && matches!(text("terminal_reason"), None | Some("completed"))
        && ended_normally(result.get("stop_reason"))
        && absent("api_error_status")
        && absent("structured_output")
        && text("result").unwrap_or_default().trim().is_empty()
}

#[cfg(all(test, unix))]
#[path = "empty_reply_tests.rs"]
mod tests;
