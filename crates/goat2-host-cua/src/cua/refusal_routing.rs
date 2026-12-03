//! Structured driver refusal routing (S1-17).
use super::screen_error::{ScreenRunError, fail};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructuredDriverRefusal {
    SavePanelRestricted,
    SecurityPrompt,
    PointerBusy,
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
}
