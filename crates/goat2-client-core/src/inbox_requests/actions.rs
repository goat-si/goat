// Parity-Pair: packages/goat2-client/src/testing/inboxRequestState.ts
//! Which answers a request takes, and the host command that carries each one. The host refuses every other outcome
//! (`crates/goat2-host-core/src/core/actor/resolve.rs`).

use serde::{Deserialize, Serialize};

use super::InboxRequestKind;
use super::state::InboxRequestPhase;

/// One answer a person can give.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InboxAction {
    Accept,
    AcceptForSession,
    /// Only for a sign-in.
    AcceptAlways,
    Decline,
    Cancel,
    /// A question's answers, or typed words for a decision.
    Answer,
    /// One of a decision's options.
    Decide,
    Resend,
    Drop,
    /// Opens the browser tab or desktop that a handoff holds. The request stays open.
    TakeOver,
    Save,
    SaveLogin,
    SaveCard,
    /// A secret that a password manager holds. Offered by the app when it has a provider.
    Reference,
}

/// What decides the answers of a request besides its state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxRequestFacts {
    pub kind: InboxRequestKind,
    /// The choices an approval names, as on the wire. Empty means the standard ones.
    #[serde(default)]
    pub approval_decisions: Vec<String>,
    /// A decision that lists options.
    #[serde(default)]
    pub has_options: bool,
    /// What a secret request asks for (`login`, `card`, `code`, `secret`). None while it is not known.
    #[serde(default)]
    pub secret_kind: Option<String>,
    /// Whether an approval's prompt and reason show the whole action (`false` when hidden facts
    /// exist or omitted from legacy hosts). Omitted when false to match `TurnItemBody::ApprovalRequest`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exact: bool,
}

/// How an answer is sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxActionCommand {
    /// The host command: `resolve_request`, `answer_secret_request` or `handoff_take_over`.
    pub command: String,
    /// The `outcome` of a `resolve_request`.
    pub outcome: Option<String>,
    /// The `answer.type` of an `answer_secret_request`.
    pub answer_type: Option<String>,
    /// The request stays open after the host accepted this.
    pub keeps_open: bool,
}

fn approval_actions(decisions: &[String]) -> Vec<InboxAction> {
    let mut actions = Vec::new();
    for decision in decisions {
        let action = match decision.as_str() {
            "accept" => InboxAction::Accept,
            "acceptForSession" => InboxAction::AcceptForSession,
            // The host refuses "acceptAlways" for an approval, also when the engine names it.
            "decline" => InboxAction::Decline,
            "cancel" => InboxAction::Cancel,
            _ => continue,
        };
        if !actions.contains(&action) {
            actions.push(action);
        }
    }
    if actions.is_empty() && decisions.is_empty() {
        return vec![
            InboxAction::Accept,
            InboxAction::AcceptForSession,
            InboxAction::Decline,
            InboxAction::Cancel,
        ];
    }
    actions
}

/// The answers that can be sent now. Empty unless the request is ready and this device may operate the computer that takes
/// the answer.
pub fn available_actions(
    facts: &InboxRequestFacts,
    phase: InboxRequestPhase,
    can_operate: bool,
) -> Vec<InboxAction> {
    if phase != InboxRequestPhase::Ready || !can_operate {
        return Vec::new();
    }
    match facts.kind {
        InboxRequestKind::Approval => approval_actions(&facts.approval_decisions),
        InboxRequestKind::Question => vec![InboxAction::Answer, InboxAction::Cancel],
        InboxRequestKind::Decision if facts.has_options => {
            vec![
                InboxAction::Decide,
                InboxAction::Answer,
                InboxAction::Cancel,
            ]
        }
        InboxRequestKind::Decision => vec![InboxAction::Answer, InboxAction::Cancel],
        InboxRequestKind::Resend => vec![InboxAction::Resend, InboxAction::Drop],
        InboxRequestKind::Signin => vec![InboxAction::Accept, InboxAction::Cancel],
        InboxRequestKind::Handoff => vec![
            InboxAction::TakeOver,
            InboxAction::Accept,
            InboxAction::Cancel,
        ],
        InboxRequestKind::Secret => match facts.secret_kind.as_deref() {
            None => vec![InboxAction::Decline],
            Some("login") => vec![InboxAction::SaveLogin, InboxAction::Decline],
            Some("card") => vec![InboxAction::SaveCard, InboxAction::Decline],
            Some(_) => vec![InboxAction::Save, InboxAction::Decline],
        },
        InboxRequestKind::Unsupported => Vec::new(),
    }
}

/// The command for `action` on a request of `kind`, or None when the host takes no such answer.
pub fn action_command(kind: InboxRequestKind, action: InboxAction) -> Option<InboxActionCommand> {
    use InboxAction as A;
    use InboxRequestKind as K;
    let resolve = |outcome: &str| {
        Some(InboxActionCommand {
            command: "resolve_request".to_owned(),
            outcome: Some(outcome.to_owned()),
            answer_type: None,
            keeps_open: false,
        })
    };
    let secret = |answer_type: &str| {
        Some(InboxActionCommand {
            command: "answer_secret_request".to_owned(),
            outcome: None,
            answer_type: Some(answer_type.to_owned()),
            keeps_open: false,
        })
    };
    match (kind, action) {
        (K::Approval | K::Signin, A::Accept) => resolve("accept"),
        (K::Approval | K::Signin, A::AcceptForSession) => resolve("acceptForSession"),
        (K::Signin, A::AcceptAlways) => resolve("acceptAlways"),
        (K::Approval | K::Signin, A::Decline) => resolve("decline"),
        (K::Approval | K::Signin | K::Question | K::Decision, A::Cancel) => resolve("cancel"),
        (K::Question | K::Decision, A::Answer) => resolve("answered"),
        (K::Decision, A::Decide) => resolve("decided"),
        (K::Resend, A::Resend) => resolve("resend"),
        (K::Resend, A::Drop) => resolve("dropped"),
        (K::Handoff, A::TakeOver) => Some(InboxActionCommand {
            command: "handoff_take_over".to_owned(),
            outcome: None,
            answer_type: None,
            keeps_open: true,
        }),
        (K::Handoff, A::Accept) => resolve("accept"),
        // A handoff has no "decline": the host takes only accept and cancel.
        (K::Handoff, A::Decline | A::Cancel) => resolve("cancel"),
        (K::Secret, A::Save) => secret("save"),
        (K::Secret, A::SaveLogin) => secret("save_login"),
        (K::Secret, A::SaveCard) => secret("save_card"),
        (K::Secret, A::Reference) => secret("reference"),
        (K::Secret, A::Decline | A::Cancel) => secret("decline"),
        _ => None,
    }
}
