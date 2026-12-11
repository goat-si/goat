//! Cursor extension requests and notifications, using the shared Grok request/event pattern.
use goat2_contracts::{UserInputOption, UserInputQuestion};
use goat2_engine_acp::{FlavorEvent, flavor::ExtRequest};
use serde_json::{Map, Value, json};

fn text<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|key| value.get(*key).and_then(Value::as_str))
}

/// Build Cursor's answered envelope: one `{questionId, selectedOptionIds, freeformText?}` entry per
/// answered question, in question order (`AskQuestionResult.Answer` in `@cursor/sdk` 1.5.7:
/// `question_id`, `selected_option_ids`, `freeform_text`). GOAT may return labels, so they are
/// translated back to option ids; text that names no option is what the user typed and travels as
/// `freeformText` instead of being dropped.
fn answer(questions: &[UserInputQuestion], answers: Option<&Map<String, Value>>) -> Value {
    let Some(answers) = answers else {
        return json!({"outcome":{"outcome":"cancelled"}});
    };
    let mut result = Vec::new();
    for question in questions {
        let Some(value) = answers.get(&question.id) else {
            continue;
        };
        let values: Vec<&str> = match value {
            Value::Array(items) => items.iter().filter_map(Value::as_str).collect(),
            Value::String(s) => vec![s.as_str()],
            _ => Vec::new(),
        };
        let mut ids: Vec<String> = Vec::new();
        let mut typed: Vec<&str> = Vec::new();
        for value in values {
            // An option id wins over another option's label that happens to equal it.
            let picked = question
                .options
                .iter()
                .find(|option| option.value.as_deref() == Some(value))
                .or_else(|| question.options.iter().find(|option| option.label == value));
            match picked {
                Some(option) => {
                    ids.push(option.value.clone().unwrap_or_else(|| option.label.clone()));
                }
                None if !value.trim().is_empty() => typed.push(value),
                None => {}
            }
        }
        let mut entry = Map::new();
        entry.insert("questionId".into(), json!(question.id));
        entry.insert("selectedOptionIds".into(), json!(ids));
        if !typed.is_empty() {
            entry.insert("freeformText".into(), json!(typed.join("\n")));
        }
        result.push(Value::Object(entry));
    }
    json!({"outcome":{"outcome":"answered", "answers":result}})
}

pub(crate) fn request(method: &str, params: &Value) -> ExtRequest {
    match method {
        "cursor/create_plan" => {
            let markdown = text(params, &["plan", "markdown", "content"]).map(str::to_owned);
            let fallback = "Cursor proposed a plan.".to_owned();
            let summary = markdown.clone().unwrap_or_else(|| fallback.clone());
            let questions = vec![UserInputQuestion {
                id: "plan-approval".into(),
                header: "Plan review".into(),
                question: summary.clone(),
                options: vec![
                    UserInputOption {
                        label: "Accept".into(),
                        description: "Approve this plan".into(),
                        value: Some("accept".into()),
                        preview: None,
                    },
                    UserInputOption {
                        label: "Reject".into(),
                        description: "Reject this plan".into(),
                        value: Some("reject".into()),
                        preview: None,
                    },
                ],
                multi_select: Some(false),
                allow_custom_answer: Some(false),
                initial_answer: None,
                required: Some(true),
            }];
            ExtRequest::ReviewPlan {
                markdown,
                fallback,
                native_id: text(params, &["toolCallId", "requestId", "id"])
                    .unwrap_or("cursor-plan")
                    .to_owned(),
                summary,
                questions,
                answer: Box::new(|answers| {
                    let choice =
                        answers
                            .and_then(|a| a.get("plan-approval"))
                            .and_then(|v| match v {
                                Value::String(s) => Some(s.as_str()),
                                Value::Array(a) if a.len() == 1 => a[0].as_str(),
                                _ => None,
                            });
                    let outcome = match choice {
                        Some("accept" | "Accept") => "accepted",
                        Some("reject" | "Reject") => "rejected",
                        _ => "cancelled",
                    };
                    json!({"outcome":{"outcome":outcome}})
                }),
            }
        }
        "cursor/ask_question" => {
            let source = params
                .get("questions")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_else(|| vec![params.clone()]);
            let questions: Vec<UserInputQuestion> = source
                .iter()
                .enumerate()
                .map(|(index, question)| {
                    let id = text(question, &["id"])
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("question-{index}"));
                    let prompt = text(question, &["prompt", "question", "text"])
                        .unwrap_or("Cursor has a question");
                    let options = question
                        .get("options")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(|option| {
                            let label = text(option, &["label", "text", "id"])
                                .or_else(|| option.as_str())?;
                            Some(UserInputOption {
                                label: label.to_owned(),
                                description: text(option, &["description"])
                                    .unwrap_or("")
                                    .to_owned(),
                                value: Some(
                                    text(option, &["id", "value"]).unwrap_or(label).to_owned(),
                                ),
                                preview: None,
                            })
                        })
                        .collect();
                    UserInputQuestion {
                        id,
                        header: "Question".into(),
                        question: prompt.into(),
                        options,
                        multi_select: question.get("allowMultiple").and_then(Value::as_bool),
                        allow_custom_answer: None,
                        initial_answer: None,
                        required: None,
                    }
                })
                .collect();
            let summary = questions
                .first()
                .map(|q| q.question.clone())
                .unwrap_or_else(|| "Cursor has a question".into());
            let native_id = text(params, &["toolCallId", "requestId", "id"])
                .unwrap_or("cursor-question")
                .to_owned();
            let answer_questions = questions.clone();
            ExtRequest::AskUser {
                native_id,
                summary,
                questions,
                answer: Box::new(move |answers| answer(&answer_questions, answers)),
            }
        }
        _ if method.starts_with("cursor/") => ExtRequest::Respond(json!({})),
        _ => ExtRequest::Unhandled,
    }
}

/// Most todo entries one session keeps.
const MAX_TODOS: usize = 200;
/// Most sessions (the root and its subagents) with a todo list.
const MAX_TODO_SESSIONS: usize = 64;
/// Most tool calls whose session is remembered.
const MAX_TOOL_SESSIONS: usize = 1024;

type TodoList = Vec<(Option<String>, Value)>;

#[derive(Debug, Default)]
struct TodoState {
    /// Each session's list, so a `merge: true` update (only the changed todos, by id) is laid
    /// over that session's last list instead of replacing it.
    lists: Vec<(Option<String>, TodoList)>,
    /// The session each tool call was reported on: cursor-agent's todo request names its
    /// `updateTodos` tool call but no session, and a subagent's todos belong to the subagent.
    tool_sessions: std::collections::VecDeque<(String, String)>,
}

/// The todo lists of one agent process (its root session and subagents).
#[derive(Debug, Default)]
pub struct Todos(std::sync::Mutex<TodoState>);

impl Todos {
    /// Remember which session reported a tool call (`params` of a `session/update`).
    pub fn observe(&self, params: &Value) {
        let update = params.get("update");
        let kind = update.and_then(|u| text(u, &["sessionUpdate"]));
        if !matches!(kind, Some("tool_call" | "tool_call_update")) {
            return;
        }
        let (Some(session), Some(call)) = (
            text(params, &["sessionId"]),
            update.and_then(|u| text(u, &["toolCallId"])),
        ) else {
            return;
        };
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if state.tool_sessions.iter().any(|(id, _)| id == call) {
            return;
        }
        if state.tool_sessions.len() >= MAX_TOOL_SESSIONS {
            state.tool_sessions.pop_front();
        }
        state
            .tool_sessions
            .push_back((call.to_owned(), session.to_owned()));
    }
}

/// One todo as an ACP plan entry, or None for a cancelled todo (the helper drops those too,
/// apps/engine-helper/src/engines/cursor/projection.ts `updateTodos`).
fn todo_entry(todo: &Value) -> Option<Option<Value>> {
    let content = text(todo, &["content", "text", "title"]).or_else(|| todo.as_str())?;
    if content.trim().is_empty() {
        return None;
    }
    let status = match text(todo, &["status"]).unwrap_or("pending") {
        "cancelled" | "canceled" => return Some(None),
        "completed" | "done" => "completed",
        "in_progress" | "inProgress" | "running" => "in_progress",
        _ => "pending",
    };
    let priority = match text(todo, &["priority"]).unwrap_or("medium") {
        "high" => "high",
        "low" => "low",
        _ => "medium",
    };
    Some(Some(
        json!({"content":content,"status":status,"priority":priority}),
    ))
}

/// Cursor's todo update (`{toolCallId, todos: [{id, content, status}], merge}` from cursor-agent
/// 2026.09.18 `sendToolExtensionNotification`) as the session's whole todo list.
fn todo_update(params: &Value, todos: &Todos) -> Vec<FlavorEvent> {
    let Some(list) = params
        .get("todos")
        .or_else(|| params.get("entries"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut guard = todos.0.lock().unwrap_or_else(|e| e.into_inner());
    let session = text(params, &["sessionId"]).map(str::to_owned).or_else(|| {
        let call = text(params, &["toolCallId"])?;
        guard
            .tool_sessions
            .iter()
            .find(|(id, _)| id == call)
            .map(|(_, session)| session.clone())
    });
    let index = match guard.lists.iter().position(|(s, _)| *s == session) {
        Some(index) => index,
        None => {
            if guard.lists.len() >= MAX_TODO_SESSIONS {
                guard.lists.remove(0);
            }
            guard.lists.push((session.clone(), Vec::new()));
            guard.lists.len() - 1
        }
    };
    let state = &mut guard.lists[index].1;
    if params.get("merge") != Some(&Value::Bool(true)) {
        state.clear();
    }
    for todo in list {
        let Some(entry) = todo_entry(todo) else {
            continue;
        };
        let id = text(todo, &["id"]).map(str::to_owned);
        let index = id.as_ref().and_then(|id| {
            state
                .iter()
                .position(|(known, _)| known.as_ref() == Some(id))
        });
        match (entry, index) {
            (Some(entry), Some(index)) => state[index].1 = entry,
            (Some(entry), None) if state.len() < MAX_TODOS => state.push((id, entry)),
            (Some(_), None) => {}
            (None, Some(index)) => {
                state.remove(index);
            }
            (None, None) => {}
        }
    }
    let entries: Vec<Value> = state.iter().map(|(_, entry)| entry.clone()).collect();
    let mut update = json!({"update":{"sessionUpdate":"plan","entries":entries}});
    if let Some(session) = session {
        update["sessionId"] = Value::String(session);
    }
    vec![FlavorEvent::SessionUpdate(update)]
}

/// cursor-agent sends its todo list as a JSON-RPC request (the ACP SDK's `extMethod`): show it
/// and answer.
pub(crate) fn update_todos_request(params: &Value, todos: &Todos) -> ExtRequest {
    ExtRequest::RespondWithEvents {
        response: json!({}),
        events: todo_update(params, todos),
    }
}

pub(crate) fn notification(method: &str, params: &Value, todos: &Todos) -> Vec<FlavorEvent> {
    if method != "cursor/update_todos" {
        return Vec::new();
    }
    todo_update(params, todos)
}

#[cfg(test)]
#[path = "ext_tests.rs"]
mod tests;
