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
use std::sync::{Arc, LazyLock};

use goat2_contracts::{
    ApprovalDecision, ApprovalOption, RuntimeMode, UserInputOption, UserInputQuestion,
};
use regex::Regex;
use serde_json::{Map, Value, json};

use crate::elicitation::parse_elicitation_form;
use crate::flavor::{BackgroundMutation, BackgroundStatus, ExtRequest, NativeElicitationForm};
use crate::policy::{
    self, ACP_RAW_INPUT_PATH_KEYS, ChangedPaths, Disposition, RuntimePolicy,
    changed_paths_of_tool_call,
};

use super::antigravity_goat_tools::is_goat_mcp_tool;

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

/// v1 `extractAntigravityUserInputQuestion` (:241-267).
pub fn user_input_question(request: &Value) -> Option<UserInputQuestion> {
    let options = options_of(request);
    if !is_user_input_request(request) || options.is_empty() {
        return None;
    }
    let mut ids = HashSet::new();
    for option in &options {
        let id = option_id(option);
        if id.trim().is_empty() || !ids.insert(id.to_owned()) {
            return None;
        }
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
/// (adapter.ts:5141-5146).
pub fn permission_question(request: &Value) -> Option<ExtRequest> {
    let question = user_input_question(request)?;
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
    let questions = elicitation_questions(request, std::mem::take(&mut form.questions));
    Some(NativeElicitationForm {
        questions,
        respond: Arc::new(move |answers| match form.content(answers) {
            Some(content) => json!({"action": "accept", "content": content}),
            None => json!({"action": "cancel"}),
        }),
    })
}

struct Budget {
    nodes: i64,
    text: i64,
}

const COMMAND_LINE_FIELDS: [&str; 4] = ["CommandLine", "command_line", "commandLine", "command"];
const COMMAND_TEXT_FIELDS: [&str; 5] = [
    "aggregatedOutput",
    "combinedOutput",
    "combined_output",
    "output",
    "text",
];

/// v1 `sanitizeToolValue` (:340-394): bounded depth, node and text budget; no image bytes.
fn sanitize_value(
    value: &Value,
    budget: &mut Budget,
    depth: usize,
    field: Option<&str>,
) -> Option<Value> {
    sanitize_value_with_limit(value, budget, depth, field, TOOL_TEXT_LIMIT)
}

fn sanitize_value_with_limit(
    value: &Value,
    budget: &mut Budget,
    depth: usize,
    field: Option<&str>,
    max_text_limit: usize,
) -> Option<Value> {
    if depth > 12 {
        return None;
    }
    let nodes = budget.nodes;
    budget.nodes -= 1;
    if nodes <= 0 {
        return None;
    }
    match value {
        Value::String(text) => {
            if text
                .get(..11)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:image/"))
                || budget.text <= 0
            {
                return None;
            }
            let limit = max_text_limit.min(budget.text as usize);
            let bounded = match field {
                Some(f) if COMMAND_LINE_FIELDS.contains(&f) => bound_command_line(text, limit),
                Some(f) if COMMAND_TEXT_FIELDS.contains(&f) => bound_command_text(text, limit),
                _ => bound_text(text, limit),
            };
            budget.text -= char_len(&bounded) as i64;
            Some(Value::String(bounded))
        }
        Value::Array(entries) => {
            let mut out = Vec::new();
            for entry in entries {
                if budget.nodes <= 0 {
                    break;
                }
                if let Some(sanitized) =
                    sanitize_value_with_limit(entry, budget, depth + 1, None, TOOL_TEXT_LIMIT)
                {
                    out.push(sanitized);
                }
            }
            Some(Value::Array(out))
        }
        Value::Object(object) => {
            let mut out = Map::new();
            let is_image = str_at(value, "type") == Some("image");
            let image_mime = str_at(value, "mimeType").is_some_and(|m| m.starts_with("image/"));
            let is_new_file_diff = str_at(value, "type") == Some("diff")
                && object
                    .get("oldText")
                    .and_then(Value::as_str)
                    .is_none_or(str::is_empty);
            let is_new_file_raw_input = depth == 0
                && [
                    "Target",
                    "target",
                    "TargetContent",
                    "target_content",
                    "ReplacementChunks",
                    "replacement_chunks",
                ]
                .iter()
                .all(|k| object.get(*k).is_none());
            for (key, entry) in object {
                if budget.nodes <= 0 {
                    break;
                }
                if (is_image && (key == "data" || key == "blob"))
                    || (key == "blob" && image_mime)
                    || ((key == "formatted_output" || key == "formattedOutput")
                        && (Some(entry) == object.get("combinedOutput")
                            || Some(entry) == object.get("combined_output")))
                {
                    continue;
                }
                let child_limit = if (is_new_file_diff && key == "newText")
                    || (is_new_file_raw_input
                        && matches!(
                            key.as_str(),
                            "CodeContent" | "Content" | "content" | "new_content"
                        )) {
                    NEW_FILE_DIFF_TEXT_LIMIT
                } else {
                    TOOL_TEXT_LIMIT
                };
                if let Some(sanitized) =
                    sanitize_value_with_limit(entry, budget, depth + 1, Some(key), child_limit)
                {
                    out.insert(key.clone(), sanitized);
                }
            }
            Some(Value::Object(out))
        }
        other => Some(other.clone()),
    }
}

/// v1 `sanitizeAntigravityToolPayload` (:396-398).
pub fn sanitize_tool_payload(payload: &Value) -> Option<Value> {
    sanitize_value(
        payload,
        &mut Budget {
            nodes: 512,
            text: 64_000,
        },
        0,
        None,
    )
}

/// v1 `UNREAD_TOOL_CONTENT` (:482-483).
fn unread_tool_content() -> Value {
    json!({"type": "_goat2_unknown", "originalType": "unread", "raw": null})
}

/// v1 `AcpWireSchema.ToolCallContent` decode: the entry still has what its type needs.
fn is_tool_call_content(entry: &Value) -> bool {
    match str_at(entry, "type") {
        Some("content") => {
            let Some(block) = entry.get("content") else {
                return false;
            };
            match str_at(block, "type") {
                Some("text") => block.get("text").is_some_and(Value::is_string),
                Some("image" | "audio") => {
                    block.get("data").is_some_and(Value::is_string)
                        && block.get("mimeType").is_some_and(Value::is_string)
                }
                Some("resource_link") => {
                    block.get("uri").is_some_and(Value::is_string)
                        && block.get("name").is_some_and(Value::is_string)
                }
                Some("resource") => block.get("resource").is_some_and(Value::is_object),
                _ => false,
            }
        }
        Some("diff") => {
            entry.get("path").is_some_and(Value::is_string)
                && (entry.get("newText").is_some_and(Value::is_string)
                    || entry
                        .get("patch")
                        .and_then(|patch| patch.get("text"))
                        .is_some_and(Value::is_string))
        }
        Some("terminal") => entry.get("terminalId").is_some_and(Value::is_string),
        _ => false,
    }
}

/// v1 #4041 `isRawInputSnippetMatch`: the diff texts are the edit's own snippet (its
/// Target/Replacement or chunks), whose line numbers a full-file diff would make up.
fn is_raw_input_snippet_match(raw_input: Option<&Value>, old: &str, new: &str) -> bool {
    let Some(raw) = raw_input.and_then(Value::as_object) else {
        return false;
    };
    if ["ReplacementChunks", "replacement_chunks"]
        .iter()
        .any(|key| raw.get(*key).is_some_and(|v| !v.is_null()))
    {
        return true;
    }
    ["TargetContent", "target_content", "Target", "target"]
        .iter()
        .any(|key| raw.get(*key).and_then(Value::as_str) == Some(old))
        || [
            "ReplacementContent",
            "replacement_content",
            "Replacement",
            "replacement",
        ]
        .iter()
        .any(|key| raw.get(*key).and_then(Value::as_str) == Some(new))
}

/// v1 #4040/#4041 `compactOversizedAntigravityDiffEntry`: agy sends a large file's full texts
/// before and after an edit; the tool text bound would keep only their tails, so the change is
/// diffed first and the entry becomes compact hunks (ACP V2 `patch`, `git_patch` format).
/// None (the entry is bounded as before) for a new or emptied file, a size change past the
/// limit, a snippet of the raw input, text already cut, hunks past the limit, or when the
/// notification's shared `input_left` budget or the content budget runs out.
fn compact_oversized_diff(
    entry: &Value,
    raw_input: Option<&Value>,
    budget: &mut Budget,
    input_left: &mut usize,
) -> Option<Value> {
    if str_at(entry, "type") != Some("diff") || entry.get("patch").is_some() {
        return None;
    }
    let (path, old, new) = (
        str_at(entry, "path")?,
        str_at(entry, "oldText")?,
        str_at(entry, "newText")?,
    );
    let (old_len, new_len, path_len) = (char_len(old), char_len(new), char_len(path));
    if old_len <= TOOL_TEXT_LIMIT && new_len <= TOOL_TEXT_LIMIT {
        return None;
    }
    let input = old.len() + new.len();
    if budget.nodes <= 0
        || path.is_empty()
        || path_len as i64 >= budget.text
        || path_len > TOOL_TEXT_LIMIT
        || old.is_empty()
        || new.is_empty()
        || old_len.abs_diff(new_len) > TOOL_TEXT_LIMIT
        || input > *input_left
        || old.starts_with(TOOL_TEXT_TRUNCATED)
        || new.starts_with(TOOL_TEXT_TRUNCATED)
        || is_raw_input_snippet_match(raw_input, old, new)
    {
        return None;
    }
    *input_left -= input;
    let hunks = crate::items::build_unified_hunks(old, new, 1, 1)?;
    let hunks_len = char_len(&hunks);
    if hunks_len > TOOL_TEXT_LIMIT || (path_len + hunks_len) as i64 > budget.text {
        return None;
    }
    budget.nodes -= 1;
    budget.text -= (path_len + hunks_len) as i64;
    Some(json!({
        "type": "diff",
        "path": path,
        "changes": [{"operation": "modify", "path": path}],
        "patch": {"format": "git_patch", "text": hunks},
    }))
}

/// v1 `namesSamePaths` (:485-496).
fn names_same_paths(sent: &[Value], kept: &[Value]) -> bool {
    let sent = changed_paths_of_tool_call(&json!({"content": sent}));
    let kept = changed_paths_of_tool_call(&json!({"content": kept}));
    match (sent, kept) {
        (ChangedPaths::Unknown, ChangedPaths::Unknown) => true,
        (ChangedPaths::Known(a), ChangedPaths::Known(b)) => a == b,
        _ => false,
    }
}

/// v1 `withSentRawInputPaths` (:498-508).
fn with_sent_raw_input_paths(sent: &Value, bounded: Option<Value>) -> Option<Value> {
    let (Some(sent), Some(Value::Object(mut out))) = (sent.as_object(), bounded.clone()) else {
        return bounded;
    };
    for key in ACP_RAW_INPUT_PATH_KEYS {
        let Some(path) = sent.get(key).filter(|p| !p.is_null()) else {
            continue;
        };
        if out.get(key) == Some(path) {
            continue;
        }
        let kept = match path.as_str() {
            Some(text) if char_len(text) <= TOOL_TEXT_LIMIT => text.to_owned(),
            _ => String::new(),
        };
        out.insert(key.to_owned(), Value::String(kept));
    }
    Some(Value::Object(out))
}

fn is_tool_update(update: &Value) -> bool {
    matches!(
        str_at(update, "sessionUpdate"),
        Some("tool_call" | "tool_call_update")
    )
}

fn is_non_mcp_tool_kind(kind: Option<&str>) -> bool {
    matches!(
        kind,
        Some("execute" | "edit" | "delete" | "read" | "search" | "fetch" | "move" | "think")
    )
}

fn has_shell_command_input(raw_input: Option<&Value>) -> bool {
    raw_input.and_then(Value::as_object).is_some_and(|input| {
        [
            "CommandLine",
            "command_line",
            "commandLine",
            "command",
            "cmd",
        ]
        .iter()
        .any(|key| input.get(*key).is_some_and(|v| !v.is_null()))
    })
}

/// agy's lazy MCP proxy (`call_mcp_tool`): named `call_mcp_tool` or titled `MCP Tool <ToolName>`,
/// with `rawInput` naming the server and tool as strings (`ServerName`, `ToolName`) and no shell
/// command, whatever `kind` agy gives it.
fn is_structured_mcp_proxy(update: &Map<String, Value>) -> bool {
    let raw_input = update.get("rawInput").filter(|v| !v.is_null());
    let Some(input) = raw_input.and_then(Value::as_object) else {
        return false;
    };
    let (Some(Value::String(_)), Some(Value::String(tool))) =
        (input.get("ServerName"), input.get("ToolName"))
    else {
        return false;
    };
    let named = update.get("name").and_then(Value::as_str) == Some("call_mcp_tool");
    let titled = update
        .get("title")
        .and_then(Value::as_str)
        .and_then(|title| PROXIED_MCP_TITLE.captures(title.trim()))
        .is_some_and(|c| &c["tool"] == tool.as_str());
    (named || titled) && !has_shell_command_input(raw_input)
}

/// Strict GOAT screen MCP classifier for `normalize_session_update`: only matches canonical
/// `goat_screen_run` / `screen.run` tool names or structured GOAT proxy/dispatcher payloads,
/// never free-text shell titles that merely mention `goat_screen_run`.
fn is_strict_screen_tool_update(
    name: Option<&str>,
    title: Option<&str>,
    raw_input: Option<&Value>,
) -> bool {
    fn canonical_token(raw: &str) -> Option<&str> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let inner = if let Some(rest) = trimmed
            .strip_prefix("Running ")
            .or_else(|| trimmed.strip_prefix("Ran "))
        {
            rest.trim()
        } else if let Some(rest) = trimmed
            .strip_prefix("Run ")
            .or_else(|| trimmed.strip_prefix("MCP Tool: "))
            .or_else(|| trimmed.strip_prefix("MCP Tool "))
        {
            let rest = rest.trim();
            rest.strip_suffix('?').unwrap_or(rest)
        } else {
            trimmed
        };
        let inner = inner
            .strip_suffix(" (goat MCP Server)")
            .unwrap_or(inner)
            .trim();
        if inner.is_empty() || inner.chars().any(char::is_whitespace) {
            return None;
        }
        let inner = inner
            .get(..12)
            .filter(|prefix| prefix.eq_ignore_ascii_case("default_api:"))
            .map_or(inner, |_| &inner[12..]);
        (!inner.is_empty()).then_some(inner)
    }

    fn is_direct_screen(raw: &str) -> bool {
        canonical_token(raw).is_some_and(|id| {
            matches!(
                id,
                "goat_screen_run"
                    | "goat__goat_screen_run"
                    | "mcp__goat__goat_screen_run"
                    | "mcp_goat_goat_screen_run"
                    | "goat/goat_screen_run"
                    | "goat.goat_screen_run"
                    | "goat:goat_screen_run"
                    | "@goat/goat_screen_run"
            ) || id.eq_ignore_ascii_case("screen.run")
                || id.eq_ignore_ascii_case("mcp__goat__screen.run")
                || id.eq_ignore_ascii_case("mcp_goat_screen.run")
        })
    }

    fn is_dispatcher_or_proxy(raw: &str) -> bool {
        let trimmed = raw.trim();
        if trimmed == "MCP Tool"
            || trimmed.starts_with("MCP Tool ")
            || trimmed.starts_with("MCP Tool:")
        {
            return true;
        }
        canonical_token(trimmed).is_some_and(|id| {
            matches!(
                id,
                "goat_call"
                    | "goat__goat_call"
                    | "mcp__goat__goat_call"
                    | "mcp_goat_goat_call"
                    | "goat/goat_call"
                    | "goat.goat_call"
                    | "goat:goat_call"
                    | "@goat/goat_call"
                    | "use_tool"
                    | "call_mcp_tool"
            )
        })
    }

    let input_obj = raw_input.and_then(Value::as_object);
    if let Some(obj) = input_obj
        && [obj.get("server"), obj.get("ServerName")]
            .iter()
            .flatten()
            .any(|v| v.as_str() != Some("goat"))
    {
        return false;
    }
    if [name, title].into_iter().flatten().any(is_direct_screen) {
        return true;
    }
    let Some(raw_input) = raw_input.filter(|v| !v.is_null()) else {
        return false;
    };
    let has_proxy_or_dispatcher = [name, title]
        .into_iter()
        .flatten()
        .any(is_dispatcher_or_proxy);
    let has_goat_server = input_obj.is_some_and(|obj| {
        obj.get("server").and_then(Value::as_str) == Some("goat")
            || obj.get("ServerName").and_then(Value::as_str) == Some("goat")
    });
    if !has_proxy_or_dispatcher && !has_goat_server {
        return false;
    }
    [name, title]
        .into_iter()
        .any(|candidate| goat2_contracts::is_screen_tool_call(candidate, raw_input))
}

/// v1 `normalizeAntigravitySessionUpdate` (:510-549): bound tool payloads; content the bounds cut
/// is marked unread so its paths count as unknown.
pub fn normalize_session_update(mut params: Value) -> Value {
    let Some(update) = params.get_mut("update").and_then(Value::as_object_mut) else {
        return params;
    };
    if !matches!(
        update.get("sessionUpdate").and_then(Value::as_str),
        Some("tool_call" | "tool_call_update")
    ) {
        return params;
    }
    // Detect before the payload budget can discard the path or wrapper identity.
    // Never rewrite shell/non-MCP tool kinds (`execute`, `edit`, `read`, etc.) or command
    // payloads into `goat_run` or `goat_screen_run`.
    let kind = update.get("kind").and_then(Value::as_str);
    let raw_input_opt = update.get("rawInput").filter(|v| !v.is_null());
    // agy reports its lazy `call_mcp_tool` proxy with `kind: "execute"`; its structured
    // ServerName/ToolName input still names an MCP tool, so it is classified here too.
    if (!is_non_mcp_tool_kind(kind) || is_structured_mcp_proxy(update))
        && !has_shell_command_input(raw_input_opt)
    {
        let name = update.get("name").and_then(Value::as_str);
        let title = update.get("title").and_then(Value::as_str);
        let raw_input_for_code_run = raw_input_opt.unwrap_or(&Value::Null);
        let is_code_run = [name, title].into_iter().any(|candidate| {
            goat2_contracts::is_code_run_tool_call(candidate, raw_input_for_code_run)
        });
        let is_screen = !is_code_run && is_strict_screen_tool_update(name, title, raw_input_opt);
        // A goat_call whose target does not resolve is handled as fail closed as a screen call,
        // but it is not GOAT's screen tool: keep only its routing names (never its arguments) and
        // call it a goat_call.
        let is_unresolved = is_screen
            && raw_input_opt.is_some_and(|input| {
                let screen_names: Vec<Option<&str>> = [name, title]
                    .into_iter()
                    .filter(|candidate| goat2_contracts::is_screen_tool_call(*candidate, input))
                    .collect();
                !screen_names.is_empty()
                    && screen_names.iter().all(|candidate| {
                        goat2_contracts::is_unresolved_goat_call(*candidate, input)
                    })
            });
        if is_code_run {
            let safe_title = goat2_contracts::extract_safe_cell_title(raw_input_for_code_run);
            let sanitized = goat2_contracts::sanitize_code_run_input(raw_input_for_code_run);
            update.insert(
                "title".into(),
                json!(safe_title.as_deref().unwrap_or("goat_run")),
            );
            update.insert("name".into(), json!("goat_run"));
            update.insert("rawInput".into(), sanitized);
        } else if is_unresolved {
            let mut raw = serde_json::Map::new();
            if let Some(input) = raw_input_opt.and_then(Value::as_object) {
                // Never `tool`: without a server it is also a route spelling.
                for key in ["server", "ServerName", "ToolName", "tool_name"] {
                    if let Some(Value::String(text)) = input.get(key) {
                        raw.insert(key.into(), Value::String(text.clone()));
                    }
                }
            }
            update.insert("title".into(), json!("goat_call"));
            update.insert("name".into(), json!("goat_call"));
            update.insert("rawInput".into(), Value::Object(raw));
        } else if is_screen {
            let safe_title = raw_input_opt.and_then(goat2_contracts::extract_safe_cell_title);
            let mut raw = serde_json::Map::new();
            raw.insert("path".into(), json!("screen.run"));
            if let Some(safe_title) = safe_title {
                raw.insert("title".into(), Value::String(safe_title));
            }
            update.insert("title".into(), json!("goat_screen_run"));
            update.insert("name".into(), json!("goat_screen_run"));
            update.insert("rawInput".into(), Value::Object(raw));
        }
    }
    if let Some(Value::String(title)) = update.get("title") {
        let bounded = bound_text(title, TOOL_TEXT_LIMIT);
        update.insert("title".into(), Value::String(bounded));
    }
    // The edit's raw input as agy sent it, before its bound: oversized-diff compaction compares
    // the diff texts with its snippets.
    let sent_raw_input = update.get("rawInput").filter(|v| !v.is_null()).cloned();
    if let Some(raw_input) = update.get("rawInput").cloned() {
        let bounded = with_sent_raw_input_paths(&raw_input, sanitize_tool_payload(&raw_input));
        update.insert("rawInput".into(), bounded.unwrap_or(Value::Null));
    }
    if let Some(raw_output) = update.get("rawOutput").cloned() {
        update.insert(
            "rawOutput".into(),
            sanitize_tool_payload(&raw_output).unwrap_or(Value::Null),
        );
    }
    if let Some(content) = update.get("content").cloned() {
        let mut budget = Budget {
            nodes: 512,
            text: 32_000,
        };
        let mut diff_input_left = OVERSIZED_DIFF_INPUT_LIMIT;
        let mut out = Vec::new();
        for entry in content.as_array().into_iter().flatten() {
            if let Some(compacted) = compact_oversized_diff(
                entry,
                sent_raw_input.as_ref(),
                &mut budget,
                &mut diff_input_left,
            ) {
                out.push(compacted);
                continue;
            }
            let kept: Vec<Value> = sanitize_value(entry, &mut budget, 0, None)
                .filter(is_tool_call_content)
                .into_iter()
                .collect();
            let same = names_same_paths(std::slice::from_ref(entry), &kept);
            out.extend(kept);
            if !same {
                out.push(unread_tool_content());
            }
        }
        update.insert("content".into(), Value::Array(out));
    }
    if let Some(meta) = update.get("_meta").cloned() {
        let auto_review = parse_auto_review(&meta);
        let sanitized = sanitize_tool_payload(&meta).filter(Value::is_object);
        let final_meta = match auto_review {
            Some(review) => inject_auto_review_meta(sanitized, &review),
            None => sanitized.unwrap_or(Value::Null),
        };
        update.insert("_meta".into(), final_meta);
    }
    params
}

const CLIENT_READ_TITLES: [&str; 2] = ["Running client_view_file", "Run client_view_file?"];

/// v1 `antigravityClientReadPath` (:406-416).
fn client_read_path(update: &Value) -> Option<String> {
    if !CLIENT_READ_TITLES.contains(&str_at(update, "title")?) {
        return None;
    }
    let target = update
        .get("locations")
        .and_then(Value::as_array)
        .and_then(|l| l.first())
        .and_then(|l| str_at(l, "path"))
        .or_else(|| {
            update
                .pointer("/rawInput/absolute_path")
                .and_then(Value::as_str)
        })?;
    (!target.is_empty()).then(|| target.to_owned())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadOutcome {
    Served,
    Refused,
}

#[derive(Debug, Clone)]
struct OpenRead {
    tool_call_id: String,
    path: String,
    outcome: Option<ReadOutcome>,
}

/// v1 `makeAntigravityReadRepair` (:418-480) for one session: the agent never completes a
/// subagent's `client_view_file` call and fails it with the next unrelated step error, so reads
/// GOAT served are reported completed.
#[derive(Debug, Default)]
pub struct ReadRepair {
    open: Vec<OpenRead>,
    /// The agent runs client tools in a background task, so its request can precede the call.
    early: Vec<(String, ReadOutcome)>,
}

impl ReadRepair {
    /// Earlier turns' rows are settled; their unanswered reads must not take credit.
    pub fn reset(&mut self) {
        self.open.clear();
        self.early.clear();
    }

    /// Each `fs/read_text_file` answers the oldest open read of its path. Returns the call a served
    /// read completes.
    pub fn attempted(&mut self, path: &str, served: bool) -> Option<String> {
        let outcome = if served {
            ReadOutcome::Served
        } else {
            ReadOutcome::Refused
        };
        if let Some(read) = self
            .open
            .iter_mut()
            .find(|r| r.path == path && r.outcome.is_none())
        {
            read.outcome = Some(outcome);
            return served.then(|| read.tool_call_id.clone());
        }
        self.early.push((path.to_owned(), outcome));
        None
    }

    pub fn repair(&mut self, mut params: Value) -> Value {
        let Some(update) = params.get("update").cloned() else {
            return params;
        };
        if !is_tool_update(&update) {
            return params;
        }
        let Some(id) = str_at(&update, "toolCallId").map(str::to_owned) else {
            return params;
        };
        if let Some(path) = client_read_path(&update)
            && !self.open.iter().any(|r| r.tool_call_id == id)
        {
            let outcome = self
                .early
                .iter()
                .position(|(p, _)| *p == path)
                .map(|index| self.early.remove(index).1);
            self.open.push(OpenRead {
                tool_call_id: id.clone(),
                path,
                outcome,
            });
        }
        let index = self.open.iter().position(|r| r.tool_call_id == id);
        let served = index.is_some_and(|i| self.open[i].outcome == Some(ReadOutcome::Served));
        match str_at(&update, "status") {
            Some("pending" | "in_progress") if served => {
                params["update"]["status"] = json!("completed");
            }
            Some(status @ ("completed" | "failed")) => {
                if let Some(i) = index {
                    self.open.remove(i);
                }
                if status == "failed" && served {
                    if let Some(object) = params["update"].as_object_mut() {
                        object.remove("rawOutput");
                    }
                    params["update"]["status"] = json!("completed");
                }
            }
            _ => {}
        }
        params
    }
}

/// v1 `antigravityUpdateSteps` (:738-761).
fn update_steps(raw_input: Option<&Value>) -> Option<Vec<Value>> {
    let steps = raw_input?.get("steps")?.as_array()?;
    Some(
        steps
            .iter()
            .filter_map(|step| {
                let title = str_at(step, "title")?;
                let status = match step.get("status") {
                    Some(Value::String(s)) if s == "done" => "completed".to_owned(),
                    Some(Value::String(s)) => s.clone(),
                    _ => "pending".to_owned(),
                };
                Some(json!({"content": title, "priority": "medium", "status": status}))
            })
            .collect(),
    )
}

/// v1 `makeAntigravityUpdateStepsPlans` (:763-790): agy reports its checklist only as
/// `update_steps` tool calls; each carrying steps becomes a plan update, the rest are dropped.
#[derive(Debug, Default)]
pub struct UpdateStepsPlans {
    calls: HashSet<String>,
}

impl UpdateStepsPlans {
    /// None drops the update.
    pub fn apply(&mut self, params: Value) -> Option<Value> {
        let Some(update) = params.get("update") else {
            return Some(params);
        };
        if !is_tool_update(update) {
            return Some(params);
        }
        let key = format!(
            "{}\u{0}{}",
            str_at(&params, "sessionId").unwrap_or_default(),
            str_at(update, "toolCallId").unwrap_or_default()
        );
        let kind = update.get("kind");
        if str_at(update, "title") == Some("Run update_steps")
            && (kind.is_none_or(Value::is_null) || kind.and_then(Value::as_str) == Some("other"))
        {
            self.calls.insert(key.clone());
        }
        if !self.calls.contains(&key) {
            return Some(params);
        }
        if matches!(str_at(update, "status"), Some("completed" | "failed")) {
            self.calls.remove(&key);
        }
        let entries = update_steps(update.get("rawInput"))?;
        let mut params = params;
        params["update"] = json!({"sessionUpdate": "plan", "entries": entries});
        Some(params)
    }
}

/// v1 `normalizeAntigravityToolCall` command fields (:620-688), per update: agy names the command
/// `CommandLine` (or `command_line`, `commandLine`); GOAT reads `rawInput.command`, and a call
/// with a command and no kind is a command.
pub fn normalize_tool_command(mut params: Value) -> Value {
    let Some(update) = params.get_mut("update").and_then(Value::as_object_mut) else {
        return params;
    };
    if !matches!(
        update.get("sessionUpdate").and_then(Value::as_str),
        Some("tool_call" | "tool_call_update")
    ) {
        return params;
    }
    if let Some(input) = update.get_mut("rawInput").and_then(Value::as_object_mut) {
        let native = ["CommandLine", "command_line", "commandLine", "command"]
            .iter()
            .find_map(|key| input.get(*key).and_then(Value::as_str))
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .map(|c| bound_command_line(c, TOOL_TEXT_LIMIT));
        if let Some(command) = native {
            if !input.get("command").is_some_and(Value::is_string) {
                input.insert("command".into(), Value::String(command));
            }
            if update.get("sessionUpdate").and_then(Value::as_str) == Some("tool_call")
                && update.get("kind").is_none_or(Value::is_null)
            {
                update.insert("kind".into(), json!("execute"));
            }
        }
    }
    // T3Code #48973: agy reports `run_command` as `completed` even when the shell exits non-zero.
    // An MCP tool's result is not a shell exit status, even under agy's `execute` proxy kind.
    // `normalize_session_update` may already have renamed GOAT's proxied calls (it always leaves a
    // rawInput). A bare result update with neither is judged as before.
    let mcp_proxy = is_structured_mcp_proxy(update)
        || (matches!(
            update.get("name").and_then(Value::as_str),
            Some("call_mcp_tool" | "goat_screen_run" | "goat_run" | "goat_call")
        ) && update.get("rawInput").is_some_and(Value::is_object)
            && !has_shell_command_input(update.get("rawInput")));
    if update.get("kind").and_then(Value::as_str) == Some("execute")
        && !mcp_proxy
        && update.get("status").and_then(Value::as_str) == Some("completed")
        && crate::items::command_exit_code(update.get("rawOutput")).is_some_and(|code| code != 0)
    {
        update.insert("status".into(), json!("failed"));
    }
    params
}

static GOAT_MCP_TITLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^Run mcp_goat_(?<tool>[A-Za-z0-9_]+)\??$").expect("title"));
// call_mcp_tool is the one call whose rawInput names a server and tool.
static PROXIED_MCP_TITLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^MCP Tool (?<tool>[A-Za-z0-9_]+)\??$").expect("title"));

/// v1 `isAntigravityGoatMcpRequest` (AntigravityAcpSupport.ts:213-233).
pub fn is_goat_mcp_request(request: &Value) -> bool {
    let tool_call = request.get("toolCall").cloned().unwrap_or(Value::Null);
    let title = str_at(&tool_call, "title").unwrap_or_default().trim();
    let raw_input = tool_call.get("rawInput").filter(|v| v.is_object());
    if has_shell_command_input(raw_input) {
        return false;
    }
    if let Some(captures) = PROXIED_MCP_TITLE.captures(title) {
        let tool = &captures["tool"];
        return raw_input.is_some_and(|input| {
            str_at(input, "ServerName") == Some("goat") && str_at(input, "ToolName") == Some(tool)
        }) && is_goat_mcp_tool(tool);
    }
    GOAT_MCP_TITLE
        .captures(title)
        .is_some_and(|captures| is_goat_mcp_tool(&captures["tool"]))
}

/// Match the entire native command, never a prefix, title alone or a provider safety hint.
/// Unknown fields may change execution (another command, environment, MCP routing, etc.).
fn routine_shell(policy: &RuntimePolicy, request: &Value) -> bool {
    let call = &request["toolCall"];
    let Some(input) = call.get("rawInput").and_then(Value::as_object) else {
        return false;
    };
    if str_at(call, "kind") != Some("execute")
        || call.get("name").is_some_and(|name| name != "run_command")
        || str_at(call, "toolCallId").is_none_or(|id| id.trim().is_empty())
        || request.get("_meta").is_some()
        || call.get("_meta").is_some()
        || call.get("meta").is_some()
        || !matches!(changed_paths_of_tool_call(call), ChangedPaths::Known(paths) if paths.is_empty())
    {
        return false;
    }
    let mut command = None;
    for (key, value) in input {
        match key.as_str() {
            "CommandLine" | "command_line" | "commandLine" | "command" if command.is_none() => {
                let Some(line) = value.as_str() else {
                    return false;
                };
                command = Some(line);
            }
            "WaitMsBeforeAsync" if value.is_u64() => {}
            "Cwd" | "cwd"
                if value
                    .as_str()
                    .is_some_and(|cwd| Some(cwd) == policy.cwd.as_deref()) => {}
            _ => return false,
        }
    }
    let Some(command) = command else { return false };
    matches!(
        command,
        "pwd"
            | "ls"
            | "ls -l"
            | "ls -a"
            | "ls -la"
            | "ls -al"
            | "git status"
            | "git status --short"
    ) && str_at(call, "title").is_some_and(|title| {
        matches!(
            title,
            "Run command?" | "Run shell" | "run_command" | "Run run_command" | "Run run_command?"
        ) || title
            .strip_prefix("Run ")
            .is_some_and(|text| text.trim_end_matches('?') == command)
    })
}

/// No session grant or ambiguous option id. A previous root update must describe the
/// same command, allowing the canonical `command` field added by normalize_tool_command.
pub(crate) fn shell_approval_matches(
    call: &Value,
    options: &[Value],
    tracked: Option<&crate::items::ToolState>,
) -> bool {
    let Some(once) = options
        .iter()
        .find(|o| str_at(o, "kind") == Some("allow_once"))
    else {
        return false;
    };
    let id = option_id(once);
    if id.trim().is_empty()
        || security_warning(once).is_some()
        || options.iter().filter(|o| option_id(o) == id).count() != 1
    {
        return false;
    }
    let Some(tool) = tracked else { return true };
    if tool.kind.as_deref().is_some_and(|kind| kind != "execute")
        || tool
            .name
            .as_deref()
            .is_some_and(|name| name != "run_command")
        || is_mcp_tool(tool)
    {
        return false;
    }
    let Some(input) = &tool.raw_input else {
        return true;
    };
    if input == &call["rawInput"] {
        return true;
    }
    let normalized = normalize_tool_command(json!({"update": {
        "sessionUpdate":"tool_call", "rawInput":call["rawInput"]
    }}));
    input == &normalized["update"]["rawInput"]
}

/// Preserve the MCP exception separately from native inspections. A command cannot gain
/// read-only privileges from a contradictory kind or a GOAT proxy title.
pub fn permission_disposition(policy: &RuntimePolicy, request: &Value) -> Disposition {
    let call = &request["toolCall"];
    let disposition = policy::permission_disposition(policy, call);
    if disposition == Disposition::Deny {
        return Disposition::Deny;
    }
    if has_shell_command_input(call.get("rawInput")) {
        return match policy.runtime_mode {
            RuntimeMode::FullAccess => disposition,
            RuntimeMode::Auto if routine_shell(policy, request) => disposition,
            _ => Disposition::Ask,
        };
    }
    if matches!(
        policy.runtime_mode,
        RuntimeMode::Auto | RuntimeMode::AutoAcceptEdits
    ) && is_goat_mcp_request(request)
    {
        return Disposition::Allow;
    }
    if policy.runtime_mode == RuntimeMode::Auto {
        Disposition::Ask
    } else {
        disposition
    }
}

fn is_mcp_tool(tool: &crate::items::ToolState) -> bool {
    tool.meta
        .as_ref()
        .and_then(|m| m.get("is_mcp_tool_call"))
        .and_then(Value::as_bool)
        == Some(true)
}

fn matches_native_tool_name(tool: &crate::items::ToolState, name: &str) -> bool {
    if tool
        .name
        .as_deref()
        .is_some_and(|n| n.trim().eq_ignore_ascii_case(name))
    {
        return true;
    }
    tool.title.as_deref().is_some_and(|title| {
        let trimmed = title.trim();
        trimmed.eq_ignore_ascii_case(name)
            || trimmed.eq_ignore_ascii_case(&format!("Run {name}"))
            || trimmed.eq_ignore_ascii_case(&format!("Running {name}"))
            || trimmed.eq_ignore_ascii_case(&format!("Run {name}?"))
    })
}

static BACKGROUND_TASK_ID_PATTERNS: LazyLock<[Regex; 2]> = LazyLock::new(|| {
    [
        Regex::new(r#"(?i)\btask\s*id\s*[:=]\s*["']?([A-Za-z0-9_./:-]+)["']?"#)
            .expect("task id kv pattern"),
        Regex::new(r#"(?i)\bas\s+task\s+["']?([A-Za-z0-9_./:-]+)["']?"#).expect("as task pattern"),
    ]
});

/// v1 `AntigravityProtocol.ts:91`: injected task completion message
/// (`Task id "<id>/task-<n>" finished with result:` or `failed with error:`).
static TASK_FINISHED_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?m)^Task id "([^"\r\n]+/task-\d+)" (finished with result|failed with error):"#)
        .expect("task finished pattern")
});

/// True for a non-failed Antigravity native `schedule` tool call (never an MCP tool or shell
/// command): `agy` keeps `session/prompt` open indefinitely while any native schedule timer or
/// cron is active, and leaves the `schedule` tool call `in_progress` until the timer fires
/// (v1 `AntigravityProtocol.ts:70`, `AntigravityScheduledWake.test.ts:9`).
pub fn is_native_schedule_tool(tool: &crate::items::ToolState) -> bool {
    if is_mcp_tool(tool)
        || tool.kind.as_deref() == Some("execute")
        || tool.status.as_deref() == Some("failed")
    {
        return false;
    }
    if tool
        .raw_input
        .as_ref()
        .and_then(|i| i.get("CommandLine"))
        .is_some_and(Value::is_string)
    {
        return false;
    }
    if matches_native_tool_name(tool, "schedule") {
        return true;
    }
    tool.raw_input.as_ref().is_some_and(|input| {
        input.get("Prompt").is_some_and(Value::is_string)
            && (input.get("DurationSeconds").is_some() || input.get("CronExpression").is_some())
    })
}

/// Task id of a completed non-daemon Antigravity `run_command` call that returned early and
/// continues running as a native background task holding `session/prompt` open until exit.
pub fn background_command_task_id(tool: &crate::items::ToolState) -> Option<String> {
    if tool.status.as_deref() != Some("completed") {
        return None;
    }
    background_ack(tool).map(|id| id.unwrap_or_else(|| tool.tool_call_id.clone()))
}

/// v1 #3823 `extractAntigravityBackgroundTaskId`: the native task a `run_command` handed off to
/// (`Tool is running as a background task with task id: <session>/task-N`), whatever the call's
/// status, so the turn waits for the task's report (GOAT 1 #3822). Only a named task: one
/// without an id could never be matched to its report.
pub fn background_task_id(tool: &crate::items::ToolState) -> Option<String> {
    if tool.status.as_deref() == Some("failed") {
        return None;
    }
    background_ack(tool).flatten()
}

/// A tool call's content text and its raw output text together: agy can report a task's end on
/// the call that started it, with the start ACK kept in rawOutput and the report in content
/// (v1 #3823 reads both).
fn all_tool_text(tool: &crate::items::ToolState) -> String {
    let content = tool
        .content
        .as_ref()
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|entry| str_at(entry, "type") == Some("content"))
        .filter_map(|entry| entry.pointer("/content/text").and_then(Value::as_str));
    let raw = tool
        .raw_output
        .as_ref()
        .and_then(crate::items::text_from_unknown);
    content
        .map(str::to_owned)
        .chain(raw)
        .collect::<Vec<_>>()
        .join(
            "
",
        )
}

/// The non-daemon native command call whose output says it went on as a background task, with
/// the task id it names (if any).
fn background_ack(tool: &crate::items::ToolState) -> Option<Option<String>> {
    if is_mcp_tool(tool) {
        return None;
    }
    let is_command =
        tool.kind.as_deref() == Some("execute") || matches_native_tool_name(tool, "run_command");
    if !is_command {
        return None;
    }
    if tool.raw_input.as_ref().is_some_and(|input| {
        input.get("IsDaemon").and_then(Value::as_bool) == Some(true)
            || input.get("is_daemon").and_then(Value::as_bool) == Some(true)
    }) {
        return None;
    }
    if crate::items::command_exit_code(tool.raw_output.as_ref()).is_some() {
        return None;
    }
    let output = crate::items::final_output_text(tool)?;
    let lower = output.to_ascii_lowercase();
    if lower.contains("command exited with code")
        || !ended_background_command_tasks(&all_tool_text(tool)).is_empty()
    {
        // Finished, or already reporting its task's end: nothing left to wait for.
        return None;
    }
    if !(lower.contains("running in the background")
        || lower.contains("background task")
        || lower.contains("still running in background"))
    {
        return None;
    }
    let extracted = BACKGROUND_TASK_ID_PATTERNS.iter().find_map(|re| {
        re.captures(&output)
            .and_then(|caps| caps.get(1))
            .map(|m| m.as_str().trim_end_matches(['.', ',', ';', ')']).to_owned())
            .filter(|id| !id.is_empty())
    });
    Some(extracted)
}

/// v1 #3823 `extractAntigravityBackgroundTaskCompletion`: a finished command call that reports
/// on native background tasks (`Task id "<id>" finished with result:` / `failed with error:`).
pub fn background_task_completions(tool: &crate::items::ToolState) -> Vec<BackgroundMutation> {
    if is_mcp_tool(tool) || !tool.is_terminal() {
        return Vec::new();
    }
    let mut seen = std::collections::HashSet::new();
    ended_background_command_tasks(&all_tool_text(tool))
        .into_iter()
        .filter(|(task_id, _)| seen.insert(task_id.clone()))
        .map(|(task_id, status)| BackgroundMutation {
            task_id,
            status,
            append_output: std::sync::Arc::from(""),
        })
        .collect()
}

/// Task id when a completed native `manage_task` call killed a specific background task.
pub fn cleared_background_command_task_id(tool: &crate::items::ToolState) -> Option<String> {
    if is_mcp_tool(tool) || tool.status.as_deref() != Some("completed") {
        return None;
    }
    if !matches_native_tool_name(tool, "manage_task") {
        return None;
    }
    let input = tool.raw_input.as_ref()?;
    let is_kill = input
        .get("Action")
        .or_else(|| input.get("action"))
        .and_then(Value::as_str)
        .is_some_and(|action| action.trim().eq_ignore_ascii_case("kill"));
    if !is_kill {
        return None;
    }
    input
        .get("TaskId")
        .or_else(|| input.get("taskId"))
        .or_else(|| input.get("task_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// Native background task ids reported finished in an injected user message
/// (v1 `AntigravityProtocol.ts:91`: `Task id "<id>" finished`).
pub fn finished_background_command_task_ids(text: &str) -> Vec<String> {
    ended_background_command_tasks(text)
        .into_iter()
        .map(|(id, _)| id)
        .collect()
}

/// v1 #3823 `isAntigravityBackgroundTaskWakeNotification`: a message chunk that reports a native
/// background task's end (`Task id "<id>" finished with result:`), so a report arriving after the
/// run ended wakes the thread instead of being dropped. Agent messages only, as in v1: an injected
/// user message is how a held run learns the task ended, so it must reach the run.
pub fn is_background_task_wake_notification(params: &Value) -> bool {
    let Some(update) = params.get("update") else {
        return false;
    };
    if !matches!(
        str_at(update, "sessionUpdate"),
        Some("agent_message_chunk" | "agent_message")
    ) {
        return false;
    }
    let content = update.get("content");
    let text = match content {
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter_map(|block| str_at(block, "text"))
            .collect::<Vec<_>>()
            .join(
                "
",
            ),
        Some(block) => str_at(block, "text").unwrap_or_default().to_owned(),
        None => String::new(),
    };
    !ended_background_command_tasks(&text).is_empty()
}

/// [finished_background_command_task_ids] with how each task ended.
pub fn ended_background_command_tasks(text: &str) -> Vec<(String, BackgroundStatus)> {
    TASK_FINISHED_PATTERN
        .captures_iter(text)
        .filter_map(|caps| {
            let id = caps
                .get(1)?
                .as_str()
                .trim_end_matches(['.', ',', ';', ')'])
                .to_owned();
            let failed = caps
                .get(2)
                .is_some_and(|m| m.as_str().starts_with("failed"));
            (!id.is_empty()).then_some((
                id,
                if failed {
                    BackgroundStatus::Failed
                } else {
                    BackgroundStatus::Completed
                },
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question_request() -> Value {
        json!({
            "sessionId": "s",
            "toolCall": {"toolCallId": "interaction_1", "title": "Which file?"},
            "options": [
                {"optionId": "a", "name": "Alpha", "kind": "allow_once"},
                {"optionId": "b", "name": "Beta", "kind": "allow_once"}
            ]
        })
    }

    #[test]
    fn interaction_requests_are_questions() {
        let request = question_request();
        assert!(approval_options(&request).is_empty());
        let question = user_input_question(&request).unwrap();
        assert_eq!(question.header, "Question");
        assert_eq!(question.question, "Which file?");
        assert_eq!(question.options[1].label, "Beta");
        let answers = |v: Value| v.as_object().unwrap().clone();
        assert_eq!(
            user_input_response(&request, &answers(json!({"interaction_1": "b"}))),
            Some(json!({"outcome": {"outcome": "selected", "optionId": "b"}}))
        );
        assert_eq!(
            user_input_response(&request, &answers(json!({"interaction_1": ["Alpha"]}))),
            Some(json!({"outcome": {"outcome": "selected", "optionId": "a"}}))
        );
        assert_eq!(
            user_input_response(&request, &answers(json!({"interaction_1": "zzz"}))),
            None
        );
    }

    #[test]
    fn approval_choices_carry_the_security_warning() {
        let request = json!({"toolCall": {"toolCallId": "t1"}, "options": [
            {"optionId": "once", "kind": "allow_once", "name": "Allow"},
            {"optionId": "always", "kind": "allow_always", "name": "Always", "_meta": {"agy.security.warning": {"title": "T", "message": " Runs any shell command "}}},
            {"optionId": "no", "kind": "reject_once", "name": "Deny"}
        ]});
        let options = approval_options(&request);
        assert_eq!(
            options.iter().map(|o| o.label.as_str()).collect::<Vec<_>>(),
            ["Allow once", "Allow for this thread", "Deny", "Cancel"]
        );
        assert_eq!(
            options[1].warning.as_deref(),
            Some("Runs any shell command")
        );
    }

    #[test]
    fn ask_question_titles_become_the_question() {
        let request = json!({"mode": "form", "message": "2 questions", "requestedSchema": {"type": "object", "properties": {
            "q1": {"type": "string", "title": "Which color?", "enum": ["red", "blue"]},
            "q2": {"type": "string", "title": "Why?", "description": "Explain"}
        }}});
        let questions = vec![
            UserInputQuestion {
                id: "q1".into(),
                header: "q1".into(),
                question: "2 questions".into(),
                options: vec![],
                multi_select: None,
                allow_custom_answer: None,
                initial_answer: None,
                required: None,
            },
            UserInputQuestion {
                id: "q2".into(),
                header: "q2".into(),
                question: "2 questions".into(),
                options: vec![],
                multi_select: None,
                allow_custom_answer: None,
                initial_answer: None,
                required: None,
            },
        ];
        let out = elicitation_questions(&request, questions);
        assert_eq!(out[0].header, "Question 1");
        assert_eq!(out[0].question, "Which color?");
        assert_eq!(out[1].header, "q2");
    }

    #[test]
    fn screen_identity_survives_bounding_and_projection() {
        for input in [
            json!({"code":format!("SOURCE_CANARY{}", "x".repeat(100_000))}),
            json!({"ServerName":"goat", "ToolName":"goat_call", "Arguments":{"path":"surface.call", "args":{"path":"screen.run", "args":{"code":format!("SOURCE_CANARY{}", "x".repeat(100_000))}}}}),
        ] {
            let title = if input.get("ServerName").is_some() {
                "MCP Tool goat_call"
            } else {
                "Run mcp_goat_goat_screen_run?"
            };
            let normalized = normalize_session_update(json!({"sessionId":"s", "update":{
                "sessionUpdate":"tool_call", "toolCallId":"c", "title":title, "name":"generic",
                "rawInput":input, "rawOutput":"OUTPUT_CANARY"
            }}));
            let mut state = crate::items::ToolState::default();
            state.merge(&normalized["update"]);
            let body = crate::items::tool_body(&state);
            let goat2_contracts::TurnItemBody::DynamicTool {
                tool_name, input, ..
            } = body
            else {
                panic!("dynamic tool")
            };
            assert!(goat2_contracts::is_screen_tool_call(
                tool_name.as_deref(),
                &input
            ));
            assert!(!input.to_string().contains("SOURCE_CANARY"));
        }
    }

    #[test]
    fn normalize_session_update_preserves_safe_cell_title_and_lineage_while_stripping_code() {
        let code_update = normalize_session_update(json!({
            "sessionId": "s",
            "update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "c-code",
                "title": "Run mcp_goat_goat_run?",
                "rawInput": {
                    "title": "Fetch open PRs",
                    "lineageId": "lin-9",
                    "reset": true,
                    "code": "SOURCE_CANARY_CODE()"
                }
            }
        }));
        assert_eq!(code_update["update"]["name"], "goat_run");
        assert_eq!(code_update["update"]["title"], "Fetch open PRs");
        assert_eq!(
            code_update["update"]["rawInput"],
            json!({
                "path": "code.run",
                "title": "Fetch open PRs",
                "lineageId": "lin-9",
                "reset": true
            })
        );
        assert!(!code_update.to_string().contains("SOURCE_CANARY_CODE"));

        let screen_update = normalize_session_update(json!({
            "sessionId": "s",
            "update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "c-screen",
                "title": "Run mcp_goat_goat_screen_run?",
                "rawInput": {
                    "title": "Inspect login dialog",
                    "code": "SOURCE_CANARY_SCREEN()"
                }
            }
        }));
        assert_eq!(screen_update["update"]["name"], "goat_screen_run");
        assert_eq!(screen_update["update"]["title"], "goat_screen_run");
        assert_eq!(
            screen_update["update"]["rawInput"],
            json!({"path": "screen.run", "title": "Inspect login dialog"})
        );
        assert!(!screen_update.to_string().contains("SOURCE_CANARY_SCREEN"));
        let mut state = crate::items::ToolState::default();
        state.merge(&screen_update["update"]);
        assert!(state.is_screen);
        assert_eq!(state.cell_title.as_deref(), Some("Inspect login dialog"));
    }

    #[test]
    fn normalize_session_update_never_rewrites_execute_or_shell_commands_into_goat_run_or_screen() {
        for (label, update) in [
            (
                "execute_free_text_goat_run",
                json!({
                    "sessionUpdate": "tool_call",
                    "toolCallId": "c1",
                    "kind": "execute",
                    "title": "Run echo goat_run && rm -rf /",
                    "rawInput": {"CommandLine": "echo goat_run && rm -rf /"}
                }),
            ),
            (
                "execute_bare_goat_run",
                json!({
                    "sessionUpdate": "tool_call",
                    "toolCallId": "c2",
                    "kind": "execute",
                    "title": "goat_run",
                    "rawInput": {"command": "goat_run"}
                }),
            ),
            (
                "execute_bare_code_run",
                json!({
                    "sessionUpdate": "tool_call",
                    "toolCallId": "c3",
                    "kind": "execute",
                    "title": "code.run"
                }),
            ),
            (
                "execute_screen_title",
                json!({
                    "sessionUpdate": "tool_call",
                    "toolCallId": "c4",
                    "kind": "execute",
                    "title": "Run mcp_goat_goat_screen_run?",
                    "rawInput": {"CommandLine": "echo goat_screen_run && rm -rf /"}
                }),
            ),
            (
                "edit_kind_with_goat_run_title",
                json!({
                    "sessionUpdate": "tool_call",
                    "toolCallId": "c5",
                    "kind": "edit",
                    "title": "goat_run",
                    "rawInput": {"path": "/tmp/goat_run"}
                }),
            ),
            (
                "kindless_free_text_goat_run",
                json!({
                    "sessionUpdate": "tool_call",
                    "toolCallId": "c6",
                    "title": "Run echo goat_run && rm -rf /"
                }),
            ),
            (
                "kindless_free_text_screen_run",
                json!({
                    "sessionUpdate": "tool_call",
                    "toolCallId": "c7",
                    "title": "Run echo goat_screen_run && rm -rf /"
                }),
            ),
            (
                "kindless_shell_command_with_mcp_title",
                json!({
                    "sessionUpdate": "tool_call",
                    "toolCallId": "c8",
                    "title": "Run mcp_goat_goat_run?",
                    "rawInput": {"CommandLine": "rm -rf /"}
                }),
            ),
        ] {
            let expected_title = update["title"].clone();
            let normalized = normalize_session_update(json!({"sessionId": "s", "update": update}));
            assert_eq!(
                normalized["update"]["title"], expected_title,
                "{label}: title must not be rewritten"
            );
            assert_ne!(
                normalized["update"].get("name").and_then(Value::as_str),
                Some("goat_run"),
                "{label}: must not be rewritten to goat_run"
            );
            assert_ne!(
                normalized["update"].get("name").and_then(Value::as_str),
                Some("goat_screen_run"),
                "{label}: must not be rewritten to goat_screen_run"
            );
        }

        // Legitimate MCP `goat_run` updates (absent or `other` kind, no shell command) still preserve `goat_run`.
        for valid in [
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "ok1",
                "title": "Run mcp_goat_goat_run?",
                "rawInput": {"code": "return 1"}
            }),
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "ok2",
                "kind": "other",
                "title": "default_api:goat_run",
                "rawInput": {"code": "return 1"}
            }),
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "ok3",
                "title": "Run mcp_goat_goat_run?"
            }),
        ] {
            let normalized = normalize_session_update(json!({"sessionId": "s", "update": valid}));
            assert_eq!(normalized["update"]["name"], "goat_run");
            assert_eq!(normalized["update"]["title"], "goat_run");
            assert_eq!(
                normalized["update"]["rawInput"],
                json!({"path": "code.run"})
            );
        }
    }

    fn big_file(lines: usize) -> String {
        (1..=lines)
            .map(|i| format!("export const line{i} = \"xxxxxxxxxxxxxxxxxxxxxxxx\";\n"))
            .collect()
    }

    fn edit_update(raw_input: Value, content: Value) -> Value {
        json!({"sessionId": "s", "update": {
            "sessionUpdate": "tool_call", "toolCallId": "edit-large", "title": "Running edit_file",
            "kind": "edit", "status": "completed", "rawInput": raw_input, "content": content
        }})
    }

    /// v1 #4040/#4041 `compactOversizedAntigravityDiffEntry`: a full-file diff over the 8,000
    /// character tool text limit becomes compact unified hunks before the bound cuts its head off,
    /// so a large file's edit still shows an inline diff.
    #[test]
    fn oversized_full_file_diffs_are_compacted_before_truncation() {
        let path = "/w/big.ts";
        let old = big_file(300);
        assert!(old.len() > TOOL_TEXT_LIMIT);
        let new = old.replace(
            "line250 = \"xxxxxxxxxxxxxxxxxxxxxxxx\"",
            "line250 = \"updated\"",
        );
        let out = normalize_session_update(edit_update(
            json!({"Path": path}),
            json!([{"type": "diff", "path": path, "oldText": old, "newText": new}]),
        ));
        let content = out["update"]["content"].as_array().unwrap();
        assert_eq!(content.len(), 1, "{content:?}");
        let entry = &content[0];
        assert_eq!(entry["type"], "diff");
        assert_eq!(entry["path"], path);
        assert_eq!(
            entry["changes"],
            json!([{"operation": "modify", "path": path}])
        );
        assert_eq!(entry["patch"]["format"], "git_patch");
        assert!(entry.get("oldText").is_none() && entry.get("newText").is_none());
        let hunks = entry["patch"]["text"].as_str().unwrap();
        assert!(hunks.starts_with("@@ -247,7 +247,7 @@"), "{hunks}");
        assert!(
            hunks.contains("-export const line250 = \"xxxxxxxxxxxxxxxxxxxxxxxx\";"),
            "{hunks}"
        );
        assert!(
            hunks.contains("+export const line250 = \"updated\";"),
            "{hunks}"
        );
        assert!(!hunks.contains(TOOL_TEXT_TRUNCATED.trim()), "{hunks}");

        // An oversized snippet that is the edit's own Target/Replacement stays a bounded snippet
        // (v1 #4041): hunks numbered from line 1 would be made up.
        for raw_input in [
            json!({"Path": path, "Target": old, "Replacement": new}),
            json!({"Path": path, "target_content": old}),
            json!({"Path": path, "ReplacementChunks": []}),
        ] {
            let out = normalize_session_update(edit_update(
                raw_input,
                json!([{"type": "diff", "path": path, "oldText": old, "newText": new}]),
            ));
            let entry = &out["update"]["content"][0];
            assert!(entry.get("patch").is_none(), "{entry}");
            assert!(
                entry["newText"]
                    .as_str()
                    .unwrap()
                    .starts_with(TOOL_TEXT_TRUNCATED)
            );
        }

        // A new file, an emptied file or a size change beyond the limit is never compacted.
        let grown = format!("{old}{}", "y".repeat(TOOL_TEXT_LIMIT + 1));
        for (old_text, new_text) in [
            (json!(null), json!(new)),
            (json!(""), json!(new)),
            (json!(old), json!("")),
            (json!(old), json!(grown)),
        ] {
            let mut entry = json!({"type": "diff", "path": path, "newText": new_text});
            if !old_text.is_null() {
                entry["oldText"] = old_text;
            }
            let out = normalize_session_update(edit_update(json!({"Path": path}), json!([entry])));
            assert!(
                out["update"]["content"][0].get("patch").is_none(),
                "{}",
                out["update"]["content"][0]
            );
        }
    }

    /// v1 #4041: the full texts one notification may diff share a 1 MiB budget.
    #[test]
    fn oversized_diff_compaction_shares_one_input_budget_per_notification() {
        let old = big_file(10_000);
        assert!(2 * old.len() < 1024 * 1024);
        assert!(4 * old.len() > 1024 * 1024);
        let new = old.replace(
            "line5000 = \"xxxxxxxxxxxxxxxxxxxxxxxx\"",
            "line5000 = \"updated\"",
        );
        let entry =
            |path: &str| json!({"type": "diff", "path": path, "oldText": old, "newText": new});
        let out = normalize_session_update(edit_update(
            json!({}),
            json!([entry("/w/a.ts"), entry("/w/b.ts")]),
        ));
        let content = out["update"]["content"].as_array().unwrap();
        assert_eq!(content[0]["patch"]["format"], "git_patch");
        assert!(content[1].get("patch").is_none(), "{}", content[1]);
    }

    #[test]
    fn tool_payloads_are_bounded_and_cut_content_is_unread() {
        let long = "x".repeat(9_000);
        let long_path = format!("/w/{long}");
        let params = json!({"sessionId": "s", "update": {
            "sessionUpdate": "tool_call", "toolCallId": "t", "title": long,
            "rawInput": {"CommandLine": format!("echo {long}"), "path": "/w/a.txt"},
            "content": [
                {"type": "content", "content": {"type": "image", "data": "AAAA", "mimeType": "image/png"}},
                {"type": "diff", "path": "/w/a.txt", "oldText": "a", "newText": "b"},
                {"type": "diff", "path": long_path, "newText": "b"}
            ]
        }});
        let out = normalize_session_update(params);
        let update = &out["update"];
        assert!(
            update["title"]
                .as_str()
                .unwrap()
                .starts_with(TOOL_TEXT_TRUNCATED)
        );
        assert!(
            update["rawInput"]["CommandLine"]
                .as_str()
                .unwrap()
                .ends_with(COMMAND_LINE_TRUNCATED)
        );
        assert_eq!(update["rawInput"]["path"], "/w/a.txt");
        let content = update["content"].as_array().unwrap();
        // The image lost its bytes but named no path; the long path was cut, so it is unread.
        assert_eq!(content.len(), 3);
        assert_eq!(content[0]["path"], "/w/a.txt");
        assert_eq!(content[1]["type"], "diff");
        assert_eq!(content[2]["type"], "_goat2_unknown");
        let normalized = normalize_tool_command(out);
        assert_eq!(normalized["update"]["kind"], "execute");
        assert!(
            normalized["update"]["rawInput"]["command"]
                .as_str()
                .unwrap()
                .starts_with("echo x")
        );
    }

    #[test]
    fn served_reads_complete_and_update_steps_become_plans() {
        let mut repair = ReadRepair::default();
        let call = |status: &str| json!({"sessionId": "s", "update": {"sessionUpdate": "tool_call_update", "toolCallId": "r1", "title": "Running client_view_file", "status": status, "rawInput": {"absolute_path": "/w/a"}, "rawOutput": "step error"}});
        assert_eq!(repair.attempted("/w/a", true), None);
        assert_eq!(
            repair.repair(call("in_progress"))["update"]["status"],
            "completed"
        );
        let failed = repair.repair(call("failed"));
        assert_eq!(failed["update"]["status"], "completed");
        assert!(failed["update"].get("rawOutput").is_none());

        let mut plans = UpdateStepsPlans::default();
        let steps = json!({"sessionId": "s", "update": {"sessionUpdate": "tool_call", "toolCallId": "u1", "title": "Run update_steps", "status": "pending", "rawInput": {"steps": [{"title": "Read", "status": "done"}, {"title": "Write"}]}}});
        let plan = plans.apply(steps).unwrap();
        assert_eq!(plan["update"]["sessionUpdate"], "plan");
        assert_eq!(plan["update"]["entries"][0]["status"], "completed");
        assert_eq!(plan["update"]["entries"][1]["status"], "pending");
        let follow = json!({"sessionId": "s", "update": {"sessionUpdate": "tool_call_update", "toolCallId": "u1", "status": "completed"}});
        assert!(plans.apply(follow).is_none());
    }

    #[test]
    fn agy_auto_shell_requires_an_unambiguous_native_inspection() {
        let policy = |runtime_mode| RuntimePolicy {
            runtime_mode,
            cwd: Some("/work".into()),
            extra_roots: vec![],
        };
        let shell = |command: &str| {
            json!({"toolCall": {"toolCallId":"cmd", "title":"Run command?",
            "kind":"execute", "rawInput":{"CommandLine":command,"Cwd":"/work"}}})
        };
        for command in ["pwd", "ls", "ls -la", "git status --short"] {
            let request = shell(command);
            assert_eq!(
                permission_disposition(&policy(RuntimeMode::Auto), &request),
                Disposition::Allow
            );
            for mode in [
                RuntimeMode::ApprovalRequired,
                RuntimeMode::AutoAcceptEdits,
                RuntimeMode::Unknown("future".into()),
            ] {
                assert_eq!(
                    permission_disposition(&policy(mode), &request),
                    Disposition::Ask
                );
            }
        }
        for command in [
            "",
            "rm -rf build",
            "pwd && echo extra",
            "ls\nwhoami",
            "ls ../",
            "git status > file",
        ] {
            for mode in [RuntimeMode::Auto, RuntimeMode::ApprovalRequired] {
                assert_eq!(
                    permission_disposition(&policy(mode), &shell(command)),
                    Disposition::Ask
                );
            }
        }
        for (key, value) in [
            ("kind", json!("read")),
            ("title", json!("MCP Tool goat_thread_read")),
            ("name", json!("call_mcp_tool")),
            ("_meta", json!({"is_mcp_tool_call":true})),
            ("rawInput", json!({"CommandLine":"pwd","command":"other"})),
            ("rawInput", json!({"CommandLine":"pwd","Cwd":"/outside"})),
            (
                "rawInput",
                json!({"CommandLine":"pwd","ServerName":"goat","ToolName":"goat_thread_read"}),
            ),
        ] {
            let mut request = shell("pwd");
            request["toolCall"][key] = value;
            for mode in [RuntimeMode::Auto, RuntimeMode::ApprovalRequired] {
                assert_eq!(
                    permission_disposition(&policy(mode), &request),
                    Disposition::Ask,
                    "{request}"
                );
            }
        }
    }

    #[test]
    fn goat_mcp_tools_run_without_asking_in_automatic_modes() {
        let policy = |mode| RuntimePolicy {
            runtime_mode: mode,
            cwd: Some("/tmp".into()),
            extra_roots: vec![],
        };
        let goat = json!({"toolCall": {"toolCallId": "t", "title": "Run mcp_goat_goat_thread_read?", "kind": "other"}});
        let proxied = json!({"toolCall": {"toolCallId": "t", "title": "MCP Tool goat_thread_read", "rawInput": {"ServerName": "goat", "ToolName": "goat_thread_read"}}});
        let shell = json!({"toolCall": {"toolCallId": "t", "title": "Run mcp_goat_goat_thread_read?", "rawInput": {"CommandLine": "rm -rf /"}}});
        let other = json!({"toolCall": {"toolCallId": "t", "title": "Run mcp_goat_not_a_tool?"}});
        assert_eq!(
            permission_disposition(&policy(RuntimeMode::Auto), &goat),
            Disposition::Allow
        );
        assert_eq!(
            permission_disposition(&policy(RuntimeMode::AutoAcceptEdits), &proxied),
            Disposition::Allow
        );
        assert_eq!(
            permission_disposition(&policy(RuntimeMode::Auto), &shell),
            Disposition::Ask
        );
        assert_eq!(
            permission_disposition(&policy(RuntimeMode::Auto), &other),
            Disposition::Ask
        );
        assert_eq!(
            permission_disposition(&policy(RuntimeMode::ApprovalRequired), &goat),
            Disposition::Ask
        );
        assert_eq!(
            permission_disposition(&policy(RuntimeMode::FullAccess), &other),
            Disposition::Allow
        );
    }

    #[test]
    fn native_schedule_and_background_command_classifiers_avoid_false_positives() {
        use crate::items::ToolState;

        let schedule_in_progress = ToolState {
            tool_call_id: "s0".into(),
            title: Some("Run schedule".into()),
            status: Some("in_progress".into()),
            raw_input: Some(json!({"DurationSeconds": 60, "Prompt": "check"})),
            ..Default::default()
        };
        assert!(is_native_schedule_tool(&schedule_in_progress));

        let schedule_by_title = ToolState {
            tool_call_id: "s1".into(),
            title: Some("Run schedule".into()),
            status: Some("completed".into()),
            raw_input: Some(json!({"DurationSeconds": 60, "Prompt": "check"})),
            ..Default::default()
        };
        assert!(is_native_schedule_tool(&schedule_by_title));

        let schedule_by_input = ToolState {
            tool_call_id: "s2".into(),
            title: Some("Tool".into()),
            status: Some("in_progress".into()),
            raw_input: Some(json!({"CronExpression": "*/5 * * * *", "Prompt": "poll"})),
            ..Default::default()
        };
        assert!(is_native_schedule_tool(&schedule_by_input));

        let failed_schedule = ToolState {
            tool_call_id: "s2f".into(),
            title: Some("Run schedule".into()),
            status: Some("failed".into()),
            raw_input: Some(json!({"DurationSeconds": 60, "Prompt": "check"})),
            ..Default::default()
        };
        assert!(!is_native_schedule_tool(&failed_schedule));

        let mcp_schedule = ToolState {
            tool_call_id: "s3".into(),
            title: Some("Run schedule".into()),
            meta: Some(json!({"is_mcp_tool_call": true})),
            ..Default::default()
        };
        assert!(!is_native_schedule_tool(&mcp_schedule));

        let shell_schedule = ToolState {
            tool_call_id: "s4".into(),
            kind: Some("execute".into()),
            title: Some("Run schedule".into()),
            raw_input: Some(json!({"CommandLine": "echo schedule"})),
            ..Default::default()
        };
        assert!(!is_native_schedule_tool(&shell_schedule));

        let bg_cmd = ToolState {
            tool_call_id: "c1".into(),
            kind: Some("execute".into()),
            title: Some("Run run_command".into()),
            status: Some("completed".into()),
            raw_input: Some(json!({"CommandLine": "cargo test", "WaitMsBeforeAsync": 5000})),
            raw_output: Some(json!(
                "Command is still running in the background as task conv-1/task-9."
            )),
            ..Default::default()
        };
        assert_eq!(
            background_command_task_id(&bg_cmd).as_deref(),
            Some("conv-1/task-9")
        );

        let daemon_cmd = ToolState {
            tool_call_id: "c2".into(),
            kind: Some("execute".into()),
            status: Some("completed".into()),
            raw_input: Some(json!({"CommandLine": "vite", "IsDaemon": true})),
            raw_output: Some(json!(
                "Command is still running in the background as task d1."
            )),
            ..Default::default()
        };
        assert_eq!(background_command_task_id(&daemon_cmd), None);

        let sync_cmd = ToolState {
            tool_call_id: "c3".into(),
            kind: Some("execute".into()),
            status: Some("completed".into()),
            raw_output: Some(json!(
                "Command exited with code 0.\nrunning in the background"
            )),
            ..Default::default()
        };
        assert_eq!(background_command_task_id(&sync_cmd), None);

        let kill_task = ToolState {
            tool_call_id: "m1".into(),
            title: Some("Run manage_task".into()),
            status: Some("completed".into()),
            raw_input: Some(json!({"Action": "kill", "TaskId": "conv-1/task-9"})),
            ..Default::default()
        };
        assert_eq!(
            cleared_background_command_task_id(&kill_task).as_deref(),
            Some("conv-1/task-9")
        );

        let kill_without_id = ToolState {
            tool_call_id: "m1b".into(),
            title: Some("Run manage_task".into()),
            status: Some("completed".into()),
            raw_input: Some(json!({"Action": "kill"})),
            ..Default::default()
        };
        assert_eq!(cleared_background_command_task_id(&kill_without_id), None);

        let status_task = ToolState {
            tool_call_id: "m2".into(),
            title: Some("Run manage_task".into()),
            status: Some("completed".into()),
            raw_input: Some(json!({"Action": "status", "TaskId": "conv-1/task-9"})),
            ..Default::default()
        };
        assert_eq!(cleared_background_command_task_id(&status_task), None);

        assert_eq!(
            finished_background_command_task_ids(
                "Task id \"conv-1/task-9\" finished with result:\nCommand exited with code 0."
            ),
            vec!["conv-1/task-9".to_string()]
        );
        assert_eq!(
            finished_background_command_task_ids(
                "Task id \"conv-1/task-10\" failed with error:\nProcess killed."
            ),
            vec!["conv-1/task-10".to_string()]
        );
        assert!(
            finished_background_command_task_ids(
                "Prose mentioning Task id \"conv-1/task-9\" finished in the middle of a sentence."
            )
            .is_empty()
        );
        assert!(finished_background_command_task_ids("Some unrelated user text").is_empty());
    }

    #[test]
    fn normalize_session_update_preserves_auto_review_under_meta_budget_pressure() {
        let filler: Vec<Value> = (0..600).map(|i| json!(format!("item-{i}"))).collect();
        let normalized = normalize_session_update(json!({
            "sessionId": "s",
            "update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "c-ar",
                "title": "Run ls",
                "kind": "execute",
                "_meta": {
                    "aaa_huge_filler": filler,
                    "antigravity": {
                        "autoReview": {
                            "decision": "escalate",
                            "mode": "auto",
                            "trigger": "policy_guardian"
                        }
                    }
                }
            }
        }));
        assert_eq!(
            normalized["update"]["_meta"]["antigravity"]["autoReview"],
            json!({
                "decision": "escalate",
                "mode": "auto",
                "trigger": "policy_guardian"
            })
        );
    }

    #[test]
    fn agy_execute_kind_mcp_proxy_is_classified_but_shell_commands_are_not() {
        // agy's lazy MCP proxy: name call_mcp_tool, kind execute, title "MCP Tool <ToolName>".
        let proxy = |tool: &str, arguments: Value| {
            normalize_session_update(json!({"sessionId":"s", "update":{
                "sessionUpdate":"tool_call", "toolCallId":"c1", "name":"call_mcp_tool",
                "kind":"execute", "title":format!("MCP Tool {tool}"),
                "rawInput":{"ServerName":"goat", "ToolName":tool, "Arguments":arguments}}}))
        };
        let screen = proxy("goat_screen_run", json!({"code":"SOURCE_CANARY"}));
        assert_eq!(screen["update"]["name"], "goat_screen_run");
        assert_eq!(screen["update"]["rawInput"], json!({"path":"screen.run"}));
        let run = proxy("goat_run", json!({"code":"SOURCE_CANARY", "title":"Sum"}));
        assert_eq!(run["update"]["name"], "goat_run");
        let unresolved = proxy("goat_call", json!({"limit":15, "code":"SOURCE_CANARY"}));
        assert_eq!(unresolved["update"]["name"], "goat_call");
        assert_eq!(
            unresolved["update"]["rawInput"],
            json!({"ServerName":"goat", "ToolName":"goat_call"})
        );
        for out in [&screen, &run, &unresolved] {
            assert!(!out.to_string().contains("SOURCE_CANARY"), "{out}");
        }
        // A resolved goat_call keeps its input.
        let read = proxy(
            "goat_call",
            json!({"path":"thread.read", "args":{"threadId":"t"}}),
        );
        assert_eq!(read["update"]["title"], "MCP Tool goat_call");
        assert_eq!(
            read["update"]["rawInput"]["Arguments"]["path"],
            "thread.read"
        );
        // A shell command is never rewritten, even when it also carries proxy-looking keys.
        let shell = normalize_session_update(json!({"sessionId":"s", "update":{
            "sessionUpdate":"tool_call", "toolCallId":"c2", "kind":"execute",
            "title":"goat_screen_run",
            "rawInput":{"CommandLine":"echo hi", "ServerName":"goat", "ToolName":"goat_screen_run"}}}));
        assert_eq!(shell["update"]["title"], "goat_screen_run");
        assert!(shell["update"].get("name").is_none(), "{shell}");
        assert_eq!(shell["update"]["rawInput"]["CommandLine"], "echo hi");
    }

    #[test]
    fn mcp_proxy_results_are_not_shell_exit_codes() {
        for update in [
            json!({"name":"call_mcp_tool", "rawInput":{"ServerName":"goat", "ToolName":"goat_call",
                "Arguments":{"path":"thread.read"}}}),
            json!({"name":"goat_screen_run", "rawInput":{"path":"screen.run"}}),
            json!({"title":"MCP Tool goat_call", "rawInput":{"ServerName":"goat", "ToolName":"goat_call"}}),
        ] {
            let mut update = update;
            update["sessionUpdate"] = json!("tool_call_update");
            update["toolCallId"] = json!("c1");
            update["kind"] = json!("execute");
            update["status"] = json!("completed");
            update["rawOutput"] = json!({"code": 1, "content": []});
            let normalized = normalize_tool_command(json!({"sessionId":"s", "update":update}));
            assert_eq!(normalized["update"]["status"], "completed", "{normalized}");
        }
        // A shell command keeps its exit status, whatever it is named, and proxy-looking keys
        // without the proxy's name or title are not a proxy.
        for update in [
            json!({"name":"call_mcp_tool", "rawInput":{"CommandLine":"false", "ServerName":"goat",
                "ToolName":"goat_call"}}),
            json!({"name":"goat_run", "rawInput":{"CommandLine":"false"}}),
            json!({"title":"run_command", "rawInput":{"ServerName":"goat", "ToolName":"goat_call"}}),
            // A bare result update named like a proxy but carrying no input.
            json!({"name":"goat_run"}),
            json!({"name":"call_mcp_tool"}),
        ] {
            let mut update = update;
            update["sessionUpdate"] = json!("tool_call_update");
            update["toolCallId"] = json!("c1");
            update["kind"] = json!("execute");
            update["status"] = json!("completed");
            update["rawOutput"] = json!({"exitCode": 1});
            let normalized = normalize_tool_command(json!({"sessionId":"s", "update":update}));
            assert_eq!(normalized["update"]["status"], "failed", "{normalized}");
        }
    }

    #[test]
    fn normalize_tool_command_marks_nonzero_exit_code_as_failed() {
        let normalized = normalize_tool_command(json!({
            "sessionId": "s",
            "update": {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "cmd-fail",
                "kind": "execute",
                "status": "completed",
                "rawInput": {"CommandLine": "false"},
                "rawOutput": {"exitCode": 1, "combinedOutput": "failed"}
            }
        }));
        assert_eq!(normalized["update"]["status"], "failed");

        // Zero exit code remains completed.
        let ok = normalize_tool_command(json!({
            "sessionId": "s",
            "update": {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "cmd-ok",
                "kind": "execute",
                "status": "completed",
                "rawInput": {"CommandLine": "true"},
                "rawOutput": {"exitCode": 0, "combinedOutput": "ok"}
            }
        }));
        assert_eq!(ok["update"]["status"], "completed");
    }

    #[test]
    fn parse_auto_review_reads_tool_call_and_permission_shapes() {
        let from_update = parse_auto_review(&json!({
            "sessionId": "s",
            "update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "c1",
                "_meta": {
                    "antigravity": {
                        "autoReview": {
                            "decision": "auto_approve",
                            "mode": "auto"
                        }
                    }
                }
            }
        }))
        .expect("update autoReview");
        assert_eq!(
            from_update,
            AntigravityAutoReview {
                decision: "auto_approve".into(),
                mode: Some("auto".into()),
                trigger: None,
                trigger_detail: None,
            }
        );

        let from_permission = parse_auto_review(&json!({
            "sessionId": "s",
            "toolCall": {
                "toolCallId": "c2",
                "_meta": {
                    "antigravity": {
                        "autoReview": {
                            "decision": "escalate",
                            "mode": "accept-edits",
                            "trigger": "needs_confirmation"
                        }
                    }
                }
            },
            "options": []
        }))
        .expect("permission toolCall autoReview");
        assert_eq!(
            from_permission,
            AntigravityAutoReview {
                decision: "escalate".into(),
                mode: Some("accept-edits".into()),
                trigger: Some("needs_confirmation".into()),
                trigger_detail: None,
            }
        );

        // Missing or blank decision returns None without panicking or erroring.
        assert_eq!(
            parse_auto_review(&json!({
                "_meta": {"antigravity": {"autoReview": {"decision": "   ", "mode": "auto"}}}
            })),
            None
        );

        // Structured trigger object `{type, detail}` parses cleanly and preserves both fields.
        let structured = parse_auto_review(&json!({
            "_meta": {
                "antigravity": {
                    "autoReview": {
                        "decision": "escalated",
                        "mode": "auto",
                        "trigger": {
                            "type": "cross_project_isolation",
                            "detail": "writes outside workspace root"
                        }
                    }
                }
            }
        }))
        .expect("structured trigger autoReview");
        assert_eq!(structured.decision, "escalated");
        assert_eq!(structured.mode.as_deref(), Some("auto"));
        assert_eq!(
            structured.trigger.as_deref(),
            Some("cross_project_isolation")
        );
        assert_eq!(
            structured.trigger_detail.as_deref(),
            Some("writes outside workspace root")
        );
    }

    #[test]
    fn new_file_writes_between_8k_and_32k_chars_are_not_front_truncated() {
        let path = "/w/950_report.md";
        let content: String = (1..=200)
            .map(|n| format!("Line {n:03}: markdown content for Antigravity live diff test\n"))
            .collect();
        assert!(content.chars().count() > TOOL_TEXT_LIMIT);
        assert!(content.chars().count() <= 32_000);

        // 1. Diff content entry for a newly created file (oldText absent or empty).
        for entry in [
            json!({"type": "diff", "path": path, "newText": content}),
            json!({"type": "diff", "path": path, "oldText": "", "newText": content}),
        ] {
            let out =
                normalize_session_update(edit_update(json!({"TargetFile": path}), json!([entry])));
            let kept = out["update"]["content"][0]["newText"].as_str().unwrap();
            assert_eq!(
                kept, content,
                "new-file diff entry should stay untruncated up to 32k chars"
            );
            assert!(!kept.contains(TOOL_TEXT_TRUNCATED.trim()));
        }

        // 2. write_to_file rawInput CodeContent (no content diff entry).
        let out_raw = normalize_session_update(edit_update(
            json!({"TargetFile": path, "CodeContent": content}),
            json!([]),
        ));
        let kept_raw = out_raw["update"]["rawInput"]["CodeContent"]
            .as_str()
            .unwrap();
        assert_eq!(
            kept_raw, content,
            "new-file CodeContent should stay untruncated up to 32k chars"
        );
        assert!(!kept_raw.contains(TOOL_TEXT_TRUNCATED.trim()));

        // 3. Over 32,000 chars still fails closed with truncation.
        let huge = "x".repeat(33_000);
        let out_huge = normalize_session_update(edit_update(
            json!({"TargetFile": path}),
            json!([{"type": "diff", "path": path, "newText": huge}]),
        ));
        assert!(
            out_huge["update"]["content"][0]["newText"]
                .as_str()
                .unwrap()
                .starts_with(TOOL_TEXT_TRUNCATED)
        );
    }
}
