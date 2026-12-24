//! What a phone may conclude about a step without a good answer, and what a person typed as a cost limit.
//!
//! The computer keeps the outcome of a step under its request id and answers that id with it from then on, an unknown outcome too. So an id is
//! sent again only while its answer may have been lost, and it is given up once a refresh showed what became of the session.

use serde::Serialize;

use super::actions::CloudSessionAction;

/// What an error says about the step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudStepOutcome {
    /// It did not happen. A new try needs a new id.
    Refused,
    /// It may have happened, and doing it twice costs nothing. A new try takes a new id, because the computer keeps "unknown" for this one.
    Repeatable,
    /// It may have happened, and doing it twice can cost money. The computer keeps "unknown" for the id. The provider knows more.
    Unknown,
    /// No answer came back. The same id finds out, and never runs the step twice.
    Lost,
}

impl CloudStepOutcome {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Refused => "refused",
            Self::Repeatable => "repeatable",
            Self::Unknown => "unknown",
            Self::Lost => "lost",
        }
    }

    /// Anything else than these codes counts as lost.
    pub fn from_code(code: &str) -> Self {
        match code {
            "refused" => Self::Refused,
            "repeatable" => Self::Repeatable,
            "unknown" => Self::Unknown,
            _ => Self::Lost,
        }
    }
}

/// How long a step can still take effect after it was sent. The computer gives a provider 20 seconds, once it is the step's turn.
const STEP_SETTLED_MS: u64 = 45_000;

/// Reads the `code` of a failed step. Without an `action` this version knows, the step counts as one that costs money. A phone gets no `reason`, and no code when no answer came. `held` is the outcome of an earlier try with
/// the same id. A code this version does not know never says that a step did not happen.
pub fn cloud_step_outcome(
    action: Option<CloudSessionAction>,
    code: Option<&str>,
    held: Option<CloudStepOutcome>,
) -> CloudStepOutcome {
    let is_free = action.is_some_and(|action| !action.costs_money());
    match code.map(str::trim).unwrap_or_default() {
        // The computer keeps both for the id.
        "unknown_outcome" | "internal" if is_free => CloudStepOutcome::Repeatable,
        "unknown_outcome" | "internal" => CloudStepOutcome::Unknown,
        // The step's own refusals, kept for the id. They stand for the earlier try too.
        "failed_precondition" | "resource_exhausted" | "not_found" => CloudStepOutcome::Refused,
        // Also said before the id is looked up, by the computer or by the phone itself. They say nothing about an earlier try.
        "invalid_request"
        | "unauthenticated"
        | "permission_denied"
        | "conflict"
        | "unavailable"
        | "revoked"
        | "pending_limit_exceeded" => held.unwrap_or(CloudStepOutcome::Refused),
        _ => held.unwrap_or(CloudStepOutcome::Lost),
    }
}

/// Whether a good refresh of the session settles a step, so its id is given up. `waited_ms` is the time from the last send that could run the
/// step to the start of the refresh. A refresh that comes too early shows a session that the step can still change.
pub fn cloud_refresh_settles(outcome: CloudStepOutcome, waited_ms: u64) -> bool {
    match outcome {
        CloudStepOutcome::Refused | CloudStepOutcome::Repeatable => true,
        CloudStepOutcome::Unknown | CloudStepOutcome::Lost => waited_ms >= STEP_SETTLED_MS,
    }
}

/// The highest limit a person can type, in cents.
const MAX_LIMIT_CENTS: u32 = 100_000_000;

/// Reads a typed amount of US dollars as cents. The decimal mark is a point or a comma, with one or two digits after it. `None` for
/// anything else, and for an amount that is not above `current_cents`.
pub fn cloud_cost_limit_cents(typed: &str, current_cents: Option<u32>) -> Option<u32> {
    let typed = typed.trim();
    let (dollars, rest) = typed.split_once(['.', ',']).unwrap_or((typed, "0"));
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    if !digits(dollars) || !digits(rest) || rest.len() > 2 {
        return None;
    }
    let part: u32 = rest.parse().ok()?;
    let part = if rest.len() == 1 { part * 10 } else { part };
    let cents = (dollars.parse::<u32>().ok()?)
        .checked_mul(100)?
        .checked_add(part)?;
    (cents > current_cents.unwrap_or(0) && cents <= MAX_LIMIT_CENTS).then_some(cents)
}
