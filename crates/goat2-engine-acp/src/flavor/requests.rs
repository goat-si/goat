//! What the driver hands an agent with a prompt, and how it answers the agent's own requests.

use std::path::PathBuf;
use std::sync::Arc;

use goat2_contracts::{ApprovalDecision, ApprovalOption, ChatAttachment, UserInputQuestion};
use serde_json::{Map, Value};

use super::FlavorEvent;

/// An attachment of the turn with its saved file, when the host could resolve it.
#[derive(Debug, Clone, Copy)]
pub struct PromptAttachment<'a> {
    pub attachment: &'a ChatAttachment,
    pub path: Option<&'a std::path::Path>,
}

/// What the driver knows about the session when a flavor rewrites a prompt (v1 `rewriteUserText`
/// receives the session launch and the turn's runtime policy).
#[derive(Debug, Clone, Default)]
pub struct PromptContext {
    pub cwd: String,
    /// The agent program the session launched.
    pub program: PathBuf,
    /// Variables the session set on top of the inherited environment.
    pub launch_env: Vec<(String, String)>,
}

/// A `session/prompt` error as the agent answered it (v1 `AcpRequestError`).
#[derive(Debug, Clone, PartialEq)]
pub struct PromptError {
    pub code: i32,
    pub message: String,
    pub data: Option<Value>,
}

/// v1 `watchPromptOutcome` check: sees a prompt the agent answered and reports a failure its
/// stop reason hid. May block on file reads; the driver runs it off the async runtime.
pub trait PromptOutcomeCheck: Send {
    fn check(self: Box<Self>, response: &Value) -> Option<String>;
}

/// The answer to an `fs/read_text_file` request a flavor serves.
pub struct ClientRead {
    /// The response, or a JSON-RPC error code and message.
    pub response: Result<Value, (i32, String)>,
    /// Session updates to project after answering (Antigravity reports a served read as done).
    pub events: Vec<FlavorEvent>,
}

/// Answers of a question form become the elicitation response (`{action, content}`).
pub type ElicitationRespond = Arc<dyn Fn(&Map<String, Value>) -> Value + Send + Sync>;

/// v1 `ElicitationQuestionForm` returned by a flavor's `extractElicitationForm`: an agent's own
/// question form (Droid, omp, OpenCode) with its own answer mapping.
#[derive(Clone)]
pub struct NativeElicitationForm {
    pub questions: Vec<UserInputQuestion>,
    pub respond: ElicitationRespond,
}

impl std::fmt::Debug for NativeElicitationForm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeElicitationForm")
            .field("questions", &self.questions)
            .finish_non_exhaustive()
    }
}

/// Builds the reply to an extension request from the person's answers (None: dismissed or
/// cancelled).
pub type ExtAnswer = Box<dyn FnOnce(Option<&Map<String, Value>>) -> Value + Send>;

/// What the driver does with an agent-to-client extension request (v1 runtime `handleExtRequest`).
pub enum ExtRequest {
    /// Answer "method not found".
    Unhandled,
    /// Answer now.
    Respond(Value),
    /// Apply `events` as if the agent had sent them as notifications, then answer with `response`
    /// (agents that send their notifications as requests, e.g. cursor-agent's `cursor/update_todos`
    /// over the ACP SDK's `extMethod`).
    RespondWithEvents {
        response: Value,
        events: Vec<FlavorEvent>,
    },
    /// Ask the person and keep the request open until they answer (xAI `ask_user_question`,
    /// v1 grok `adapter.ts:200-230`). `answer` builds the reply.
    AskUser {
        native_id: String,
        summary: String,
        questions: Vec<goat2_contracts::UserInputQuestion>,
        answer: ExtAnswer,
    },
    /// Show a proposed plan and keep its review request open for the person.
    ReviewPlan {
        markdown: Option<String>,
        fallback: String,
        native_id: String,
        summary: String,
        questions: Vec<goat2_contracts::UserInputQuestion>,
        answer: ExtAnswer,
    },
    /// Record a proposed plan for the turn, then answer with `response` (xAI `exit_plan_mode`,
    /// v1 grok `adapter.ts:171-197`). Without `markdown` the plan is the last one captured in this
    /// turn (v1 `lastProposedPlanMarkdown`), else `fallback`.
    CapturePlan {
        markdown: Option<String>,
        fallback: String,
        response: Value,
    },
}

/// v1 default approval options: what the request's option kinds allow, plus cancel.
pub fn default_approval_options(request: &Value) -> Vec<ApprovalOption> {
    let options = request
        .get("options")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let has = |kind: &str| {
        options
            .iter()
            .any(|o| o.get("kind").and_then(Value::as_str) == Some(kind))
    };
    let option = |decision, label: &str| ApprovalOption {
        decision,
        label: label.into(),
        warning: None,
    };
    let mut out = vec![option(ApprovalDecision::Cancel, "Cancel")];
    for (kind, decision, label) in [
        ("reject_once", ApprovalDecision::Decline, "Decline"),
        (
            "allow_always",
            ApprovalDecision::AcceptForSession,
            "Always allow",
        ),
        ("allow_once", ApprovalDecision::Accept, "Approve"),
    ] {
        if has(kind) {
            out.push(option(decision, label));
        }
    }
    out
}
