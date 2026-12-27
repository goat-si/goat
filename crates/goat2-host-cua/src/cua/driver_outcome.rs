//! Port of v1 apps/server/src/cua/ComputerUseDriverOutcome.ts @ 916b5ccc1b2: what a driver reply
//! says about whether input went out.
//!
//! markUnverified runs on each driver reply in CuaDriver::call_envelope (v1 ran it in its lease
//! proxy). Left out, with why: endForDriverExit is a re-export of ComputerUseDriverExit, outside
//! this slice. The unappliedInput diagnostic is
//! dropped as in action_outcome.rs.
//!
//! The message is the JSON-RPC envelope v1 reads: { result?, error?, status? }, where status is
//! "not_started" or "unknown_outcome" when GOAT itself refused or lost the call.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value};

use super::action_outcome::{
    ActionOutcomeInput, ActionOutcomeSafety, DriverToolResult, EffectKind, OutcomeStatus,
    PRE_DISPATCH_CODES, RefusalCategory, RetryClass, action_result_from_driver,
    classify_action_outcome, classify_computer_use_action_outcome,
};
use super::lease_messages::is_read_only_call;
pub use super::terminal::TerminalReason as Terminal;

const STALL_CODE: &str = "capture_backend_stalled";
// The driver's refusal once native capture is off (cua-driver platform-macos capture.rs).
#[allow(
    clippy::expect_used,
    reason = "literal pattern; tests force it to compile"
)]
static STALL_MESSAGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"capture_backend_stalled: [0-9]+ earlier native captures never completed")
        .expect("valid regex")
});

#[cfg(test)]
mod tests {
    #[test]
    fn stall_message_pattern_compiles() {
        std::sync::LazyLock::force(&super::STALL_MESSAGE);
    }
}

/// Whether a driver reply says its native screen capture is stuck until the driver restarts. Only
/// an error's code, reason or message counts: a window can show the word in its own text.
pub fn capture_stalled(line: &str) -> bool {
    if !line.contains(STALL_CODE) {
        return false;
    }
    let Ok(message) = serde_json::from_str::<Value>(line) else {
        return false;
    };
    let error = message.get("error").filter(|v| v.is_object());
    let result = message.get("result").filter(|v| v.is_object());
    if error.is_none() && result.and_then(|v| v.get("isError")) != Some(&Value::Bool(true)) {
        return false;
    }
    let structured = error
        .and_then(|v| v.get("data"))
        .filter(|v| !v.is_null())
        .or_else(|| result.and_then(|v| v.get("structuredContent")))
        .filter(|v| v.is_object());
    if structured
        .and_then(|v| v.get("code"))
        .and_then(Value::as_str)
        == Some(STALL_CODE)
    {
        return true;
    }
    let matches = |v: &Value| v.as_str().is_some_and(|s| STALL_MESSAGE.is_match(s));
    structured
        .and_then(|v| v.get("reason"))
        .is_some_and(matches)
        || error.and_then(|v| v.get("message")).is_some_and(matches)
        || result
            .and_then(|v| v.get("content"))
            .and_then(Value::as_array)
            .is_some_and(|blocks| {
                blocks
                    .iter()
                    .any(|v| v.is_object() && v.get("text").is_some_and(matches))
            })
}

pub fn driver_screen_locked(message: &Value) -> bool {
    let error = message.get("error").filter(|v| v.is_object());
    let result = message.get("result").filter(|v| v.is_object());
    let raw = if let Some(error) = error {
        error.get("data")
    } else {
        result.and_then(|v| v.get("structuredContent"))
    };
    let Some(raw) = raw.filter(|v| v.is_object()) else {
        return false;
    };
    let code = if let Some(refusal) = raw.get("refusal").filter(|v| v.is_object()) {
        refusal.get("code")
    } else {
        raw.get("code")
    };
    code.and_then(Value::as_str) == Some("screen_locked")
        && (raw.get("effect").is_none() || str_of(raw.get("effect")) == Some("refused"))
        && (error.is_some()
            || result.and_then(|v| v.get("isError")) == Some(&Value::Bool(true))
            || str_of(raw.get("effect")) == Some("refused")
            || str_of(raw.get("status")) == Some("refused"))
}

fn str_of(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str)
}
fn record(value: Option<&Value>) -> Option<&Map<String, Value>> {
    value.and_then(Value::as_object)
}
/// v1 "x == null": absent or JSON null.
fn nullish(value: Option<&Value>) -> bool {
    value.is_none_or(Value::is_null)
}
fn is_true(value: Option<&Value>) -> bool {
    value == Some(&Value::Bool(true))
}

/// The driver's own word that nothing went out, on refusals that carry no effect: bring_to_front's
/// pre-checks (activated and request_accepted false) and a paste kept out of browser chrome.
fn says_not_sent(structured: &Map<String, Value>) -> bool {
    let is_false = |key: &str| structured.get(key) == Some(&Value::Bool(false));
    is_false("dispatched")
        || is_false("delivered")
        || (is_false("activated") && is_false("request_accepted"))
}

/// v1 ComputerUseRefusalDetail (contracts/cua.ts), with ComputerUseControlEnd's literals.
pub const REFUSAL_DETAILS: &[&str] = &[
    "save_panel_restricted",
    "security_prompt",
    "pointer_busy",
    "target_busy",
    "invalid_target",
    "control_idle",
    "app_not_approved",
    "app_not_allowed",
    "desktop_not_approved",
    "foreground_not_approved",
    "desktop_capture_off",
    "waiting_for_human",
    "private_mode",
    "screen_locked",
    "expired",
    "revoked",
    "replaced",
    "disabled",
    "unauthorized",
    "stopped",
    "stopped_all",
    "lost",
    "reconnecting",
    "transport_lost",
    "helper_restarted",
    "helper_refused",
    "helper_unsupported",
    "wrong_display",
    "screen_shared",
    "app_busy",
    "token_first",
    "pointer_locked",
    "capture_hide_unconfirmed",
    "automation_not_allowed",
    "automation_pending",
    "outside_manifest",
    "blocked_url",
    "confirmation_required",
    "consent_required",
    "approval_required",
    "interactive_auth_required",
    "requires_user_approval",
    "accessibility_denied",
    "screen_recording_denied",
    "automation_denied",
    "screenshot_required",
    "foreground_user_active",
    "permissions_pending",
    "window_moving",
    "stale_snapshot",
    "hit_test_unstable",
    "temporary_unavailable",
    "session_cleanup_pending",
    "aborted_by_user",
    "input_cancelled",
    "computer_denylist_refused",
    "hard_denied_app",
    "inter_field_fresh_view_blocked",
    "linux-hyprland-plugin-abi",
    "linux_hyprland_plugin_abi",
    "session_revoked",
    "unauthorized_peer",
    "lease_root_unavailable",
    "capture_masking_unavailable",
    "unsupported_platform",
    "unrestricted_disabled",
    "action_outcome_mismatch",
    "typed_output_mismatch",
];

pub fn refusal_detail(value: Option<&Value>) -> Option<&'static str> {
    let value = str_of(value)?;
    REFUSAL_DETAILS.iter().copied().find(|d| *d == value)
}

/// JSON-RPC errors a server raises before it runs anything: parse, request, method, params.
const PRE_DISPATCH_RPC_ERRORS: &[f64] = &[-32700.0, -32600.0, -32601.0, -32602.0];
const POSSIBLE_COMMIT_DRIVER_CODES: &[&str] = &[
    "tool_call_cancelled",
    "tool_call_abandoned",
    "tool_call_timeout",
];

// A script's call log names tools without their arguments, so menu_bar_extras there may have acted.
fn read_tool(tool: Option<&Value>) -> bool {
    is_read_only_call(str_of(tool), None)
}

/// Whether a run_script reply's call log shows it sent no input: every driver call it lists is a
/// read. A call cut off by the script's wall time ("timeout") or a log that left calls out may
/// have sent some, and a reply without a log says nothing.
fn script_sent_nothing(structured: &Map<String, Value>) -> bool {
    let Some(calls) = structured.get("calls").and_then(Value::as_array) else {
        return false;
    };
    calls.iter().all(|call| {
        let Some(call) = call.as_object() else {
            return false;
        };
        str_of(call.get("code")) != Some("timeout")
            && nullish(call.get("driver_calls_omitted"))
            && (nullish(call.get("tool")) || read_tool(call.get("tool")))
            && call
                .get("driver_calls")
                .and_then(Value::as_array)
                .is_some_and(|each| {
                    each.iter()
                        .all(|e| e.is_object() && read_tool(e.get("tool")))
                })
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DriverReplyEvidence {
    pub terminal: Option<Terminal>,
    pub read: bool,
    pub empty_script_log: bool,
    pub script_may_have_input: bool,
    pub successful_read: bool,
    pub prior_commit: bool,
    pub refused_before_dispatch: bool,
    pub effect_started: bool,
}

fn calls_len(value: &Map<String, Value>) -> Option<usize> {
    value.get("calls").and_then(Value::as_array).map(Vec::len)
}

pub fn driver_reply_evidence(
    tool: Option<&str>,
    message: &Value,
    args: Option<&Value>,
) -> DriverReplyEvidence {
    let result = record(message.get("result"));
    let error = record(message.get("error"));
    let status = str_of(message.get("status"));
    let fields: Vec<&Map<String, Value>> = [
        record(result.and_then(|r| r.get("structuredContent"))),
        error,
        record(error.and_then(|e| e.get("data"))),
    ]
    .into_iter()
    .flatten()
    .collect();
    let logs: Vec<&Map<String, Value>> = fields
        .iter()
        .copied()
        .filter(|v| v.contains_key("calls"))
        .collect();
    let read = is_read_only_call(tool, args)
        || (tool == Some("run_script")
            && status != Some("unknown_outcome")
            && logs.iter().any(|v| calls_len(v).is_some_and(|n| n > 0))
            && logs.iter().all(|v| script_sent_nothing(v)));
    let has_code = |code: &str| {
        fields.iter().any(|v| {
            str_of(v.get("code")) == Some(code)
                || str_of(record(v.get("refusal")).and_then(|r| r.get("code"))) == Some(code)
        })
    };
    let has_person_stop = fields.iter().any(|v| {
        v.get("personStop")
            .is_some_and(|p| !p.is_null() && *p != Value::Bool(false))
    });
    let failure = error.is_some()
        || is_true(result.and_then(|r| r.get("isError")))
        || has_person_stop
        || status == Some("unknown_outcome")
        || status == Some("not_started");
    let successful_read = read && !failure;
    let started = fields
        .iter()
        .any(|v| v.get("effect").is_some() && str_of(v.get("effect")) != Some("refused"));
    let marked = fields
        .iter()
        .any(|v| is_true(record(v.get("safety")).and_then(|s| s.get("possibleCommit"))));
    let refused = fields.iter().any(|v| {
        str_of(v.get("effect")) == Some("refused") || str_of(v.get("status")) == Some("refused")
    });
    let terminal = if successful_read {
        None
    } else if has_person_stop || has_code("stopped_by_person") {
        Some(Terminal::StoppedByPerson)
    } else if has_code("screen_locked") {
        Some(Terminal::ScreenLocked)
    } else {
        None
    };
    let refused_before_dispatch = !started
        && !marked
        && status != Some("unknown_outcome")
        && (status == Some("not_started") || refused || failure);
    DriverReplyEvidence {
        terminal,
        read,
        empty_script_log: tool == Some("run_script")
            && !logs.is_empty()
            && logs.iter().all(|v| calls_len(v) == Some(0)),
        script_may_have_input: tool == Some("run_script")
            && logs.iter().any(|v| !script_sent_nothing(v)),
        successful_read,
        prior_commit: marked && !successful_read,
        refused_before_dispatch,
        effect_started: (marked && !successful_read)
            || (!read
                && (started
                    || status == Some("unknown_outcome")
                    || (terminal.is_some() && !refused_before_dispatch))),
    }
}

/// The safety a reply already carries, as GOAT marked it on an earlier pass.
fn marked_safety(message: &Value) -> Option<&Value> {
    if let Some(error) = record(message.get("error")) {
        return record(error.get("data")).and_then(|d| d.get("safety"));
    }
    record(message.get("result"))
        .and_then(|r| record(r.get("structuredContent")))
        .and_then(|s| s.get("safety"))
}

/// A write's outcome safety; a reply already marked as possibly committed keeps that mark.
pub fn driver_outcome_safety(
    tool: Option<&str>,
    message: &Value,
    args: Option<&Value>,
) -> ActionOutcomeSafety {
    let evidence = driver_reply_evidence(tool, message, args);
    let safety = classified_safety(tool, message, args, &evidence);
    if evidence.terminal.is_some() {
        return ActionOutcomeSafety {
            retry_class: RetryClass::Never,
            ..safety
        };
    }
    let marked = record(marked_safety(message));
    if !safety.possible_commit
        && !evidence.read
        && marked.is_some_and(|m| is_true(m.get("possibleCommit")))
    {
        classify_action_outcome(
            ActionOutcomeInput::new(EffectKind::Write, OutcomeStatus::Indeterminate)
                .dispatched(true),
        )
    } else {
        safety
    }
}

fn classify(
    effect: EffectKind,
    status: OutcomeStatus,
    dispatched: Option<bool>,
    category: Option<RefusalCategory>,
) -> ActionOutcomeSafety {
    classify_action_outcome(ActionOutcomeInput {
        effect,
        status,
        dispatched,
        refusal_category: category,
    })
}

fn classified_safety(
    tool: Option<&str>,
    message: &Value,
    args: Option<&Value>,
    evidence: &DriverReplyEvidence,
) -> ActionOutcomeSafety {
    let status = str_of(message.get("status"));
    let result = record(message.get("result"));
    let error = record(message.get("error"));
    let empty = Map::new();
    let raw = match error {
        Some(error) => record(error.get("data")).unwrap_or(&empty),
        None => record(result.and_then(|r| r.get("structuredContent"))).unwrap_or(&empty),
    };
    // The lease proxy's rule: an explicit effect outranks a refused status.
    let mut structured = raw.clone();
    if raw.get("effect").is_some() && str_of(raw.get("status")) == Some("refused") {
        structured.remove("status");
    }
    if evidence.terminal.is_some() {
        let effect = if evidence.read && !evidence.prior_commit {
            EffectKind::Read
        } else {
            EffectKind::Write
        };
        let status = if evidence.effect_started {
            OutcomeStatus::Indeterminate
        } else {
            OutcomeStatus::Refused
        };
        return ActionOutcomeSafety {
            retry_class: RetryClass::Never,
            ..classify(
                effect,
                status,
                Some(evidence.effect_started),
                Some(RefusalCategory::Terminal),
            )
        };
    }
    let effect =
        if evidence.read || (evidence.empty_script_log && status != Some("unknown_outcome")) {
            EffectKind::Read
        } else {
            EffectKind::Write
        };
    if status == Some("unknown_outcome") && effect == EffectKind::Write {
        return classify(effect, OutcomeStatus::Indeterminate, Some(true), None);
    }
    if evidence.script_may_have_input {
        return classify(
            EffectKind::Write,
            OutcomeStatus::Indeterminate,
            Some(true),
            None,
        );
    }
    if effect == EffectKind::Write
        && (str_of(structured.get("effect")) == Some("unverifiable")
            || structured.get("readback_available") == Some(&Value::Bool(false))
            || structured.get("readback_unreadable") == Some(&Value::Bool(true))
            || str_of(structured.get("post_action_readback")) == Some("unreadable"))
    {
        return classify(effect, OutcomeStatus::Indeterminate, Some(true), None);
    }
    let effect_absent = structured.get("effect").is_none();
    let absent_or_refused = effect_absent || str_of(structured.get("effect")) == Some("refused");
    let rpc_failed = error.is_some() || is_true(result.and_then(|r| r.get("isError")));
    // GOAT's own refusal (ComputerUseLeaseResponses refusal) names its detail and sent nothing.
    if let Some(detail) = refusal_detail(structured.get("detail"))
        && structured.contains_key("refused")
        && absent_or_refused
        && (status == Some("not_started") || rpc_failed)
    {
        return refusal_safety(detail, tool, args);
    }
    if status == Some("not_started") {
        return classify(effect, OutcomeStatus::Refused, Some(false), None);
    }
    let failed = rpc_failed || status == Some("unknown_outcome");
    let refusal_code = match record(structured.get("refusal")) {
        Some(refusal) => refusal.get("code"),
        None => structured.get("code"),
    };
    if absent_or_refused
        && str_of(refusal_code).is_some_and(|c| {
            matches!(
                crate::cua::refusal_routing::classify_driver_refusal_code(c),
                Some(crate::cua::refusal_routing::StructuredDriverRefusal::PointerBusy)
            )
        })
    {
        return classify(
            effect,
            OutcomeStatus::Refused,
            Some(false),
            Some(RefusalCategory::Transient),
        );
    }
    if matches!(
        str_of(refusal_code),
        Some(
            "user_interacting"
                | "user_actively_typing"
                | "recent_hid_keydown_would_misdirect"
                | "foreground_user_active"
                | "desktop_busy"
                | "desktop_lease_unavailable"
        )
    ) && absent_or_refused
        && (failed
            || str_of(structured.get("effect")) == Some("refused")
            || str_of(structured.get("status")) == Some("refused"))
    {
        return classify(
            effect,
            OutcomeStatus::Refused,
            Some(false),
            Some(RefusalCategory::Reobserve),
        );
    }
    if effect == EffectKind::Read && !failed {
        return classify(effect, OutcomeStatus::Completed, None, None);
    }
    let code = str_of(structured.get("code"));
    if str_of(structured.get("effect")) == Some("unknown")
        || code.is_some_and(|c| POSSIBLE_COMMIT_DRIVER_CODES.contains(&c))
    {
        let status = if code == Some("tool_call_timeout") {
            OutcomeStatus::TimedOut
        } else {
            OutcomeStatus::Indeterminate
        };
        return classify(effect, status, Some(true), None);
    }
    // The driver's own word that nothing went out, without an effect to outrank it.
    if effect_absent && says_not_sent(&structured) {
        return classify(
            effect,
            OutcomeStatus::Refused,
            Some(false),
            Some(RefusalCategory::Reobserve),
        );
    }
    if let Some(error) = error
        && effect_absent
        && error
            .get("code")
            .and_then(Value::as_f64)
            .is_some_and(|c| PRE_DISPATCH_RPC_ERRORS.contains(&c))
    {
        return classify(
            effect,
            OutcomeStatus::Refused,
            Some(false),
            Some(RefusalCategory::FixInput),
        );
    }
    let structured = Value::Object(structured);
    classify_computer_use_action_outcome(
        &action_result_from_driver(&DriverToolResult {
            tool,
            is_error: failed,
            text: "",
            structured: &structured,
        }),
        Some(effect),
    )
}

/// Whether the driver refused a write before sending any of it, so it never reached the app.
pub fn driver_refused(tool: Option<&str>, message: &Value, args: Option<&Value>) -> bool {
    driver_outcome_safety(tool, message, args)
        .code
        .starts_with("write_refused_")
}

/// What a GOAT refusal asks the agent to do next; unlisted details wait for a person or GOAT.
fn refusal_category(detail: &str) -> RefusalCategory {
    match detail {
        "target_busy"
        | "app_busy"
        | "invalid_target"
        | "wrong_display"
        | "app_not_approved"
        | "screenshot_required"
        | "stale_snapshot" => RefusalCategory::Reobserve,
        "capture_hide_unconfirmed"
        | "pointer_busy"
        | "window_moving"
        | "hit_test_unstable"
        | "temporary_unavailable"
        | "session_cleanup_pending"
        | "permissions_pending" => RefusalCategory::Transient,
        "foreground_not_approved"
        | "desktop_capture_off"
        | "screen_shared"
        | "token_first"
        | "pointer_locked" => RefusalCategory::FixInput,
        _ => RefusalCategory::Terminal,
    }
}

/// A call GOAT refused before it reached the driver: nothing was sent.
pub fn refusal_safety(
    detail: &str,
    tool: Option<&str>,
    args: Option<&Value>,
) -> ActionOutcomeSafety {
    let effect = if is_read_only_call(tool, args) {
        EffectKind::Read
    } else {
        EffectKind::Write
    };
    classify(
        effect,
        OutcomeStatus::Refused,
        Some(false),
        Some(refusal_category(detail)),
    )
}

/// v1 UNVERIFIED_INPUT_NOTE (ComputerUseDriverOutcome.ts:51-52).
pub const UNVERIFIED_INPUT_NOTE: &str = "GOAT: this input was already sent when the driver reported the error, so it may have acted. Do not resend it unchanged; observe the window before retrying.";

/// Codes the pinned Linux driver answers with `effect: "none"` only when it refused before any
/// input left (goat-cu platform-linux): `foreground_unavailable` (input/foreground.rs, the
/// activation check or a text plan refused before the body runs; a stop after keys is rewrapped
/// without the code), `element_bounds_unavailable` (tools/click.rs, unusable bounds before the
/// click) and `stale_element_token` (the observed AT-SPI object is gone).
const NONE_EFFECT_NOT_SENT_CODES: &[&str] = &[
    "foreground_unavailable",
    "element_bounds_unavailable",
    "stale_element_token",
];

/// Brings the pinned Linux driver's off-contract `effect: "none"` into the contract's
/// `ActionEffect` before anything reads the reply. GOAT reads any effect other than `refused` as
/// input that started, so "none" made refusals that sent nothing look possibly committed. It becomes
/// `refused` only for [NONE_EFFECT_NOT_SENT_CODES]; every other "none" site may follow input
/// (`foreground_timeout` after a worker that may have sent keys, `option_not_found` after the combo
/// was opened, `close_window_failed` after the close request, `background_pointer_failed` after a
/// real pointer dispatch), so it becomes `unverifiable`. The driver's word stays in `driver_effect`.
pub fn normalize_driver_effect(structured: &mut Value) {
    let Some(map) = structured.as_object_mut() else {
        return;
    };
    if activation_proven(map) {
        map.insert("effect".into(), Value::String("confirmed".into()));
        return;
    }
    if str_of(map.get("effect")) != Some("none") {
        return;
    }
    let code = record(map.get("refusal"))
        .and_then(|r| str_of(r.get("code")))
        .or_else(|| str_of(map.get("code")));
    let effect = if code.is_some_and(|c| NONE_EFFECT_NOT_SENT_CODES.contains(&c)) {
        "refused"
    } else {
        "unverifiable"
    };
    map.insert("driver_effect".into(), Value::String("none".into()));
    map.insert("effect".into(), Value::String(effect.into()));
}

/// The pinned macOS driver checks a `bring_to_front` itself and says so with `status: "activated"`,
/// `activated: true` and a `bring_to_front_*_verified` code, but sends no `effect`. An effect it does
/// send always wins.
fn activation_proven(reply: &Map<String, Value>) -> bool {
    !reply.contains_key("effect")
        && str_of(reply.get("status")) == Some("activated")
        && is_true(reply.get("activated"))
        && str_of(reply.get("code"))
            .is_some_and(|code| code.starts_with("bring_to_front_") && code.ends_with("_verified"))
}

fn active_sheet_is_well_formed(sheet: Option<&Value>) -> bool {
    let Some(sheet) = sheet.and_then(Value::as_object) else {
        return false;
    };
    let pid = sheet.get("pid").and_then(Value::as_u64).unwrap_or(0);
    let window = sheet.get("window_id").and_then(Value::as_u64).unwrap_or(0);
    let parent = sheet
        .get("parent_window_id")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    pid > 0 && window > 0 && parent > 0 && window != parent
}

/// Validates the sheet metadata after the driver has replied. goat.7 includes an explicit
/// `effect: "confirmed"`, so this check cannot live only in `normalize_driver_effect`.
pub(crate) fn sanitize_bring_to_front_envelope(
    envelope: &mut Value,
    bound_pid: u64,
    bound_window_id: u64,
) -> bool {
    let Some(structured) = envelope
        .get_mut("result")
        .and_then(Value::as_object_mut)
        .and_then(|result| result.get_mut("structuredContent"))
        .and_then(Value::as_object_mut)
    else {
        return false;
    };
    // A reply without a code stands on its explicit effect. A code that is there must be a verified one.
    let no_code = !structured.contains_key("code");
    let code = structured
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let verified_code = code.starts_with("bring_to_front_") && code.ends_with("_verified");
    let with_sheet_code = code == "bring_to_front_exact_window_verified_with_sheet";
    let explicit_effect = structured
        .get("effect")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if matches!(explicit_effect.as_deref(), Some("partial" | "refused")) {
        return false;
    }
    let sheet = structured
        .get("active_sheet")
        .filter(|sheet| !sheet.is_null());
    let sheet_valid = match sheet {
        Some(sheet) if active_sheet_is_well_formed(Some(sheet)) => {
            let Some(object) = sheet.as_object() else {
                return false;
            };
            let window = object.get("window_id").and_then(Value::as_u64).unwrap_or(0);
            let parent = object
                .get("parent_window_id")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            window == bound_window_id || parent == bound_window_id
        }
        Some(_) => false,
        None => !with_sheet_code,
    };
    let identity_valid = verified_code || with_sheet_code || no_code;
    // What the reply does say must fit an activation of the bound window.
    let fits_bound_window = structured
        .get("status")
        .is_none_or(|status| status.as_str() == Some("activated"))
        && structured
            .get("pid")
            .is_none_or(|pid| pid.as_u64() == Some(bound_pid))
        && structured
            .get("window_id")
            .is_none_or(|window| window.as_u64() == Some(bound_window_id));
    let activation_valid = if with_sheet_code {
        structured.get("status").and_then(Value::as_str) == Some("activated")
            && structured.get("activated") == Some(&Value::Bool(true))
            && structured.get("pid").and_then(Value::as_u64) == Some(bound_pid)
            && structured.get("window_id").and_then(Value::as_u64) == Some(bound_window_id)
    } else if verified_code {
        structured
            .get("activated")
            .is_none_or(|activated| activated == &Value::Bool(true))
            && fits_bound_window
    } else {
        explicit_effect.as_deref() == Some("confirmed")
            && structured.get("activated") == Some(&Value::Bool(true))
            && fits_bound_window
    };
    let effect_valid = if with_sheet_code {
        explicit_effect.as_deref() == Some("confirmed")
    } else {
        explicit_effect
            .as_deref()
            .is_none_or(|effect| effect == "confirmed")
    };
    if identity_valid && activation_valid && effect_valid && sheet_valid {
        return false;
    }
    if let Some(effect) = structured.get("effect").cloned() {
        structured.insert("driver_effect".into(), effect);
    }
    structured.insert("effect".into(), Value::String("unverifiable".into()));
    structured.insert(
        "host_validation".into(),
        Value::String(
            if !identity_valid {
                "invalid_activation_code"
            } else if !activation_valid {
                "invalid_activation_identity"
            } else if with_sheet_code && explicit_effect.as_deref() != Some("confirmed") {
                "missing_confirmed_effect"
            } else {
                "invalid_active_sheet"
            }
            .into(),
        ),
    );
    let safety_envelope = serde_json::json!({
        "result": {"structuredContent": structured.clone()}
    });
    let safety = driver_outcome_safety(Some("bring_to_front"), &safety_envelope, None);
    structured.insert("safety".into(), safety_value(&safety));
    true
}

pub(crate) fn active_sheet_targets_window(value: Option<&Value>, window_id: u64) -> Option<bool> {
    let sheet = value?.get("active_sheet")?.as_object()?;
    let window = sheet.get("window_id")?.as_u64()?;
    Some(window == window_id)
}

/// Whether the system took a `bring_to_front` request whose result the driver could not verify, as
/// it answers while a sheet or dialog of the app holds the focus.
pub(crate) fn activation_accepted_unverified(tool: &str, structured: Option<&Value>) -> bool {
    tool == "bring_to_front"
        && structured.and_then(Value::as_object).is_some_and(|reply| {
            is_true(reply.get("request_accepted"))
                && str_of(reply.get("code")).is_some_and(|code| {
                    code.starts_with("bring_to_front_") && code.ends_with("_unverified")
                })
        })
}

fn safety_value(safety: &ActionOutcomeSafety) -> Value {
    serde_json::to_value(safety).unwrap_or(Value::Null)
}

/// Port of v1 markUnverified (ComputerUseDriverOutcome.ts:313-375): the driver's reply with GOAT's
/// outcome safety, and with effect "unverifiable" added when an input error may have acted. v1
/// ran it in its lease proxy on every driver reply line; GOAT 2 runs it on the reply message in
/// CuaDriver::call_envelope (the desktop engine's only driver path), so a driver error after
/// dispatch reaches DesktopDriverReplies as unknown_outcome with effectStarted, never as a plain
/// failure. A success without structuredContent gets the safety as a text block (v1: Codex shows
/// a non-null structuredContent in place of every content block).
pub fn mark_unverified(tool: Option<&str>, message: Value, args: Option<&Value>) -> Value {
    let Some(tool) = tool else {
        return message;
    };
    let Value::Object(mut message) = message else {
        return message;
    };
    let read = is_read_only_call(Some(tool), args);
    let safety = driver_outcome_safety(Some(tool), &Value::Object(message.clone()), args);
    if let Some(Value::Object(error)) = message.get_mut("error") {
        let data = match error.remove("data") {
            None => Map::new(),
            Some(Value::Object(data)) => data,
            Some(raw) => Map::from_iter([("driverData".to_owned(), raw)]),
        };
        let note = !read && safety.possible_commit;
        if note && let Some(Value::String(text)) = error.get_mut("message") {
            text.push(' ');
            text.push_str(UNVERIFIED_INPUT_NOTE);
        }
        let mut data = data;
        data.insert("safety".into(), safety_value(&safety));
        error.insert("data".into(), Value::Object(data));
        return Value::Object(message);
    }
    let Some(Value::Object(result)) = message.get_mut("result") else {
        return Value::Object(message);
    };
    let is_error = result.get("isError") == Some(&Value::Bool(true));
    let mut content = match result.get("content") {
        Some(Value::Array(items)) => items.clone(),
        _ => Vec::new(),
    };
    let structured_is_record = matches!(result.get("structuredContent"), Some(Value::Object(_)));
    if !structured_is_record && (read || !is_error) {
        if read {
            return Value::Object(message);
        }
        content.push(serde_json::json!({
            "type": "text",
            "text": format!("GOAT outcome: {}", serde_json::json!({"safety": safety_value(&safety)})),
        }));
        result.insert("content".into(), Value::Array(content));
        return Value::Object(message);
    }
    let mut structured = match result.get("structuredContent") {
        Some(Value::Object(s)) => s.clone(),
        _ => Map::new(),
    };
    let warn = !read && is_error && safety.possible_commit;
    let pre_dispatch = structured
        .get("code")
        .and_then(Value::as_str)
        .is_some_and(|code| PRE_DISPATCH_CODES.contains(&code));
    let mark = warn
        && !structured.contains_key("effect")
        && structured.get("status").and_then(Value::as_str) != Some("refused")
        && !pre_dispatch;
    if warn {
        content.push(serde_json::json!({"type": "text", "text": UNVERIFIED_INPUT_NOTE}));
        result.insert("content".into(), Value::Array(content));
    }
    if mark {
        structured.insert("effect".into(), Value::String("unverifiable".into()));
    }
    structured.insert("safety".into(), safety_value(&safety));
    result.insert("structuredContent".into(), Value::Object(structured));
    Value::Object(message)
}
