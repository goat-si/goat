//! The open human request a card names, and the approval card a typed answer is bound to.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::RequestId;

crate::open_enum! {
    /// What kind of human step a request needs.
    pub enum RequestKind {
    Approval => "approval",
    Question => "question",
    Signin => "signin",
    /// A run settled as `unknown` waits for a person to choose resend or drop.
    Resend => "resend",
    /// A choice among options (v1 `goat_decision_request`). Silence never approves.
    Decision => "decision",
    /// A secret or one-time code the person types (Paper I3, v1 `SecretRequestCard`); the request
    /// carries [crate::RequestSecret]. Listed and counted in the inbox (owner O-3).
    Secret => "secret",
    /// An agent asks a person to finish a step on its browser tab or desktop (lane P3-V stage 0,
    /// v1 `PreviewHandoffs.ts`); the request carries [crate::RequestHandoff]. Counted, listed and
    /// docked like `signin` (owner decision 2026-11-29: a separate kind, since it reads differently).
    Handoff => "handoff",
    /// The engine hit a usage limit (v1 `ChannelTaskNeedsYouKind` `usage_limit`,
    /// channelWorkerObservation.ts:44-75). Shown only on the bot's needs-you strip: no attention
    /// event, no notification, not in `openAsks` (docs/structure/71 section 1). Lane E opens it as a
    /// thread-level request (`runId` null) from `EngineEvent::UsageLimited` and closes it
    /// `withdrawn` when the limit clears.
    UsageLimit => "usage_limit",
    }
}

/// The open human request summarised on the card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NeedsYou {
    pub kind: RequestKind,
    /// At most [NEEDS_YOU_SUMMARY_MAX_CHARS] characters.
    pub summary: String,
    /// The open request's id, so another machine's Inbox answers exactly this request. Absent on a
    /// card from an older host and for a full-access escalation ([NeedsYou::shared_request_id]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub request_id: Option<RequestId>,
}

/// Prefix of a full-access escalation's request id. Only a person in the desktop app of the
/// machine that asks may answer one.
pub const ESCALATION_REQUEST_PREFIX: &str = "escalation_";

impl NeedsYou {
    /// `id` as a card may carry it to other devices: None for a full-access escalation, which no
    /// other device may answer.
    pub fn shared_request_id(id: &RequestId) -> Option<RequestId> {
        (!id.as_str().starts_with(ESCALATION_REQUEST_PREFIX)).then(|| id.clone())
    }
}

/// When a request has no `expiresAt`, a typed chat approval may answer it for this long after it
/// opened (`openedAt`).
pub const CHAT_APPROVAL_WINDOW_MS: i64 = 10 * 60 * 1000;

/// The approval card a person saw when they typed a short approval ("yes", "승인") or denial
/// ("no", "거절") into the composer (`send_chat_approval`). The host compares every field with
/// its own open request inside the thread's actor and refuses on any difference, so a card that
/// changed, was replaced or expired between render and send is never answered from chat.
///
/// - `approvalContentHash`: `"sha256:"` + lowercase hex SHA-256 of the UTF-8 JSON array
///   `[requestId, kind, summary, context ?? "", itemId ?? "", expiresAt ?? ""]` (compact JSON,
///   as `JSON.stringify` writes it).
/// - `cardRevision`: the request's `openedAt` in Unix milliseconds (floor).
/// - `expiresAtMs`: `expiresAt` in Unix milliseconds, or `openedAt` plus
///   [CHAT_APPROVAL_WINDOW_MS] when the request has none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChatApprovalTargetBinding {
    pub request_id: RequestId,
    #[schemars(length(min = 1, max = 128))]
    pub approval_content_hash: String,
    pub card_revision: u64,
    pub expires_at_ms: i64,
}
