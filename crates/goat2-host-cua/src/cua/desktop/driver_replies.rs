//! Port of v1 apps/server/src/screenCode/DesktopDriverReplies.ts @ 916b5ccc1b2: driver replies
//! read as host results.
//!
//! A reply is the envelope v1's ComputerUsePrimitiveReply holds: { result?, error?, status?,
//! hops? }, with result the MCP tools/call result (content, structuredContent, isError).
//! JavaScript semantics kept on purpose: lengths and cuts count UTF-16 units, \s is JavaScript's
//! set, a JSON null is a present value (only a missing key is undefined), and fail() falls back
//! to its default next step when the driver said nothing.

use serde_json::{Map, Value};

use crate::cua::action_outcome::{ActionOutcomeSafety, is_value_write_tool, value_write_proven};
use crate::cua::driver_outcome::{driver_outcome_safety, driver_reply_evidence, refusal_detail};
use crate::cua::js::{collapse_js_space, is_js_space, js_trim, utf16_len, utf16_prefix};
use crate::cua::refusal_routing::{RecoveryAction, SafeRefusalCode, clamp_recovery_action};
use crate::cua::screen_error::{OBSERVE_AND_RETRY, ScreenRunError, fail};
use crate::cua::terminal::{TerminalState, terminal_failure};
use crate::cua::window_liveness::NOT_RESPONDING;

/// v1 ComputerUseRefusalReason (contracts/computerUseProtocol.ts).
pub const REFUSAL_REASONS: &[&str] = &[
    "userStoppedSession",
    "userIntervened",
    "screenLocked",
    "permissionsNotGranted",
    "permissionsPending",
    "appNotAllowed",
    "blockedURL",
    "incompatibleClientVersion",
    "targetRefused",
    "staleElement",
    "epochChanged",
    "windowNotFound",
    "ownerMismatch",
    "targetGone",
    "privateMode",
    "leaseRequired",
    "foregroundNotAllowed",
    "backgroundUnavailable",
    "unsupported",
    "invalidRequest",
    "frameTooLarge",
    "busy",
    "helperUnavailable",
];

fn object(value: Option<&Value>) -> Option<&Map<String, Value>> {
    value.and_then(Value::as_object)
}
fn array(value: Option<&Value>) -> &[Value] {
    value.and_then(Value::as_array).map_or(&[], Vec::as_slice)
}
/// v1 string(): a non-empty string.
fn string(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).filter(|s| !s.is_empty())
}
fn get<'a>(map: Option<&'a Map<String, Value>>, key: &str) -> Option<&'a Value> {
    map.and_then(|m| m.get(key))
}
/// v1 "structured?.effect === undefined": no structured record, or no effect key.
fn effect_undefined(structured: Option<&Map<String, Value>>) -> bool {
    get(structured, "effect").is_none()
}
fn effect_is(structured: Option<&Map<String, Value>>, effect: &str) -> bool {
    get(structured, "effect").and_then(Value::as_str) == Some(effect)
}

/// v1 driverValue: the tool result's structuredContent, else the result itself.
pub fn driver_value(reply: &Value) -> Option<&Value> {
    let result = reply.get("result").filter(|r| r.is_object())?;
    match result.get("structuredContent") {
        Some(v) if !v.is_null() => Some(v),
        _ => Some(result),
    }
}

fn is_refusal_reason(value: Option<&Value>) -> Option<&'static str> {
    let value = value.and_then(Value::as_str)?;
    REFUSAL_REASONS.iter().copied().find(|r| *r == value)
}

/// v1 refusalOf, spread onto an error after its base fields.
fn with_refusal(
    mut error: ScreenRunError,
    structured: Option<&Map<String, Value>>,
) -> ScreenRunError {
    if let Some(refused) = is_refusal_reason(get(structured, "refused")) {
        error.refused = Some(refused);
    }
    if let Some(detail) = refusal_detail(get(structured, "detail")) {
        error.detail = Some(detail.to_owned());
    }
    if let Some(app) = string(get(structured, "app")).filter(|a| utf16_len(a) <= 200) {
        error.app = Some(app.to_owned());
    }
    if let Some(holder) = string(get(structured, "holderThreadId")).filter(|h| utf16_len(h) <= 200)
    {
        error.holder_thread_id = Some(holder.to_owned());
    }
    error
}

/// The text parts of a tool result, one entry per content block (None for a non-text block).
fn texts(result: Option<&Map<String, Value>>) -> Vec<Option<&str>> {
    array(get(result, "content"))
        .iter()
        .map(|part| {
            let part = part.as_object();
            if get(part, "type").and_then(Value::as_str) == Some("text") {
                string(get(part, "text"))
            } else {
                None
            }
        })
        .collect()
}

/// What the refusal told the agent: why the call did not run and what to do instead.
fn refusal_text(
    result: Option<&Map<String, Value>>,
    structured: Option<&Map<String, Value>>,
) -> Option<String> {
    let said = string(get(object(get(structured, "refusal")), "message"))
        .or_else(|| string(get(structured, "message")))
        .or_else(|| texts(result).into_iter().flatten().next())?;
    Some(if utf16_len(said) <= 1000 {
        said.to_owned()
    } else {
        format!("{}…", utf16_prefix(said, 999))
    })
}

/// The proxy's own test for a manifest denial it did not type: the driver's words name the manifest.
fn names_manifest(
    result: Option<&Map<String, Value>>,
    structured: Option<&Map<String, Value>>,
) -> bool {
    texts(result)
        .into_iter()
        .chain([
            string(get(object(get(structured, "refusal")), "message")),
            string(get(structured, "message")),
        ])
        .any(|text| text.is_some_and(|t| t.contains("capability manifest")))
}

fn refusal_code(structured: Option<&Map<String, Value>>) -> Option<&str> {
    string(get(object(get(structured, "refusal")), "code"))
        .or_else(|| string(get(structured, "code")))
}

fn raw_recovery_action(structured: Option<&Map<String, Value>>) -> Option<RecoveryAction> {
    string(get(object(get(structured, "refusal")), "recovery_action"))
        .or_else(|| string(get(structured, "recovery_action")))
        .and_then(RecoveryAction::from_wire)
}

fn readback_unreadable(structured: Option<&Map<String, Value>>) -> bool {
    get(structured, "readback_available") == Some(&Value::Bool(false))
        || get(structured, "readback_unreadable") == Some(&Value::Bool(true))
        || string(get(structured, "post_action_readback")) == Some("unreadable")
}

fn get_u64_field(structured: Option<&Map<String, Value>>, keys: &[&str]) -> Option<u64> {
    let nested = object(get(structured, "refusal"));
    for key in keys {
        if let Some(v) = get(nested, key).and_then(Value::as_u64) {
            return Some(v);
        }
        if let Some(v) = get(structured, key).and_then(Value::as_u64) {
            return Some(v);
        }
    }
    None
}

fn get_str_field<'a>(structured: Option<&'a Map<String, Value>>, keys: &[&str]) -> Option<&'a str> {
    let nested = object(get(structured, "refusal"));
    for key in keys {
        if let Some(v) = string(get(nested, key)) {
            return Some(v);
        }
        if let Some(v) = string(get(structured, key)) {
            return Some(v);
        }
    }
    None
}

fn get_bool_field(structured: Option<&Map<String, Value>>, keys: &[&str]) -> Option<bool> {
    let nested = object(get(structured, "refusal"));
    for key in keys {
        if let Some(v) = get(nested, key).and_then(Value::as_bool) {
            return Some(v);
        }
        if let Some(v) = get(structured, key).and_then(Value::as_bool) {
            return Some(v);
        }
    }
    None
}

/// Structured driver refusal & collaborative yield metadata preserved from raw driver replies
/// (`DF-405` / `KT-BUG-04`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriverRefusalMetadata {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub driver_code: Option<String>,
    pub human_yield: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frontmost: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_scope: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idle_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_after_ms: Option<u64>,
}

impl DriverRefusalMetadata {
    pub fn to_json(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

/// Extracts preserved collaborative yield / refusal metadata (`driverCode`, `human_yield`,
/// `frontmost`, `window_scope`, `idle_ms`, `retry_after_ms`) from a driver reply envelope.
pub fn driver_refusal_metadata(reply: &Value) -> Option<DriverRefusalMetadata> {
    let structured = driver_payload(reply)?;
    let raw_driver_code = get_str_field(Some(structured), &["driverCode", "driver_code"])
        .or_else(|| refusal_code(Some(structured)));
    let explicit_human_yield =
        get_bool_field(Some(structured), &["human_yield", "humanYield"]).unwrap_or(false);
    let human_yield = explicit_human_yield || refusal_code(Some(structured)) == Some("human_yield");
    let frontmost = get_str_field(
        Some(structured),
        &["frontmost", "frontmost_app", "frontmostApp"],
    )
    .map(|v| utf16_prefix(&collapse_js_space(v), 120).to_owned());
    let window_scope = get_str_field(Some(structured), &["window_scope", "windowScope"])
        .map(|v| utf16_prefix(&collapse_js_space(v), 64).to_owned());
    let idle_ms = get_u64_field(Some(structured), &["idle_ms", "idleMs"]);
    let retry_after_ms = get_u64_field(Some(structured), &["retry_after_ms", "retryAfterMs"]);
    if raw_driver_code.is_none()
        && !human_yield
        && frontmost.is_none()
        && window_scope.is_none()
        && idle_ms.is_none()
        && retry_after_ms.is_none()
    {
        return None;
    }
    Some(DriverRefusalMetadata {
        driver_code: raw_driver_code.map(|v| utf16_prefix(v, 80).to_owned()),
        human_yield,
        frontmost,
        window_scope,
        idle_ms,
        retry_after_ms,
    })
}

/// The driver's own effect and code, kept on a failed call's receipt beside GOAT's error code.
fn driver_evidence(structured: Option<&Map<String, Value>>) -> Vec<String> {
    let mut evidence = Vec::new();
    if let Some(effect) = string(get(structured, "effect")) {
        evidence.push(format!("driver:effect={}", utf16_prefix(effect, 80)));
    }
    if let Some(code) = refusal_code(structured) {
        evidence.push(format!("driver:code={}", utf16_prefix(code, 80)));
    }
    if let Some(driver_code) = get_str_field(structured, &["driverCode", "driver_code"])
        && Some(driver_code) != refusal_code(structured)
    {
        evidence.push(format!(
            "driver:driver_code={}",
            utf16_prefix(driver_code, 80)
        ));
    }
    if get_bool_field(structured, &["human_yield", "humanYield"]) == Some(true)
        || refusal_code(structured) == Some("human_yield")
    {
        evidence.push("driver:human_yield=true".to_owned());
    }
    if let Some(frontmost) =
        get_str_field(structured, &["frontmost", "frontmost_app", "frontmostApp"])
    {
        evidence.push(format!(
            "driver:frontmost={}",
            utf16_prefix(&collapse_js_space(frontmost), 120)
        ));
    }
    if let Some(scope) = get_str_field(structured, &["window_scope", "windowScope"]) {
        evidence.push(format!(
            "driver:window_scope={}",
            utf16_prefix(&collapse_js_space(scope), 64)
        ));
    }
    if let Some(idle_ms) = get_u64_field(structured, &["idle_ms", "idleMs"]) {
        evidence.push(format!("driver:idle_ms={idle_ms}"));
    }
    if let Some(retry_after_ms) = get_u64_field(structured, &["retry_after_ms", "retryAfterMs"]) {
        evidence.push(format!("driver:retry_after_ms={retry_after_ms}"));
    }
    if get(structured, "keys_sent") == Some(&Value::Bool(false)) {
        evidence.push("driver:keys_sent=false".to_owned());
    }
    if let Some(action) = raw_recovery_action(structured) {
        evidence.push(format!("driver:recovery_action={}", action.as_str()));
    }
    evidence
}

/// The driver's structured answer: a tool result's content, else a JSON-RPC error's data or the error.
fn driver_payload(reply: &Value) -> Option<&Map<String, Value>> {
    object(get(object(reply.get("result")), "structuredContent"))
        .or_else(|| object(get(object(reply.get("error")), "data")))
        .or_else(|| object(reply.get("error")))
}

/// Exposes the driver's structured payload map for refusal metadata extraction.
pub fn driver_structured_payload(reply: &Value) -> Option<&Map<String, Value>> {
    driver_payload(reply)
}

/// Extracts the raw driver refusal code (`refusal.code` or `code`), if any.
pub fn driver_refusal_code(reply: &Value) -> Option<&str> {
    let payload = driver_payload(reply);
    linux_lifted_code(payload).or_else(|| refusal_code(payload))
}

mod classification;
/// Reasons the pinned Linux driver wraps in `background_unavailable` / `foreground_unavailable`
/// (platform-linux tools/impl_.rs `hyprland_input_result`: the Hyprland compositor's own code moves
/// to `reason`). Each one means something different from "this window takes no background input".
mod linux;
mod pre_dispatch;
mod result;

use classification::*;
use linux::*;
use pre_dispatch::*;

pub(crate) use linux::UIPI_REFUSAL_CODES;
pub use linux::{driver_error, driver_failure_next_step, driver_retry_after_ms};
pub use result::{DispatchCategory, DispatchResult, WarningSource, driver_result, driver_warnings};

#[cfg(test)]
#[path = "driver_replies/tests.rs"]
mod structured_refusal_tests;
