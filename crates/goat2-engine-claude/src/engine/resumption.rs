//! Opt-in same-turn continuation for Claude streaming turns stopped on `pause_turn`, server
//! timeout, or `max_tokens`.
//!
//! When opted in (`ClaudeEngineOptions::same_turn_resumption`, `GOAT_CLAUDE_SAME_TURN_RESUMPTION`,
//! or `--settings {"sameTurnResumption": true}`), the session advertises the
//! `resumption-2026-10-08` beta via `ANTHROPIC_CUSTOM_HEADERS` and stitches up to
//! [MAX_SAME_TURN_CONTINUATIONS] automatic continuations into one logical assistant turn.
//!
//! Note: Claude Code's `--input-format stream-json` stdin protocol only starts a continuation turn
//! in response to an incoming `user` frame (unlike direct HTTP Messages API calls), so each
//! in-turn continuation writes an ungated continuation user frame and stitches the resulting
//! deltas and assistant snapshot onto the original item id.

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
    /// Streamed text accumulated in the current segment before an `assistant` snapshot arrives
    /// (preserves partial text across mid-stream timeouts that never emit a snapshot).
    streamed_text: Option<(String, String)>,
    /// Set when the 3-continuation cap is reached so `finish()` emits the warning after the answer.
    cap_reached: bool,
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

    pub(super) fn take_cap_reached(&mut self) -> bool {
        std::mem::take(&mut self.cap_reached)
    }

    /// Maps a live `text_delta` onto the stitched item id when continuing an existing text block,
    /// and (only when resumption is enabled) accumulates the streamed text so a mid-stream timeout
    /// without a snapshot is still stitched across continuations.
    pub(super) fn on_stream_text_delta(
        &mut self,
        message_id: &str,
        index: u64,
        text: &str,
        prompt_started: bool,
        resumption_enabled: bool,
    ) -> String {
        let item_id = if prompt_started && let Some(anchor) = self.stitch.as_mut() {
            match &anchor.bound_stream {
                None => {
                    anchor.bound_stream = Some((message_id.to_owned(), index));
                    anchor.item_id.clone()
                }
                Some((bound_msg, bound_idx)) if bound_msg == message_id && *bound_idx == index => {
                    anchor.item_id.clone()
                }
                Some(_) => format!("{message_id}:{index}"),
            }
        } else {
            format!("{message_id}:{index}")
        };
        if resumption_enabled && prompt_started && !text.is_empty() {
            match self.streamed_text.as_mut() {
                Some((id, buf)) if *id == item_id => buf.push_str(text),
                _ => self.streamed_text = Some((item_id.clone(), text.to_owned())),
            }
        }
        item_id
    }

    /// Stitches continuation text onto the carried anchor when present (only for the turn's own
    /// started prompt, never for an unrelated background wake).
    pub(super) fn take_stitch_for_text(
        &mut self,
        text: &str,
        prompt_started: bool,
    ) -> Option<(String, String)> {
        if !prompt_started {
            return None;
        }
        self.streamed_text = None;
        let mut anchor = self.stitch.take()?;
        anchor.prefix.push_str(text);
        Some((anchor.item_id, anchor.prefix))
    }

    /// Drops delta accumulation once an authoritative assistant snapshot or tool call arrives.
    pub(super) fn clear_streamed_text(&mut self) {
        self.streamed_text = None;
    }

    /// Restores any carried stitch anchor (plus any trailing deltas on that same item id) back to
    /// `held_text` when `held_text` is empty. Never promotes unanchored delta-only text into a
    /// completed item (leaving interrupted/failed streams to the host), and preserves the anchor
    /// when `held_text` currently holds unrelated pre-continuation wake text.
    pub(super) fn restore_stitch(&mut self, held_text: &mut Option<(String, String)>) {
        let trailing = self.streamed_text.take();
        if held_text.is_none()
            && let Some(mut anchor) = self.stitch.take()
        {
            if let Some((stream_id, delta)) = trailing
                && stream_id == anchor.item_id
            {
                anchor.prefix.push_str(&delta);
            }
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
/// value, preserving all other headers, coalescing duplicate `anthropic-beta` lines, and
/// deduplicating beta tokens case-insensitively.
pub(crate) fn merge_resumption_beta_headers(existing: Option<&str>) -> String {
    let beta_header = goat2_engine_api::ANTHROPIC_BETA_HEADER;
    let mut lines: Vec<String> = Vec::new();
    let mut beta_tokens: Vec<String> = Vec::new();
    let mut beta_slot: Option<usize> = None;
    for raw_line in existing.unwrap_or_default().lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some((name, value)) = trimmed.split_once(':')
            && name.trim().eq_ignore_ascii_case(beta_header)
        {
            if beta_slot.is_none() {
                beta_slot = Some(lines.len());
                lines.push(String::new());
            }
            for part in value.split(',') {
                let part = part.trim();
                if !part.is_empty() && !beta_tokens.iter().any(|t| t.eq_ignore_ascii_case(part)) {
                    beta_tokens.push(part.to_owned());
                }
            }
        } else {
            lines.push(trimmed.to_owned());
        }
    }
    if !beta_tokens
        .iter()
        .any(|t| t.eq_ignore_ascii_case(RESUMPTION_BETA))
    {
        beta_tokens.push(RESUMPTION_BETA.to_owned());
    }
    let header_line = format!("{beta_header}: {}", beta_tokens.join(","));
    match beta_slot {
        Some(idx) => lines[idx] = header_line,
        None => lines.push(header_line),
    }
    lines.join("\n")
}

/// Applies the `resumption-2026-10-08` beta header to `launch.env_set` when enabled. Updates the
/// last matching `ANTHROPIC_CUSTOM_HEADERS` entry (matching child-process last-wins semantics).
pub(super) fn apply_beta_header(launch: &mut crate::process::Launch) {
    let existing_pos = launch.env_set.iter().rposition(|(key, _)| {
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
        let eligible =
            turn.prompt_started && !turn.interrupted && !turn.steered && !turn.empty.stop_asked;
        let Some(trigger) = eligible.then(|| trigger_for(turn, result)).flatten() else {
            return false;
        };
        // `pause_turn` may stop while server-side tools (`server_tool_use`) are still awaiting
        // results; keep those rows open across the continuation, while disallowing open client tools.
        let tools_ok = match trigger {
            ResumptionTrigger::PauseTurn => turn.tools.values().all(|call| call.is_server_tool),
            ResumptionTrigger::MaxTokens | ResumptionTrigger::ServerTimeout => {
                turn.tools.is_empty()
            }
        };
        if !tools_ok {
            return false;
        }
        let Some(prompt) = turn.prompt_uuid.clone() else {
            return false;
        };
        let turn_id = turn.id.clone();
        if turn.resumption.earlier.len() >= MAX_SAME_TURN_CONTINUATIONS {
            turn.resumption.restore_stitch(&mut turn.held_text);
            turn.resumption.cap_reached = true;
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
        // Carry held assistant text OR delta-only streamed text (mid-stream timeout before an
        // assistant snapshot) into the stitch anchor, resetting `bound_stream` for the next segment.
        // If an earlier text block is already in `held_text` while a later block timed out
        // mid-stream, flush the earlier block as Commentary and anchor the timed-out block.
        let both_blocks = state.turn.as_ref().is_some_and(|t| {
            t.held_text.is_some()
                && t.resumption
                    .streamed_text
                    .as_ref()
                    .is_some_and(|(_, d)| !d.trim().is_empty())
        });
        if both_blocks {
            self.flush_text(state, AssistantMessagePhase::Commentary);
        }
        let Some(turn) = state.turn.as_mut() else {
            return true;
        };
        let streamed = turn.resumption.streamed_text.take();
        if let Some((item_id, prefix)) = turn.held_text.take() {
            turn.resumption.stitch = Some(StitchAnchor {
                item_id,
                prefix,
                bound_stream: None,
            });
        } else if let Some((stream_id, delta)) = streamed {
            if let Some(anchor) = turn.resumption.stitch.as_mut() {
                if stream_id == anchor.item_id {
                    anchor.prefix.push_str(&delta);
                }
                anchor.bound_stream = None;
            } else if !delta.trim().is_empty() {
                turn.resumption.stitch = Some(StitchAnchor {
                    item_id: stream_id,
                    prefix: delta,
                    bound_stream: None,
                });
            }
        } else if let Some(anchor) = turn.resumption.stitch.as_mut() {
            anchor.bound_stream = None;
        } else if result.get("is_error").and_then(Value::as_bool) != Some(true)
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
    /// settle cleanly with the held result (preserving `FinalAnswer` phase before exit flush).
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

    pub(super) fn note_resumption_cap(&self, state: &mut State, turn_id: &str) {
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
