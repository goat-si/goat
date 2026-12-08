//! The fields of v1's ScreenRunError (packages/contracts/src/screenCode.ts @ 916b5ccc1b2) that
//! the desktop engine fills. The screen port's AppError carries only static text, so the engine
//! maps one of these to a code, an effect and a fixed next step at its edge; the driver's own
//! words stay here, for tests and for the host's private log.

use super::action_outcome::ActionOutcomeSafety;
use super::refusal_routing::RecoveryAction;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenRunError {
    /// One of v1's ScreenRunError code literals.
    pub code: &'static str,
    pub effect_started: bool,
    pub next_step: String,
    pub safety: Option<ActionOutcomeSafety>,
    /// Closed 4-class recovery action after host safety clamping.
    pub recovery_action: Option<RecoveryAction>,
    /// A v1 ComputerUseRefusalReason literal.
    pub refused: Option<&'static str>,
    pub detail: Option<String>,
    /// Host-defined, content-free explanation safe to return through the app boundary.
    pub public_message: Option<&'static str>,
    pub app: Option<String>,
    pub holder_thread_id: Option<String>,
    /// What the driver said of the call, such as its effect and code.
    pub evidence: Vec<String>,
    /// Alternate live on-screen windows on the same PID when failing closed on a ghost/closed window (`CUA-N1`).
    pub candidate_windows: Vec<crate::screen::app_port::CandidateWindow>,
}

impl ScreenRunError {
    /// Returns the closed 4-class recovery action for this error, enforcing the hard safety clamp
    /// so any `effect_started` or possible-commit outcome always yields
    /// [RecoveryAction::UseDifferentTool] (never [RecoveryAction::Retry]).
    pub fn effective_recovery_action(&self) -> RecoveryAction {
        let started = self.effect_started
            || self.safety.is_some_and(|s| s.possible_commit)
            || self.code == "unknown_outcome";
        super::refusal_routing::clamp_recovery_action(
            None,
            started,
            self.recovery_action,
            Some(self.detail.as_deref().unwrap_or(self.code)),
        )
    }
}

/// v1 DesktopDriverReplies fail(): nothing started.
pub fn fail(code: &'static str, next_step: impl Into<String>) -> ScreenRunError {
    ScreenRunError {
        code,
        effect_started: false,
        next_step: next_step.into(),
        safety: None,
        recovery_action: None,
        refused: None,
        detail: None,
        public_message: None,
        app: None,
        holder_thread_id: None,
        evidence: Vec::new(),
        candidate_windows: Vec::new(),
    }
}

/// fail()'s default next step.
pub const OBSERVE_AND_RETRY: &str = "Observe the desktop and try again.";
