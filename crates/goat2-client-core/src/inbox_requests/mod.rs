//! Inbox requests of every paired computer: one list out of many, the request behind a listed summary, and how far its
//! answer is.
//!
//! A phone paired with two computers can hear of one request twice. The computer that asks lists the whole request, and a hub
//! that follows it lists a summary with the same request id. [InboxFleet] keeps each computer's list apart, so a summary
//! never replaces the record of the computer that asks, whichever list came first and whichever is dropped first.
//!
//! - `record` reads one listed `DecisionItem`.
//! - [fleet] joins the lists ([InboxFleet::rows]) and says where an answer goes ([InboxFleet::answer_target]).
//! - [matcher] finds the open request of a thread that a summary stands for.
//! - [actions] says which answers a request takes and how each is sent.
//! - [state] follows one request from its summary to its answer.
//!
//! Pure and synchronous. Secret values never enter this module: it names the kind of answer, and the app sends the value.
//! TypeScript twins: `packages/goat2-client/src/inboxRequests.ts`, and `inboxFleet.ts` and `inboxRequestState.ts` in
//! `packages/goat2-client/src/testing/`, held together by `tests/fixtures/inbox-requests.json`.

pub mod actions;
pub mod fleet;
pub mod matcher;
mod record;
pub mod state;

#[cfg(test)]
mod tests;

pub use actions::{
    InboxAction, InboxActionCommand, InboxRequestFacts, action_command, available_actions,
};
pub use fleet::{
    InboxAnswerRefusal, InboxAnswerTarget, InboxComputer, InboxFleet, InboxListError,
    InboxListReport, InboxMachineRef, InboxReadiness, InboxRequestRef, InboxRow,
};
pub use matcher::{
    InboxListedRequest, InboxOpenRequest, InboxThreadRequest, match_open_request, open_requests,
};
pub use state::{
    InboxAnswerFailure, InboxRequestEvent, InboxRequestPhase, InboxRequestState, InboxTransition,
    classify_answer_failure, transition,
};

use goat2_contracts::card::ESCALATION_REQUEST_PREFIX;
use serde::{Deserialize, Serialize};

/// What a request asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InboxRequestKind {
    Approval,
    Question,
    Decision,
    Resend,
    Signin,
    Secret,
    Handoff,
    /// A kind this version does not know. It is shown and answered on the computer that asks.
    Unsupported,
}

impl InboxRequestKind {
    /// Reads a wire kind. A usage limit is never an Inbox request.
    pub fn from_wire(raw: &str) -> Option<Self> {
        Some(match raw {
            "approval" | "permission" => Self::Approval,
            "question" | "user_input" => Self::Question,
            "decision" => Self::Decision,
            "resend" => Self::Resend,
            "signin" => Self::Signin,
            "secret" => Self::Secret,
            "handoff" => Self::Handoff,
            "usage_limit" => return None,
            _ => Self::Unsupported,
        })
    }
}

/// True for a full access escalation. Only a person in the app of the computer that asks may answer one.
pub fn is_owner_only_request(request_id: &str) -> bool {
    request_id.starts_with(ESCALATION_REQUEST_PREFIX)
}

/// True for the notice that Codex hooks wait for review. The hooks are reviewed on the computer that has them.
fn is_codex_hooks(approval_kind: &str) -> bool {
    approval_kind.eq_ignore_ascii_case("codex-hooks")
        || approval_kind.eq_ignore_ascii_case("codex_hooks")
}
