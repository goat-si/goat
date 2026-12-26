//! Dialogs that name their fields: permission prompts, structured questions, and the requests
//! GOAT answers itself because nobody could answer them here.

use goat2_contracts::{
    ApprovalDecision, ApprovalOption, NoticeSeverity, ProviderRequestKind, RequestId, RequestKind,
    RequestOutcome, TurnItemBody, TurnItemStatus, UserInputOption, UserInputQuestion,
};
use goat2_engine_api::{EngineEvent, RequestAnswer};
use serde_json::{Map, Value, json};

use super::requests::{MHC_ALLOW_ONCE, MHC_DENY};
use super::{Translator, s};

/// Status key GOAT's own extension sets while its approval gate runs in the session.
const GATE_STATUS_KEY: &str = "goat-approval-gate";
/// Last line GOAT's extension adds to a confirm: the tool call it asks about.
const CALL_LINE: &str = "\n\nGOAT call: ";
/// The most of a call's arguments a permission card carries.
const MAX_ARGUMENT_CHARS: usize = 64 * 1024;
/// UI requests the engine sends without waiting for a reply.
const ONE_WAY_METHODS: &[&str] = &[
    "notify",
    "setStatus",
    "setSubagentCost",
    "setWidget",
    "setTitle",
    "set_editor_text",
];

/// A tool permission prompt and how to answer it.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::pi) struct PermissionPrompt {
    head: String,
    detail: String,
    kind: ProviderRequestKind,
    /// The values that mean "allow this once" and "deny".
    pub allow: String,
    pub deny: String,
    /// "Allow for session" may answer a later prompt with the same key.
    pub cacheable: bool,
    pub key: (String, String),
    /// The tool call this prompt approves.
    pub call: Option<String>,
    /// A tool of GOAT's own MCP bridge, which GOAT's extension gates itself.
    pub goat_tool: bool,
    /// A denial also refuses the session's other open prompts.
    pub deny_refuses_others: bool,
}

/// What GOAT does with a request it cannot put in front of a person.
#[derive(Debug, PartialEq)]
pub(in crate::pi) struct Unattended {
    pub reply: Option<Value>,
    pub notice: Option<&'static str>,
}

/// The gate state a status record of GOAT's extension reports.
pub(in crate::pi) fn gate_signal(record: &Value) -> Option<bool> {
    (s(record, "type") == Some("extension_ui_request")
        && s(record, "method") == Some("setStatus")
        && s(record, "statusKey") == Some(GATE_STATUS_KEY))
    .then(|| s(record, "statusText") == Some("on"))
}

/// Takes the call line off a confirm of GOAT's extension and returns the call id.
pub(in crate::pi) fn take_call_id(record: &mut Value) -> Option<String> {
    let title = s(record, "title")?;
    if s(record, "method") != Some("confirm")
        || !(title.starts_with("Allow ") && title.ends_with('?'))
    {
        return None;
    }
    let (message, call) = s(record, "message")?.rsplit_once(CALL_LINE)?;
    if call.is_empty() || call.contains(char::is_whitespace) {
        return None;
    }
    let (message, call) = (message.to_owned(), call.to_owned());
    record["message"] = json!(message);
    Some(call)
}

/// The reply and notice for a request no card can answer. None leaves it to a card, or needs no
/// reply at all. reply_id names the reply of a secret prompt.
pub(in crate::pi) fn unattended(
    event: &Value,
    reply_id: impl FnOnce() -> String,
) -> Option<Unattended> {
    let method = s(event, "method")?;
    let id = s(event, "id")?;
    let cancel = |notice| {
        Some(Unattended {
            reply: Some(json!({"type":"extension_ui_response","id":id,"cancelled":true})),
            notice,
        })
    };
    match method {
        "input" if event["secret"] == true => {
            let reply_id = reply_id();
            Some(Unattended {
                reply: Some(json!({
                    "type": "extension_ui_response",
                    "id": reply_id,
                    "uiRequestId": id,
                    "answerId": reply_id,
                    "secret": true,
                    "cancelled": true,
                })),
                notice: Some(
                    "asked for a secret. GOAT does not pass secrets to it, so the request was cancelled.",
                ),
            })
        }
        "select" if event["grantSelect"] == true => cancel(Some(
            "asked to save a permanent environment grant. GOAT cannot save one, so nothing was granted.",
        )),
        "question" if asked_questions(event).is_none() => cancel(None),
        "confirm" | "select" | "input" | "editor" | "question" => None,
        "custom_unsupported" => Some(Unattended {
            reply: None,
            notice: Some("has an extension screen that only opens in its terminal UI."),
        }),
        method if ONE_WAY_METHODS.contains(&method) => None,
        _ => cancel(None),
    }
}

/// The questions of a question request, or None when one of them cannot be shown and answered.
pub(in crate::pi) fn asked_questions(event: &Value) -> Option<Vec<UserInputQuestion>> {
    if s(event, "method") != Some("question") {
        return None;
    }
    let mut asked: Vec<UserInputQuestion> = Vec::new();
    for question in event.get("questions")?.as_array()? {
        let id = s(question, "id").filter(|id| !id.trim().is_empty())?;
        let text = s(question, "question").filter(|text| !text.trim().is_empty())?;
        if asked.iter().any(|other| other.id == id) {
            return None;
        }
        let options = question
            .get("options")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|option| {
                let label = s(option, "label")?;
                Some(UserInputOption {
                    label: label.into(),
                    description: s(option, "description")
                        .filter(|text| !text.trim().is_empty())
                        .unwrap_or(label)
                        .into(),
                    value: Some(label.into()),
                    preview: None,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        asked.push(UserInputQuestion {
            id: id.into(),
            header: s(question, "header")
                .filter(|text| !text.trim().is_empty())
                .unwrap_or("Question")
                .into(),
            question: text.into(),
            options,
            multi_select: (question["multiSelect"] == true).then_some(true),
            allow_custom_answer: None,
            initial_answer: None,
            required: None,
        });
    }
    (!asked.is_empty()).then_some(asked)
}

/// The fields that answer asked with answer; a cancel when it answers nothing, since the engine
/// keeps a question open after an empty answer.
pub(in crate::pi) fn question_reply(asked: &[UserInputQuestion], answer: &RequestAnswer) -> Value {
    let cancelled = json!({"cancelled": true});
    if matches!(
        answer.outcome,
        RequestOutcome::Decline | RequestOutcome::Cancel
    ) {
        return cancelled;
    }
    let mut comment = answer.text.clone().filter(|text| !text.trim().is_empty());
    let mut replies = Map::new();
    for question in asked {
        let values: Vec<String> = match answer
            .answers
            .as_ref()
            .and_then(|answers| answers.get(&question.id))
        {
            Some(Value::String(value)) => vec![value.clone()],
            Some(Value::Array(values)) => values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            _ if asked.len() == 1 => comment.take().into_iter().collect(),
            _ => Vec::new(),
        };
        let (mut selected, mut typed) = (Vec::<String>::new(), Vec::<String>::new());
        for value in values {
            let known = question.options.iter().any(|option| option.label == value);
            let list = if known { &mut selected } else { &mut typed };
            if !value.trim().is_empty() && !list.contains(&value) {
                list.push(value);
            }
        }
        if comment
            .as_ref()
            .is_some_and(|text| selected.contains(text) || typed.contains(text))
        {
            comment = None;
        }
        if selected.is_empty() && typed.is_empty() {
            continue;
        }
        let mut reply = json!({"selected": selected});
        if !typed.is_empty() {
            reply["text"] = json!(typed.join("\n"));
        }
        replies.insert(question.id.clone(), reply);
    }
    if replies.is_empty() && comment.is_none() {
        return cancelled;
    }
    let mut body = json!({"answers": replies});
    if let Some(comment) = comment {
        body["comment"] = json!(comment);
    }
    body
}

/// Every pattern names something: a bare wildcard would cover every later call.
fn concrete(patterns: &[&str]) -> bool {
    !patterns.is_empty()
        && patterns
            .iter()
            .all(|pattern| pattern.chars().any(char::is_alphanumeric))
}

impl Translator {
    /// The permission prompt a select is: OmO and mhc send the request as fields, and mhc also
    /// has a title-only form. Pi has no permission prompts, so its selects stay plain choices.
    pub(in crate::pi) fn permission_prompt(&self, event: &Value) -> Option<PermissionPrompt> {
        self.structured_permission(event).or_else(|| {
            let (head, detail) = self.mhc_permission(event)?;
            let key = (
                s(event, "title").unwrap_or("").to_owned(),
                s(event, "message").unwrap_or("").to_owned(),
            );
            Some(PermissionPrompt {
                head: head.to_owned(),
                detail: detail.to_owned(),
                // mhc asks for every file tool (edit, write, apply_patch, multiedit) as edit.
                kind: if head.ends_with(": edit") {
                    ProviderRequestKind::FileChange
                } else {
                    ProviderRequestKind::Command
                },
                allow: MHC_ALLOW_ONCE.into(),
                deny: MHC_DENY.into(),
                cacheable: !crate::pi::session::is_non_cacheable_approval(&key.0, &key.1),
                key,
                call: None,
                goat_tool: false,
                deny_refuses_others: false,
            })
        })
    }

    fn structured_permission(&self, event: &Value) -> Option<PermissionPrompt> {
        if self.driver == "pi"
            || s(event, "method") != Some("select")
            || event["grantSelect"] == true
        {
            return None;
        }
        let request = event.get("permissionRequest")?.as_object()?;
        let permission = request
            .get("permission")?
            .as_str()
            .filter(|name| !name.trim().is_empty())?;
        let labels = event.get("options")?.as_array()?;
        let value_of = |label: &str| {
            let index = labels.iter().position(|option| option == label)?;
            let id = event
                .get("optionIds")
                .and_then(|ids| ids.get(index))
                .and_then(Value::as_str);
            Some(id.unwrap_or(label).to_owned())
        };
        let (allow, deny) = (value_of(MHC_ALLOW_ONCE)?, value_of(MHC_DENY)?);
        let title = s(event, "title").unwrap_or("");
        let (head, detail) = title.split_once("\n\n").unwrap_or((title, ""));
        let head = if head.trim().is_empty() {
            format!("Permission required: {permission}")
        } else {
            head.to_owned()
        };
        let preview = event
            .pointer("/permissionRequest/preview/text")
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty());
        let call = s(event, "toolCallId").filter(|id| !id.is_empty());
        let mut parts: Vec<String> = Vec::new();
        if !detail.trim().is_empty() {
            parts.push(detail.to_owned());
        }
        if let Some(preview) = preview {
            if !detail.contains(preview) {
                parts.push(preview.to_owned());
            }
        } else if !matches!(permission, "read" | "list" | "grep")
            && let Some(arguments) = call.and_then(|call| self.call_arguments(call))
        {
            parts.push(arguments);
        }
        if parts.is_empty() {
            parts.push(head.clone());
        }
        let patterns: Vec<&str> = request
            .get("patterns")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let cacheable = match permission {
            "edit" | "read" | "list" | "grep" => concrete(&patterns),
            "bash" => preview.is_some(),
            _ => false,
        } && !crate::pi::session::is_non_cacheable_approval(title, "");
        let mut scope = request.clone();
        scope.remove("pendingRejectCount");
        Some(PermissionPrompt {
            head,
            detail: parts.join("\n\n"),
            kind: match permission {
                "edit" => ProviderRequestKind::FileChange,
                "read" | "list" | "grep" => ProviderRequestKind::FileRead,
                _ => ProviderRequestKind::Command,
            },
            allow,
            deny,
            cacheable,
            key: (title.to_owned(), Value::Object(scope).to_string()),
            call: call.map(str::to_owned),
            goat_tool: permission.starts_with("mcp__goat__"),
            deny_refuses_others: request.contains_key("pendingRejectCount"),
        })
    }

    /// The arguments of a running call, as its start record gave them.
    fn call_arguments(&self, call: &str) -> Option<String> {
        let args = &self.tools.get(call).filter(|tool| tool.active)?.args;
        if args.is_null() {
            return None;
        }
        let text = serde_json::to_string_pretty(args).ok()?;
        let total = text.chars().count();
        if total <= MAX_ARGUMENT_CHARS {
            return Some(text);
        }
        let shown: String = text.chars().take(MAX_ARGUMENT_CHARS).collect();
        Some(format!(
            "{shown}\n... {} more characters not shown",
            total - MAX_ARGUMENT_CHARS
        ))
    }

    pub(super) fn open_permission(
        &mut self,
        turn: &str,
        id: &str,
        prompt: PermissionPrompt,
    ) -> EngineEvent {
        // A prompt GOAT never remembers gets no "for session" choice, which would do nothing (as
        // Codex's command_options when session approval is disallowed).
        let option = |decision, label: &str| ApprovalOption {
            decision,
            label: label.to_owned(),
            warning: None,
        };
        let body = TurnItemBody::ApprovalRequest {
            request_id: RequestId::new(Self::item_id(turn, id).0),
            request_kind: prompt.kind,
            prompt: Some(prompt.detail.clone()),
            reason: None,
            options: (!prompt.cacheable).then(|| {
                vec![
                    option(ApprovalDecision::Accept, "Allow"),
                    option(ApprovalDecision::Decline, "Decline"),
                    option(ApprovalDecision::Cancel, "Cancel"),
                ]
            }),
            exact: false,
        };
        self.open_request(
            turn,
            id,
            &prompt.head,
            RequestKind::Approval,
            prompt.detail,
            body,
        )
    }

    pub(super) fn open_questions(
        &mut self,
        turn: &str,
        id: &str,
        questions: Vec<UserInputQuestion>,
    ) -> EngineEvent {
        let summary = questions
            .iter()
            .map(|question| question.question.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let body = TurnItemBody::UserInputRequest {
            restart_message_eligible: Some(true),
            request_id: RequestId::new(Self::item_id(turn, id).0),
            questions,
        };
        self.open_request(turn, id, "Question", RequestKind::Question, summary, body)
    }

    /// An informational line in the open turn. text continues the engine's name.
    pub(in crate::pi) fn notice(&mut self, turn: &str, id: &str, text: &str) -> EngineEvent {
        let message = format!("{} {text}", self.name());
        self.emit(
            turn,
            &format!("notice:{id}"),
            TurnItemStatus::Completed,
            None,
            TurnItemBody::SystemNotice {
                message,
                severity: Some(NoticeSeverity::Info),
            },
            None,
        )
    }
}

#[cfg(test)]
#[path = "dialogs_tests.rs"]
mod tests;
