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

/// Reasons the pinned Linux driver wraps in `background_unavailable` / `foreground_unavailable`
/// (platform-linux tools/impl_.rs `hyprland_input_result`: the Hyprland compositor's own code moves
/// to `reason`). Each one means something different from "this window takes no background input".
const LINUX_WRAPPED_REASONS: &[&str] = &[
    // The compositor waits for the person to approve agent input (driver tier: security).
    "permission_required",
    "pending_operator_approval",
    // The app is not on an agent seat (XWayland, unattested or unbound client).
    "client_not_bound",
    "client_xwayland",
    "client_unattested",
    // Another call holds the input lane.
    "lane_busy",
    "primary_target_busy",
    // The compositor's agent input plugin went away.
    "plugin_disabled",
    "plugin_shutdown",
    "generation_exhausted",
    // The desktop or the target changed since it was observed.
    "desktop_changed",
    "stale_target",
    "target_changed",
];

/// The real cause of a pinned Linux driver refusal the driver wrapped in `background_unavailable` /
/// `foreground_unavailable`: a locked Hyprland session or a display in DPMS standby
/// (wayland/hyprland_input.rs `explain_session_unavailable`), a `/dev/uinput` it cannot open
/// (`cause`, tools/impl_.rs `input_error_result`), or a compositor code in `reason`.
fn linux_lifted_code(structured: Option<&Map<String, Value>>) -> Option<&'static str> {
    let code = string(get(structured, "code"))?;
    if !matches!(code, "background_unavailable" | "foreground_unavailable") {
        return None;
    }
    let unavailable = string(get(structured, "unavailable"));
    if get(structured, "session_locked") == Some(&Value::Bool(true))
        || unavailable == Some("session_locked")
    {
        return Some("screen_locked");
    }
    if get(structured, "display_asleep") == Some(&Value::Bool(true))
        || unavailable == Some("compositor_dpms_off")
    {
        return Some("compositor_dpms_off");
    }
    if string(get(structured, "cause")) == Some("uinput_unavailable") {
        return Some("uinput_unavailable");
    }
    let reason = string(get(structured, "reason"))?;
    LINUX_WRAPPED_REASONS.iter().copied().find(|r| *r == reason)
}

/// Typed answer for a refused (nothing sent) pinned Linux driver refusal whose real cause
/// [linux_lifted_code] found. The driver's own words name only the wrapper, so GOAT's are used.
fn classify_linux_lifted_refusal(
    lifted: &'static str,
    structured: Option<&Map<String, Value>>,
) -> ScreenRunError {
    let (code, message, refused, recovery) = match lifted {
        "screen_locked" => (
            "screen_locked",
            "The desktop session is locked, so input is refused until the person unlocks it; nothing was sent. Ask the person to unlock the screen, then observe again.",
            "screenLocked",
            RecoveryAction::AskUser,
        ),
        "permission_required" | "pending_operator_approval" => (
            "permission_required",
            "The compositor is waiting for the person to approve agent input for this app; nothing was sent. Ask the person to approve it on the desktop, then observe again. Do not retry in a loop.",
            "permissionsPending",
            RecoveryAction::AskUser,
        ),
        "compositor_dpms_off" => (
            "unsupported",
            "The display is powered off (DPMS standby), so desktop input is refused until it is on; nothing was sent. Use accessibility actions (element numbers, setValue, menu) or ask the person to wake the display.",
            "backgroundUnavailable",
            RecoveryAction::UseDifferentTool,
        ),
        "uinput_unavailable" => (
            "unsupported",
            "Background input needs a writable /dev/uinput, which this session does not offer; nothing was sent. Use element numbers (accessibility actions) or request foreground control.",
            "backgroundUnavailable",
            RecoveryAction::UseDifferentTool,
        ),
        "client_not_bound" | "client_xwayland" | "client_unattested" => (
            "unsupported",
            "This app does not take background pointer or key input on the compositor's agent seats; nothing was sent. Use element numbers (accessibility actions), the browser tools for a web page, or request foreground control.",
            "backgroundUnavailable",
            RecoveryAction::UseDifferentTool,
        ),
        "lane_busy" | "primary_target_busy" => (
            "unavailable",
            "Another call is using this app's input lane; nothing was sent. Wait a moment, observe again, then act.",
            "busy",
            RecoveryAction::Retry,
        ),
        "plugin_disabled" | "plugin_shutdown" | "generation_exhausted" => (
            "unavailable",
            "The compositor's agent input plugin is off or restarting; nothing was sent. Use element numbers (accessibility actions) or request foreground control.",
            "helperUnavailable",
            RecoveryAction::UseDifferentTool,
        ),
        _ => (
            "stale_reference",
            "The desktop or the target changed since it was observed; nothing was sent. Observe again and act on the new state.",
            "staleElement",
            RecoveryAction::UseDifferentTool,
        ),
    };
    let mut error = with_refusal(fail(code, message), structured);
    error.refused = Some(refused);
    error.detail = Some(lifted.to_owned());
    error.recovery_action = Some(recovery);
    error
}

/// The pinned Linux driver's portal refusals carry no code, only these fixed words
/// (platform-linux wayland/portal_screenshot.rs `refusal`, wayland/portal_screencast.rs
/// `ConsentRefused`): the person denied or never answered the desktop portal's consent prompt.
const LINUX_PORTAL_DENIAL_TEXTS: &[&str] = &[
    "xdg-desktop-portal Screenshot denied",
    "xdg-desktop-portal Screenshot not granted",
    "portal ScreenCast start was refused",
    "portal ScreenCast consent was not granted",
];

fn is_linux_portal_denial(said: Option<&str>) -> bool {
    said.is_some_and(|text| LINUX_PORTAL_DENIAL_TEXTS.iter().any(|t| text.contains(t)))
}

/// Extracts an optional `retry_after_ms` hint from a driver reply envelope.
pub fn driver_retry_after_ms(reply: &Value) -> Option<u64> {
    let structured = driver_payload(reply);
    get(object(get(structured, "refusal")), "retry_after_ms")
        .and_then(Value::as_u64)
        .or_else(|| get(structured, "retry_after_ms").and_then(Value::as_u64))
}

pub fn driver_error(
    reply: &Value,
    tool: Option<&str>,
    args: Option<&Value>,
) -> Option<ScreenRunError> {
    let mut error = classify_driver_error(reply, tool, args)?;
    let payload = driver_payload(reply);
    let effect = string(get(payload, "effect"));
    let raw_action = raw_recovery_action(payload);
    let lifted = linux_lifted_code(payload);
    let code = lifted
        .or_else(|| refusal_code(payload))
        .or(Some(error.code));
    // A Tier 1 cause GOAT lifted out of a background refusal keeps GOAT's recovery: the driver's
    // own recovery_action describes the wrapper ("try another route"), not a locked session.
    let lifted_hard_block = lifted.is_some_and(|c| {
        crate::cua::refusal_routing::classify_refusal_tier(Some(c), error.code)
            == crate::cua::refusal_routing::RefusalTier::HardBlock
    });
    if raw_action.is_some() || error.recovery_action.is_some() {
        let possible_commit =
            error.effect_started || driver_outcome_safety(tool, reply, args).possible_commit;
        let chosen = if lifted_hard_block {
            error.recovery_action.or(raw_action)
        } else {
            raw_action.or(error.recovery_action)
        };
        error.recovery_action = Some(clamp_recovery_action(effect, possible_commit, chosen, code));
    }
    let evidence = driver_evidence(payload);
    if !evidence.is_empty() {
        error.evidence = evidence;
    }
    Some(error)
}

pub fn driver_failure_next_step(
    reply: &Value,
    error: &ScreenRunError,
    possible_commit: bool,
) -> String {
    let code = refusal_code(driver_payload(reply));
    // replaceWithTerminal(error).reason: an error whose code is a terminal reason.
    let terminal = matches!(error.code, "stopped_by_person" | "screen_locked");
    if possible_commit
        && !terminal
        && matches!(code, Some("desktop_busy" | "desktop_lease_unavailable"))
    {
        "Earlier input may have landed. Observe before acting; never resend it.".to_owned()
    } else {
        error.next_step.clone()
    }
}

const BACKGROUND_CONTAINMENT_CODES: &[&str] = &[
    "sheet_or_modal_on_target_window",
    "foreign_overlay_above_granted",
    "hit_test_foreign_pid",
    "focused_window_mismatch",
    "focused_element_foreign_pid",
    "focused_element_not_at_point",
    "mouse_containment_unverifiable",
    "keyboard_containment_unverifiable",
    "off_space_containment_unverifiable",
    // Windows: another window covers the point a synthesized pointer event would hit
    // (foreground) or the background route found the target covered.
    "window_occluded",
    "background_occluded",
    // Linux: another app's window covers the point (MPX pointer), or a background chord would
    // reach the window instead of the window manager.
    "target_occluded",
    "wm_chord_unavailable",
];
/// Windows UIPI: the target runs at a higher integrity level or elevated, so Windows would drop
/// the input without an error. The pinned driver refuses with `target_elevated` (its integrity
/// preflight), `input_preflight_failed` (a token it could not read, fail-closed) or
/// `background_uipi_blocked` (the background route); older drivers used the `uipi_*` names.
pub(crate) const UIPI_REFUSAL_CODES: &[&str] = &[
    "uipi_blocked",
    "uipi_elevation_mismatch",
    "elevated_window",
    "target_elevated",
    "input_preflight_failed",
    "background_uipi_blocked",
];
const IDENTITY_REFUSAL_CODES: &[&str] = &[
    "identity_not_unique",
    "identity_unproven",
    "ambiguous_target",
];
const SECURE_INPUT_REFUSAL_CODES: &[&str] = &["secure_input_active", "secure_field"];
const USER_TYPING_REFUSAL_CODES: &[&str] = &[
    "user_interacting",
    "user_actively_typing",
    "recent_hid_keydown_would_misdirect",
    "foreground_user_active",
];

fn said_or(said: &Option<String>, default: &str) -> String {
    said.clone().unwrap_or_else(|| default.to_owned())
}
/// fail(code, said): v1's default parameter takes over when said is undefined.
fn fail_said(code: &'static str, said: &Option<String>) -> ScreenRunError {
    fail(code, said_or(said, OBSERVE_AND_RETRY))
}

fn classify_pre_dispatch_refusal_code(
    code: Option<&str>,
    said: &Option<String>,
    structured: Option<&Map<String, Value>>,
) -> Option<ScreenRunError> {
    let code = code?;
    if let Some(kind) = crate::cua::refusal_routing::classify_driver_refusal_code(code) {
        let retry = get(object(get(structured, "refusal")), "retry_after_ms")
            .and_then(Value::as_u64)
            .or_else(|| get(structured, "retry_after_ms").and_then(Value::as_u64));
        let mut error = with_refusal(
            crate::cua::refusal_routing::to_screen_run_error(kind, said.as_deref(), retry),
            structured,
        );
        let guidance = crate::cua::refusal_routing::guidance_for(kind, None, retry);
        error.refused = Some(guidance.refused);
        error.detail = Some(guidance.detail.into());
        return Some(error);
    }
    let refused = |error: ScreenRunError, refused: &'static str| {
        let mut error = with_refusal(error, structured);
        error.refused = Some(refused);
        error
    };
    if SECURE_INPUT_REFUSAL_CODES.contains(&code) {
        return Some(refused(
            fail(
                "private",
                said_or(
                    said,
                    "A secure field or secure input mode is active; nothing was sent. Wait until secure input ends before continuing.",
                ),
            ),
            "privateMode",
        ));
    }
    if code == "titlebar_would_raise_window" {
        return Some(refused(
            fail(
                "unsupported",
                said_or(
                    said,
                    "Clicking the title bar in background mode would raise the window; nothing was sent. Use another control or request foreground control.",
                ),
            ),
            "backgroundUnavailable",
        ));
    }
    if BACKGROUND_CONTAINMENT_CODES.contains(&code) {
        let mut error = refused(
            fail(
                "unsupported",
                said_or(
                    said,
                    "Background containment or target focus could not be verified; nothing was sent. Observe again, target an unobstructed control, or request foreground control.",
                ),
            ),
            "backgroundUnavailable",
        );
        if error.detail.is_none() {
            error.detail = Some(code.to_owned());
        }
        return Some(error);
    }
    if IDENTITY_REFUSAL_CODES.contains(&code) {
        return Some(refused(
            fail(
                "stale_reference",
                said_or(
                    said,
                    "Target identity could not be uniquely verified; nothing was sent. Observe again and pick an unambiguous element.",
                ),
            ),
            "staleElement",
        ));
    }
    if code == "lock_timeout" {
        return Some(refused(
            fail(
                "unavailable",
                said_or(
                    said,
                    "The desktop driver lock timed out before sending input; nothing was sent. Wait a moment and retry.",
                ),
            ),
            "helperUnavailable",
        ));
    }
    if code == "screenshot_required" {
        let mut error = refused(
            fail(
                "screenshot_required",
                said_or(
                    said,
                    "No cached backing frame matches this window; take a fresh screenshot before zooming or acting on pixels.",
                ),
            ),
            "staleElement",
        );
        error.recovery_action = Some(RecoveryAction::UseDifferentTool);
        return Some(error);
    }
    if matches!(
        code,
        "accessibility_denied"
            | "screen_recording_denied"
            | "automation_denied"
            | "automation_not_allowed"
            | "automation_pending"
    ) {
        let mut error = refused(
            fail(
                "permission_denied",
                said_or(
                    said,
                    "OS accessibility, screen recording, or automation permission is missing; ask the person to grant it.",
                ),
            ),
            if code == "automation_pending" {
                "permissionsPending"
            } else {
                "permissionsNotGranted"
            },
        );
        error.detail = Some(code.to_owned());
        error.recovery_action = Some(RecoveryAction::AskUser);
        return Some(error);
    }
    if UIPI_REFUSAL_CODES.contains(&code) {
        let mut error = refused(
            fail(
                "elevated_window_restricted",
                said_or(
                    said,
                    "Target window runs with elevated privileges (UIPI) and cannot be automated; nothing was sent. Ask the person to run it unelevated or handle this step directly.",
                ),
            ),
            "appNotAllowed",
        );
        error.detail = Some(code.to_owned());
        error.recovery_action = Some(RecoveryAction::AskUser);
        return Some(error);
    }
    if code == "sendinput_swallowed" {
        // Windows swallows synthesized input only across a boundary GOAT may not cross (a secure
        // desktop, a lock, an elevated foreground window), and the driver refuses before injecting
        // anything. Retrying cannot help, and it must never read as a delivered action.
        let mut error = refused(
            fail(
                "input_swallowed",
                said_or(
                    said,
                    "Windows is swallowing synthesized input right now (a secure desktop, a lock screen or an elevated window in front); nothing was delivered. Ask the person to clear it, then observe again.",
                ),
            ),
            "appNotAllowed",
        );
        error.detail = Some(code.to_owned());
        error.recovery_action = Some(RecoveryAction::AskUser);
        return Some(error);
    }
    if code == "capture_excluded" {
        // The window keeps itself out of captures (display affinity) or is minimized: a screenshot
        // would be black, so the driver refuses instead of returning empty pixels.
        let mut error = refused(
            fail(
                "capture_excluded",
                said_or(
                    said,
                    "This window keeps its contents out of screen captures, so a screenshot would be black; nothing was sent. Use the accessibility tree (observe) instead, or bring a minimized window to the front.",
                ),
            ),
            "targetRefused",
        );
        error.detail = Some(code.to_owned());
        error.recovery_action = Some(RecoveryAction::UseDifferentTool);
        return Some(error);
    }
    if matches!(
        code,
        "session_0"
            | "non_interactive_session"
            | "display_unavailable"
            | "no_display"
            | "xdg_runtime_dir_invalid"
            | "dbus_session_unavailable"
            | "wayland_session_unsupported"
            | "wayland_backend_disabled"
    ) {
        let mut error = refused(
            fail(
                "computer_use_unavailable",
                said_or(
                    said,
                    "No interactive desktop session is available for computer use; nothing was sent.",
                ),
            ),
            "helperUnavailable",
        );
        error.detail = Some(code.to_owned());
        error.recovery_action = Some(RecoveryAction::Stop);
        return Some(error);
    }
    if matches!(
        code,
        "uia_helper_missing" | "smart_app_control" | "driver_missing"
    ) {
        let mut error = refused(
            fail(
                "computer_use_driver_missing",
                said_or(
                    said,
                    "The local computer use driver is missing or blocked; nothing was sent. Open Settings > Computer use to install or repair it.",
                ),
            ),
            "helperUnavailable",
        );
        error.detail = Some(code.to_owned());
        error.recovery_action = Some(RecoveryAction::AskUser);
        return Some(error);
    }
    if matches!(
        code,
        "wayland_portal_denied" | "wayland_portal_cancelled" | "portal_consent_required"
    ) {
        let mut error = refused(
            fail(
                "portal_consent_required",
                said_or(
                    said,
                    "Desktop portal consent is required for screen capture or input; nothing was sent. Ask the person to approve the prompt and do not retry in a loop.",
                ),
            ),
            "permissionsNotGranted",
        );
        error.detail = Some(code.to_owned());
        error.recovery_action = Some(RecoveryAction::AskUser);
        return Some(error);
    }
    if matches!(
        code,
        "invalid_arguments"
            | "invalid_action_target"
            | "window_id_required"
            | "point_outside_window"
            | "point_outside_desktop"
            | "capture_coordinate_invalid"
            | "capture_id_invalid"
    ) {
        let mut error = refused(fail_said("invalid_argument", said), "invalidRequest");
        if error.detail.is_none() {
            error.detail = Some(code.to_owned());
        }
        return Some(error);
    }
    if matches!(
        code,
        "stale_element_token" | "stale_geometry" | "stale_snapshot" | "stale_observation"
    ) {
        let mut error = refused(fail_said("stale_reference", said), "staleElement");
        if error.detail.is_none() {
            error.detail = Some(code.to_owned());
        }
        return Some(error);
    }
    if code == "not_editable" {
        let mut error = refused(
            fail(
                "not_editable",
                said_or(
                    said,
                    "Target element is not editable or did not confirm focus; nothing was sent.",
                ),
            ),
            "targetRefused",
        );
        error.detail = Some("not_editable".to_owned());
        error.recovery_action = Some(RecoveryAction::UseDifferentTool);
        return Some(error);
    }
    if matches!(
        code,
        "popup_keyboard_grab" | "modified_pointer_unavailable" | "uinput_unavailable"
    ) {
        // Pinned Linux driver refusals before any input: an open popup's keyboard grab would drop
        // the keys, a Wayland pointer route cannot hold modifiers through a drag, and the
        // focus-free input device (/dev/uinput) could not be opened.
        let default = match code {
            "popup_keyboard_grab" => {
                "An open popup holds the keyboard, so keys would be lost; nothing was sent. Dismiss the popup or click its item by element number, then retry."
            }
            "modified_pointer_unavailable" => {
                "This desktop's pointer route cannot hold a modifier key through a drag; nothing was sent. Use an unmodified drag, a menu, or a keyboard shortcut."
            }
            _ => {
                "Background input needs a writable /dev/uinput, which this session does not offer; nothing was sent. Use element numbers (accessibility actions) or request foreground control."
            }
        };
        let mut error = refused(
            fail("unsupported", said_or(said, default)),
            if code == "popup_keyboard_grab" {
                "targetRefused"
            } else {
                "unsupported"
            },
        );
        error.detail = Some(code.to_owned());
        error.recovery_action = Some(RecoveryAction::UseDifferentTool);
        return Some(error);
    }
    if matches!(
        code,
        "select_menu_would_raise_window"
            | "action_unavailable"
            | "control_unsupported"
            | "atspi_unavailable"
            | "atspi_disabled"
            | "input_delivery_unavailable"
    ) {
        let mut error = refused(
            fail_said("unsupported", said),
            if code == "select_menu_would_raise_window" {
                "backgroundUnavailable"
            } else {
                "unsupported"
            },
        );
        error.detail = Some(code.to_owned());
        error.recovery_action = Some(RecoveryAction::UseDifferentTool);
        return Some(error);
    }
    if matches!(
        code,
        "no_compositor"
            | "x11_window_unredirected"
            | "input_busy"
            | "window_moving"
            | "hit_test_unstable"
            | "temporary_unavailable"
            | "session_cleanup_pending"
    ) {
        let mut error = refused(fail_said("unavailable", said), "busy");
        error.detail = Some(code.to_owned());
        error.recovery_action = Some(
            if matches!(code, "no_compositor" | "x11_window_unredirected") {
                RecoveryAction::UseDifferentTool
            } else {
                RecoveryAction::Retry
            },
        );
        return Some(error);
    }
    if matches!(
        code,
        "aborted_by_user" | "session_revoked" | "unauthorized_peer" | "lease_root_unavailable"
    ) {
        let mut error = refused(
            fail(
                if code == "aborted_by_user" {
                    "stopped_by_person"
                } else {
                    "unavailable"
                },
                said_or(
                    said,
                    "The computer use session ended or was revoked; do not retry unchanged.",
                ),
            ),
            if code == "aborted_by_user" {
                "userStoppedSession"
            } else {
                "helperUnavailable"
            },
        );
        error.recovery_action = Some(RecoveryAction::Stop);
        return Some(error);
    }
    None
}

/// A JavaScript number as a template literal prints it, for the safe integers v1 prints.
fn js_integer(value: f64) -> String {
    format!("{}", value as i64)
}
fn safe_integer(value: Option<&Value>) -> Option<f64> {
    let n = value?.as_f64()?;
    (n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.0).then_some(n)
}

fn classify_driver_error(
    reply: &Value,
    tool: Option<&str>,
    args: Option<&Value>,
) -> Option<ScreenRunError> {
    let result = object(reply.get("result"));
    let structured = driver_payload(reply);
    let nested = string(get(object(get(structured, "refusal")), "code"));
    let outer = string(get(structured, "code"));
    let evidence = driver_reply_evidence(tool, reply, args);
    if evidence.successful_read {
        return None;
    }
    let terminal_code = evidence.terminal.map(|t| t.code());
    let driver_code = terminal_code.or(nested).or(outer);
    let safety = if evidence.effect_started && evidence.terminal.is_some() {
        terminal_failure(
            TerminalState {
                reason: evidence.terminal,
                possible_commit: true,
            },
            "list_apps",
            Some(&Value::Object(Map::new())),
            true,
        )
        .and_then(|e| e.safety)
    } else {
        None
    };
    let said = if terminal_code.is_some() && terminal_code != nested.or(outer) {
        None
    } else {
        refusal_text(result, structured)
    };
    if let Some(terminal) = terminal_code {
        let default = if terminal == "screen_locked" {
            "The screen is locked; stop until the person unlocks it."
        } else {
            "The person stopped computer use; do not retry this turn."
        };
        let mut error = fail(terminal, said_or(&said, default));
        error.effect_started = evidence.effect_started;
        error.safety = safety;
        return Some(with_refusal(error, structured));
    }
    let status = reply.get("status").and_then(Value::as_str);
    if status == Some("not_started") && effect_is(structured, "unverifiable") {
        let mut error = fail("unknown_outcome", OBSERVE_AND_RETRY);
        error.effect_started = true;
        return Some(error);
    }
    if status == Some("unknown_outcome") {
        let mut error = fail("unknown_outcome", OBSERVE_AND_RETRY);
        error.effect_started = true;
        return Some(error);
    }
    // A call outside GOAT's manifest, refused by GOAT's proxy or by the driver (typed outside_manifest,
    // naming the manifest, or a bounded resource): its words say what to do, never a permission to ask
    // for. The driver's own denial must not have run.
    let may_have_run = || -> bool { driver_outcome_safety(tool, reply, args).possible_commit };
    let detail_outside =
        get(structured, "detail").and_then(Value::as_str) == Some("outside_manifest");
    let driver_manifest_denial = (driver_code == Some("bounded_resource_outside_manifest")
        || (driver_code == Some("permission_denied")
            && (detail_outside || names_manifest(result, structured))))
        && (effect_undefined(structured) || effect_is(structured, "refused"));
    if (detail_outside && effect_undefined(structured) && driver_code.is_none())
        || (driver_manifest_denial && !may_have_run())
    {
        return Some(with_refusal(fail_said("unsupported", &said), structured));
    }
    let explicit_human_yield = driver_code == Some("human_yield")
        || get_bool_field(structured, &["human_yield", "humanYield"]) == Some(true);
    if (explicit_human_yield || driver_code.is_some_and(|c| USER_TYPING_REFUSAL_CODES.contains(&c)))
        && (effect_undefined(structured) || effect_is(structured, "refused"))
    {
        let retry = match get(object(get(structured, "refusal")), "retry_after_ms") {
            Some(v) if !v.is_null() => Some(v),
            _ => get(structured, "retry_after_ms")
                .or_else(|| get(object(get(structured, "refusal")), "retryAfterMs"))
                .or_else(|| get(structured, "retryAfterMs")),
        };
        let delay = match safe_integer(retry).filter(|n| *n >= 0.0) {
            Some(n) => format!("{} ms", js_integer(n)),
            None => "the suggested delay".to_owned(),
        };
        let code = if explicit_human_yield {
            "human_yield"
        } else {
            "user_interacting"
        };
        let mut error = with_refusal(
            fail(code, format!("Wait {delay} then observe before acting.")),
            structured,
        );
        if error.detail.is_none() {
            let preserved = get_str_field(structured, &["driverCode", "driver_code"])
                .or(driver_code)
                .unwrap_or(code);
            error.detail = Some(SafeRefusalCode::parse_or_unknown(preserved).into_string());
        }
        error.refused = Some("targetRefused");
        error.recovery_action = Some(RecoveryAction::Retry);
        return Some(error);
    }
    // GOAT refused before the driver: keep its reason so the receipt says why.
    if status == Some("not_started") {
        return Some(with_refusal(fail_said("unavailable", &said), structured));
    }
    // The bound window closed before the call ran: binding again is the way on. An input the
    // driver says may already have acted keeps that below.
    if !effect_is(structured, "unverifiable")
        && refusal_code(structured) == Some("window_id_not_found")
    {
        let mut error = fail(
            "target_missing",
            "That window is closed; pick one from screen.discover().",
        );
        error.detail = Some("window_gone".to_owned());
        return Some(error);
    }
    // The lease proxy's rule: the driver's own refusal; an explicit other effect wins over a status.
    if let Some(record) = structured
        && (if record.get("effect").is_none() {
            record.get("status").and_then(Value::as_str) == Some("refused")
        } else {
            record.get("effect").and_then(Value::as_str) == Some("refused")
        })
    {
        let code = refusal_code(structured);
        if let Some(lifted) = linux_lifted_code(structured) {
            return Some(classify_linux_lifted_refusal(lifted, structured));
        }
        if matches!(code, Some("desktop_busy" | "desktop_lease_unavailable")) {
            let next = if code == Some("desktop_busy") {
                "Another driver session is using the desktop input; nothing was sent. Wait a moment, observe again, then act.".to_owned()
            } else {
                format!(
                    "{}; nothing was sent. Wait a moment, observe again, then act.",
                    said.as_deref()
                        .unwrap_or("The desktop input lease could not be checked")
                )
            };
            return Some(with_refusal(fail("unavailable", next), structured));
        }
        if matches!(
            code,
            Some(
                "window_geometry_changed"
                    | "capture_frame_mismatch"
                    | "capture_not_found"
                    | "capture_expired"
                    | "capture_generation_mismatch"
                    | "capture_target_mismatch"
                    | "capture_action_refused"
            )
        ) {
            return Some(with_refusal(
                fail(
                    "stale_reference",
                    "The window moved or resized since it was read; observe again and use the new { window: [x, y] } window points (or [x, y] pixels from a new screenshot).",
                ),
                structured,
            ));
        }
        if code == Some("stale_basis") {
            let reason = string(get(object(get(structured, "refusal")), "reason"))
                .or_else(|| string(get(structured, "reason")))
                .unwrap_or("unknown");
            if reason == "no_proven_origin" {
                return Some(with_refusal(
                    fail(
                        "unsupported",
                        "This desktop cannot prove where the window is, so screenshot pixels cannot be clicked; pass an element number from observe(). Nothing was sent.",
                    ),
                    structured,
                ));
            }
            return Some(with_refusal(
                fail(
                    "stale_reference",
                    format!(
                        "The window moved, resized or changed scale since that screenshot ({}); take a new screenshot and click its [x, y] pixels. Nothing was sent.",
                        utf16_prefix(reason, 80)
                    ),
                ),
                structured,
            ));
        }
        if code == Some("background_unavailable") {
            let mut error = with_refusal(
                fail(
                    "unsupported",
                    said_or(
                        &said,
                        "This window does not take background input; use another element or the keyboard.",
                    ),
                ),
                structured,
            );
            error.refused = Some("backgroundUnavailable");
            return Some(error);
        }
        if code == Some("foreground_unavailable") {
            return Some(with_refusal(
                fail(
                    "unavailable",
                    said_or(&said, "The window could not be brought to the front."),
                ),
                structured,
            ));
        }
        if let Some(typed) = classify_pre_dispatch_refusal_code(code, &said, structured) {
            return Some(typed);
        }
        let invalid_coord = matches!(
            code,
            Some(
                "invalid_arguments"
                    | "point_outside_window"
                    | "point_outside_desktop"
                    | "capture_coordinate_invalid"
                    | "capture_id_invalid"
            )
        );
        let failure = if invalid_coord {
            "invalid_argument"
        } else if code == Some("stale_element_token") {
            "stale_reference"
        } else if code == Some("permission_denied") {
            "permission_denied"
        } else {
            // Tier 2 Pass-Through default: NEVER collapse unknown/operational driver refusals
            // into OS `permission_denied`.
            "driver_refused"
        };
        let mut error = with_refusal(fail_said(failure, &said), structured);
        if failure == "driver_refused" {
            if error.detail.is_none()
                && let Some(raw) = code
            {
                error.detail = Some(SafeRefusalCode::parse_or_unknown(raw).into_string());
            }
            if error.recovery_action.is_none() {
                error.recovery_action = Some(clamp_recovery_action(
                    Some("refused"),
                    false,
                    raw_recovery_action(structured),
                    code,
                ));
            }
        }
        return Some(error);
    }
    if get(result, "isError") == Some(&Value::Bool(true)) || reply.get("error").is_some() {
        if effect_is(structured, "unverifiable") {
            let mut error = fail("unknown_outcome", OBSERVE_AND_RETRY);
            error.effect_started = true;
            return Some(error);
        }
        if effect_undefined(structured)
            && !may_have_run()
            && let Some(typed) = classify_pre_dispatch_refusal_code(driver_code, &said, structured)
        {
            return Some(typed);
        }
        // An effect of "refused" never gets here: the refused branch above answers it.
        if effect_undefined(structured)
            && driver_code == Some("permission_denied")
            && !may_have_run()
        {
            return Some(with_refusal(
                fail(
                    "permission_denied",
                    said_or(
                        &said,
                        "The driver refused permission; read the receipt and request the required admission.",
                    ),
                ),
                structured,
            ));
        }
        if effect_undefined(structured)
            && !may_have_run()
            && let Some(raw) = driver_code
            && raw != "unknown_outcome"
        {
            let mut error = with_refusal(fail_said("driver_refused", &said), structured);
            if error.detail.is_none() {
                error.detail = Some(SafeRefusalCode::parse_or_unknown(raw).into_string());
            }
            if error.recovery_action.is_none() {
                error.recovery_action = Some(clamp_recovery_action(
                    Some("refused"),
                    false,
                    raw_recovery_action(structured),
                    Some(raw),
                ));
            }
            return Some(error);
        }
        // A denied desktop portal (pinned Linux driver): prose only, no code. Nothing was captured
        // or sent, and only the person can grant it.
        if effect_undefined(structured)
            && driver_code.is_none()
            && !may_have_run()
            && is_linux_portal_denial(said.as_deref())
            && let Some(typed) = classify_pre_dispatch_refusal_code(
                Some("portal_consent_required"),
                &said,
                structured,
            )
        {
            return Some(typed);
        }
        let mut error = with_refusal(fail_said("downstream_failure", &said), structured);
        let explicit_started_effect = matches!(
            get(structured, "effect").and_then(Value::as_str),
            Some("partial" | "confirmed" | "suspected_noop")
        );
        let rpc_marked_possible_commit = reply
            .get("error")
            .and_then(|e| e.get("data"))
            .and_then(|d| d.get("safety"))
            .and_then(|s| s.get("possibleCommit"))
            == Some(&Value::Bool(true));
        if explicit_started_effect || rpc_marked_possible_commit {
            let outcome_safety = driver_outcome_safety(tool, reply, args);
            if outcome_safety.possible_commit {
                error.effect_started = true;
                error.safety = Some(outcome_safety);
            }
        }
        return Some(error);
    }
    None
}

fn focus_restoration_warning(value: Option<&Value>) -> Option<String> {
    let focus = object(value)?;
    let pid = safe_integer(focus.get("prior_pid"))
        .filter(|p| *p > 0.0)
        .map(js_integer);
    let reason =
        string(focus.get("reason")).map(|r| utf16_prefix(&collapse_js_space(r), 100).to_owned());
    let of_pid = |prefix: &str| {
        pid.as_ref()
            .map(|p| format!("{prefix}{p})"))
            .unwrap_or_default()
    };
    match focus.get("status").and_then(Value::as_str) {
        Some("abandoned") => Some(match reason.as_deref() {
            Some("panic") => format!(
                "focus restoration failed (panic): the prior app{} may not have been restored",
                of_pid(" (pid ")
            ),
            Some("unconfirmed") => format!(
                "focus restoration unconfirmed: the prior app{} may not be in front",
                of_pid(" (pid ")
            ),
            _ => format!(
                "focus restoration abandoned{}{}",
                reason
                    .as_deref()
                    .filter(|r| !r.is_empty())
                    .map(|r| format!(": {r}"))
                    .unwrap_or_default(),
                of_pid(" (prior app pid ")
            ),
        }),
        Some("restored") => Some(format!(
            "focus restored to the prior app{}",
            of_pid(" (pid ")
        )),
        _ => None,
    }
}

/// text.split(/(?<=[.!?])\s+/u): split at each run of JavaScript whitespace that follows ., ! or ?.
fn split_sentences(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut previous: Option<char> = None;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        if is_js_space(c) && matches!(previous, Some('.' | '!' | '?')) {
            parts.push(&text[start..at]);
            let mut end = at + c.len_utf8();
            while let Some(&(next_at, next)) = chars.peek() {
                if !is_js_space(next) {
                    break;
                }
                end = next_at + next.len_utf8();
                chars.next();
            }
            start = end;
            previous = None;
            continue;
        }
        previous = Some(c);
    }
    parts.push(&text[start..]);
    parts
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WarningSource {
    Input,
    Read,
}

/// Driver notes the model must see; only an input's own text can carry a disabled-action note.
pub fn driver_warnings(reply: &Value, source: WarningSource) -> Vec<String> {
    let fields = object(driver_value(reply));
    let texts = texts(object(reply.get("result")));
    let mut focus = get(fields, "focus_restoration").cloned();
    if !fields.is_some_and(|f| f.contains_key("focus_restoration")) {
        const PREFIX: &str = "focus_restoration: ";
        for text in texts.iter().flatten() {
            let Some(rest) = text.strip_prefix(PREFIX) else {
                continue;
            };
            if let Ok(parsed @ Value::Object(_)) = serde_json::from_str::<Value>(rest) {
                focus = Some(parsed);
                break;
            }
        }
    }
    let focus_warning = focus_restoration_warning(focus.as_ref());
    let is_string = |key: &str| get(fields, key).is_some_and(Value::is_string);
    let input_texts: &[Option<&str>] =
        if source == WarningSource::Input && !is_string("warning") && !is_string("note") {
            &texts
        } else {
            &[]
        };
    const UNVERIFIED: &str = "Its effect is unverified.";
    let marked = input_texts
        .iter()
        .flatten()
        .find(|t| t.contains(UNVERIFIED));
    // marked.split(UNVERIFIED, 2)[1]: the text between the first and any second mark.
    let after = marked.map(|m| {
        let rest = &m[m.find(UNVERIFIED).expect("contains") + UNVERIFIED.len()..];
        rest.find(UNVERIFIED).map_or(rest, |end| &rest[..end])
    });
    let fallback = if get(fields, "effect").and_then(Value::as_str) == Some("suspected_noop") {
        input_texts
            .iter()
            .flatten()
            .find(|t| t.contains("disabled"))
            .copied()
    } else {
        None
    };
    let disabled = after
        .or(fallback)
        .and_then(|text| {
            split_sentences(text)
                .into_iter()
                .find(|s| s.to_ascii_lowercase().contains("disabled"))
        })
        .map(str::to_owned);
    let focus_unconfirmed = (source == WarningSource::Input
        && get(fields, "focus_confirmed") == Some(&Value::Bool(false)))
    .then(|| "target focus was not confirmed after input; verify focus before typing".to_owned());
    let not_editable = refusal_code(fields) == Some("not_editable");
    let keys_not_sent = get(fields, "keys_sent") == Some(&Value::Bool(false));
    let not_sent_warning = if source == WarningSource::Input && not_editable && keys_not_sent {
        Some("target focus was not confirmed; no text or keys were sent".to_owned())
    } else if source == WarningSource::Input && keys_not_sent {
        Some("no text or keys were sent".to_owned())
    } else if source == WarningSource::Input && not_editable {
        Some("target element is not editable".to_owned())
    } else {
        None
    };
    let mut warnings: Vec<String> = Vec::new();
    for item in [
        focus_warning,
        focus_unconfirmed,
        not_sent_warning,
        disabled,
        string(get(fields, "note")).map(str::to_owned),
        string(get(fields, "warning")).map(str::to_owned),
    ]
    .into_iter()
    .flatten()
    {
        let item = utf16_prefix(js_trim(&collapse_js_space(&item)), 200).to_owned();
        if !item.is_empty() && !warnings.contains(&item) {
            warnings.push(item);
        }
    }
    warnings.truncate(4);
    warnings
}

/// v1 ScreenHostDispatchResult's receipt category.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchCategory {
    Confirmed,
    Partial,
    Refused,
    SuspectedNoop,
    Unverifiable,
}

/// v1 ScreenHostDispatchResult as driverResult fills it.
#[derive(Debug, Clone, PartialEq)]
pub struct DispatchResult {
    pub value: Option<Value>,
    pub category: DispatchCategory,
    pub warnings: Vec<String>,
    pub evidence: Vec<String>,
    pub safety: ActionOutcomeSafety,
    pub recovery_action: Option<RecoveryAction>,
}

/// An input tool's answer as a receipt category, read the way computer use reads it.
pub fn driver_result(tool: &str, reply: &Value) -> DispatchResult {
    let value = driver_value(reply);
    let fields = object(value);
    let effect = get(fields, "effect").and_then(Value::as_str);
    let focus_unconfirmed = get(fields, "focus_confirmed") == Some(&Value::Bool(false));
    let unreadable = readback_unreadable(fields);
    let not_editable = refusal_code(fields) == Some("not_editable");
    let keys_not_sent = get(fields, "keys_sent") == Some(&Value::Bool(false));
    // A typed or set value is confirmed only when the driver read it back (action_outcome.rs).
    let readback_missing = effect == Some("confirmed")
        && is_value_write_tool(Some(tool))
        && !value.is_some_and(value_write_proven);
    let category = match effect {
        Some("confirmed")
            if !focus_unconfirmed
                && !unreadable
                && !not_editable
                && !keys_not_sent
                && !readback_missing =>
        {
            DispatchCategory::Confirmed
        }
        Some("partial") => DispatchCategory::Partial,
        Some("refused") => DispatchCategory::Refused,
        Some("suspected_noop" | "no_drop" | "not_applied") => DispatchCategory::SuspectedNoop,
        _ if not_editable || keys_not_sent => DispatchCategory::SuspectedNoop,
        _ => DispatchCategory::Unverifiable,
    };
    let warnings = driver_warnings(reply, WarningSource::Input);
    let mut evidence = if category == DispatchCategory::Confirmed {
        vec!["driver:effect=confirmed".to_owned()]
    } else if category == DispatchCategory::Unverifiable
        && refusal_code(fields).is_none()
        && !keys_not_sent
    {
        Vec::new()
    } else {
        driver_evidence(fields)
    };
    if focus_unconfirmed {
        evidence.push("driver:focus_confirmed=false".to_owned());
    }
    if unreadable {
        evidence.push("driver:readback_available=false".to_owned());
    }
    if readback_missing {
        evidence.push("driver:value_readback=missing".to_owned());
    }
    let safety = driver_outcome_safety(Some(tool), reply, None);
    let recovery_action = match category {
        DispatchCategory::Confirmed => None,
        DispatchCategory::Partial
        | DispatchCategory::Unverifiable
        | DispatchCategory::SuspectedNoop => Some(clamp_recovery_action(
            effect,
            true,
            raw_recovery_action(fields),
            refusal_code(fields),
        )),
        DispatchCategory::Refused => Some(clamp_recovery_action(
            Some("refused"),
            safety.possible_commit,
            raw_recovery_action(fields),
            refusal_code(fields),
        )),
    };
    DispatchResult {
        value: value.cloned(),
        category,
        warnings,
        evidence,
        safety,
        recovery_action,
    }
}

#[cfg(test)]
mod structured_refusal_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn structured_codes_are_refused_in_flat_nested_and_error_envelopes() {
        for (code, expected, category) in [
            (
                "save_panel_restricted",
                "save_panel_restricted",
                "targetRefused",
            ),
            (
                "security_prompt_protected",
                "security_prompt",
                "appNotAllowed",
            ),
            ("POINTER_BUSY", "pointer_busy", "busy"),
        ] {
            for payload in [
                json!({"effect":"refused", "code":code, "retry_after_ms":123}),
                json!({"status":"refused", "refusal":{"code":code,"retry_after_ms":123}}),
                json!({"code":code,"retry_after_ms":123}),
            ] {
                let reply = json!({"result":{"isError":true,"structuredContent":payload}});
                let error = driver_error(&reply, Some("click"), None).unwrap();
                assert_eq!(error.code, expected, "{reply}");
                assert_eq!(error.refused, Some(category));
                assert_eq!(error.detail.as_deref(), Some(expected));
                assert!(!error.effect_started);
                if expected == "pointer_busy" {
                    assert!(error.next_step.contains("123 ms"));
                }
            }
            for payload in [
                json!({"effect":"refused", "code":code}),
                json!({"status":"refused", "refusal":{"code":code}}),
            ] {
                let reply = json!({"result":{"structuredContent":payload}});
                let error = driver_error(&reply, Some("click"), None).unwrap();
                assert_eq!(error.code, expected);
                assert_eq!(error.refused, Some(category));
            }
            let reply = json!({"result":{"isError":true,"structuredContent":{"effect":"unverifiable","code":code}}});
            assert!(driver_outcome_safety(Some("click"), &reply, None).possible_commit);
            let error = driver_error(&reply, Some("click"), None).unwrap();
            assert_ne!(error.code, expected, "{reply}");
            let conflict = json!({"status":"not_started","result":{"isError":true,"structuredContent":{"status":"refused","effect":"unverifiable","code":code}}});
            assert!(driver_outcome_safety(Some("click"), &conflict, None).possible_commit);
            assert_eq!(
                driver_error(&conflict, Some("click"), None).unwrap().code,
                "unknown_outcome"
            );
        }
    }

    #[test]
    fn unreadable_readback_never_maps_to_confirmed_and_clamps_recovery_action() {
        let reply = json!({
            "status": "settled",
            "result": {
                "isError": false,
                "structuredContent": {
                    "effect": "confirmed",
                    "readback_available": false,
                    "recovery_action": "retry"
                }
            }
        });
        let res = driver_result("set_value", &reply);
        assert_eq!(res.category, DispatchCategory::Unverifiable);
        assert!(res.safety.possible_commit);
        assert_eq!(res.recovery_action, Some(RecoveryAction::UseDifferentTool));
        assert!(
            res.evidence
                .contains(&"driver:readback_available=false".to_owned())
        );

        let partial = json!({
            "status": "settled",
            "result": {
                "isError": false,
                "structuredContent": {
                    "effect": "partial",
                    "code": "type_budget_exhausted",
                    "recovery_action": "retry"
                }
            }
        });
        let partial_res = driver_result("type_text", &partial);
        assert_eq!(partial_res.category, DispatchCategory::Partial);
        assert_eq!(
            partial_res.recovery_action,
            Some(RecoveryAction::UseDifferentTool)
        );
    }

    /// A value write (typed text, a set value) that the driver calls confirmed without saying it
    /// read the value back is a claim with no proof: it reads as unverifiable, never confirmed,
    /// and the receipt says the read-back was missing.
    #[test]
    fn a_value_write_confirmed_without_read_back_evidence_is_unverifiable() {
        for tool in ["type_text", "type_text_chars", "set_value"] {
            for payload in [
                json!({"effect": "confirmed"}),
                json!({"effect": "confirmed", "evidence": []}),
                json!({"effect": "confirmed", "verified": false}),
                json!({"effect": "confirmed", "verified": "true"}),
                json!({"effect": "confirmed", "evidence": "value_readback"}),
                json!({"effect": "confirmed", "evidence": [{"kind": "window_change", "detail": "a popup opened"}]}),
                json!({"effect": "confirmed", "evidence": [{"detail": "value_readback"}]}),
                json!({"effect": "confirmed", "verified": false, "evidence": [{"kind": "value_readback"}]}),
            ] {
                let reply = json!({"status": "settled", "result": {"isError": false, "structuredContent": payload}});
                let res = driver_result(tool, &reply);
                assert_eq!(
                    res.category,
                    DispatchCategory::Unverifiable,
                    "{tool} {payload}"
                );
                assert!(
                    res.evidence
                        .contains(&"driver:value_readback=missing".to_owned()),
                    "{tool} {payload}: {:?}",
                    res.evidence
                );
                assert!(!res.evidence.contains(&"driver:effect=confirmed".to_owned()));
                assert!(res.safety.possible_commit, "{tool} {payload}");
                assert_eq!(res.safety.code, "write_indeterminate", "{tool} {payload}");
                assert_eq!(res.recovery_action, Some(RecoveryAction::UseDifferentTool));
            }
        }
    }

    #[test]
    fn a_value_write_confirmed_with_read_back_evidence_stays_confirmed() {
        for tool in ["type_text", "type_text_chars", "set_value"] {
            for payload in [
                // The pinned drivers' own shape: verified mirrors a trusted read-back.
                json!({"effect": "confirmed", "verified": true, "path": "ax"}),
                json!({"effect": "confirmed", "evidence": [{"kind": "value_readback", "detail": "value read back as 42"}]}),
                json!({"effect": "confirmed", "evidence": [{"kind": "window_change"}, {"kind": "accessibility_readback"}]}),
                json!({"effect": "confirmed", "evidence": [{"kind": "browser_readback"}]}),
            ] {
                let reply = json!({"status": "settled", "result": {"isError": false, "structuredContent": payload}});
                let res = driver_result(tool, &reply);
                assert_eq!(
                    res.category,
                    DispatchCategory::Confirmed,
                    "{tool} {payload}"
                );
                assert_eq!(res.safety.code, "write_committed", "{tool} {payload}");
                assert_eq!(res.recovery_action, None);
            }
        }
        // Tools that do not write a value keep reading the driver's confirmed as before.
        for tool in ["click", "press_key", "scroll"] {
            let reply = json!({"status": "settled", "result": {"isError": false, "structuredContent": {"effect": "confirmed"}}});
            assert_eq!(
                driver_result(tool, &reply).category,
                DispatchCategory::Confirmed,
                "{tool}"
            );
        }
    }

    #[test]
    fn new_refusal_codes_and_clamped_recovery_action() {
        let confirm = json!({
            "status": "settled",
            "result": {
                "isError": true,
                "structuredContent": {
                    "effect": "refused",
                    "code": "confirmation_required",
                    "recovery_action": "ask_user"
                }
            }
        });
        let err = driver_error(&confirm, Some("press_key"), None).unwrap();
        assert_eq!(err.code, "confirmation_required");
        assert!(!err.effect_started);
        assert_eq!(err.recovery_action, Some(RecoveryAction::AskUser));

        let shot = json!({
            "status": "settled",
            "result": {
                "isError": true,
                "structuredContent": {
                    "effect": "refused",
                    "code": "screenshot_required",
                    "recovery_action": "use_different_tool"
                }
            }
        });
        let shot_err = driver_error(&shot, Some("zoom"), None).unwrap();
        assert_eq!(shot_err.code, "screenshot_required");
        assert!(!shot_err.effect_started);
        assert_eq!(
            shot_err.recovery_action,
            Some(RecoveryAction::UseDifferentTool)
        );

        let partial_err_reply = json!({
            "status": "settled",
            "result": {
                "isError": true,
                "structuredContent": {
                    "effect": "partial",
                    "code": "type_budget_exhausted",
                    "recovery_action": "retry"
                }
            }
        });
        let clamped = driver_error(&partial_err_reply, Some("type_text"), None).unwrap();
        assert_eq!(
            clamped.recovery_action,
            Some(RecoveryAction::UseDifferentTool)
        );
        assert_eq!(
            clamped.effective_recovery_action(),
            RecoveryAction::UseDifferentTool
        );
    }

    #[test]
    fn unknown_driver_refusal_never_collapses_to_permission_denied() {
        for raw_code in [
            "future_unknown_code_xyz",
            "window_not_key",
            "menu_path_unavailable",
            "element_disabled",
            "ax_timeout",
        ] {
            let reply = json!({
                "status": "settled",
                "result": {
                    "isError": true,
                    "structuredContent": {
                        "effect": "refused",
                        "code": raw_code
                    }
                }
            });
            let err = driver_error(&reply, Some("click"), None).unwrap();
            assert_eq!(err.code, "driver_refused", "{raw_code}");
            assert_ne!(err.code, "permission_denied", "{raw_code}");
            assert_ne!(err.code, "unknown_outcome", "{raw_code}");
            assert!(!err.effect_started, "{raw_code}");
            assert_eq!(err.detail.as_deref(), Some(raw_code));
        }

        // Effect-less pre-dispatch errors (`isError: true` without `effect`) must not drop to downstream_failure.
        for (raw_code, expected) in [
            ("invalid_arguments", "invalid_argument"),
            ("stale_element_token", "stale_reference"),
            ("not_editable", "not_editable"),
            ("action_unavailable", "unsupported"),
            ("input_busy", "unavailable"),
            ("uac_prompt", "security_prompt"),
            ("uipi_blocked", "elevated_window_restricted"),
            ("session_0", "computer_use_unavailable"),
            ("uia_helper_missing", "computer_use_driver_missing"),
            ("wayland_portal_denied", "portal_consent_required"),
            ("atspi_unavailable", "unsupported"),
            ("no_compositor", "unavailable"),
        ] {
            let reply = json!({
                "status": "settled",
                "result": {
                    "isError": true,
                    "structuredContent": {
                        "code": raw_code
                    }
                }
            });
            let err = driver_error(&reply, Some("click"), None).unwrap();
            assert_eq!(err.code, expected, "{raw_code}");
            assert!(!err.effect_started, "{raw_code}");
        }
    }

    #[test]
    fn not_editable_and_keys_sent_false_are_never_disguised_as_unverifiable() {
        // FocusDispatch::Indeterminate: isError: false, effect: "unverifiable", code: "not_editable", keys_sent: false
        let indeterminate = json!({
            "status": "settled",
            "result": {
                "isError": false,
                "structuredContent": {
                    "code": "not_editable",
                    "effect": "unverifiable",
                    "keys_sent": false,
                    "message": "the focus action was not confirmed; no value or keys were sent."
                }
            }
        });
        let res = driver_result("type_text", &indeterminate);
        assert_eq!(res.category, DispatchCategory::SuspectedNoop);
        assert!(
            res.warnings
                .iter()
                .any(|w| w.contains("no text or keys were sent")),
            "expected honest not-sent warning: {:?}",
            res.warnings
        );
        assert!(
            res.evidence
                .contains(&"driver:code=not_editable".to_owned())
        );
        assert!(res.evidence.contains(&"driver:keys_sent=false".to_owned()));
        assert_eq!(res.recovery_action, Some(RecoveryAction::UseDifferentTool));

        // FocusDispatch::SentAx: isError: false, effect: "partial", code: "not_editable", keys_sent: false
        let partial = json!({
            "status": "settled",
            "result": {
                "isError": false,
                "structuredContent": {
                    "code": "not_editable",
                    "effect": "partial",
                    "keys_sent": false
                }
            }
        });
        let partial_res = driver_result("type_text", &partial);
        assert_eq!(partial_res.category, DispatchCategory::Partial);
        assert!(
            partial_res
                .warnings
                .iter()
                .any(|w| w.contains("no text or keys were sent"))
        );
        assert!(
            partial_res
                .evidence
                .contains(&"driver:keys_sent=false".to_owned())
        );

        // FocusDispatch::None: effect: "refused", code: "not_editable", keys_sent: false
        let refused = json!({
            "status": "settled",
            "result": {
                "isError": true,
                "structuredContent": {
                    "code": "not_editable",
                    "effect": "refused",
                    "keys_sent": false
                }
            }
        });
        let err = driver_error(&refused, Some("type_text"), None).unwrap();
        assert_eq!(err.code, "not_editable");
        assert!(!err.effect_started);
    }

    #[test]
    fn possible_commit_is_error_partial_and_jsonrpc_error_set_effect_started() {
        // isError: true with explicit non-refusal effect ("partial") preserves effect_started + safety.
        let partial_err = json!({
            "status": "settled",
            "result": {
                "isError": true,
                "structuredContent": {
                    "code": "interrupted",
                    "effect": "partial"
                },
                "content": [{"type": "text", "text": "input interrupted mid-click"}]
            }
        });
        let err = driver_error(&partial_err, Some("click"), None).unwrap();
        assert_eq!(err.code, "downstream_failure");
        assert!(
            err.effect_started,
            "isError: true + effect: partial must set effect_started = true"
        );
        assert_eq!(
            err.safety.as_ref().map(|s| s.possible_commit),
            Some(true),
            "isError: true + effect: partial must attach safety.possible_commit = true"
        );

        // JSON-RPC -32000 error envelope marked with data.safety.possibleCommit = true.
        let rpc_err = json!({
            "jsonrpc": "2.0",
            "id": 9,
            "error": {
                "code": -32000,
                "message": "driver crashed after posting click",
                "data": {
                    "safety": {
                        "possibleCommit": true
                    }
                }
            }
        });
        let err2 = driver_error(&rpc_err, Some("click"), None).unwrap();
        assert_eq!(err2.code, "downstream_failure");
        assert!(
            err2.effect_started,
            "JSON-RPC -32000 error with possibleCommit must set effect_started = true"
        );
        assert_eq!(
            err2.safety.as_ref().map(|s| s.possible_commit),
            Some(true),
            "JSON-RPC -32000 error must attach safety.possible_commit = true"
        );
    }

    #[test]
    fn human_yield_and_typing_codes_preserve_distinct_metadata_and_soft_yield_retry() {
        let yield_reply = json!({
            "status": "settled",
            "result": {
                "isError": true,
                "structuredContent": {
                    "effect": "refused",
                    "code": "human_yield",
                    "driverCode": "foreground_window_input_active",
                    "human_yield": true,
                    "frontmost": "com.kakao.KakaoTalkMac",
                    "window_scope": "same_window",
                    "idle_ms": 420,
                    "retry_after_ms": 2580
                }
            }
        });
        let err = driver_error(&yield_reply, Some("click"), None).unwrap();
        assert_eq!(err.code, "human_yield");
        assert_ne!(err.code, "user_interacting");
        assert_eq!(err.refused, Some("targetRefused"));
        assert_eq!(
            err.detail.as_deref(),
            Some("foreground_window_input_active")
        );
        assert_eq!(err.recovery_action, Some(RecoveryAction::Retry));
        assert!(!err.effect_started);
        assert!(err.next_step.contains("2580 ms"), "{}", err.next_step);
        assert!(err.evidence.contains(&"driver:code=human_yield".to_owned()));
        assert!(
            err.evidence
                .contains(&"driver:driver_code=foreground_window_input_active".to_owned())
        );
        assert!(err.evidence.contains(&"driver:human_yield=true".to_owned()));
        assert!(
            err.evidence
                .contains(&"driver:frontmost=com.kakao.KakaoTalkMac".to_owned())
        );
        assert!(
            err.evidence
                .contains(&"driver:window_scope=same_window".to_owned())
        );
        assert!(err.evidence.contains(&"driver:idle_ms=420".to_owned()));
        assert!(
            err.evidence
                .contains(&"driver:retry_after_ms=2580".to_owned())
        );

        let meta = driver_refusal_metadata(&yield_reply).expect("structured yield metadata");
        assert_eq!(
            meta,
            DriverRefusalMetadata {
                driver_code: Some("foreground_window_input_active".into()),
                human_yield: true,
                frontmost: Some("com.kakao.KakaoTalkMac".into()),
                window_scope: Some("same_window".into()),
                idle_ms: Some(420),
                retry_after_ms: Some(2580),
            }
        );
        assert_eq!(
            meta.to_json(),
            json!({
                "driverCode": "foreground_window_input_active",
                "humanYield": true,
                "frontmost": "com.kakao.KakaoTalkMac",
                "windowScope": "same_window",
                "idleMs": 420,
                "retryAfterMs": 2580
            })
        );

        // Distinct legacy typing/foreground codes keep their exact raw code in `detail` + Retry.
        for code in [
            "user_actively_typing",
            "recent_hid_keydown_would_misdirect",
            "foreground_user_active",
        ] {
            let reply = json!({
                "status": "settled",
                "result": {
                    "isError": true,
                    "structuredContent": {
                        "effect": "refused",
                        "code": code,
                        "frontmost": "com.apple.TextEdit",
                        "window_scope": "same_window",
                        "idle_ms": 150,
                        "retry_after_ms": 1000
                    }
                }
            });
            let err = driver_error(&reply, Some("type_text"), None).unwrap();
            assert_eq!(err.code, "user_interacting");
            assert_eq!(err.detail.as_deref(), Some(code));
            assert_eq!(err.recovery_action, Some(RecoveryAction::Retry));
            assert!(
                err.evidence
                    .contains(&"driver:window_scope=same_window".to_owned())
            );
        }

        // Explicit `human_yield: true` with a distinct driver `code` must preserve
        // `error.code == "human_yield"` while keeping the distinct raw code in `detail`.
        let flagged_yield = json!({
            "status": "settled",
            "result": {
                "isError": true,
                "structuredContent": {
                    "effect": "refused",
                    "code": "foreground_window_input_active",
                    "human_yield": true,
                    "frontmost": "com.apple.Safari",
                    "window_scope": "same_window",
                    "idle_ms": 180,
                    "retry_after_ms": 1500
                }
            }
        });
        let err = driver_error(&flagged_yield, Some("click"), None)
            .expect("explicit human_yield flag yields typed error");
        assert_eq!(err.code, "human_yield");
        assert_eq!(
            err.detail.as_deref(),
            Some("foreground_window_input_active")
        );
        assert_eq!(err.recovery_action, Some(RecoveryAction::Retry));
        let meta = driver_refusal_metadata(&flagged_yield).expect("yield metadata");
        assert!(meta.human_yield);
        assert_eq!(
            meta.driver_code.as_deref(),
            Some("foreground_window_input_active")
        );
        assert_eq!(meta.frontmost.as_deref(), Some("com.apple.Safari"));
        assert_eq!(meta.idle_ms, Some(180));
        assert_eq!(meta.retry_after_ms, Some(1500));
    }

    #[test]
    fn unclassified_refusal_and_error_codes_preserve_raw_code_and_never_collapse_to_permission_denied()
     {
        for raw_code in [
            "close_button_blocked",
            "settings_window_modal",
            "ax_close_failed",
        ] {
            // Explicit pre-dispatch refusal (`status: "refused"` or `effect: "refused"`):
            for payload in [
                json!({ "status": "refused", "code": raw_code }),
                json!({ "effect": "refused", "code": raw_code }),
                json!({ "status": "refused", "refusal": { "code": raw_code } }),
            ] {
                let reply = json!({
                    "status": "settled",
                    "result": {
                        "isError": true,
                        "structuredContent": payload
                    }
                });
                let err = driver_error(&reply, Some("click"), None).unwrap();
                assert_eq!(err.code, "driver_refused", "{raw_code}");
                assert_ne!(err.code, "permission_denied", "{raw_code}");
                assert_eq!(err.detail.as_deref(), Some(raw_code));
                assert!(!err.effect_started);
            }

            // Read-only tool (`get_accessibility_tree`) with no `effect` cannot have committed a write:
            let read_err = driver_error(
                &json!({
                    "status": "settled",
                    "result": {
                        "isError": true,
                        "structuredContent": { "code": raw_code }
                    }
                }),
                Some("get_accessibility_tree"),
                None,
            )
            .unwrap();
            assert_eq!(read_err.code, "driver_refused", "{raw_code}");
            assert_ne!(read_err.code, "permission_denied", "{raw_code}");
            assert_eq!(read_err.detail.as_deref(), Some(raw_code));
            assert!(!read_err.effect_started);

            // Write tool (`click`) with omitted `effect` keeps `downstream_failure` fail-closed
            // safety while still preserving raw `detail` (never flattening to `permission_denied`).
            let write_err = driver_error(
                &json!({
                    "status": "settled",
                    "result": {
                        "isError": true,
                        "structuredContent": { "code": raw_code }
                    }
                }),
                Some("click"),
                None,
            )
            .unwrap();
            assert_eq!(write_err.code, "downstream_failure", "{raw_code}");
            assert_ne!(write_err.code, "permission_denied", "{raw_code}");
            assert!(
                write_err
                    .evidence
                    .contains(&format!("driver:code={raw_code}")),
                "{:?}",
                write_err.evidence
            );
        }
    }

    /// The pinned Windows driver's refusals (platform-windows input_refusal.rs, input/uipi.rs,
    /// input/swallow_probe.rs, input/delivery.rs, terminal.rs), in the shapes it sends.
    #[test]
    fn pinned_windows_driver_refusals_route_honestly() {
        use crate::cua::refusal_routing::{RefusalTier, classify_refusal_tier};
        let envelope = |structured: Value| {
            json!({
                "status": "settled",
                "result": {
                    "isError": true,
                    "content": [{"type": "text", "text": "Driver words."}],
                    "structuredContent": structured
                }
            })
        };
        // InputRefused::tool_result.
        let input_refused = |code: &str, reason: &str| {
            envelope(json!({
                "status": "refused",
                "code": code,
                "effect": "refused",
                "effect_started": false,
                "nothing_sent": true,
                "refusal": {"code": code, "reason": reason, "message": "Driver words."}
            }))
        };
        // UIPI: the integrity preflight, a token it could not read, and the background route.
        for (raw, reply) in [
            (
                "target_elevated",
                input_refused("target_elevated", "integrity_higher"),
            ),
            (
                "target_elevated",
                input_refused("target_elevated", "target_token_access_denied"),
            ),
            (
                "input_preflight_failed",
                input_refused("input_preflight_failed", "target_token_unreadable"),
            ),
            (
                "background_uipi_blocked",
                envelope(json!({
                    "code": "background_uipi_blocked",
                    "effect": "refused",
                    "escalation": {"recommended": "foreground", "reason": "r"}
                })),
            ),
        ] {
            let err = driver_error(&reply, Some("click"), None).unwrap();
            assert_eq!(err.code, "elevated_window_restricted", "{raw}");
            assert_eq!(err.refused, Some("appNotAllowed"), "{raw}");
            assert_eq!(err.detail.as_deref(), Some(raw));
            assert_eq!(err.recovery_action, Some(RecoveryAction::AskUser), "{raw}");
            assert!(!err.effect_started, "{raw}");
            assert_eq!(
                classify_refusal_tier(Some(raw), err.code),
                RefusalTier::HardBlock,
                "{raw}"
            );
        }
        // A background stroke interrupted part way may have landed: never "nothing sent".
        let interrupted =
            envelope(json!({"code": "background_uipi_blocked", "effect": "unverifiable"}));
        let err = driver_error(&interrupted, Some("click"), None).unwrap();
        assert_eq!(err.code, "unknown_outcome");
        assert!(err.effect_started);

        // Swallowed input: refused before injecting, Tier 1, ask the person.
        let swallowed = envelope(json!({"code": "sendinput_swallowed", "effect": "refused"}));
        let err = driver_error(&swallowed, Some("type_text"), None).unwrap();
        assert_eq!(err.code, "input_swallowed");
        assert_eq!(err.refused, Some("appNotAllowed"));
        assert_eq!(err.detail.as_deref(), Some("sendinput_swallowed"));
        assert_eq!(err.recovery_action, Some(RecoveryAction::AskUser));
        assert!(!err.effect_started);
        assert_eq!(
            classify_refusal_tier(Some("sendinput_swallowed"), err.code),
            RefusalTier::HardBlock
        );

        // Short SendInput after some keys went in: the write chain's unverifiable effect.
        let short =
            envelope(json!({"path": "key_events", "verified": false, "effect": "unverifiable"}));
        let err = driver_error(&short, Some("type_text"), None).unwrap();
        assert_eq!(err.code, "unknown_outcome");
        assert!(err.effect_started);
        // A foreground fallback whose outcome the driver could not tell.
        let uncertain = envelope(json!({"effect": "uncertain"}));
        let err = driver_error(&uncertain, Some("click"), None).unwrap();
        assert_ne!(err.recovery_action, Some(RecoveryAction::Retry), "{err:?}");

        // Capture affinity (WDA_EXCLUDEFROMCAPTURE or WDA_MONITOR) and a minimized window.
        for reason in ["exclude_from_capture", "window_minimized"] {
            let err = driver_error(
                &input_refused("capture_excluded", reason),
                Some("get_window_state"),
                None,
            )
            .unwrap();
            assert_eq!(err.code, "capture_excluded", "{reason}");
            assert_eq!(err.refused, Some("targetRefused"));
            assert_eq!(err.recovery_action, Some(RecoveryAction::UseDifferentTool));
            assert_eq!(
                classify_refusal_tier(Some("capture_excluded"), err.code),
                RefusalTier::PassThrough
            );
        }

        // Operational Windows refusals stay Tier 2 with a typed answer.
        for (raw, expected) in [
            ("window_occluded", "unsupported"),
            ("point_outside_desktop", "invalid_argument"),
        ] {
            let err = driver_error(&input_refused(raw, "covered"), Some("click"), None).unwrap();
            assert_eq!(err.code, expected, "{raw}");
            assert_eq!(
                classify_refusal_tier(Some(raw), err.code),
                RefusalTier::PassThrough,
                "{raw}"
            );
        }
        let console = envelope(json!({
            "code": "input_delivery_unavailable",
            "effect": "refused",
            "retryable": false,
            "alternative_route": "process_or_pty"
        }));
        let err = driver_error(&console, Some("type_text"), None).unwrap();
        assert_eq!(err.code, "unsupported");
        assert_eq!(err.recovery_action, Some(RecoveryAction::UseDifferentTool));
    }
    /// The pinned Linux driver's refusals (goat-cu platform-linux tools/impl_.rs
    /// `input_error_result`, `linux_input_error`, `hyprland_input_result`; tools/set_value.rs;
    /// tools/drag.rs; wayland/portal_screenshot.rs, wayland/portal_screencast.rs), in the shapes it
    /// sends, read through the intake every live reply takes (normalize_driver_effect, then
    /// mark_unverified, as CuaDriver::call_envelope does).
    #[test]
    fn pinned_linux_driver_refusals_route_honestly() {
        use crate::cua::driver_outcome::{mark_unverified, normalize_driver_effect};
        use crate::cua::refusal_routing::{RefusalTier, classify_refusal_tier};
        let intake = |tool: &str, text: &str, structured: Option<Value>| {
            let mut result = json!({
                "isError": true,
                "content": [{"type": "text", "text": text}],
            });
            if let Some(mut structured) = structured {
                normalize_driver_effect(&mut structured);
                result["structuredContent"] = structured;
            }
            mark_unverified(
                Some(tool),
                json!({"status": "settled", "result": result}),
                Some(&json!({})),
            )
        };
        let tier = |reply: &Value, err: &ScreenRunError| {
            classify_refusal_tier(driver_refusal_code(reply), err.code)
        };

        // effect "none" where the driver refused before any input: nothing sent, never a possibly
        // committed downstream failure.
        for (tool, structured, code) in [
            (
                "type_text",
                json!({"code": "foreground_unavailable", "effect": "none",
                       "detail": "foreground_unavailable: control character U+0008 cannot be typed; nothing was typed"}),
                "unavailable",
            ),
            (
                "click",
                json!({"code": "element_bounds_unavailable", "effect": "none", "element_index": 4}),
                "driver_refused",
            ),
            (
                "click",
                json!({"code": "stale_element_token", "effect": "none"}),
                "stale_reference",
            ),
        ] {
            let reply = intake(tool, "Driver words.", Some(structured));
            let err = driver_error(&reply, Some(tool), None).unwrap();
            assert_eq!(err.code, code, "{reply}");
            assert!(!err.effect_started, "{reply}");
            assert!(
                !driver_outcome_safety(Some(tool), &reply, None).possible_commit,
                "{reply}"
            );
        }
        // effect "none" after input may have left: unverifiable, never "nothing sent".
        for (tool, structured) in [
            // spawn_blocking_bounded: the worker may already have sent keys.
            (
                "type_text",
                json!({"code": "foreground_timeout", "effect": "none"}),
            ),
            // The combo was clicked open (and maybe Escape sent) before the option was missing.
            (
                "set_value",
                json!({"code": "option_not_found", "effect": "none"}),
            ),
            (
                "click",
                json!({"code": "background_pointer_failed", "effect": "none", "path": "mpx_pointer"}),
            ),
            (
                "hotkey",
                json!({"code": "close_window_failed", "effect": "none"}),
            ),
        ] {
            let reply = intake(tool, "Driver words.", Some(structured));
            let err = driver_error(&reply, Some(tool), None).unwrap();
            assert_eq!(err.code, "unknown_outcome", "{reply}");
            assert!(err.effect_started, "{reply}");
        }

        // Hyprland refusals the driver wraps in background/foreground_unavailable.
        let wrapped = |code: &str, reason: &str, extra: Value| {
            let mut structured = json!({
                "ok": false, "code": code, "reason": reason, "detail": "compositor words",
                "effect": "refused", "route": "synthetic_events", "verified": false,
            });
            if let (Some(map), Value::Object(extra)) = (structured.as_object_mut(), extra) {
                map.extend(extra);
            }
            intake(
                "click",
                &format!("{code} ({reason}): compositor words"),
                Some(structured),
            )
        };
        // A locked session (explain_session_unavailable): Tier 1, ask the person.
        for reply in [
            wrapped(
                "background_unavailable",
                "session_unavailable",
                json!({"unavailable": "session_locked", "session_locked": true}),
            ),
            wrapped(
                "foreground_unavailable",
                "foreground_session_unavailable",
                json!({"unavailable": "session_locked"}),
            ),
        ] {
            let err = driver_error(&reply, Some("click"), None).unwrap();
            assert_eq!(err.code, "screen_locked", "{reply}");
            assert_eq!(err.refused, Some("screenLocked"));
            assert_eq!(err.recovery_action, Some(RecoveryAction::AskUser));
            assert!(!err.effect_started);
            assert_eq!(tier(&reply, &err), RefusalTier::HardBlock, "{reply}");
        }
        // The compositor waits for the person's approval (the driver's own tier: security), even
        // when the driver suggests another route.
        for reason in ["permission_required", "pending_operator_approval"] {
            let reply = wrapped(
                "background_unavailable",
                reason,
                json!({"challenge": "c", "recovery_action": "use_different_tool"}),
            );
            let err = driver_error(&reply, Some("click"), None).unwrap();
            assert_eq!(err.code, "permission_required", "{reason}");
            assert_eq!(err.refused, Some("permissionsPending"));
            assert_eq!(err.detail.as_deref(), Some(reason));
            assert_eq!(
                err.recovery_action,
                Some(RecoveryAction::AskUser),
                "{reason}"
            );
            assert_eq!(tier(&reply, &err), RefusalTier::HardBlock, "{reason}");
        }
        // Operational Hyprland refusals: Tier 2 with their own answer.
        for (reason, extra, code, refused, recovery) in [
            (
                "lane_busy",
                json!({}),
                "unavailable",
                "busy",
                RecoveryAction::Retry,
            ),
            (
                "primary_target_busy",
                json!({}),
                "unavailable",
                "busy",
                RecoveryAction::Retry,
            ),
            (
                "plugin_shutdown",
                json!({}),
                "unavailable",
                "helperUnavailable",
                RecoveryAction::UseDifferentTool,
            ),
            (
                "desktop_changed",
                json!({}),
                "stale_reference",
                "staleElement",
                RecoveryAction::UseDifferentTool,
            ),
            (
                "stale_target",
                json!({}),
                "stale_reference",
                "staleElement",
                RecoveryAction::UseDifferentTool,
            ),
            (
                "client_xwayland",
                json!({"hint": "h"}),
                "unsupported",
                "backgroundUnavailable",
                RecoveryAction::UseDifferentTool,
            ),
            (
                "session_unavailable",
                json!({"unavailable": "compositor_dpms_off", "display_asleep": true}),
                "unsupported",
                "backgroundUnavailable",
                RecoveryAction::UseDifferentTool,
            ),
        ] {
            let reply = wrapped("background_unavailable", reason, extra);
            let err = driver_error(&reply, Some("click"), None).unwrap();
            assert_eq!(err.code, code, "{reason}");
            assert_eq!(err.refused, Some(refused), "{reason}");
            assert_eq!(err.recovery_action, Some(recovery), "{reason}");
            assert!(!err.effect_started, "{reason}");
            assert_eq!(tier(&reply, &err), RefusalTier::PassThrough, "{reason}");
        }
        // Keys the compositor acknowledged before an interruption stay partial.
        let partial = intake(
            "type_text",
            "background_unavailable (text_interrupted): lane lost",
            Some(json!({
                "ok": false, "code": "background_unavailable", "reason": "text_interrupted",
                "effect": "partial", "delivery": {"mode": "background", "delivered_count": 3}
            })),
        );
        let err = driver_error(&partial, Some("type_text"), None).unwrap();
        assert!(err.effect_started, "{partial}");
        assert_ne!(err.recovery_action, Some(RecoveryAction::Retry));
        // A locked session wrapped around keys that already landed is not "nothing sent" either.
        let locked_partial = intake(
            "type_text",
            "background_unavailable (session_unavailable)",
            Some(json!({
                "ok": false, "code": "background_unavailable", "reason": "session_unavailable",
                "unavailable": "session_locked", "effect": "partial",
                "delivery": {"mode": "background", "delivered_count": 1}
            })),
        );
        let err = driver_error(&locked_partial, Some("type_text"), None).unwrap();
        assert!(err.effect_started, "{locked_partial}");

        // /dev/uinput: as the cause of a background refusal, and as its own code.
        let cause = intake(
            "press_key",
            "Background delivery is not available",
            Some(json!({
                "code": "background_unavailable", "cause": "uinput_unavailable",
                "detail": "Linux uinput device unavailable: Permission denied", "effect": "refused",
                "escalation": {"recommended": "foreground", "reason": "r"}
            })),
        );
        let err = driver_error(&cause, Some("press_key"), None).unwrap();
        assert_eq!(err.code, "unsupported");
        assert_eq!(err.detail.as_deref(), Some("uinput_unavailable"));
        assert_eq!(driver_refusal_code(&cause), Some("uinput_unavailable"));
        assert_eq!(tier(&cause, &err), RefusalTier::PassThrough);
        let own = intake(
            "click",
            "Linux uinput device unavailable: disabled on KDE Plasma X11",
            Some(json!({"code": "uinput_unavailable"})),
        );
        let err = driver_error(&own, Some("click"), None).unwrap();
        assert_eq!(err.code, "unsupported", "{own}");
        assert!(!err.effect_started);
        assert_eq!(err.recovery_action, Some(RecoveryAction::UseDifferentTool));

        // Linux-only refusals before any input.
        for (tool, code, expected) in [
            ("press_key", "popup_keyboard_grab", "unsupported"),
            ("hotkey", "wm_chord_unavailable", "unsupported"),
            ("drag", "modified_pointer_unavailable", "unsupported"),
            ("click", "target_occluded", "unsupported"),
            ("click", "stale_observation", "stale_reference"),
        ] {
            let reply = intake(
                tool,
                "Driver words.",
                Some(json!({"code": code, "effect": "refused", "verified": false})),
            );
            let err = driver_error(&reply, Some(tool), None).unwrap();
            assert_eq!(err.code, expected, "{code}");
            assert_eq!(err.detail.as_deref(), Some(code), "{code}");
            assert!(!err.effect_started, "{code}");
            assert_eq!(tier(&reply, &err), RefusalTier::PassThrough, "{code}");
        }

        // Desktop portal denials carry words only: Tier 1 consent, ask the person.
        for text in [
            "get_window_state: xdg-desktop-portal Screenshot denied: Cancelled. Grant screenshot permission for this process in the desktop's privacy settings and retry.",
            "xdg-desktop-portal Screenshot not granted: the portal ended the request without a screenshot and gave no reason.",
            "portal ScreenCast start was refused (consent denied or dialog dismissed): Cancelled",
            "portal ScreenCast consent was not granted within 60s",
        ] {
            let reply = intake("get_window_state", text, None);
            let err = driver_error(&reply, Some("get_window_state"), None).unwrap();
            assert_eq!(err.code, "portal_consent_required", "{text}");
            assert_eq!(err.refused, Some("permissionsNotGranted"));
            assert_eq!(err.recovery_action, Some(RecoveryAction::AskUser));
            assert_eq!(tier(&reply, &err), RefusalTier::HardBlock, "{text}");
        }
        // Other portal failures (not running, unresponsive) are not a consent question.
        let unreachable = intake(
            "get_window_state",
            "portal ScreenCast proxy unreachable: ServiceUnknown. Install xdg-desktop-portal-gnome.",
            None,
        );
        let err = driver_error(&unreachable, Some("get_window_state"), None).unwrap();
        assert_ne!(err.code, "portal_consent_required");
    }

    #[test]
    fn only_effect_none_proven_before_input_reads_as_refused() {
        use crate::cua::driver_outcome::normalize_driver_effect;
        let normalized = |mut value: Value| {
            normalize_driver_effect(&mut value);
            value
        };
        let refused = normalized(json!({"code": "foreground_unavailable", "effect": "none"}));
        assert_eq!(refused["effect"], "refused");
        assert_eq!(refused["driver_effect"], "none");
        let nested =
            normalized(json!({"refusal": {"code": "stale_element_token"}, "effect": "none"}));
        assert_eq!(nested["effect"], "refused");
        for code in [
            "foreground_timeout",
            "option_not_found",
            "set_value_unavailable",
            "x",
        ] {
            let value = normalized(json!({"code": code, "effect": "none"}));
            assert_eq!(value["effect"], "unverifiable", "{code}");
        }
        assert_eq!(
            normalized(json!({"effect": "none"}))["effect"],
            "unverifiable"
        );
        // Contract effects are untouched.
        for effect in ["refused", "partial", "confirmed", "unverifiable"] {
            let value = normalized(json!({"code": "foreground_unavailable", "effect": effect}));
            assert_eq!(value["effect"], effect);
            assert!(value.get("driver_effect").is_none());
        }
    }
}
