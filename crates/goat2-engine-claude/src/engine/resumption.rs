//! Opt-in same-turn continuation for Claude streaming turns stopped on `pause_turn`, server
//! timeout, or `max_tokens`.
//!
//! When opted in (`ClaudeEngineOptions::same_turn_resumption`, `GOAT_CLAUDE_SAME_TURN_RESUMPTION`,
//! or `--settings {"sameTurnResumption": true}`), the session advertises the
//! `resumption-2026-10-08` beta via `ANTHROPIC_CUSTOM_HEADERS` and stitches up to
//! [MAX_SAME_TURN_CONTINUATIONS] automatic continuations into one logical assistant turn.

use std::ffi::OsString;

use super::*;

/// Anthropic beta enabling server-side same-turn resumption.
pub const RESUMPTION_BETA: &str = "resumption-2026-10-08";

/// Maximum automatic same-turn continuations stitched into one logical assistant turn.
pub const MAX_SAME_TURN_CONTINUATIONS: usize = 3;

/// Environment opt-in toggle (default off).
pub const OPT_IN_ENV: &str = "GOAT_CLAUDE_SAME_TURN_RESUMPTION";

const OPT_IN_SETTING: &str = "sameTurnResumption";
const CUSTOM_HEADERS_ENV: &str = "ANTHROPIC_CUSTOM_HEADERS";

const CONTINUE_PROMPT: &str =
    "Continue seamlessly from where your previous response stopped without repeating prior text.";

const CAP_NOTICE: &str = "Claude reached the limit of 3 automatic same-turn continuations. Send a follow-up message if you need more.";

/// Why a streaming turn segment stopped early and can be resumed in-turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ResumptionTrigger {
    PauseTurn,
    MaxTokens,
    ServerTimeout,
}

#[derive(Debug)]
struct StitchAnchor {
    item_id: String,
    prefix: String,
    bound_stream: Option<(String, u64)>,
}

/// Per-turn state for same-turn continuation and assistant message stitching.
#[derive(Debug, Default)]
pub(super) struct SameTurnResumption {
    /// Stop reason observed on the latest model message or `message_delta` frame.
    last_stop_reason: Option<String>,
    /// Prompt uuids of earlier segments in this logical turn.
    earlier: Vec<String>,
    /// Result frame held while a continuation prompt is queued.
    result: Option<Value>,
    /// Prefix text carried from the previous segment so continuation output stitches into one item.
    stitch: Option<StitchAnchor>,
}

impl SameTurnResumption {
    pub(super) fn on_message_start(&mut self) {
        self.last_stop_reason = None;
    }

    pub(super) fn note_stop_reason(&mut self, stop_reason: Option<&Value>) {
        if let Some(reason) = stop_reason.and_then(Value::as_str) {
            self.last_stop_reason = Some(reason.to_owned());
        }
    }

    pub(super) fn wrote(&self, uuid: &str) -> bool {
        self.earlier.iter().any(|earlier| earlier == uuid)
    }

    pub(super) fn continuation_count(&self) -> usize {
        self.earlier.len()
    }

    /// Maps a live `text_delta` onto the stitched item id when continuing an existing text block.
    pub(super) fn stream_item_id(&mut self, message_id: &str, index: u64) -> String {
        if let Some(anchor) = self.stitch.as_mut() {
            match &anchor.bound_stream {
                None => {
                    anchor.bound_stream = Some((message_id.to_owned(), index));
                    return anchor.item_id.clone();
                }
                Some((bound_msg, bound_idx)) if bound_msg == message_id && *bound_idx == index => {
                    return anchor.item_id.clone();
                }
                Some(_) => {}
            }
        }
        format!("{message_id}:{index}")
    }

    /// Stitches continuation text onto the carried anchor when present.
    pub(super) fn take_stitch_for_text(&mut self, text: &str) -> Option<(String, String)> {
        let mut anchor = self.stitch.take()?;
        anchor.prefix.push_str(text);
        Some((anchor.item_id, anchor.prefix))
    }

    /// Restores any carried prefix text back to `held_text` before flushing or finishing.
    pub(super) fn restore_stitch(&mut self, held_text: &mut Option<(String, String)>) {
        if held_text.is_none()
            && let Some(anchor) = self.stitch.take()
        {
            *held_text = Some((anchor.item_id, anchor.prefix));
        }
    }
}

fn parse_bool_env(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// Merges `anthropic-beta: ...,resumption-2026-10-08` into an existing `ANTHROPIC_CUSTOM_HEADERS`
/// value, preserving all other headers and deduplicating beta tokens case-insensitively.
pub(crate) fn merge_resumption_beta_headers(existing: Option<&str>) -> String {
    let beta_header = goat2_engine_api::ANTHROPIC_BETA_HEADER;
    let mut lines: Vec<String> = Vec::new();
    let mut merged_beta = false;
    for raw_line in existing.unwrap_or_default().lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some((name, value)) = trimmed.split_once(':')
            && name.trim().eq_ignore_ascii_case(beta_header)
        {
            let combined = append_beta_token(value, RESUMPTION_BETA);
            lines.push(format!("{beta_header}: {combined}"));
            merged_beta = true;
        } else {
            lines.push(trimmed.to_owned());
        }
    }
    if !merged_beta {
        lines.push(format!("{beta_header}: {RESUMPTION_BETA}"));
    }
    lines.join("\n")
}

fn append_beta_token(existing: &str, token: &str) -> String {
    let mut names: Vec<&str> = Vec::new();
    for part in existing.split(',').chain([token]) {
        let part = part.trim();
        if !part.is_empty() && !names.iter().any(|seen| seen.eq_ignore_ascii_case(part)) {
            names.push(part);
        }
    }
    names.join(",")
}

/// Applies the `resumption-2026-10-08` beta header to `launch.env_set` when enabled.
pub(super) fn apply_beta_header(launch: &mut crate::process::Launch) {
    let existing_pos = launch.env_set.iter().position(|(key, _)| {
        key.to_str()
            .is_some_and(|k| goat2_engine_api::process::env_name_matches(k, CUSTOM_HEADERS_ENV))
    });
    let inherited = std::env::var(CUSTOM_HEADERS_ENV).ok();
    let current = existing_pos
        .and_then(|idx| launch.env_set[idx].1.to_str().map(str::to_owned))
        .or(inherited);
    let merged = merge_resumption_beta_headers(current.as_deref());
    if let Some(idx) = existing_pos {
        launch.env_set[idx].1 = OsString::from(merged);
    } else {
        launch
            .env_set
            .push((OsString::from(CUSTOM_HEADERS_ENV), OsString::from(merged)));
    }
}

fn is_timeout_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "timeout_error",
        "server_timeout",
        "request timed out",
        "stream timed out",
        "gateway timeout",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn is_server_timeout(result: &Value) -> bool {
    let terminal = result.get("terminal_reason").and_then(Value::as_str);
    if matches!(
        terminal,
        Some("timeout" | "server_timeout" | "model_timeout" | "stream_timeout" | "request_timeout")
    ) {
        return true;
    }
    let status = result.get("api_error_status").and_then(Value::as_u64);
    if matches!(status, Some(408 | 504 | 524)) {
        return true;
    }
    let is_error = result.get("is_error").and_then(Value::as_bool) == Some(true)
        || result.get("subtype").and_then(Value::as_str) != Some("success");
    if !is_error {
        return false;
    }
    let result_timeout = result
        .get("result")
        .and_then(Value::as_str)
        .is_some_and(is_timeout_text);
    let errors_timeout = result
        .get("errors")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .any(is_timeout_text);
    result_timeout || errors_timeout
}

fn trigger_for(turn: &Turn, result: &Value) -> Option<ResumptionTrigger> {
    if turn.auth_failure
        || turn.billing_failure
        || turn.usage_limit
        || turn.refused
        || names_policy_refusal(result.get("stop_reason"))
        || is_billing_failure(result, turn.billing_failure)
    {
        return None;
    }
    if result.get("is_error").and_then(Value::as_bool) == Some(true)
        && result
            .get("result")
            .and_then(Value::as_str)
            .is_some_and(is_account_switch_refusal)
    {
        return None;
    }
    let stop = result
        .get("stop_reason")
        .and_then(Value::as_str)
        .or(turn.resumption.last_stop_reason.as_deref());
    let is_error = result.get("is_error").and_then(Value::as_bool) == Some(true);
    let status = result.get("api_error_status").and_then(Value::as_u64);
    if !is_error && status.is_none() {
        match stop {
            Some("pause_turn") => return Some(ResumptionTrigger::PauseTurn),
            Some("max_tokens") => return Some(ResumptionTrigger::MaxTokens),
            _ => {}
        }
    }
    is_server_timeout(result).then_some(ResumptionTrigger::ServerTimeout)
}

impl Inner {
    /// Whether opt-in same-turn resumption is enabled for this session.
    pub(super) fn same_turn_resumption_enabled(
        &self,
        launch_settings: &Map<String, Value>,
    ) -> bool {
        if self.bot_api_confined || self.strict_mcp_only_tools.is_some() {
            return false;
        }
        if let Some(raw) = self.launch_env(OPT_IN_ENV)
            && let Some(explicit) = parse_bool_env(&raw)
        {
            return explicit;
        }
        self.options.same_turn_resumption
            || launch_settings.get(OPT_IN_SETTING).and_then(Value::as_bool) == Some(true)
    }

    /// Continues the active turn in place when opted in and `result` ended on `pause_turn`,
    /// `max_tokens`, or a server timeout, up to [MAX_SAME_TURN_CONTINUATIONS] times.
    pub(super) fn continue_resumption(&self, state: &mut State, result: &Value) -> bool {
        if !self.same_turn_resumption_enabled(&state.launch_settings) {
            return false;
        }
        let chat = self.subagent_limit != Some(0)
            && self.strict_mcp_only_tools.is_none()
            && !self.bot_api_confined;
        let settled = state.lifecycle == Lifecycle::Reported
            && !(state.exited || state.shutting_down || state.stopping)
            && state.interrupt_request.is_none()
            && state.pending.is_empty();
        if !chat || !settled {
            return false;
        }
        let Some(turn) = state.turn.as_mut() else {
            return false;
        };
        let eligible = turn.prompt_started
            && !turn.interrupted
            && !turn.steered
            && !turn.empty.stop_asked
            && turn.tools.is_empty();
        let Some(trigger) = eligible.then(|| trigger_for(turn, result)).flatten() else {
            return false;
        };
        let Some(prompt) = turn.prompt_uuid.clone() else {
            return false;
        };
        let turn_id = turn.id.clone();
        if turn.resumption.earlier.len() >= MAX_SAME_TURN_CONTINUATIONS {
            turn.resumption.restore_stitch(&mut turn.held_text);
            self.note_resumption_cap(state, &turn_id);
            return false;
        }
        let uuid = util::uuid();
        if !self.write(&protocol::user_message(
            json!(CONTINUE_PROMPT),
            Some(&uuid),
            None,
        )) {
            return false;
        }
        tracing::info!(
            thread = %self.thread_id,
            attempt = turn.resumption.earlier.len() + 1,
            ?trigger,
            "Claude stopped mid-turn; requesting same-turn continuation"
        );
        // Carry any held assistant text into the stitch anchor so the resumed segment stitches into
        // the same logical assistant message item instead of splitting into separate bubbles.
        if let Some((item_id, prefix)) = turn.held_text.take() {
            turn.resumption.stitch = Some(StitchAnchor {
                item_id,
                prefix,
                bound_stream: None,
            });
        } else if turn.resumption.stitch.is_none()
            && result.get("is_error").and_then(Value::as_bool) != Some(true)
            && let Some(text) = result
                .get("result")
                .and_then(Value::as_str)
                .filter(|t| !t.trim().is_empty())
        {
            turn.resumption.stitch = Some(StitchAnchor {
                item_id: format!("{turn_id}:result"),
                prefix: text.to_owned(),
                bound_stream: None,
            });
        }
        turn.resumption.earlier.push(prompt);
        turn.resumption.last_stop_reason = None;
        turn.resumption.result = Some(result.clone());
        turn.prompt_uuid = Some(uuid);
        turn.prompt_started = false;
        true
    }

    /// Claude will not run the pending same-turn continuation `uuid`: restore any stitched prefix
    /// and settle with the held result (or wait for any outstanding steer).
    pub(super) fn drop_resumption(&self, state: &mut State, uuid: &str) -> bool {
        let Some(result) = state
            .turn
            .as_mut()
            .filter(|turn| turn.prompt_uuid.as_deref() == Some(uuid) && !turn.prompt_started)
            .and_then(|turn| {
                let res = turn.resumption.result.take()?;
                turn.resumption.restore_stitch(&mut turn.held_text);
                Some(res)
            })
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
        turn.prompt_started = true;
        if Self::steers_outstanding(turn) {
            turn.held_result = Some(result);
            turn.absorbed_result = true;
        }
        true
    }

    /// Claude exited before starting a pending same-turn continuation: restore stitched text and
    /// settle cleanly with the held result.
    pub(super) fn end_unstarted_resumption(&self, state: &mut State) {
        if let Some(turn) = state.turn.as_mut()
            && !turn.prompt_started
            && !turn.interrupted
            && turn.steers.is_empty()
            && let Some(result) = turn.resumption.result.take()
        {
            turn.resumption.restore_stitch(&mut turn.held_text);
            self.finish(state, &result);
        }
    }

    fn note_resumption_cap(&self, state: &mut State, turn_id: &str) {
        let id = format!("{turn_id}:same-turn-resumption-cap");
        let item = self.item(
            state,
            turn_id,
            &id,
            None,
            TurnItemStatus::Completed,
            TurnItemBody::SystemNotice {
                message: CAP_NOTICE.to_owned(),
                severity: Some(goat2_contracts::NoticeSeverity::Warning),
            },
        );
        self.complete(state, turn_id, item, None);
    }
}

#[cfg(all(test, unix))]
#[path = "resumption_tests.rs"]
mod tests;
