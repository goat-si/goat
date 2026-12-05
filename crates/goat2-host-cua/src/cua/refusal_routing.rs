//! Structured driver refusal routing and 4-class recovery classification.
use super::screen_error::{ScreenRunError, fail};

/// Closed 4-class machine-actionable recovery classification for structured driver outcomes.
///
/// Hard safety invariant: any `partial`, `unverifiable`, `suspected_noop`, or `effect_started`
/// outcome MUST clamp to [RecoveryAction::UseDifferentTool] (never [RecoveryAction::Retry]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryAction {
    Retry,
    AskUser,
    UseDifferentTool,
    Stop,
}

impl RecoveryAction {
    pub const ALL: &'static [Self] = &[
        Self::Retry,
        Self::AskUser,
        Self::UseDifferentTool,
        Self::Stop,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Retry => "retry",
            Self::AskUser => "ask_user",
            Self::UseDifferentTool => "use_different_tool",
            Self::Stop => "stop",
        }
    }

    pub fn from_wire(raw: &str) -> Option<Self> {
        match raw.trim() {
            "retry" => Some(Self::Retry),
            "ask_user" => Some(Self::AskUser),
            "use_different_tool" => Some(Self::UseDifferentTool),
            "stop" => Some(Self::Stop),
            _ => None,
        }
    }
}

/// Maps a pre-dispatch refusal error code into the closed 4-class [RecoveryAction].
pub fn recovery_action_for_refusal_code(code: Option<&str>) -> RecoveryAction {
    match code.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some(
            "pointer_busy"
            | "desktop_pointer_busy"
            | "desktop_busy"
            | "user_interacting"
            | "user_actively_typing"
            | "recent_hid_keydown_would_misdirect"
            | "foreground_user_active"
            | "permissions_pending"
            | "window_moving"
            | "stale_snapshot"
            | "capture_expired"
            | "hit_test_unstable"
            | "temporary_unavailable"
            | "session_cleanup_pending"
            | "lock_timeout",
        ) => RecoveryAction::Retry,
        Some(
            "save_panel_restricted"
            | "security_prompt"
            | "security_prompt_protected"
            | "os_security_prompt"
            | "os_permission_prompt_requires_trusted_host"
            | "permission_denied"
            | "accessibility_denied"
            | "screen_recording_denied"
            | "automation_denied"
            | "confirmation_required"
            | "consent_required"
            | "approval_required"
            | "interactive_auth_required"
            | "requires_user_approval"
            | "secure_input_active"
            | "secure_field"
            | "private_mode"
            | "private"
            | "screen_locked",
        ) => RecoveryAction::AskUser,
        Some(
            "stopped_by_person"
            | "aborted_by_user"
            | "session_ended"
            | "session_revoked"
            | "unauthorized_peer"
            | "lease_root_unavailable"
            | "desktop_lease_unavailable"
            | "capture_masking_unavailable"
            | "unsupported_platform"
            | "unrestricted_disabled"
            | "action_outcome_mismatch"
            | "typed_output_mismatch",
        ) => RecoveryAction::Stop,
        _ => RecoveryAction::UseDifferentTool,
    }
}

/// Enforces the hard safety clamp for 4-class recovery actions.
///
/// Any `partial`, `unverifiable`, `suspected_noop` (including `no_drop` / `not_applied` /
/// `unknown`), or `effect_started == true` outcome unconditionally clamps to
/// [RecoveryAction::UseDifferentTool] (re-observe / switch strategy; NEVER [RecoveryAction::Retry]),
/// even if a driver payload suggested `"retry"`.
pub fn clamp_recovery_action(
    effect: Option<&str>,
    effect_started: bool,
    raw_recovery_action: Option<RecoveryAction>,
    refusal_code: Option<&str>,
) -> RecoveryAction {
    let uncertain_or_partial = effect_started
        || matches!(
            effect.map(str::trim),
            Some(
                "partial"
                    | "unverifiable"
                    | "suspected_noop"
                    | "no_drop"
                    | "not_applied"
                    | "unknown"
            )
        );
    if uncertain_or_partial {
        return RecoveryAction::UseDifferentTool;
    }
    raw_recovery_action.unwrap_or_else(|| recovery_action_for_refusal_code(refusal_code))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructuredDriverRefusal {
    SavePanelRestricted,
    SecurityPrompt,
    PointerBusy,
    ConfirmationRequired,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeedsYouGuidance {
    pub code: &'static str,
    pub refused: &'static str,
    pub detail: &'static str,
    pub title: &'static str,
    pub message: &'static str,
    pub next_step: String,
    pub requires_human: bool,
    pub retry_after_ms: Option<u64>,
}

pub fn classify_driver_refusal_code(code: &str) -> Option<StructuredDriverRefusal> {
    match code.to_ascii_lowercase().as_str() {
        "save_panel_restricted" => Some(StructuredDriverRefusal::SavePanelRestricted),
        "security_prompt"
        | "security_prompt_protected"
        | "os_security_prompt"
        | "os_permission_prompt_requires_trusted_host" => {
            Some(StructuredDriverRefusal::SecurityPrompt)
        }
        "pointer_busy" | "desktop_pointer_busy" => Some(StructuredDriverRefusal::PointerBusy),
        "confirmation_required"
        | "consent_required"
        | "approval_required"
        | "interactive_auth_required"
        | "requires_user_approval" => Some(StructuredDriverRefusal::ConfirmationRequired),
        _ => None,
    }
}

pub fn guidance_for(
    refusal: StructuredDriverRefusal,
    said: Option<&str>,
    retry_after_ms: Option<u64>,
) -> NeedsYouGuidance {
    let (code, refused, title, message, next, human) = match refusal {
        StructuredDriverRefusal::SavePanelRestricted => (
            "save_panel_restricted",
            "targetRefused",
            "File dialog needs you",
            "macOS Open/Save dialogs are restricted for safety; nothing was sent.",
            "Ask the person to choose the path or file directly.",
            true,
        ),
        StructuredDriverRefusal::SecurityPrompt => (
            "security_prompt",
            "appNotAllowed",
            "Security prompt needs you",
            "This OS security or permission prompt is protected and cannot be automated; nothing was sent.",
            "Ask the person to handle the prompt directly.",
            true,
        ),
        StructuredDriverRefusal::PointerBusy => (
            "pointer_busy",
            "busy",
            "Pointer busy",
            "The pointer is currently busy; nothing was sent.",
            "Wait briefly and observe before retrying.",
            false,
        ),
        StructuredDriverRefusal::ConfirmationRequired => (
            "confirmation_required",
            "targetRefused",
            "Confirmation required",
            "This affirmative submission or sensitive action requires explicit user confirmation; nothing was sent.",
            "Ask the person to confirm or submit directly.",
            true,
        ),
    };
    let next_step = if refusal == StructuredDriverRefusal::PointerBusy {
        retry_after_ms.map_or_else(
            || format!("{message} {next}"),
            |ms| format!("{message} Wait {ms} ms and observe before retrying."),
        )
    } else {
        format!("{message} {next}")
    };
    let next_step = match said.filter(|s| !s.trim().is_empty()) {
        Some(s) => format!("{next_step} Driver said: {s}"),
        None => next_step,
    };
    NeedsYouGuidance {
        code,
        refused,
        detail: code,
        title,
        message,
        next_step,
        requires_human: human,
        retry_after_ms,
    }
}

pub fn to_screen_run_error(
    refusal: StructuredDriverRefusal,
    said: Option<&str>,
    retry_after_ms: Option<u64>,
) -> ScreenRunError {
    let guidance = guidance_for(refusal, said, retry_after_ms);
    let mut error = fail(guidance.code, guidance.next_step);
    error.refused = Some(guidance.refused);
    error.detail = Some(guidance.detail.into());
    error.recovery_action = Some(match refusal {
        StructuredDriverRefusal::PointerBusy => RecoveryAction::Retry,
        StructuredDriverRefusal::SavePanelRestricted
        | StructuredDriverRefusal::SecurityPrompt
        | StructuredDriverRefusal::ConfirmationRequired => RecoveryAction::AskUser,
    });
    error
}

pub fn static_app_error_text(code: &str) -> Option<(&'static str, &'static str)> {
    match code {
        "save_panel_restricted" => Some((
            "File dialog needs you",
            "macOS Open/Save dialogs are restricted for safety; nothing was sent. Ask the person to choose the path or file directly.",
        )),
        "security_prompt" => Some((
            "Security prompt needs you",
            "This OS security or permission prompt is protected and cannot be automated; nothing was sent. Ask the person to handle it directly.",
        )),
        "pointer_busy" => Some((
            "Pointer busy",
            "The pointer is currently busy; nothing was sent. Wait briefly and observe before retrying.",
        )),
        "private_mode" | "private" => Some((
            "Private mode",
            "Nothing was sent. Ask the person to leave private mode before continuing.",
        )),
        "confirmation_required" => Some((
            "Confirmation required",
            "This affirmative submission requires explicit user confirmation; nothing was sent. Ask the person to confirm directly.",
        )),
        "screenshot_required" => Some((
            "Screenshot required",
            "No cached backing frame matches this window; take a fresh screenshot before zooming or acting on pixels.",
        )),
        "computer_use_crash_loop" => Some((
            "Computer use driver cooling down",
            "The computer use driver exited repeatedly without answering; wait briefly and observe the desktop again.",
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn aliases_and_guidance() {
        for code in [
            "security_prompt",
            "security_prompt_protected",
            "os_security_prompt",
            "os_permission_prompt_requires_trusted_host",
        ] {
            assert_eq!(
                classify_driver_refusal_code(code),
                Some(StructuredDriverRefusal::SecurityPrompt)
            );
        }
        for code in ["pointer_busy", "POINTER_BUSY", "desktop_pointer_busy"] {
            assert_eq!(
                classify_driver_refusal_code(code),
                Some(StructuredDriverRefusal::PointerBusy)
            );
        }
        assert_eq!(classify_driver_refusal_code("other"), None);
        for (code, human) in [
            ("save_panel_restricted", true),
            ("security_prompt", true),
            ("pointer_busy", false),
        ] {
            let r = classify_driver_refusal_code(code).unwrap();
            let g = guidance_for(r, None, Some(250));
            assert_eq!(g.code, code);
            assert_eq!(g.requires_human, human);
            assert!(g.next_step.contains("nothing was sent"));
            let e = to_screen_run_error(r, None, None);
            assert!(!e.effect_started);
            assert_eq!(e.refused, Some(g.refused));
            assert_eq!(e.detail.as_deref(), Some(code));
            assert!(static_app_error_text(code).is_some());
        }
        assert!(
            guidance_for(StructuredDriverRefusal::PointerBusy, None, Some(250))
                .next_step
                .contains("250 ms")
        );
        assert_eq!(
            static_app_error_text("private"),
            static_app_error_text("private_mode")
        );
    }

    #[test]
    fn recovery_action_hard_clamp_never_retries_uncertain_or_partial_outcomes() {
        for effect in [
            Some("partial"),
            Some("unverifiable"),
            Some("suspected_noop"),
            Some("no_drop"),
            Some("not_applied"),
            Some("unknown"),
        ] {
            for raw in [
                None,
                Some(RecoveryAction::Retry),
                Some(RecoveryAction::AskUser),
                Some(RecoveryAction::UseDifferentTool),
                Some(RecoveryAction::Stop),
            ] {
                assert_eq!(
                    clamp_recovery_action(effect, false, raw, Some("desktop_busy")),
                    RecoveryAction::UseDifferentTool,
                    "effect={effect:?} raw={raw:?} must unconditionally clamp to use_different_tool"
                );
            }
        }
        assert_eq!(
            clamp_recovery_action(
                Some("refused"),
                true,
                Some(RecoveryAction::Retry),
                Some("pointer_busy"),
            ),
            RecoveryAction::UseDifferentTool,
            "effect_started=true must never return retry"
        );
        assert_eq!(
            clamp_recovery_action(Some("refused"), false, None, Some("desktop_busy")),
            RecoveryAction::Retry
        );
        assert_eq!(
            clamp_recovery_action(Some("refused"), false, None, Some("confirmation_required")),
            RecoveryAction::AskUser
        );
        assert_eq!(
            clamp_recovery_action(Some("refused"), false, None, Some("aborted_by_user")),
            RecoveryAction::Stop
        );
        assert_eq!(
            clamp_recovery_action(Some("refused"), false, None, Some("screenshot_required")),
            RecoveryAction::UseDifferentTool
        );
    }
}
