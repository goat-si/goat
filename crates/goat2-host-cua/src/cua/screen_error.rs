//! The fields of v1's ScreenRunError (packages/contracts/src/screenCode.ts @ 916b5ccc1b2) that
//! the desktop engine fills. The screen port's AppError carries only static text, so the engine
//! maps one of these to a code, an effect and a fixed next step at its edge; the driver's own
//! words stay here, for tests and for the host's private log.

use super::action_outcome::ActionOutcomeSafety;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenRunError {
    /// One of v1's ScreenRunError code literals.
    pub code: &'static str,
    pub effect_started: bool,
    pub next_step: String,
    pub safety: Option<ActionOutcomeSafety>,
    /// A v1 ComputerUseRefusalReason literal.
    pub refused: Option<&'static str>,
    pub detail: Option<String>,
    /// Host-defined, content-free explanation safe to return through the app boundary.
    pub public_message: Option<&'static str>,
    pub app: Option<String>,
    pub holder_thread_id: Option<String>,
    /// What the driver said of the call, such as its effect and code.
    pub evidence: Vec<String>,
}

/// v1 DesktopDriverReplies fail(): nothing started.
pub fn fail(code: &'static str, next_step: impl Into<String>) -> ScreenRunError {
    ScreenRunError {
        code,
        effect_started: false,
        next_step: next_step.into(),
        safety: None,
        refused: None,
        detail: None,
        public_message: None,
        app: None,
        holder_thread_id: None,
        evidence: Vec::new(),
    }
}

/// fail()'s default next step.
pub const OBSERVE_AND_RETRY: &str = "Observe the desktop and try again.";
