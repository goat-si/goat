//! Port of v1 packages/shared/src/actionOutcomeSafety.ts @ 916b5ccc1b2, and of the driver-reply
//! half of packages/shared/src/computerUseActions.ts @ 916b5ccc1b2 (PRE_DISPATCH_CODES,
//! REFUSAL_CODES, actionResultFromDriver). driverCallFor, the other half, maps app methods to
//! driver arguments and comes with the input slice.
//!
//! One deliberate difference: v1 carries an unappliedInput diagnostic (the field, the requested
//! and the applied text) on some outcomes. It never changes possibleCommit, retryClass or code,
//! and it holds the typed text, which GOAT 2's screen port must not carry, so it is left out.

use serde::Serialize;
use serde_json::Value;

use super::js::js_trim;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RetryClass {
    Never,
    FixInput,
    SameKey,
    NewKey,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WriteStatus {
    NotApplicable,
    NotStarted,
    RejectedBeforeCommit,
    MayHaveApplied,
    Committed,
}

/// v1 ActionOutcomeSafety (contracts/actionOutcomeSafety.ts) without unappliedInput.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionOutcomeSafety {
    pub possible_commit: bool,
    pub retry_class: RetryClass,
    pub write_status: WriteStatus,
    /// One of v1's ActionOutcomeCode literals.
    pub code: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectKind {
    Read,
    Write,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutcomeStatus {
    Completed,
    Refused,
    Unapplied,
    Partial,
    TimedOut,
    Indeterminate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusalCategory {
    Transient,
    Reobserve,
    FixInput,
    Terminal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActionOutcomeInput {
    pub effect: EffectKind,
    pub status: OutcomeStatus,
    /// Whether input already crossed the dispatch gate before a timeout or interruption occurred.
    pub dispatched: Option<bool>,
    pub refusal_category: Option<RefusalCategory>,
}

impl ActionOutcomeInput {
    pub fn new(effect: EffectKind, status: OutcomeStatus) -> Self {
        Self {
            effect,
            status,
            dispatched: None,
            refusal_category: None,
        }
    }
    pub fn dispatched(mut self, dispatched: bool) -> Self {
        self.dispatched = Some(dispatched);
        self
    }
    pub fn category(mut self, category: RefusalCategory) -> Self {
        self.refusal_category = Some(category);
        self
    }
}

const TRANSIENT_CU_REFUSALS: &[&str] = &["busy", "helperUnavailable"];
const REOBSERVE_CU_REFUSALS: &[&str] = &[
    "staleElement",
    "epochChanged",
    "windowNotFound",
    "ownerMismatch",
    "targetGone",
];
const FIX_INPUT_CU_REFUSALS: &[&str] = &[
    "invalidRequest",
    "frameTooLarge",
    "foregroundNotAllowed",
    "backgroundUnavailable",
    "targetRefused",
    "leaseRequired",
];
/// Closed Tier 1 terminal refusal allowlist. Any unknown/future refusal reason defaults to
/// [RefusalCategory::Reobserve] so operational refusals pass through and remain recoverable.
const TERMINAL_CU_REFUSALS: &[&str] = &[
    "userStoppedSession",
    "userIntervened",
    "screenLocked",
    "permissionsNotGranted",
    "permissionsPending",
    "appNotAllowed",
    "blockedURL",
    "incompatibleClientVersion",
    "privateMode",
    "unsupported",
];

const fn safety(
    possible_commit: bool,
    retry_class: RetryClass,
    write_status: WriteStatus,
    code: &'static str,
) -> ActionOutcomeSafety {
    ActionOutcomeSafety {
        possible_commit,
        retry_class,
        write_status,
        code,
    }
}

/// Classifies whether an action may have mutated target state and how a caller may safely retry.
/// Uncertain writes fail closed (possibleCommit: true, retryClass: "never") so callers re-read
/// target state instead of replaying a side effect.
pub fn classify_action_outcome(input: ActionOutcomeInput) -> ActionOutcomeSafety {
    use OutcomeStatus as S;
    use RetryClass as R;
    use WriteStatus as W;
    if input.effect == EffectKind::Read {
        return match input.status {
            S::Completed => safety(false, R::Never, W::NotApplicable, "read_completed"),
            S::Refused | S::Unapplied => {
                let retry = match input.refusal_category.unwrap_or(RefusalCategory::FixInput) {
                    RefusalCategory::Transient => R::SameKey,
                    RefusalCategory::Reobserve => R::NewKey,
                    RefusalCategory::Terminal => R::Never,
                    RefusalCategory::FixInput => R::FixInput,
                };
                safety(false, retry, W::NotApplicable, "read_failed_pre_dispatch")
            }
            S::TimedOut => safety(false, R::SameKey, W::NotApplicable, "read_timed_out"),
            S::Partial | S::Indeterminate => {
                safety(false, R::SameKey, W::NotApplicable, "read_indeterminate")
            }
        };
    }
    match input.status {
        S::Completed => safety(true, R::Never, W::Committed, "write_committed"),
        // Input that went out is never shown to have left the target untouched.
        S::Unapplied if input.dispatched == Some(true) => {
            safety(true, R::Never, W::MayHaveApplied, "write_indeterminate")
        }
        S::Unapplied => safety(
            false,
            R::FixInput,
            W::RejectedBeforeCommit,
            "write_unapplied",
        ),
        S::Refused if input.dispatched == Some(true) => {
            safety(true, R::Never, W::MayHaveApplied, "write_indeterminate")
        }
        S::Refused => match input.refusal_category.unwrap_or(RefusalCategory::Terminal) {
            RefusalCategory::Transient => {
                safety(false, R::SameKey, W::NotStarted, "write_refused_transient")
            }
            RefusalCategory::Reobserve => {
                safety(false, R::NewKey, W::NotStarted, "write_refused_reobserve")
            }
            RefusalCategory::FixInput => safety(
                false,
                R::FixInput,
                W::RejectedBeforeCommit,
                "write_refused_fix_input",
            ),
            RefusalCategory::Terminal => {
                safety(false, R::Never, W::NotStarted, "write_refused_terminal")
            }
        },
        S::Partial => safety(true, R::Never, W::MayHaveApplied, "write_partial"),
        S::TimedOut if input.dispatched == Some(false) => {
            safety(false, R::SameKey, W::NotStarted, "write_refused_transient")
        }
        S::TimedOut => safety(true, R::Never, W::MayHaveApplied, "write_timed_out"),
        S::Indeterminate if input.dispatched == Some(false) => {
            safety(false, R::SameKey, W::NotStarted, "write_refused_transient")
        }
        S::Indeterminate => safety(true, R::Never, W::MayHaveApplied, "write_indeterminate"),
    }
}

pub fn classify_computer_use_refusal_reason(reason: &str) -> RefusalCategory {
    if TRANSIENT_CU_REFUSALS.contains(&reason) {
        RefusalCategory::Transient
    } else if REOBSERVE_CU_REFUSALS.contains(&reason) {
        RefusalCategory::Reobserve
    } else if FIX_INPUT_CU_REFUSALS.contains(&reason) {
        RefusalCategory::FixInput
    } else if TERMINAL_CU_REFUSALS.contains(&reason) {
        RefusalCategory::Terminal
    } else {
        // Open Tier 2 default: unknown/future refusal reasons are recoverable via re-observe.
        RefusalCategory::Reobserve
    }
}

/// v1 ComputerUseActionResult's outcome for sent input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SentOutcome {
    Confirmed,
    SuspectedNoop,
    Partial,
    Unverifiable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dispatch {
    Verified,
    DispatchedUnknown,
}

/// v1 ComputerUseActionResult (computerUseProtocol.ts), as actionResultFromDriver builds it. The
/// delivery field it copies from the request is left out: classification never reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionResult {
    Sent {
        outcome: SentOutcome,
        dispatch: Dispatch,
        detail: Option<String>,
    },
    Refused {
        /// A v1 ComputerUseRefusalReason literal.
        reason: &'static str,
        message: String,
    },
}

pub fn classify_computer_use_action_outcome(
    result: &ActionResult,
    effect: Option<EffectKind>,
) -> ActionOutcomeSafety {
    let effect = effect.unwrap_or(EffectKind::Write);
    let input = |status| ActionOutcomeInput::new(effect, status);
    match result {
        ActionResult::Sent {
            outcome, detail, ..
        } => match outcome {
            SentOutcome::Confirmed => classify_action_outcome(input(OutcomeStatus::Completed)),
            SentOutcome::SuspectedNoop => {
                classify_action_outcome(input(OutcomeStatus::Indeterminate).dispatched(true))
            }
            SentOutcome::Partial => {
                classify_action_outcome(input(OutcomeStatus::Partial).dispatched(true))
            }
            SentOutcome::Unverifiable => {
                let lower = detail.as_deref().map(str::to_lowercase);
                let timed_out = lower
                    .as_deref()
                    .is_some_and(|d| d.contains("deadline") || d.contains("timed out"));
                let status = if timed_out {
                    OutcomeStatus::TimedOut
                } else {
                    OutcomeStatus::Indeterminate
                };
                classify_action_outcome(input(status).dispatched(true))
            }
        },
        ActionResult::Refused { reason, .. } => classify_action_outcome(
            input(OutcomeStatus::Refused)
                .dispatched(false)
                .category(classify_computer_use_refusal_reason(reason)),
        ),
    }
}

/// Returns true only when an action definitely left target state untouched and can be retried
/// with the exact same request parameters.
pub fn is_safe_to_auto_retry(outcome: &ActionOutcomeSafety) -> bool {
    !outcome.possible_commit
        && outcome.retry_class == RetryClass::SameKey
        && matches!(
            outcome.write_status,
            WriteStatus::NotApplicable | WriteStatus::NotStarted
        )
}

/// Driver codes that only fire before input leaves (computerUseActions.ts). foreground_unavailable
/// and background_unavailable are not here: both can follow input that already started.
pub const PRE_DISPATCH_CODES: &[&str] = &[
    "save_panel_restricted",
    "security_prompt",
    "security_prompt_protected",
    "os_security_prompt",
    "os_permission_prompt_requires_trusted_host",
    "pointer_busy",
    "POINTER_BUSY",
    "desktop_pointer_busy",
    "stale_element_token",
    "stale_geometry",
    "screenshot_context_missing",
    "px_frame_mismatch",
    "px_window_not_found",
    "px_capture_unavailable",
    "window_id_not_found",
    "window_owner_pid_mismatch",
    "window_target_not_found",
    "window_target_resolution_failed",
    "permission_denied",
    "user_interacting",
    "screen_locked",
    "invalid_arguments",
    "invalid_action_target",
    "select_menu_would_raise_window",
    "titlebar_would_raise_window",
    "secure_input_active",
    "secure_field",
    "sheet_or_modal_on_target_window",
    "foreign_overlay_above_granted",
    "hit_test_foreign_pid",
    "focused_window_mismatch",
    "focused_element_foreign_pid",
    "focused_element_not_at_point",
    "mouse_containment_unverifiable",
    "keyboard_containment_unverifiable",
    "off_space_containment_unverifiable",
    "user_actively_typing",
    "recent_hid_keydown_would_misdirect",
    "identity_not_unique",
    "identity_unproven",
    "ambiguous_target",
    "lock_timeout",
    "window_id_required",
    "session_required",
    "session_not_started",
    "session_ended",
    "session_unavailable",
    "transport_lease_required",
    "unknown_tool",
    "bounded_resource_outside_manifest",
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
    "session_revoked",
    "unauthorized_peer",
    "lease_root_unavailable",
    "capture_masking_unavailable",
    "unsupported_platform",
    "unrestricted_disabled",
    // Tier 2 operational pre-dispatch codes
    "not_editable",
    "input_busy",
    "window_not_key",
    "menu_path_unavailable",
    "action_unavailable",
    "control_unsupported",
    "element_disabled",
    "element_not_visible",
    "element_bounds_unavailable",
    "option_not_found",
    "point_outside_window",
    "capture_coordinate_invalid",
    "capture_id_invalid",
    "pattern_not_supported",
    "uia_timeout",
    "focus_failed",
    "atspi_unavailable",
    "atspi_disabled",
    "no_compositor",
    "x11_window_unredirected",
    // Cross-OS Tier 1 pre-dispatch codes (WL-402)
    "automation_not_allowed",
    "automation_pending",
    "secure_desktop",
    "uac_prompt",
    "uipi_blocked",
    "uipi_elevation_mismatch",
    "elevated_window",
    "session_0",
    "non_interactive_session",
    "uia_helper_missing",
    "smart_app_control",
    "driver_missing",
    "wayland_portal_denied",
    "wayland_portal_cancelled",
    "portal_consent_required",
    "display_unavailable",
    "no_display",
    "xdg_runtime_dir_invalid",
    // Linux session preflight codes and the pinned Linux driver's refusals before any input
    // (platform-linux: popup keyboard grab, a background chord the WM would not see, a modified
    // Wayland drag, a /dev/uinput device it could not open).
    "dbus_session_unavailable",
    "wayland_session_unsupported",
    "wayland_backend_disabled",
    "popup_keyboard_grab",
    "wm_chord_unavailable",
    "modified_pointer_unavailable",
    "uinput_unavailable",
    // Windows refusals the pinned driver raises before any event leaves (its integrity preflight,
    // the swallowed-input probe, capture affinity, a point off every monitor). window_occluded,
    // background_occluded and background_uipi_blocked are not here: activation assist input or an
    // interrupted background stroke can come before them.
    "target_elevated",
    "input_preflight_failed",
    "sendinput_swallowed",
    "capture_excluded",
    "point_outside_desktop",
];

const REFUSAL_CODES: &[(&str, &str)] = &[
    ("save_panel_restricted", "targetRefused"),
    ("security_prompt", "appNotAllowed"),
    ("security_prompt_protected", "appNotAllowed"),
    ("os_security_prompt", "appNotAllowed"),
    (
        "os_permission_prompt_requires_trusted_host",
        "appNotAllowed",
    ),
    ("pointer_busy", "busy"),
    ("POINTER_BUSY", "busy"),
    ("desktop_pointer_busy", "busy"),
    ("stale_element_token", "staleElement"),
    ("stale_basis", "staleElement"),
    ("point_outside_window", "staleElement"),
    ("stale_geometry", "staleElement"),
    ("px_frame_mismatch", "staleElement"),
    ("screenshot_context_missing", "staleElement"),
    ("identity_not_unique", "staleElement"),
    ("identity_unproven", "staleElement"),
    ("ambiguous_target", "staleElement"),
    ("window_id_not_found", "windowNotFound"),
    ("window_target_not_found", "windowNotFound"),
    ("window_target_resolution_failed", "windowNotFound"),
    ("px_window_not_found", "windowNotFound"),
    ("window_owner_pid_mismatch", "ownerMismatch"),
    ("permission_denied", "permissionsNotGranted"),
    ("secure_input_active", "privateMode"),
    ("secure_field", "privateMode"),
    ("background_unavailable", "backgroundUnavailable"),
    ("select_menu_would_raise_window", "backgroundUnavailable"),
    ("titlebar_would_raise_window", "backgroundUnavailable"),
    ("sheet_or_modal_on_target_window", "backgroundUnavailable"),
    ("foreign_overlay_above_granted", "backgroundUnavailable"),
    ("hit_test_foreign_pid", "backgroundUnavailable"),
    ("focused_window_mismatch", "backgroundUnavailable"),
    ("focused_element_foreign_pid", "backgroundUnavailable"),
    ("focused_element_not_at_point", "backgroundUnavailable"),
    ("mouse_containment_unverifiable", "backgroundUnavailable"),
    ("keyboard_containment_unverifiable", "backgroundUnavailable"),
    (
        "off_space_containment_unverifiable",
        "backgroundUnavailable",
    ),
    ("target_occluded", "backgroundUnavailable"),
    ("window_minimized", "backgroundUnavailable"),
    ("foreground_unavailable", "backgroundUnavailable"),
    ("user_actively_typing", "userIntervened"),
    ("recent_hid_keydown_would_misdirect", "userIntervened"),
    ("invalid_arguments", "invalidRequest"),
    ("invalid_action_target", "invalidRequest"),
    ("window_id_required", "invalidRequest"),
    ("session_required", "helperUnavailable"),
    ("session_not_started", "helperUnavailable"),
    ("session_ended", "helperUnavailable"),
    ("session_unavailable", "helperUnavailable"),
    ("transport_lease_required", "helperUnavailable"),
    ("lock_timeout", "helperUnavailable"),
    ("confirmation_required", "targetRefused"),
    ("consent_required", "targetRefused"),
    ("approval_required", "targetRefused"),
    ("interactive_auth_required", "targetRefused"),
    ("requires_user_approval", "targetRefused"),
    ("accessibility_denied", "permissionsNotGranted"),
    ("screen_recording_denied", "permissionsNotGranted"),
    ("automation_denied", "permissionsNotGranted"),
    ("screenshot_required", "staleElement"),
    ("foreground_user_active", "userIntervened"),
    ("permissions_pending", "permissionsPending"),
    ("window_moving", "busy"),
    ("stale_snapshot", "staleElement"),
    ("hit_test_unstable", "busy"),
    ("temporary_unavailable", "busy"),
    ("session_cleanup_pending", "busy"),
    ("aborted_by_user", "userStoppedSession"),
    ("session_revoked", "helperUnavailable"),
    ("unauthorized_peer", "helperUnavailable"),
    ("lease_root_unavailable", "helperUnavailable"),
    ("capture_masking_unavailable", "backgroundUnavailable"),
    ("unsupported_platform", "unsupported"),
    ("unrestricted_disabled", "targetRefused"),
    // Tier 2 operational codes
    ("not_editable", "targetRefused"),
    ("input_busy", "busy"),
    ("window_not_key", "backgroundUnavailable"),
    ("menu_path_unavailable", "targetRefused"),
    ("action_unavailable", "targetRefused"),
    ("control_unsupported", "targetRefused"),
    ("element_disabled", "targetRefused"),
    ("element_not_visible", "targetRefused"),
    ("element_bounds_unavailable", "targetRefused"),
    ("option_not_found", "targetRefused"),
    ("capture_coordinate_invalid", "invalidRequest"),
    ("capture_id_invalid", "invalidRequest"),
    ("pattern_not_supported", "targetRefused"),
    ("uia_timeout", "busy"),
    ("focus_failed", "targetRefused"),
    ("atspi_unavailable", "targetRefused"),
    ("atspi_disabled", "targetRefused"),
    ("no_compositor", "busy"),
    ("x11_window_unredirected", "busy"),
    // Cross-OS Tier 1 codes (WL-402)
    ("automation_not_allowed", "permissionsNotGranted"),
    ("automation_pending", "permissionsPending"),
    ("secure_desktop", "appNotAllowed"),
    ("uac_prompt", "appNotAllowed"),
    ("uipi_blocked", "appNotAllowed"),
    ("uipi_elevation_mismatch", "appNotAllowed"),
    ("elevated_window", "appNotAllowed"),
    // The pinned Windows driver's codes.
    ("target_elevated", "appNotAllowed"),
    ("input_preflight_failed", "appNotAllowed"),
    ("background_uipi_blocked", "appNotAllowed"),
    ("sendinput_swallowed", "appNotAllowed"),
    ("capture_excluded", "targetRefused"),
    ("window_occluded", "backgroundUnavailable"),
    ("background_occluded", "backgroundUnavailable"),
    ("point_outside_desktop", "invalidRequest"),
    ("input_delivery_unavailable", "targetRefused"),
    ("session_0", "helperUnavailable"),
    ("non_interactive_session", "helperUnavailable"),
    ("uia_helper_missing", "helperUnavailable"),
    ("smart_app_control", "helperUnavailable"),
    ("driver_missing", "helperUnavailable"),
    ("wayland_portal_denied", "permissionsNotGranted"),
    ("wayland_portal_cancelled", "permissionsNotGranted"),
    ("portal_consent_required", "permissionsNotGranted"),
    ("display_unavailable", "helperUnavailable"),
    ("no_display", "helperUnavailable"),
    ("xdg_runtime_dir_invalid", "helperUnavailable"),
    ("dbus_session_unavailable", "helperUnavailable"),
    ("wayland_session_unsupported", "helperUnavailable"),
    ("wayland_backend_disabled", "helperUnavailable"),
    // The pinned Linux driver's codes.
    ("popup_keyboard_grab", "targetRefused"),
    ("wm_chord_unavailable", "backgroundUnavailable"),
    ("modified_pointer_unavailable", "unsupported"),
    ("uinput_unavailable", "backgroundUnavailable"),
    ("stale_observation", "staleElement"),
];

/// v1 DriverToolResult.
pub struct DriverToolResult<'a> {
    /// The driver tool that answered, when the reader knows it. A value write (see
    /// [VALUE_WRITE_TOOLS]) is confirmed only with read-back proof.
    pub tool: Option<&'a str>,
    pub is_error: bool,
    pub text: &'a str,
    pub structured: &'a Value,
}

/// Driver tools whose `confirmed` says a value landed in a control. The pinned driver core
/// publishes their `confirmed` only after it compared a fresh read of the value with the request
/// (goat-cu `cua-driver-core` `action_record.rs`, `legacy_has_publishable_readback`), so the
/// host asks for the same proof before it reports one as confirmed.
pub const VALUE_WRITE_TOOLS: &[&str] = &["type_text", "type_text_chars", "set_value"];

/// Evidence kinds that read the written value back (the driver contract's projected kinds).
/// `window_change` is left out: a window that opened says nothing about the field's value.
const VALUE_READBACK_EVIDENCE: &[&str] = &[
    "value_readback",
    "accessibility_readback",
    "browser_readback",
];

pub fn is_value_write_tool(tool: Option<&str>) -> bool {
    tool.is_some_and(|tool| VALUE_WRITE_TOOLS.contains(&tool))
}

/// Whether a driver's `confirmed` for a value write carries read-back proof: the legacy
/// `verified: true` every pinned driver sends with a trusted read-back, or an `evidence` entry of a
/// read-back kind. An explicit `verified: false` contradicts the claim and is never proof.
pub fn value_write_proven(structured: &Value) -> bool {
    match structured.get("verified") {
        Some(Value::Bool(false)) => false,
        Some(Value::Bool(true)) => true,
        _ => structured
            .get("evidence")
            .and_then(Value::as_array)
            .is_some_and(|items| {
                items.iter().any(|item| {
                    item.get("kind")
                        .and_then(Value::as_str)
                        .is_some_and(|kind| VALUE_READBACK_EVIDENCE.contains(&kind))
                })
            }),
    }
}

/// value[key] as v1's field() reads it; a JSON null counts as absent for its ?? chains.
fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.get(key).filter(|v| !v.is_null())
}

/// Reads the driver's answer to one action. A result is confirmed only when the driver says so;
/// an error after input may have been sent stays unverifiable so nothing replays it.
pub fn action_result_from_driver(result: &DriverToolResult<'_>) -> ActionResult {
    // Two envelopes: { effect, code } from input tools, and { status: "refused", refusal: { code } }
    // from the snapshot store (stale tokens).
    let nested = result.structured.get("refusal").unwrap_or(&Value::Null);
    // v1 compares the raw value: an absent effect is undefined, while a JSON null or a number is
    // present and matches none of the named cases.
    let effect_value = result.structured.get("effect");
    // The lease proxy's rule (driver_outcome.rs): an explicit effect outranks a refused status. A
    // Windows stroke the person aborted part way answers { status: "refused", effect: "partial" }:
    // some keys landed, so it must never read as nothing sent.
    let refused_by_status = effect_value.is_none()
        && result.structured.get("status").and_then(Value::as_str) == Some("refused");
    let effect = if refused_by_status {
        Some("refused")
    } else {
        effect_value.and_then(Value::as_str)
    };
    let effect_absent = !refused_by_status && effect_value.is_none();
    let code = field(nested, "code")
        .or_else(|| field(result.structured, "code"))
        .and_then(Value::as_str);
    let detail = js_trim(result.text)
        .split('\n')
        .next()
        .filter(|d| !d.is_empty())
        .map(str::to_owned);
    let known = code.and_then(|c| REFUSAL_CODES.iter().find(|(k, _)| *k == c).map(|(_, r)| *r));
    let before_input = code.is_some_and(|c| PRE_DISPATCH_CODES.contains(&c));
    // A refusal says nothing was sent, so it needs the driver's word for it: an explicit refused
    // effect, or an error code that only fires before input leaves. Any other error, such as
    // delivery_failed after a key went down, may have landed and stays unverifiable.
    if effect == Some("refused") || (before_input && effect_absent && result.is_error) {
        return ActionResult::Refused {
            reason: known.unwrap_or("targetRefused"),
            message: detail.unwrap_or_else(|| match code {
                Some(code) => format!("The driver refused: {code}."),
                None => "The driver refused.".to_owned(),
            }),
        };
    }
    let sent = |outcome, dispatch, detail| ActionResult::Sent {
        outcome,
        dispatch,
        detail,
    };
    match effect {
        Some("confirmed") => {
            let readback_unreadable = result.structured.get("readback_available")
                == Some(&Value::Bool(false))
                || result.structured.get("readback_unreadable") == Some(&Value::Bool(true))
                || result
                    .structured
                    .get("post_action_readback")
                    .and_then(Value::as_str)
                    == Some("unreadable");
            if readback_unreadable {
                return sent(
                    SentOutcome::Unverifiable,
                    Dispatch::DispatchedUnknown,
                    Some(match detail {
                        Some(d) => format!("{d} (post-action read-back was unreadable)"),
                        None => "Post-action read-back was unreadable.".to_owned(),
                    }),
                );
            }
            if result.structured.get("focus_confirmed") == Some(&Value::Bool(false)) {
                return sent(
                    SentOutcome::Unverifiable,
                    Dispatch::DispatchedUnknown,
                    Some(match detail {
                        Some(d) => format!("{d} (target focus was not confirmed)"),
                        None => "Target focus was not confirmed.".to_owned(),
                    }),
                );
            }
            // A value write the driver confirmed without reading the value back may not have
            // landed (or landed somewhere else): it stays unverifiable, and nothing replays it.
            if is_value_write_tool(result.tool) && !value_write_proven(result.structured) {
                return sent(
                    SentOutcome::Unverifiable,
                    Dispatch::DispatchedUnknown,
                    Some(match detail {
                        Some(d) => format!("{d} (the driver did not read the value back)"),
                        None => "The driver did not read the value back.".to_owned(),
                    }),
                );
            }
            sent(SentOutcome::Confirmed, Dispatch::Verified, detail)
        }
        Some("partial") => sent(SentOutcome::Partial, Dispatch::DispatchedUnknown, detail),
        Some("suspected_noop" | "no_drop") => sent(
            SentOutcome::Unverifiable,
            Dispatch::DispatchedUnknown,
            detail,
        ),
        // AXValue was read back unchanged; this proves only the local value did not take.
        Some("not_applied") => sent(SentOutcome::SuspectedNoop, Dispatch::Verified, detail),
        _ => sent(
            SentOutcome::Unverifiable,
            Dispatch::DispatchedUnknown,
            detail,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn input(effect: EffectKind, status: OutcomeStatus) -> ActionOutcomeInput {
        ActionOutcomeInput::new(effect, status)
    }

    // v1 packages/shared/src/actionOutcomeSafety.ts classifyActionOutcome, every branch.
    #[test]
    fn classifies_every_status_like_v1() {
        use EffectKind::*;
        use OutcomeStatus::*;
        let code = |i| classify_action_outcome(i).code;
        assert_eq!(code(input(Read, Completed)), "read_completed");
        assert_eq!(code(input(Read, Refused)), "read_failed_pre_dispatch");
        assert_eq!(
            classify_action_outcome(input(Read, Refused)).retry_class,
            RetryClass::FixInput
        );
        assert_eq!(
            classify_action_outcome(input(Read, Unapplied).category(RefusalCategory::Reobserve))
                .retry_class,
            RetryClass::NewKey
        );
        assert_eq!(code(input(Read, TimedOut)), "read_timed_out");
        assert_eq!(code(input(Read, Partial)), "read_indeterminate");
        assert_eq!(code(input(Write, Completed)), "write_committed");
        assert_eq!(code(input(Write, Unapplied)), "write_unapplied");
        assert_eq!(
            code(input(Write, Unapplied).dispatched(true)),
            "write_indeterminate"
        );
        assert_eq!(code(input(Write, Refused)), "write_refused_terminal");
        assert_eq!(
            code(input(Write, Refused).dispatched(true)),
            "write_indeterminate"
        );
        assert_eq!(
            code(input(Write, Refused).category(RefusalCategory::Transient)),
            "write_refused_transient"
        );
        assert_eq!(
            code(input(Write, Refused).category(RefusalCategory::Reobserve)),
            "write_refused_reobserve"
        );
        assert_eq!(
            code(input(Write, Refused).category(RefusalCategory::FixInput)),
            "write_refused_fix_input"
        );
        assert_eq!(code(input(Write, Partial)), "write_partial");
        assert_eq!(code(input(Write, TimedOut)), "write_timed_out");
        assert_eq!(
            code(input(Write, TimedOut).dispatched(false)),
            "write_refused_transient"
        );
        assert_eq!(code(input(Write, Indeterminate)), "write_indeterminate");
        assert_eq!(
            code(input(Write, Indeterminate).dispatched(false)),
            "write_refused_transient"
        );
        assert!(is_safe_to_auto_retry(&classify_action_outcome(
            input(Write, Indeterminate).dispatched(false)
        )));
        assert!(!is_safe_to_auto_retry(&classify_action_outcome(input(
            Write,
            Indeterminate
        ))));
    }

    #[test]
    fn reads_driver_answers_like_v1() {
        let read = |is_error, text: &str, structured: Value| {
            action_result_from_driver(&DriverToolResult {
                tool: None,
                is_error,
                text,
                structured: &structured,
            })
        };
        assert_eq!(
            read(
                false,
                "",
                json!({"status": "refused", "refusal": {"code": "stale_element_token"}})
            ),
            ActionResult::Refused {
                reason: "staleElement",
                message: "The driver refused: stale_element_token.".into()
            }
        );
        assert_eq!(
            read(
                true,
                "  first line\nsecond",
                json!({"code": "secure_field"})
            ),
            ActionResult::Refused {
                reason: "privateMode",
                message: "first line".into()
            }
        );
        // An error code that can follow input stays unverifiable.
        assert!(matches!(
            read(true, "", json!({"code": "delivery_failed"})),
            ActionResult::Sent {
                outcome: SentOutcome::Unverifiable,
                ..
            }
        ));
        assert_eq!(
            read(
                false,
                "",
                json!({"effect": "confirmed", "focus_confirmed": false})
            ),
            ActionResult::Sent {
                outcome: SentOutcome::Unverifiable,
                dispatch: Dispatch::DispatchedUnknown,
                detail: Some("Target focus was not confirmed.".into())
            }
        );
        assert!(matches!(
            read(false, "", json!({"effect": "not_applied"})),
            ActionResult::Sent {
                outcome: SentOutcome::SuspectedNoop,
                dispatch: Dispatch::Verified,
                ..
            }
        ));
        let timed_out = read(false, "Deadline passed", json!({"effect": "unverifiable"}));
        assert_eq!(
            classify_computer_use_action_outcome(&timed_out, None).code,
            "write_timed_out"
        );
        let refused = read(
            false,
            "",
            json!({"effect": "refused", "code": "lock_timeout"}),
        );
        assert_eq!(
            classify_computer_use_action_outcome(&refused, None).code,
            "write_refused_transient"
        );
    }

    #[test]
    fn a_value_write_needs_read_back_proof_to_read_as_confirmed() {
        let read = |tool: Option<&str>, structured: Value| {
            action_result_from_driver(&DriverToolResult {
                tool,
                is_error: false,
                text: "",
                structured: &structured,
            })
        };
        for tool in VALUE_WRITE_TOOLS {
            let bare = read(Some(tool), json!({"effect": "confirmed"}));
            assert_eq!(
                bare,
                ActionResult::Sent {
                    outcome: SentOutcome::Unverifiable,
                    dispatch: Dispatch::DispatchedUnknown,
                    detail: Some("The driver did not read the value back.".into())
                },
                "{tool}"
            );
            let safety = classify_computer_use_action_outcome(&bare, None);
            assert_eq!(safety.code, "write_indeterminate");
            assert!(safety.possible_commit);
            assert!(!is_safe_to_auto_retry(&safety));
            assert!(matches!(
                read(Some(tool), json!({"effect": "confirmed", "verified": true})),
                ActionResult::Sent {
                    outcome: SentOutcome::Confirmed,
                    dispatch: Dispatch::Verified,
                    ..
                }
            ));
            assert!(matches!(
                read(
                    Some(tool),
                    json!({"effect": "confirmed", "evidence": [{"kind": "value_readback"}]})
                ),
                ActionResult::Sent {
                    outcome: SentOutcome::Confirmed,
                    ..
                }
            ));
        }
        // A pointer or key action, or a reader that does not know the tool, reads as before.
        for tool in [Some("click"), Some("press_key"), None] {
            assert!(matches!(
                read(tool, json!({"effect": "confirmed"})),
                ActionResult::Sent {
                    outcome: SentOutcome::Confirmed,
                    ..
                }
            ));
        }
    }

    #[test]
    fn unknown_refusal_reasons_default_to_reobserve_not_terminal() {
        for unknown in ["futureReason", "unknownOperationalRefusal", "custom_code"] {
            assert_eq!(
                classify_computer_use_refusal_reason(unknown),
                RefusalCategory::Reobserve,
                "unknown reason {unknown} must not default to Terminal"
            );
        }
        for tier1 in [
            "userStoppedSession",
            "userIntervened",
            "screenLocked",
            "permissionsNotGranted",
            "permissionsPending",
            "appNotAllowed",
            "blockedURL",
            "privateMode",
        ] {
            assert_eq!(
                classify_computer_use_refusal_reason(tier1),
                RefusalCategory::Terminal,
                "Tier 1 reason {tier1} must remain Terminal"
            );
        }
    }

    #[test]
    fn an_explicit_effect_outranks_a_refused_status() {
        let read = |structured: Value| {
            action_result_from_driver(&DriverToolResult {
                tool: None,
                is_error: true,
                text: "Stopped (Esc).",
                structured: &structured,
            })
        };
        // A Windows stroke the person aborted after two keys went in.
        assert!(matches!(
            read(json!({
                "status": "refused",
                "code": "aborted_by_user",
                "effect": "partial",
                "effect_started": true,
                "inserted": 2,
                "refusal": {"code": "aborted_by_user"}
            })),
            ActionResult::Sent {
                outcome: SentOutcome::Partial,
                ..
            }
        ));
        // Aborted before any key: refused.
        assert!(matches!(
            read(json!({
                "status": "refused",
                "code": "aborted_by_user",
                "effect": "refused",
                "inserted": 0
            })),
            ActionResult::Refused {
                reason: "userStoppedSession",
                ..
            }
        ));
        // The pinned Windows driver's refusals read with their reasons.
        for (code, reason) in [
            ("target_elevated", "appNotAllowed"),
            ("input_preflight_failed", "appNotAllowed"),
            ("background_uipi_blocked", "appNotAllowed"),
            ("sendinput_swallowed", "appNotAllowed"),
            ("capture_excluded", "targetRefused"),
            ("window_occluded", "backgroundUnavailable"),
            ("point_outside_desktop", "invalidRequest"),
            ("input_delivery_unavailable", "targetRefused"),
        ] {
            let result = read(json!({"code": code, "effect": "refused"}));
            assert!(
                matches!(result, ActionResult::Refused { reason: r, .. } if r == reason),
                "{code}: {result:?}"
            );
        }
        // A pre-input code without an effect still reads as refused.
        assert!(matches!(
            read(json!({"code": "sendinput_swallowed"})),
            ActionResult::Refused { .. }
        ));
    }
}
