//! Durable decisions and the inbox rows built from them.
//!
//! Lifted from GOAT v1 (goat origin/dev 916b5ccc) `packages/contracts/src/decisions.ts` and the
//! MCP inputs in `agentSurface/entries/decision.ts` (`goat_decision_request`, `goat_decision_answer`,
//! `goat_decision_escalate`). Not carried: environment/host routing (Part 2 is local) and
//! `requiredProfile` (GOAT 2 has no permission profiles yet). Silence never approves.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::card::RequestKind;
use crate::ids::{BotId, RequestId, ThreadId};
use crate::log::DecisionOption;
use crate::turn_item::{
    ApprovalOption, ProviderRequestKind, TurnItem, TurnItemBody, UserInputQuestion,
};

/// v1 `DecisionStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DecisionStatus {
    Open,
    Answered,
    Expired,
    Withdrawn,
}

/// v1 `DecisionItem.source`: a durable decision, or an engine request projected into the inbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DecisionSource {
    Decision,
    PendingRequest,
}

/// v1 `DecisionItem.routedTo`: who is asked first while the item is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DecisionRoute {
    Parent,
    Person,
}

/// Subagent / child-thread attribution attached to connector and external-send approval cards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalOrigin {
    pub thread_id: ThreadId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub parent_thread_id: Option<ThreadId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub bot_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub role: Option<String>,
    #[serde(default)]
    pub depth: u32,
}

/// v1 `DecisionItem.from` (local fields).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DecisionFrom {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub thread_id: Option<ThreadId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub thread_title: Option<String>,
    /// The local thread that launched or delegated the asking thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub parent_thread_id: Option<ThreadId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub parent_thread_title: Option<String>,
}

/// v1 `DecisionItem.escalation`: set once the parent agent handed the item to the person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DecisionEscalation {
    pub by: String,
    pub at: String,
    pub reason: String,
}

/// v1 `DecisionItem.pending.approval`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DecisionPendingApproval {
    pub kind: ProviderRequestKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub prompt: Option<String>,
    /// The choices this request offers, as on its `approval_request` item: when present, a card
    /// shows only these (an "Allow session" button only for `acceptForSession`). Absent when the
    /// request names none, where the standard choices apply, and from hosts that predate the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub options: Option<Vec<ApprovalOption>>,
}

/// v1 `DecisionItem.pending`: the engine request a `pending_request` item projects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DecisionPending {
    pub thread_id: ThreadId,
    pub request_id: RequestId,
    pub questions: Vec<UserInputQuestion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub approval: Option<DecisionPendingApproval>,
    /// The engine's id of the tool call that asks, when the engine names one ([Self::new]). Absent for
    /// other requests and from hosts that predate the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tool_call_id: Option<String>,
    /// The tool call that started the agent whose call asks (a subagent's request), when named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub parent_tool_call_id: Option<String>,
}

impl DecisionPending {
    /// The pending part of a request, with the tool call its engine `item` names.
    pub fn new(
        thread_id: ThreadId,
        request_id: RequestId,
        questions: Vec<UserInputQuestion>,
        approval: Option<DecisionPendingApproval>,
        item: Option<&TurnItem>,
    ) -> Self {
        let tool_call_id = item.and_then(tool_call_of);
        Self {
            thread_id,
            request_id,
            questions,
            approval,
            parent_tool_call_id: tool_call_id
                .is_some()
                .then(|| item?.parent_item_id.as_ref().map(ToString::to_string))
                .flatten(),
            tool_call_id,
        }
    }
}

/// The tool call id in a request item's native reference. That reference has no kind, and some engines
/// keep their own request id there, so only the drivers and requests known to name a call are read.
fn tool_call_of(item: &TurnItem) -> Option<String> {
    let native = item.native_item_ref.as_ref()?;
    let id = native.native_id.as_deref().filter(|id| !id.is_empty())?;
    let request_id = match &item.body {
        TurnItemBody::ApprovalRequest {
            request_id,
            request_kind:
                ProviderRequestKind::Command
                | ProviderRequestKind::FileRead
                | ProviderRequestKind::FileChange
                | ProviderRequestKind::Permission,
            ..
        } => request_id,
        TurnItemBody::UserInputRequest { request_id, .. } => request_id,
        _ => return None,
    };
    let names_a_call = match native.driver.as_str() {
        // Claude's tool requests carry the call's id as their own; its other prompts never do.
        "claudeAgent" => id == request_id.as_str(),
        // OpenCode names its own request when the call is unknown.
        "opencode" => id != request_id.as_str(),
        _ => false,
    };
    (names_a_call
        && id
            .chars()
            .nth(crate::limits::DECISION_ID_MAX_CHARS)
            .is_none())
    .then(|| id.to_owned())
}

/// Destination of an inbox item in the thread's needs-you dock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DecisionDock {
    pub thread_id: ThreadId,
    pub request_id: RequestId,
}

/// v1 `DecisionItem`: one inbox row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DecisionItem {
    /// Wire-only origin of a forwarded request; absent means this host.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::MachineRef")]
    pub machine: Option<crate::MachineRef>,
    pub id: String,
    pub source: DecisionSource,
    /// Request kind for a projected pending request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub kind: Option<RequestKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub bot_id: Option<BotId>,
    /// True when listed and routed to the person; older rows default to false.
    #[serde(default)]
    pub counted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub dock: Option<DecisionDock>,
    pub from: DecisionFrom,
    pub title: String,
    pub context: String,
    pub options: Vec<DecisionOption>,
    pub recommended: Option<String>,
    pub expires_at: Option<String>,
    pub status: DecisionStatus,
    pub answer: Option<String>,
    pub answered_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub answered_by_label: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub human_required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub routed_to: Option<DecisionRoute>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub escalation: Option<DecisionEscalation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pending: Option<DecisionPending>,
    /// Subagent / child-thread lineage when a delegated run opens a connector approval card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub approval_origin: Option<ApprovalOrigin>,
    /// Optional external-send safety warning badge displayed on approval cards.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub external_send_warning: Option<String>,
    /// `true` when the host shortened this item to the wire bounds (C5-21,
    /// [DecisionItem::clamp_for_wire]): some text was cut, or options or questions were left out.
    /// Absent otherwise, never `false` or null. The full request or decision stays with the host:
    /// producers clamp only what they send (the inbox feed, `decision.list` / `decision.read`
    /// results), and every answer (`decision.answer`, the inbox answer path) is checked against
    /// the full stored request, never the clamped item. A client still shows a truncated item, but
    /// answers it from its thread (`dock` for a `pending_request`, the thread itself for a
    /// decision), never from the inbox row, because options or questions may be missing here; an
    /// agent that reads a truncated item reads the full request from its thread before answering.
    #[serde(
        default,
        skip_serializing_if = "crate::serde_util::is_false",
        deserialize_with = "crate::serde_util::true_when_present"
    )]
    #[ts(type = "true", optional)]
    #[schemars(schema_with = "crate::serde_util::true_schema")]
    pub truncated: bool,
}

impl DecisionItem {
    /// Shortens this item to the wire bounds in [crate::limits] (C5-21) and returns whether anything
    /// changed; every producer of a `DecisionItem` for the inbox feed or an agent tool calls it
    /// last. Text fields are cut to their character bounds. Ids and answer values are never cut:
    /// an option or question whose id is too long, a question option whose answer value (its
    /// `value`, or its `label` when it has none) is too long, or an approval option whose
    /// `decision` is too long, is left out instead, and so are
    /// options and questions past the count bounds; `recommended` is dropped whenever it names no
    /// kept option. Anything changed sets `truncated`. Ids and timestamps the host makes itself
    /// (the item `id`, thread and request ids, `botId`, `kind`, the timestamps) are not
    /// clamped: producers keep each at most [crate::limits::DECISION_ID_MAX_CHARS] characters.
    /// With every field at its bound, the item's JSON stays under
    /// [crate::limits::DECISION_ITEM_MAX_BYTES] (tests/c521_decision_bounds.rs).
    pub fn clamp_for_wire(&mut self) -> bool {
        use crate::limits::*;
        let mut cut = false;
        let mut text = |s: &mut String, max: usize| {
            if s.chars().nth(max).is_some() {
                *s = crate::text::clamp_chars(s, max);
                cut = true;
            }
        };
        text(&mut self.title, DECISION_TITLE_MAX_CHARS);
        text(&mut self.context, REQUEST_CONTEXT_MAX_CHARS);
        for s in [
            &mut self.from.thread_title,
            &mut self.from.parent_thread_title,
        ]
        .into_iter()
        .flatten()
        {
            text(s, DECISION_NAME_MAX_CHARS);
        }
        for s in [&mut self.answered_by, &mut self.answered_by_label]
            .into_iter()
            .flatten()
        {
            text(s, DECISION_NAME_MAX_CHARS);
        }
        if let Some(answer) = &mut self.answer {
            text(answer, DECISION_ANSWER_MAX_CHARS);
        }
        if let Some(escalation) = &mut self.escalation {
            text(&mut escalation.by, DECISION_NAME_MAX_CHARS);
            text(&mut escalation.reason, DECISION_REASON_MAX_UTF16);
        }
        if let Some(origin) = &mut self.approval_origin {
            if let Some(bot_name) = &mut origin.bot_name {
                text(bot_name, DECISION_NAME_MAX_CHARS);
            }
            if let Some(role) = &mut origin.role {
                text(role, DECISION_LABEL_MAX_CHARS);
            }
        }
        if let Some(warning) = &mut self.external_send_warning {
            text(warning, DECISION_DETAIL_MAX_CHARS);
        }
        for option in &mut self.options {
            text(&mut option.label, DECISION_LABEL_MAX_CHARS);
            text(&mut option.consequence, DECISION_DETAIL_MAX_CHARS);
        }
        if let Some(pending) = &mut self.pending {
            if let Some(approval) = &mut pending.approval {
                if let Some(prompt) = &mut approval.prompt {
                    text(prompt, DECISION_PROMPT_MAX_CHARS);
                }
                for option in approval.options.iter_mut().flatten() {
                    text(&mut option.label, DECISION_LABEL_MAX_CHARS);
                    if let Some(warning) = &mut option.warning {
                        text(warning, DECISION_DETAIL_MAX_CHARS);
                    }
                }
            }
            for question in &mut pending.questions {
                text(&mut question.header, DECISION_LABEL_MAX_CHARS);
                text(&mut question.question, DECISION_QUESTION_MAX_CHARS);
                if let Some(initial) = &mut question.initial_answer {
                    text(initial, DECISION_DETAIL_MAX_CHARS);
                }
                for option in &mut question.options {
                    // An option without a value is answered with its label: never cut that label
                    // (the option is left out below when it is too long).
                    if option.value.is_some() {
                        text(&mut option.label, DECISION_LABEL_MAX_CHARS);
                    }
                    text(&mut option.description, DECISION_DETAIL_MAX_CHARS);
                    if let Some(preview) = &mut option.preview {
                        text(preview, DECISION_DETAIL_MAX_CHARS);
                    }
                }
            }
        }
        let long_id = |id: &str| id.chars().nth(DECISION_ID_MAX_CHARS).is_some();
        let before = self.options.len();
        self.options.retain(|o| !long_id(&o.id));
        self.options.truncate(DECISION_OPTIONS_MAX);
        cut |= self.options.len() != before;
        if let Some(r) = &self.recommended
            && !self.options.iter().any(|o| &o.id == r)
        {
            self.recommended = None;
            cut = true;
        }
        if let Some(pending) = &mut self.pending {
            // A cut id would name another call: it is left out.
            for id in [&mut pending.tool_call_id, &mut pending.parent_tool_call_id] {
                cut |= id.take_if(|id| long_id(id)).is_some();
            }
            let before = pending.questions.len();
            pending.questions.retain(|q| !long_id(&q.id));
            pending.questions.truncate(DECISION_QUESTIONS_MAX);
            cut |= pending.questions.len() != before;
            if let Some(options) = pending.approval.as_mut().and_then(|a| a.options.as_mut()) {
                let before = options.len();
                options.retain(|o| {
                    let decision = o.decision.as_str();
                    decision.chars().nth(DECISION_VALUE_MAX_CHARS).is_none()
                });
                options.truncate(DECISION_QUESTION_OPTIONS_MAX);
                cut |= options.len() != before;
            }
            for question in &mut pending.questions {
                let before = question.options.len();
                question.options.retain(|o| {
                    let answer = o.value.as_deref().unwrap_or(&o.label);
                    answer.chars().nth(DECISION_VALUE_MAX_CHARS).is_none()
                });
                question.options.truncate(DECISION_QUESTION_OPTIONS_MAX);
                cut |= question.options.len() != before;
            }
        }
        if cut {
            self.truncated = true;
        }
        cut
    }
}

/// v1 `DecisionRequestInput` (MCP `decision.request`): 1 to 20 options with distinct ids.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DecisionRequestInput {
    pub title: String,
    pub context: String,
    /// 1 to 20 options (v1); enforced in serde and the JSON Schema.
    #[serde(deserialize_with = "decision_options")]
    #[schemars(length(min = 1, max = 20))]
    pub options: Vec<DecisionOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub recommended: Option<String>,
    /// Expiry closes the request unanswered; it never approves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub expires_at: Option<String>,
}

/// v1 `DecisionAnswerInput.decision` for a projected approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DecisionApprovalAnswer {
    Accept,
    Decline,
}

/// v1 `DecisionAnswerInput` (MCP `decision.answer`): `optionId` for a durable decision,
/// `answers` or `decision` for a projected request; `reason` is required. A durable decision
/// may instead take a typed answer in `text` (GOAT 2; v1 `DecisionDurableForm.tsx` offers only
/// the options, its question form `DecisionUserInputForm.tsx` "Or write your own answer").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DecisionAnswerInput {
    pub id: String,
    /// The machine of the asking thread (v1 `DecisionAnswerInput.host`, an item's `from.host`):
    /// a decision raised by a thread the caller launched on another machine is answered there.
    /// Absent: this host, else the caller's launch on another machine that owns the thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub option_id: Option<String>,
    /// A durable decision only: the answer in the answerer's own words instead of an option. Sent
    /// without `optionId` (or with `optionId: "other"` when no option has that id); the request
    /// is recorded as `answered` with this text and no `optionId`, and the asking thread is told
    /// it as the answer. Trimmed (JavaScript `trim`), then 1 to
    /// [crate::limits::DECISION_ANSWER_MAX_CHARS] characters.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "decision_text"
    )]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 4000), regex(pattern = r"\S"))]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub answers: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub decision: Option<DecisionApprovalAnswer>,
    /// v1 `TrimmedNonEmptyString.check(isMaxLength(2000))`: trimmed of ECMAScript whitespace
    /// (JavaScript `trim`), then 1 to 2000 UTF-16 code units (JavaScript `length`). Serde trims and
    /// returns the trimmed reason. The schema describes that trimmed form: its `maxLength` counts
    /// code points (the closest bound JSON Schema can express, looser only outside the BMP) and it
    /// does not trim, so padded input near the limit passes only serde.
    #[serde(deserialize_with = "decision_reason")]
    #[schemars(length(min = 1, max = 2000), regex(pattern = r"\S"))]
    pub reason: String,
}

/// v1 `DecisionEscalateInput` (MCP `decision.escalate`): only the asking thread's parent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DecisionEscalateInput {
    pub id: String,
    /// Trimmed, then 1 to 2000 UTF-16 code units (as `DecisionAnswerInput.reason`).
    #[serde(deserialize_with = "decision_reason")]
    #[schemars(length(min = 1, max = 2000), regex(pattern = r"\S"))]
    pub reason: String,
}

const DECISION_OPTIONS_MAX: usize = crate::limits::DECISION_OPTIONS_MAX;
/// v1 `maxLength(2000)` on a JavaScript string: UTF-16 code units.
pub const DECISION_REASON_MAX_UTF16: usize = 2000;
/// The option id a client may send with a typed answer when no option has it ("Other").
pub const DECISION_OTHER_OPTION_ID: &str = "other";

fn decision_text<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let Some(text) = Option::<String>::deserialize(deserializer)? else {
        return Ok(None);
    };
    let trimmed = text.trim_matches(crate::serde_util::is_ecmascript_whitespace);
    let chars = trimmed.chars().count();
    if chars == 0 || chars > crate::limits::DECISION_ANSWER_MAX_CHARS {
        return Err(serde::de::Error::custom(format!(
            "text must be 1 to {} characters and not blank",
            crate::limits::DECISION_ANSWER_MAX_CHARS
        )));
    }
    Ok(Some(trimmed.to_owned()))
}

fn decision_options<'de, D>(deserializer: D) -> Result<Vec<DecisionOption>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let options = Vec::<DecisionOption>::deserialize(deserializer)?;
    if options.is_empty() || options.len() > DECISION_OPTIONS_MAX {
        return Err(serde::de::Error::custom(format!(
            "a decision needs 1 to {DECISION_OPTIONS_MAX} options, got {}",
            options.len()
        )));
    }
    Ok(options)
}

fn decision_reason<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let reason = String::deserialize(deserializer)?;
    // v1 trims first (JavaScript `trim`: ECMAScript whitespace, the set the schema's `\S` pattern
    // uses), then counts UTF-16 code units (JavaScript `length`).
    let trimmed = reason.trim_matches(crate::serde_util::is_ecmascript_whitespace);
    let units = trimmed.encode_utf16().count();
    if units == 0 || units > DECISION_REASON_MAX_UTF16 {
        return Err(serde::de::Error::custom(format!(
            "reason must be 1 to {DECISION_REASON_MAX_UTF16} UTF-16 code units and not blank"
        )));
    }
    Ok(if trimmed.len() == reason.len() {
        reason
    } else {
        trimmed.to_owned()
    })
}
