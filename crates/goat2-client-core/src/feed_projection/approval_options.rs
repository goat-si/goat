//! Capability-driven approval option normalization and filtering shared across mobile clients.
//!
//! Matches Web's `apps/web/src/dock/requests.ts`:
//! - Known approval decisions: `accept`, `acceptForSession`, `acceptAlways`, `decline`, `cancel`.
//! - Single-call approvals (`codeCellApproval`) strip both `acceptForSession` and `acceptAlways`.
//! - `acceptAlways` is offered ONLY when explicitly named by host/engine options (never synthesized).

use super::requests::ProjectedApprovalOption;
use crate::indexes::js_trim;

/// Canonicalizes a wire approval decision token into GOAT's camelCase contract representation.
/// Returns `None` for unrecognized decision values.
pub fn normalize_approval_decision(raw: &str) -> Option<&'static str> {
    match js_trim(raw) {
        "accept" => Some("accept"),
        "acceptForSession" | "accept_for_session" => Some("acceptForSession"),
        "acceptAlways" | "accept_always" => Some("acceptAlways"),
        "decline" => Some("decline"),
        "cancel" => Some("cancel"),
        _ => None,
    }
}

/// Projects host-provided approval options for a native thread approval card.
///
/// - Normalizes snake_case aliases (`accept_always`, `accept_for_session`) to camelCase.
/// - Drops unknown decisions and preserves first-seen ordering without duplicates.
/// - Strips `acceptForSession` and `acceptAlways` when `single_call_only` is `true`
///   (e.g., `codeCellApproval`).
/// - Never synthesizes `acceptAlways` when the host omitted options.
pub fn project_thread_approval_options(
    raw_options: &[ProjectedApprovalOption],
    single_call_only: bool,
) -> Vec<ProjectedApprovalOption> {
    let mut out: Vec<ProjectedApprovalOption> = Vec::new();
    for opt in raw_options {
        let Some(decision) = normalize_approval_decision(&opt.decision) else {
            continue;
        };
        if single_call_only && !matches!(decision, "accept" | "decline" | "cancel") {
            continue;
        }
        let label = js_trim(&opt.label);
        if label.is_empty() {
            continue;
        }
        if out.iter().any(|existing| existing.decision == decision) {
            continue;
        }
        let warning = opt
            .warning
            .as_deref()
            .map(js_trim)
            .filter(|w| !w.is_empty())
            .map(str::to_owned);
        out.push(ProjectedApprovalOption {
            decision: decision.to_owned(),
            label: label.to_owned(),
            warning,
        });
    }
    out
}

/// Returns `true` iff `acceptAlways` is explicitly available for this approval request.
pub fn supports_accept_always(
    raw_options: &[ProjectedApprovalOption],
    single_call_only: bool,
) -> bool {
    if single_call_only {
        return false;
    }
    raw_options
        .iter()
        .any(|opt| normalize_approval_decision(&opt.decision) == Some("acceptAlways"))
}
