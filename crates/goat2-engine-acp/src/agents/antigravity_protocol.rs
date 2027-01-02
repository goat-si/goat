//! Antigravity's ACP protocol fixes.
//!
//! v1 `apps/server/src/provider/acp/AntigravityProtocol.ts` at 916b5ccc1b2: approval choices with
//! the shell/web security warning (:148-195), `interaction_` permission requests as questions
//! (:128-133, :197-288), `ask_question` form headers (:211-239), tool payload bounds and session
//! update normalization (:43-46, :290-398, :482-549), the client-read repair (:401-480), the
//! `update_steps` checklist as plan updates (:738-790) and native command fields (:48-64,
//! :620-688, adapted to per-update JSON). Permission disposition with GOAT MCP auto-approval from
//! `AntigravityAcpSupport.ts:213-248`. Text bounds count chars where v1 counts UTF-16 units.

use std::collections::HashSet;
use std::sync::Arc;

use goat2_contracts::{ApprovalDecision, ApprovalOption, UserInputOption, UserInputQuestion};
use serde_json::{Map, Value, json};

use crate::elicitation::parse_elicitation_form;
use crate::flavor::{ExtRequest, NativeElicitationForm};

mod sanitize;
use sanitize::{has_shell_command_input, is_structured_mcp_proxy, is_tool_update};
pub use sanitize::{normalize_session_update, sanitize_tool_payload};
mod read_repair;
pub use read_repair::{ReadRepair, UpdateStepsPlans, normalize_tool_command};
mod permissions;
use permissions::PROXIED_MCP_TITLE;
pub use permissions::permission_disposition;
pub(crate) use permissions::shell_approval_matches;
mod background;
pub use background::{
    background_command_task_id, background_task_completions, background_task_id,
    cleared_background_command_task_id, ended_background_command_tasks,
    finished_background_command_task_ids, is_background_task_wake_notification,
    is_native_schedule_tool,
};
const TOOL_TEXT_LIMIT: usize = 8_000;
/// New-file write/diff text kept untruncated before the content budget (32,000 chars) so
/// Antigravity `write_to_file` / new-file `diff` entries keep full live inline diffs up to 32k chars.
const NEW_FILE_DIFF_TEXT_LIMIT: usize = 32_000;
/// v1 #4040 `OVERSIZED_DIFF_TEXT_LIMIT`: the full file texts one notification may diff (#4041
/// made it one budget shared by the notification's entries).
const OVERSIZED_DIFF_INPUT_LIMIT: usize = 1024 * 1024;
const TOOL_TEXT_TRUNCATED: &str = "[Earlier output truncated]\n\n";
const COMMAND_LINE_TRUNCATED: &str = "\n\n[Command truncated]";
const QUESTION_LABEL_LIMIT: usize = 512;
const SECURITY_WARNING_META_KEY: &str = "agy.security.warning";
const WARNING_TEXT_LIMIT: usize = 512;
const AUTO_REVIEW_FIELD_LIMIT: usize = 256;

/// `_meta.antigravity.autoReview` payload attached to `tool_call`,
/// `tool_call_update`, and `session/request_permission` messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntigravityAutoReview {
    pub decision: String,
    pub mode: Option<String>,
    pub trigger: Option<String>,
    pub trigger_detail: Option<String>,
}

impl AntigravityAutoReview {
    pub fn to_meta_value(&self) -> Value {
        let mut map = Map::new();
        map.insert("decision".into(), Value::String(self.decision.clone()));
        if let Some(mode) = &self.mode {
            map.insert("mode".into(), Value::String(mode.clone()));
        }
        if let Some(trigger) = &self.trigger {
            if let Some(detail) = &self.trigger_detail {
                let mut trigger_map = Map::new();
                trigger_map.insert("type".into(), Value::String(trigger.clone()));
                trigger_map.insert("detail".into(), Value::String(detail.clone()));
                map.insert("trigger".into(), Value::Object(trigger_map));
            } else {
                map.insert("trigger".into(), Value::String(trigger.clone()));
            }
        }
        Value::Object(map)
    }
}

fn bounded_auto_review_text(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    Some(if char_len(text) > AUTO_REVIEW_FIELD_LIMIT {
        format!("{}...", head(text, AUTO_REVIEW_FIELD_LIMIT - 3))
    } else {
        text.to_owned()
    })
}

fn bounded_auto_review_field(value: &Value, key: &str) -> Option<String> {
    bounded_auto_review_text(str_at(value, key)?)
}

/// Extract `_meta.antigravity.autoReview` from a `session/update` envelope, a `tool_call` /
/// `tool_call_update` object, a `session/request_permission` request (top-level `_meta` or
/// `toolCall._meta`), or a raw `_meta` object.
pub fn parse_auto_review(value: &Value) -> Option<AntigravityAutoReview> {
    let raw = value
        .pointer("/_meta/antigravity/autoReview")
        .or_else(|| value.pointer("/update/_meta/antigravity/autoReview"))
        .or_else(|| value.pointer("/toolCall/_meta/antigravity/autoReview"))
        .or_else(|| value.pointer("/antigravity/autoReview"))?;
    let decision = bounded_auto_review_field(raw, "decision")?;
    let mode = bounded_auto_review_field(raw, "mode");
    let (trigger, trigger_detail) = match raw.get("trigger") {
        Some(Value::String(s)) => (bounded_auto_review_text(s), None),
        Some(Value::Object(_)) => (
            bounded_auto_review_field(raw.get("trigger")?, "type"),
            bounded_auto_review_field(raw.get("trigger")?, "detail"),
        ),
        _ => (None, None),
    };
    Some(AntigravityAutoReview {
        decision,
        mode,
        trigger,
        trigger_detail,
    })
}

fn inject_auto_review_meta(meta: Option<Value>, review: &AntigravityAutoReview) -> Value {
    let mut root = match meta {
        Some(Value::Object(map)) => map,
        _ => Map::new(),
    };
    let agy = root
        .entry("antigravity".to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    if !agy.is_object() {
        *agy = Value::Object(Map::new());
    }
    if let Some(agy_map) = agy.as_object_mut() {
        agy_map.insert("autoReview".into(), review.to_meta_value());
    }
    Value::Object(root)
}

fn str_at<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn char_len(text: &str) -> usize {
    text.chars().count()
}

fn head(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

fn tail(text: &str, limit: usize) -> String {
    let skip = char_len(text).saturating_sub(limit);
    text.chars().skip(skip).collect()
}

/// v1 `boundText` (:290-294): keeps the tail of long text.
pub fn bound_text(text: &str, limit: usize) -> String {
    if char_len(text) <= limit {
        text.to_owned()
    } else {
        format!("{TOOL_TEXT_TRUNCATED}{}", tail(text, limit))
    }
}

/// v1 `boundCommandText` (:296-305).
fn bound_command_text(text: &str, limit: usize) -> String {
    let length = char_len(text);
    if length <= limit
        || (length <= limit + char_len(TOOL_TEXT_TRUNCATED)
            && text.starts_with(TOOL_TEXT_TRUNCATED))
    {
        return text.to_owned();
    }
    format!("{TOOL_TEXT_TRUNCATED}{}", tail(text, limit))
}

/// v1 `boundCommandLine` (:307-317): a command line keeps its head.
pub fn bound_command_line(text: &str, limit: usize) -> String {
    let length = char_len(text);
    if length <= limit
        || (length <= limit + char_len(COMMAND_LINE_TRUNCATED)
            && text.ends_with(COMMAND_LINE_TRUNCATED))
    {
        return text.to_owned();
    }
    format!("{}{COMMAND_LINE_TRUNCATED}", head(text, limit))
}

fn bound_question_text(text: &str, limit: usize) -> String {
    if char_len(text) <= limit {
        text.to_owned()
    } else {
        format!("{}...", head(text, limit - 3))
    }
}

/// v1 `isAntigravityUserInputRequest` (:128-133): native questions share the permission method.
pub fn is_user_input_request(request: &Value) -> bool {
    request
        .pointer("/toolCall/toolCallId")
        .and_then(Value::as_str)
        .is_some_and(|id| id.starts_with("interaction_"))
}

fn options_of(request: &Value) -> Vec<Value> {
    request
        .get("options")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn option_id(option: &Value) -> &str {
    str_at(option, "optionId").unwrap_or_default()
}

/// v1 `antigravitySecurityWarning` (:158-168): Allow Always `_meta` warnings as option text.
fn security_warning(option: &Value) -> Option<String> {
    let warning = option.get("_meta")?.get(SECURITY_WARNING_META_KEY)?;
    let message = str_at(warning, "message")
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let title = str_at(warning, "title")
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let text = message.or(title)?;
    Some(if char_len(text) > WARNING_TEXT_LIMIT {
        format!("{}...", head(text, WARNING_TEXT_LIMIT - 3))
    } else {
        text.to_owned()
    })
}

/// v1 `antigravityApprovalOptions` (:170-195).
pub fn approval_options(request: &Value) -> Vec<ApprovalOption> {
    if is_user_input_request(request) {
        return Vec::new();
    }
    let options = options_of(request);
    let with_kind = |kind: &str| {
        options
            .iter()
            .find(|o| str_at(o, "kind") == Some(kind) && !option_id(o).trim().is_empty())
    };
    let mut out = Vec::new();
    if with_kind("allow_once").is_some() {
        out.push(ApprovalOption {
            decision: ApprovalDecision::Accept,
            label: "Allow once".into(),
            warning: None,
        });
    }
    if let Some(always) = with_kind("allow_always") {
        out.push(ApprovalOption {
            decision: ApprovalDecision::AcceptForSession,
            label: "Allow for this thread".into(),
            warning: security_warning(always),
        });
    }
    if with_kind("reject_once").is_some() {
        out.push(ApprovalOption {
            decision: ApprovalDecision::Decline,
            label: "Deny".into(),
            warning: None,
        });
    }
    out.push(ApprovalOption {
        decision: ApprovalDecision::Cancel,
        label: "Cancel".into(),
        warning: None,
    });
    out
}

fn question_label(option: &Value) -> String {
    let name = str_at(option, "name").unwrap_or_default().trim();
    let label = if name.is_empty() {
        option_id(option)
    } else {
        name
    };
    bound_question_text(label, QUESTION_LABEL_LIMIT)
}

/// v1 `extractAntigravityUserInputQuestion` (:241-267). An option without an id, or with the id of one
/// before it, cannot be answered and is left out; v1 refused the whole question.
pub fn user_input_question(request: &Value) -> Option<UserInputQuestion> {
    if !is_user_input_request(request) {
        return None;
    }
    let mut ids = HashSet::new();
    let mut options = options_of(request);
    options.retain(|option| {
        let id = option_id(option);
        !id.trim().is_empty() && ids.insert(id.to_owned())
    });
    if options.is_empty() {
        return None;
    }
    let tool_call = request.get("toolCall").cloned().unwrap_or(Value::Null);
    let question = str_at(&tool_call, "title")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Choose an option.");
    Some(UserInputQuestion {
        id: str_at(&tool_call, "toolCallId")
            .unwrap_or_default()
            .to_owned(),
        header: "Question".into(),
        question: bound_question_text(question, TOOL_TEXT_LIMIT),
        options: options
            .iter()
            .map(|option| UserInputOption {
                label: question_label(option),
                description: question_label(option),
                value: Some(option_id(option).to_owned()),
                preview: None,
            })
            .collect(),
        multi_select: Some(false),
        allow_custom_answer: Some(false),
        initial_answer: None,
        required: None,
    })
}

/// v1 `makeAntigravityUserInputResponse` (:269-288): the chosen option by id, or by a label only
/// one option has.
pub fn user_input_response(request: &Value, answers: &Map<String, Value>) -> Option<Value> {
    let question = user_input_question(request)?;
    let value = match answers.get(&question.id)? {
        Value::String(s) => s.clone(),
        Value::Array(list) if list.len() == 1 => list[0].as_str()?.to_owned(),
        _ => return None,
    };
    let options = options_of(request);
    let selected = |id: &str| json!({"outcome": {"outcome": "selected", "optionId": id}});
    if let Some(exact) = options.iter().find(|o| option_id(o) == value) {
        return Some(selected(option_id(exact)));
    }
    let matching: Vec<&Value> = options
        .iter()
        .filter(|o| question_label(o) == value)
        .collect();
    (matching.len() == 1).then(|| selected(option_id(matching[0])))
}

/// v1 `extractPermissionQuestion` for Antigravity (AntigravityAdapterV2.ts:304-311): ask the
/// question and answer with the chosen option, cancelled when dismissed or unmatched
/// (adapter.ts:5141-5146). A question without an answerable option is cancelled at once: as an approval
/// it would be allowed by the runtime mode, or wait for a choice nobody is offered.
pub fn permission_question(request: &Value) -> Option<ExtRequest> {
    if !is_user_input_request(request) {
        return None;
    }
    let Some(question) = user_input_question(request) else {
        return Some(ExtRequest::Respond(
            json!({"outcome": {"outcome": "cancelled"}}),
        ));
    };
    let request = request.clone();
    Some(ExtRequest::AskUser {
        native_id: question.id.clone(),
        summary: question.question.clone(),
        questions: vec![question],
        answer: Box::new(move |answers| {
            answers
                .and_then(|answers| user_input_response(&request, answers))
                .unwrap_or_else(|| json!({"outcome": {"outcome": "cancelled"}}))
        }),
    })
}

/// v1 `extractAntigravityElicitationForm` (:218-239): `ask_question` puts each question in its
/// field's title and only a count in the message.
fn elicitation_questions(
    request: &Value,
    questions: Vec<UserInputQuestion>,
) -> Vec<UserInputQuestion> {
    let properties = match (
        str_at(request, "mode").unwrap_or("form"),
        request
            .pointer("/requestedSchema/properties")
            .and_then(Value::as_object),
    ) {
        ("form", Some(properties)) => properties,
        _ => return questions,
    };
    questions
        .into_iter()
        .enumerate()
        .map(|(index, mut question)| {
            let Some(field) = properties.get(&question.id) else {
                return question;
            };
            let Some(title) = str_at(field, "title") else {
                return question;
            };
            let described = match field.get("description") {
                None => false,
                Some(Value::String(d)) => !d.trim().is_empty(),
                Some(_) => return question,
            };
            if described || title.trim().is_empty() {
                return question;
            }
            question.header = format!("Question {}", index + 1);
            question.question = title.trim().to_owned();
            question
        })
        .collect()
}

/// v1 `extractAntigravityElicitationForm` (:218-239) as the flavor's own form: the generic form
/// with the `ask_question` headers, answered `accept` with the typed content, or `cancel` when
/// a required answer is missing. None (not an `ask_question` form) uses the generic mapping.
pub fn elicitation_form(request: &Value) -> Option<NativeElicitationForm> {
    if str_at(request, "mode").unwrap_or("form") != "form"
        || request
            .pointer("/requestedSchema/properties")
            .and_then(Value::as_object)
            .is_none()
    {
        return None;
    }
    let schema = request.get("requestedSchema").unwrap_or(&Value::Null);
    let message = str_at(request, "message").unwrap_or_default();
    let mut form = parse_elicitation_form(schema, message, false)?;
    if form.is_zero_field() {
        return None;
    }
    let questions = elicitation_questions(request, std::mem::take(&mut form.questions));
    Some(NativeElicitationForm {
        questions,
        respond: Arc::new(move |answers| match form.content(answers) {
            Some(content) => json!({"action": "accept", "content": content}),
            None => json!({"action": "cancel"}),
        }),
    })
}

#[cfg(test)]
mod tests;
