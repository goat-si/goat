// Parity-Pair: packages/goat2-client/src/decisionProjection.ts
//! Request (`request.opened`, `request.resolved`) and Inbox item projection.
//!
//! Fixes `P1-06`, `P1-07`, and `P1-11`:
//! - Exhaustively handles ALL 8 `RequestKind`s (`approval`, `question`, `signin`, `resend`,
//!   `decision`, `secret`, `handoff`, `usage_limit`).
//! - Exhaustively handles ALL 6 kebab-case `ProviderRequestKind`s (`command`, `file-read`,
//!   `file-change`, `mcp-elicitation`, `permission`, `codex-hooks` = non-approvable notice).
//! - Reads canonical `allowCustomAnswer` (never typo `allowsCustomAnswer`), `acceptAlways`,
//!   and tagged `handoff.target["kind"]`.
//! - Handles `withdrawn`, `dropped`, `saved`, `resend`, and `decided.optionId`.

use super::{FeedProjectionError, parse_json_object};
use crate::composer_subagent::secret_request::{ProjectedRequestSecret, parse_secret};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// All 8 wire `RequestKind` variants (`crates/goat2-contracts/src/card.rs`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectedRequestKind {
    Approval,
    Question,
    Signin,
    Resend,
    Decision,
    Secret,
    Handoff,
    UsageLimit,
    Unknown(String),
}

impl ProjectedRequestKind {
    pub fn from_wire(raw: &str) -> Self {
        match raw {
            "approval" => Self::Approval,
            "question" => Self::Question,
            "signin" => Self::Signin,
            "resend" => Self::Resend,
            "decision" => Self::Decision,
            "secret" => Self::Secret,
            "handoff" => Self::Handoff,
            "usage_limit" => Self::UsageLimit,
            other => Self::Unknown(other.to_owned()),
        }
    }

    pub fn as_wire(&self) -> &str {
        match self {
            Self::Approval => "approval",
            Self::Question => "question",
            Self::Signin => "signin",
            Self::Resend => "resend",
            Self::Decision => "decision",
            Self::Secret => "secret",
            Self::Handoff => "handoff",
            Self::UsageLimit => "usage_limit",
            Self::Unknown(raw) => raw.as_str(),
        }
    }
}

/// All 6 kebab-case `ProviderRequestKind` variants (`crates/goat2-contracts/src/turn_item/types.rs`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProjectedProviderRequestKind {
    Command,
    FileRead,
    FileChange,
    McpElicitation,
    Permission,
    /// Non-approvable trust-review notice; trust is granted via `codex_hooks` `update`.
    CodexHooks,
    Unknown(String),
}

impl ProjectedProviderRequestKind {
    pub fn from_wire(raw: &str) -> Self {
        match raw {
            "command" => Self::Command,
            "file-read" => Self::FileRead,
            "file-change" => Self::FileChange,
            "mcp-elicitation" => Self::McpElicitation,
            "permission" => Self::Permission,
            "codex-hooks" => Self::CodexHooks,
            other => Self::Unknown(other.to_owned()),
        }
    }

    pub fn as_wire(&self) -> &str {
        match self {
            Self::Command => "command",
            Self::FileRead => "file-read",
            Self::FileChange => "file-change",
            Self::McpElicitation => "mcp-elicitation",
            Self::Permission => "permission",
            Self::CodexHooks => "codex-hooks",
            Self::Unknown(raw) => raw.as_str(),
        }
    }

    /// `codex-hooks` is a non-approvable notice (`turn_item/types.rs:212-214`).
    pub fn is_approvable(&self) -> bool {
        !matches!(self, Self::CodexHooks)
    }
}

/// Canonical question option projected from `UserInputOption`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedQuestionOption {
    pub label: String,
    pub description: String,
    pub value: Option<String>,
}

/// Canonical question projected from `UserInputQuestion` (`allowCustomAnswer`, NEVER `allowsCustomAnswer`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedQuestion {
    pub id: String,
    pub header: String,
    pub question: String,
    pub multi_select: bool,
    pub allow_custom_answer: bool,
    pub required: bool,
    pub initial_answer: Option<String>,
    pub options: Vec<ProjectedQuestionOption>,
}

/// Canonical approval option (`accept`, `acceptForSession`, `acceptAlways`, `decline`, `cancel`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedApprovalOption {
    pub decision: String,
    pub label: String,
    pub warning: Option<String>,
}

/// Canonical decision option (`id`, `label`, `consequence`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedDecisionOption {
    pub id: String,
    pub label: String,
    pub consequence: String,
}

/// Canonical tagged handoff target (`handoff.target["kind"]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedHandoffTarget {
    /// `"browser"`, `"desktop"`, `"phone"`, or unknown future tag.
    pub kind: String,
    /// `tabId` (browser), `controlId` (desktop), or `deviceId` (phone).
    pub target_id: Option<String>,
}

/// Canonical handoff metadata from `RequestHandoff`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedRequestHandoff {
    pub title: String,
    pub location: String,
    pub target: ProjectedHandoffTarget,
    /// Absent when the host does not say why it needs a person.
    #[serde(default)]
    pub need: Option<ProjectedHandoffNeed>,
}

/// Why only a person can do the step (`HandoffNeed` on the wire).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectedHandoffNeed {
    Captcha,
    /// `auth_wall` and `oauth`.
    SignIn,
    /// `two_factor`.
    Mfa,
    Payment,
    /// The title says what, also for a need from a newer host.
    Other,
}

impl ProjectedHandoffNeed {
    pub fn from_wire(raw: &str) -> Self {
        match raw {
            "captcha" => Self::Captcha,
            "auth_wall" | "oauth" => Self::SignIn,
            "two_factor" => Self::Mfa,
            "payment" => Self::Payment,
            _ => Self::Other,
        }
    }
}

/// What UI interaction grammar a `request.opened` card should render.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectedRequestInteraction {
    ApproveDeny,
    QuestionForm,
    DecisionChoices,
    SecretInput,
    HandoffTakeOver,
    ResendOrDrop,
    SigninNotice,
    UsageLimitNotice,
    CodexHooksNotice,
    ReadOnlyNotice,
}

/// Projected `request.opened` event (`crates/goat2-contracts/src/log/run_events.rs`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedRequestOpened {
    pub request_id: String,
    pub run_id: Option<String>,
    pub item_id: Option<String>,
    pub kind: ProjectedRequestKind,
    pub provider_request_kind: Option<ProjectedProviderRequestKind>,
    pub interaction: ProjectedRequestInteraction,
    pub approvable: bool,
    pub is_notice_only: bool,
    pub supports_accept_always: bool,
    #[serde(default)]
    pub exact: bool,
    pub summary: String,
    pub context: Option<String>,
    pub origin: String,
    pub response_mode: Option<String>,
    pub expires_at: Option<String>,
    pub opened_at: Option<String>,
    pub recommended_option_id: Option<String>,
    pub approval_options: Vec<ProjectedApprovalOption>,
    pub decision_options: Vec<ProjectedDecisionOption>,
    pub questions: Vec<ProjectedQuestion>,
    pub secret: Option<ProjectedRequestSecret>,
    pub handoff: Option<ProjectedRequestHandoff>,
}

/// Canonical resolution state of `request.resolved` (`P1-06`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectedRequestResolutionState {
    Approved,
    Declined,
    Cancelled,
    Withdrawn,
    Dropped,
    Expired,
    Answered,
    Decided,
    Saved,
    Resent,
    Unknown,
}

/// Projected `request.resolved` event (`P1-06`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedRequestResolved {
    pub request_id: String,
    pub raw_outcome: String,
    pub state: ProjectedRequestResolutionState,
    /// `true` whenever this resolution closes any pending card (including `withdrawn`, `dropped`, `expired`).
    pub closes_pending: bool,
    pub accept_always: bool,
    pub option_id: Option<String>,
    pub text: Option<String>,
    pub resolved_answer_summary: Option<String>,
}

/// Projected inbox decision item (`P1-11`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedInboxItem {
    pub id: String,
    pub thread_id: Option<String>,
    pub request_id: Option<String>,
    pub kind: ProjectedRequestKind,
    pub is_live_answerable: bool,
    pub should_open_thread_instead: bool,
    pub supports_accept_always: bool,
    #[serde(default)]
    pub exact: bool,
    pub allow_custom_answer: bool,
    pub handoff_target_kind: Option<String>,
    pub summary: String,
}

pub(crate) fn parse_questions(val: Option<&Value>) -> Vec<ProjectedQuestion> {
    let Some(arr) = val.and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|q| {
            let obj = q.as_object()?;
            let id = obj.get("id")?.as_str()?.to_owned();
            let header = obj
                .get("header")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let question = obj
                .get("question")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let multi_select = obj
                .get("multiSelect")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            // Absent means allowed, as in Web (`allowCustomAnswer !== false`).
            // Canonical contract field is `allowCustomAnswer` (NEVER typo `allowsCustomAnswer`).
            let allow_custom_answer = obj
                .get("allowCustomAnswer")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let required = obj.get("required").and_then(Value::as_bool).unwrap_or(true);
            let initial_answer = obj
                .get("initialAnswer")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let options = obj
                .get("options")
                .and_then(Value::as_array)
                .map(|opts| {
                    opts.iter()
                        .filter_map(|o| {
                            let oo = o.as_object()?;
                            Some(ProjectedQuestionOption {
                                label: oo.get("label")?.as_str()?.to_owned(),
                                description: oo
                                    .get("description")
                                    .and_then(Value::as_str)
                                    .unwrap_or_default()
                                    .to_owned(),
                                value: oo.get("value").and_then(Value::as_str).map(str::to_owned),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some(ProjectedQuestion {
                id,
                header,
                question,
                multi_select,
                allow_custom_answer,
                required,
                initial_answer,
                options,
            })
        })
        .collect()
}

pub(crate) fn parse_approval_options(val: Option<&Value>) -> Vec<ProjectedApprovalOption> {
    let Some(arr) = val.and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|o| {
            let obj = o.as_object()?;
            Some(ProjectedApprovalOption {
                decision: obj.get("decision")?.as_str()?.to_owned(),
                label: obj.get("label")?.as_str()?.to_owned(),
                warning: obj
                    .get("warning")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            })
        })
        .collect()
}

fn parse_decision_options(val: Option<&Value>) -> Vec<ProjectedDecisionOption> {
    let Some(arr) = val.and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|o| {
            let obj = o.as_object()?;
            Some(ProjectedDecisionOption {
                id: obj.get("id")?.as_str()?.to_owned(),
                label: obj.get("label")?.as_str()?.to_owned(),
                consequence: obj
                    .get("consequence")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            })
        })
        .collect()
}

pub(crate) fn parse_handoff(val: Option<&Value>) -> Option<ProjectedRequestHandoff> {
    let obj = val?.as_object()?;
    let title = obj
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let location = obj
        .get("location")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let target_obj = obj.get("target").and_then(Value::as_object)?;
    let kind = target_obj.get("kind")?.as_str()?.to_owned();
    let target_id = match kind.as_str() {
        "browser" => target_obj.get("tabId"),
        "desktop" => target_obj.get("controlId"),
        "phone" => target_obj.get("deviceId"),
        "mcp_sign_in" => target_obj.get("server"),
        _ => target_obj
            .get("tabId")
            .or_else(|| target_obj.get("controlId"))
            .or_else(|| target_obj.get("deviceId")),
    }
    .and_then(Value::as_str)
    .map(str::to_owned);
    Some(ProjectedRequestHandoff {
        title,
        location,
        target: ProjectedHandoffTarget { kind, target_id },
        need: obj
            .get("need")
            .and_then(Value::as_str)
            .map(ProjectedHandoffNeed::from_wire),
    })
}

/// Project a `request.opened` log event JSON object.
pub fn project_request_opened(
    obj: &serde_json::Map<String, Value>,
) -> Result<ProjectedRequestOpened, FeedProjectionError> {
    let request_id = obj
        .get("requestId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(FeedProjectionError::MissingField("requestId"))?
        .to_owned();
    let raw_kind = obj
        .get("kind")
        .and_then(Value::as_str)
        .ok_or(FeedProjectionError::MissingField("kind"))?;
    let kind = ProjectedRequestKind::from_wire(raw_kind);

    let item = obj.get("item").and_then(Value::as_object);
    let provider_request_kind = item
        .and_then(|i| i.get("requestKind"))
        .and_then(Value::as_str)
        .map(ProjectedProviderRequestKind::from_wire);

    let single_call_only = obj.get("codeCellApproval").is_some_and(|v| !v.is_null());
    let raw_approval_options = parse_approval_options(item.and_then(|i| i.get("options")));
    let approval_options = super::approval_options::project_thread_approval_options(
        &raw_approval_options,
        single_call_only,
    );
    let supports_accept_always =
        super::approval_options::supports_accept_always(&approval_options, single_call_only);
    let exact = kind == ProjectedRequestKind::Approval
        && item
            .and_then(|i| i.get("exact"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
    let decision_options = parse_decision_options(obj.get("options"));
    let questions = {
        let from_item = parse_questions(item.and_then(|i| i.get("questions")));
        if !from_item.is_empty() {
            from_item
        } else {
            parse_questions(obj.get("restartQuestions"))
        }
    };
    let secret_meta = parse_secret(obj.get("secret"));
    let handoff = parse_handoff(obj.get("handoff"));

    let (interaction, approvable, is_notice_only) = match &kind {
        ProjectedRequestKind::Approval => {
            if matches!(
                provider_request_kind,
                Some(ProjectedProviderRequestKind::CodexHooks)
            ) {
                (ProjectedRequestInteraction::CodexHooksNotice, false, true)
            } else {
                (ProjectedRequestInteraction::ApproveDeny, true, false)
            }
        }
        ProjectedRequestKind::Question => (ProjectedRequestInteraction::QuestionForm, false, false),
        ProjectedRequestKind::Decision => {
            (ProjectedRequestInteraction::DecisionChoices, false, false)
        }
        ProjectedRequestKind::Secret => (ProjectedRequestInteraction::SecretInput, false, false),
        ProjectedRequestKind::Handoff => {
            (ProjectedRequestInteraction::HandoffTakeOver, false, false)
        }
        ProjectedRequestKind::Resend => (ProjectedRequestInteraction::ResendOrDrop, false, false),
        ProjectedRequestKind::Signin => (ProjectedRequestInteraction::SigninNotice, false, true),
        ProjectedRequestKind::UsageLimit => {
            (ProjectedRequestInteraction::UsageLimitNotice, false, true)
        }
        ProjectedRequestKind::Unknown(_) => {
            (ProjectedRequestInteraction::ReadOnlyNotice, false, true)
        }
    };

    let summary = obj
        .get("summary")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();

    Ok(ProjectedRequestOpened {
        request_id,
        run_id: obj.get("runId").and_then(Value::as_str).map(str::to_owned),
        item_id: obj.get("itemId").and_then(Value::as_str).map(str::to_owned),
        kind,
        provider_request_kind,
        interaction,
        approvable,
        is_notice_only,
        supports_accept_always,
        exact,
        summary,
        context: obj
            .get("context")
            .and_then(Value::as_str)
            .map(str::to_owned),
        origin: obj
            .get("origin")
            .and_then(Value::as_str)
            .unwrap_or("engine")
            .to_owned(),
        response_mode: obj
            .get("responseMode")
            .and_then(Value::as_str)
            .map(str::to_owned),
        expires_at: obj
            .get("expiresAt")
            .and_then(Value::as_str)
            .map(str::to_owned),
        opened_at: obj
            .get("openedAt")
            .and_then(Value::as_str)
            .map(str::to_owned),
        recommended_option_id: obj
            .get("recommended")
            .and_then(Value::as_str)
            .map(str::to_owned),
        approval_options,
        decision_options,
        questions,
        secret: secret_meta,
        handoff,
    })
}

/// Project a `request.resolved` log event JSON object (`P1-06`).
pub fn project_request_resolved(
    obj: &serde_json::Map<String, Value>,
) -> Result<ProjectedRequestResolved, FeedProjectionError> {
    let request_id = obj
        .get("requestId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(FeedProjectionError::MissingField("requestId"))?
        .to_owned();
    let raw_outcome = obj
        .get("outcome")
        .and_then(Value::as_str)
        .ok_or(FeedProjectionError::MissingField("outcome"))?
        .to_owned();

    let state = match raw_outcome.as_str() {
        "accept" | "acceptForSession" | "acceptAlways" => ProjectedRequestResolutionState::Approved,
        "decline" => ProjectedRequestResolutionState::Declined,
        "cancel" => ProjectedRequestResolutionState::Cancelled,
        "withdrawn" => ProjectedRequestResolutionState::Withdrawn,
        "dropped" => ProjectedRequestResolutionState::Dropped,
        "expired" => ProjectedRequestResolutionState::Expired,
        "answered" => ProjectedRequestResolutionState::Answered,
        "decided" => ProjectedRequestResolutionState::Decided,
        "saved" => ProjectedRequestResolutionState::Saved,
        "resend" => ProjectedRequestResolutionState::Resent,
        _ => ProjectedRequestResolutionState::Unknown,
    };

    let accept_always = raw_outcome == "acceptAlways";
    let option_id = obj
        .get("optionId")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let text = obj.get("text").and_then(Value::as_str).map(str::to_owned);

    let resolved_answer_summary = match (&option_id, &text) {
        (Some(opt), Some(t)) if !t.trim().is_empty() => Some(format!("{opt}: {t}")),
        (Some(opt), _) => Some(opt.clone()),
        (None, Some(t)) if !t.trim().is_empty() => Some(t.clone()),
        _ => None,
    };

    Ok(ProjectedRequestResolved {
        request_id,
        raw_outcome,
        state,
        closes_pending: true,
        accept_always,
        option_id,
        text,
        resolved_answer_summary,
    })
}

/// Project one Inbox `DecisionItem` JSON (`crates/goat2-contracts/src/decision.rs`, `P1-11`).
///
/// Enforces:
/// - Real `DecisionItem` layout: `threadId` from `pending.threadId` / `dock.threadId` /
///   `from.threadId`, `title` (fallback `summary`/`context`), `pending.questions` directly,
///   `pending.approval.kind` (`codex-hooks` = non-approvable notice), `source == "decision"`,
///   `status == "open"`, and `truncated == true` (must open thread instead of answering).
/// - Canonical `allowCustomAnswer` (not `allowsCustomAnswer`), tagged `handoff.target["kind"]`,
///   and `acceptAlways` detection.
/// - Hub-synthesized remote items (`pending == null && dock == null`, e.g. `:remote-` IDs)
///   are NEVER live-answerable via a synthetic `item.id` and instruct the UI to open the thread.
pub fn project_inbox_item(item_json: &str) -> Result<ProjectedInboxItem, FeedProjectionError> {
    let obj = parse_json_object(item_json)?;
    Ok(project_inbox_object(&obj))
}

/// Fail-closed resolution of approval `exact` across inbox item sources (`pending.approval`,
/// `pending.item`, `dock.item`).
///
/// `pending.item` and `dock.item` are authoritative `TurnItem` payloads whose wire contract omits
/// `exact` when `false`, so a present `pending.item` or `dock.item` without `"exact": true` always
/// fails closed to `false`. `pending.approval` (`DecisionPendingApproval`) may not carry `exact`,
/// but any explicit non-`true` `"exact"` on it also fails closed to `false`.
pub(crate) fn resolve_inbox_approval_exact(
    approval: Option<&serde_json::Map<String, Value>>,
    pending_item: Option<&serde_json::Map<String, Value>>,
    dock_item: Option<&serde_json::Map<String, Value>>,
) -> bool {
    if approval
        .and_then(|a| a.get("exact"))
        .is_some_and(|v| v != &Value::Bool(true))
    {
        return false;
    }
    if pending_item.is_some_and(|item| item.get("exact") != Some(&Value::Bool(true))) {
        return false;
    }
    if dock_item.is_some_and(|item| item.get("exact") != Some(&Value::Bool(true))) {
        return false;
    }
    [approval, pending_item, dock_item]
        .into_iter()
        .flatten()
        .any(|obj| obj.get("exact") == Some(&Value::Bool(true)))
}

/// [project_inbox_item] for an item that is already read.
pub(crate) fn project_inbox_object(obj: &serde_json::Map<String, Value>) -> ProjectedInboxItem {
    let id = obj
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let source = obj.get("source").and_then(Value::as_str);
    let pending = obj.get("pending").and_then(Value::as_object);
    let dock = obj.get("dock").and_then(Value::as_object);
    let from = obj.get("from").and_then(Value::as_object);

    let thread_id = pending
        .and_then(|p| p.get("threadId"))
        .or_else(|| dock.and_then(|d| d.get("threadId")))
        .or_else(|| from.and_then(|f| f.get("threadId")))
        .or_else(|| obj.get("threadId"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    // Hub-synthesized remote items have `pending == None && dock == None` (including `:remote-` IDs).
    let is_synthesized_remote = pending.is_none()
        && dock.is_none()
        && (source != Some("decision") || id.contains(":remote-"));
    let has_live_request_surface = !is_synthesized_remote
        && (pending.is_some() || dock.is_some() || source == Some("decision"));

    let request_id = if has_live_request_surface {
        pending
            .and_then(|p| p.get("requestId"))
            .or_else(|| dock.and_then(|d| d.get("requestId")))
            .or_else(|| obj.get("requestId"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| (source == Some("decision") && !id.is_empty()).then(|| id.clone()))
    } else {
        None
    };

    let raw_kind = obj
        .get("kind")
        .or_else(|| pending.and_then(|p| p.get("kind")))
        .or_else(|| dock.and_then(|d| d.get("kind")))
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            if source == Some("decision") {
                "decision"
            } else {
                "unknown"
            }
        });
    let kind = ProjectedRequestKind::from_wire(raw_kind);

    let pending_item = pending
        .and_then(|p| p.get("item"))
        .and_then(Value::as_object);
    let dock_item = dock.and_then(|d| d.get("item")).and_then(Value::as_object);
    let item_obj = pending_item.or(dock_item);
    let pending_approval = pending
        .and_then(|p| p.get("approval"))
        .and_then(Value::as_object);
    let pending_approval_kind = pending_approval
        .and_then(|a| a.get("kind"))
        .and_then(Value::as_str)
        .map(ProjectedProviderRequestKind::from_wire);
    let is_codex_hooks_notice = matches!(
        pending_approval_kind,
        Some(ProjectedProviderRequestKind::CodexHooks)
    );

    let approval_options = parse_approval_options(
        pending_approval
            .and_then(|a| a.get("options"))
            .or_else(|| item_obj.and_then(|i| i.get("options")))
            .or_else(|| obj.get("approvalOptions")),
    );
    let supports_accept_always = approval_options
        .iter()
        .any(|o| o.decision == "acceptAlways");
    let exact = kind == ProjectedRequestKind::Approval
        && resolve_inbox_approval_exact(pending_approval, pending_item, dock_item);

    // `DecisionPending.questions` sits directly under `pending` (no `.item` wrapper).
    let questions = parse_questions(
        pending
            .and_then(|p| p.get("questions"))
            .or_else(|| item_obj.and_then(|i| i.get("questions")))
            .or_else(|| obj.get("questions")),
    );
    let allow_custom_answer = obj
        .get("allowCustomAnswer")
        .and_then(Value::as_bool)
        .unwrap_or_else(|| {
            if questions.is_empty() {
                kind == ProjectedRequestKind::Question
            } else {
                questions.iter().any(|q| q.allow_custom_answer)
            }
        });

    let handoff_target_kind = parse_handoff(
        pending
            .and_then(|p| p.get("handoff"))
            .or_else(|| dock.and_then(|d| d.get("handoff")))
            .or_else(|| obj.get("handoff")),
    )
    .map(|h| h.target.kind);

    let summary = obj
        .get("title")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            obj.get("summary")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            pending
                .and_then(|p| p.get("summary"))
                .and_then(Value::as_str)
        })
        .or_else(|| dock.and_then(|d| d.get("summary")).and_then(Value::as_str))
        .or_else(|| obj.get("context").and_then(Value::as_str))
        .unwrap_or_default()
        .to_owned();

    let is_truncated = obj
        .get("truncated")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let is_open = obj
        .get("status")
        .and_then(Value::as_str)
        .is_none_or(|s| s == "open");

    let is_live_answerable = has_live_request_surface
        && is_open
        && !is_truncated
        && !is_codex_hooks_notice
        && request_id.is_some()
        && !matches!(kind, ProjectedRequestKind::UsageLimit);
    let should_open_thread_instead = !is_live_answerable;

    ProjectedInboxItem {
        id,
        thread_id,
        request_id,
        kind,
        is_live_answerable,
        should_open_thread_instead,
        supports_accept_always,
        exact,
        allow_custom_answer,
        handoff_target_kind,
        summary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_handoff_says_why_it_needs_a_person() {
        use ProjectedHandoffNeed::{Captcha, Mfa, Other, Payment, SignIn};
        let wire = "captcha auth_wall oauth two_factor payment custom retina_scan";
        let needs = [Captcha, SignIn, SignIn, Mfa, Payment, Other, Other];
        for (wire, need) in wire.split(' ').zip(needs) {
            let handoff = json!({"target": {"kind": "browser"}, "need": wire});
            assert_eq!(parse_handoff(Some(&handoff)).unwrap().need, Some(need));
        }
        let silent = json!({"target": {"kind": "browser"}});
        assert_eq!(parse_handoff(Some(&silent)).unwrap().need, None);
    }
}
