//! Cursor extension requests and notifications, using the shared Grok request/event pattern.
//!
//! Payloads checked against cursor-agent 2026.12.23: `cursor/create_plan` `{toolCallId, name, overview, plan,
//! todos, phases}` answered with `{outcome: "accepted" | "rejected" (reason) | "cancelled"}`,
//! `cursor/ask_question` `{toolCallId, title, questions}` answered with `"answered"`, `"skipped"` (reason) or
//! `"cancelled"`. `cursor/task` and `cursor/generate_image` follow the finished tool call they name.
use goat2_contracts::{UserInputOption, UserInputQuestion};
use goat2_engine_acp::items::ToolState;
use goat2_engine_acp::{FlavorEvent, flavor::ExtRequest};
use goat2_engine_api::tool_media::{self, PinnedRoot};
use serde_json::{Map, Value, json};
use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

/// Most questions one request may ask at once; more are skipped, which Cursor's model is told.
const MAX_QUESTIONS: usize = 20;

fn text<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|key| value.get(*key).and_then(Value::as_str))
}

/// [text] without blank values.
fn filled<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| {
        text(value, &[*key])
            .map(str::trim)
            .filter(|s| !s.is_empty())
    })
}

/// The picked and typed values of one answer.
fn values(answer: Option<&Value>) -> Vec<&str> {
    match answer {
        Some(Value::Array(items)) => items.iter().filter_map(Value::as_str).collect(),
        Some(Value::String(value)) => vec![value.as_str()],
        _ => Vec::new(),
    }
}

/// The plan to review: its text, else what Cursor sent beside it (name, overview and todos).
fn plan_markdown(params: &Value) -> Option<String> {
    if let Some(plan) = filled(params, &["plan", "markdown", "content"]) {
        return Some(plan.to_owned());
    }
    let todos: Vec<String> = params
        .get("todos")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|todo| {
            let content = filled(todo, &["content", "text", "title"])?;
            match text(todo, &["status"]) {
                Some("cancelled" | "canceled") => None,
                Some("completed" | "done") => Some(format!("- [x] {content}")),
                _ => Some(format!("- [ ] {content}")),
            }
        })
        .collect();
    let overview = filled(params, &["overview"]);
    if overview.is_none() && todos.is_empty() {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    parts.extend(filled(params, &["name"]).map(|name| format!("# {name}")));
    parts.extend(overview.map(str::to_owned));
    parts.extend((!todos.is_empty()).then(|| todos.join("\n")));
    Some(parts.join("\n\n"))
}

/// The review's answer in Cursor's envelope. Text typed instead of a choice, or beside "Reject",
/// is why the plan is not taken as it is; only the "Accept" choice accepts it.
fn plan_outcome(answers: Option<&Map<String, Value>>) -> Value {
    let values = values(answers.and_then(|answers| answers.get("plan-approval")));
    let is = |choice: &str| values.iter().any(|v| v.trim().eq_ignore_ascii_case(choice));
    if is("accept") && !is("reject") {
        return json!({"outcome":{"outcome":"accepted"}});
    }
    let reason: Vec<&str> = values
        .iter()
        .map(|value| value.trim())
        .filter(|value| {
            !value.is_empty()
                && !value.eq_ignore_ascii_case("accept")
                && !value.eq_ignore_ascii_case("reject")
        })
        .collect();
    if !reason.is_empty() {
        json!({"outcome":{"outcome":"rejected","reason":reason.join("\n")}})
    } else if is("reject") {
        json!({"outcome":{"outcome":"rejected"}})
    } else {
        json!({"outcome":{"outcome":"cancelled"}})
    }
}

/// The option id of "Skip" in a question cursor-agent asks through `session/request_permission`.
const SKIP_OPTION: &str = "__ask_question_skip__";
/// The id of that question in GOAT's form.
const PERMISSION_QUESTION: &str = "permission-question";

/// A question sent as a permission request: when `cursor/ask_question` fails, cursor-agent asks each
/// question that way, with every choice an `allow_once` option and `__ask_question_skip__` as the
/// refusal. Read as a permission, full access and auto would pick the first choice for the person.
/// None for a real permission request.
pub(crate) fn permission_question(request: &Value) -> Option<ExtRequest> {
    let selected = |id: &str| json!({"outcome":{"outcome":"selected","optionId":id}});
    let offered = request.get("options")?.as_array()?;
    let id_of = |option: &Value| text(option, &["optionId"]).map(str::to_owned);
    if !offered
        .iter()
        .any(|o| id_of(o).as_deref() == Some(SKIP_OPTION))
    {
        return None;
    }
    let options: Vec<UserInputOption> = offered
        .iter()
        .filter_map(|option| {
            let id = id_of(option).filter(|id| id != SKIP_OPTION)?;
            Some(UserInputOption {
                label: filled(option, &["name"]).unwrap_or(&id).to_owned(),
                description: String::new(),
                value: Some(id),
                preview: None,
            })
        })
        .collect();
    if options.is_empty() {
        return Some(ExtRequest::Respond(selected(SKIP_OPTION)));
    }
    let call = request.get("toolCall").unwrap_or(&Value::Null);
    let title = filled(call, &["title"]);
    let prompt = call
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find_map(|block| filled(block.get("content")?, &["text"]));
    let question = prompt.or(title).unwrap_or("Cursor has a question");
    let questions = vec![UserInputQuestion {
        id: PERMISSION_QUESTION.into(),
        header: title
            .filter(|title| *title != question)
            .unwrap_or("Question")
            .to_owned(),
        question: question.to_owned(),
        options: options.clone(),
        multi_select: Some(false),
        // The reply can only name an option.
        allow_custom_answer: Some(false),
        initial_answer: None,
        required: Some(false),
    }];
    Some(ExtRequest::AskUser {
        native_id: text(call, &["toolCallId"])
            .unwrap_or("cursor-question")
            .to_owned(),
        summary: question.to_owned(),
        questions,
        answer: Box::new(move |answers| {
            let cancelled = json!({"outcome":{"outcome":"cancelled"}});
            let Some(answers) = answers else {
                return cancelled;
            };
            let picked = values(answers.get(PERMISSION_QUESTION));
            let Some(picked) = picked.iter().find(|value| !value.trim().is_empty()) else {
                return selected(SKIP_OPTION);
            };
            options
                .iter()
                .find(|option| option.value.as_deref() == Some(*picked))
                .or_else(|| options.iter().find(|option| option.label == *picked))
                .and_then(|option| option.value.as_deref())
                .map_or(cancelled, selected)
        }),
    })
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
        let values = values(Some(value));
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
            let markdown = plan_markdown(params);
            let fallback = "Cursor proposed a plan.".to_owned();
            let summary = markdown.clone().unwrap_or_else(|| fallback.clone());
            let questions = vec![UserInputQuestion {
                id: "plan-approval".into(),
                header: filled(params, &["name"])
                    .unwrap_or("Plan review")
                    .to_owned(),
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
                // What to change, sent to Cursor as the reason of a rejection.
                allow_custom_answer: Some(true),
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
                answer: Box::new(plan_outcome),
            }
        }
        "cursor/ask_question" => {
            let source = params
                .get("questions")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_else(|| vec![params.clone()]);
            if source.len() > MAX_QUESTIONS {
                return ExtRequest::Respond(
                    json!({"outcome":{"outcome":"skipped","reason":"too many questions"}}),
                );
            }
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
                        header: filled(question, &["header"])
                            .or_else(|| filled(params, &["title"]))
                            .unwrap_or("Question")
                            .to_owned(),
                        question: prompt.into(),
                        options,
                        multi_select: question.get("allowMultiple").and_then(Value::as_bool),
                        allow_custom_answer: Some(true),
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
    tool_sessions: VecDeque<(String, String)>,
}

/// The todo lists of one agent process (its root session and subagents).
#[derive(Debug, Default)]
pub struct Todos(std::sync::Mutex<TodoState>);

impl Todos {
    /// The session that reported tool call `call`.
    fn session_of(&self, call: &str) -> Option<String> {
        let state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        state
            .tool_sessions
            .iter()
            .find(|(id, _)| id == call)
            .map(|(_, session)| session.clone())
    }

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

/// `cursor/task`: what Cursor adds once a task call has finished, laid over that call's input so that
/// its subagent gets the model. Only for a call that was seen: the update must never start one.
pub(crate) fn task_request(params: &Value, todos: &Todos) -> ExtRequest {
    let call = filled(params, &["toolCallId"]);
    let events = call
        .and_then(|call| Some((call, todos.session_of(call)?)))
        .map(|(call, session)| {
            let mut input = Map::new();
            input.insert("_toolName".into(), json!("task"));
            for key in ["prompt", "description", "subagentType", "model"] {
                if let Some(value) = params.get(key).filter(|value| !value.is_null()) {
                    input.insert(key.into(), value.clone());
                }
            }
            FlavorEvent::SessionUpdate(json!({"sessionId":session,"update":{
                "sessionUpdate":"tool_call_update","toolCallId":call,"rawInput":input}}))
        })
        .into_iter()
        .collect();
    ExtRequest::RespondWithEvents {
        response: json!({}),
        events,
    }
}

/// Most image calls remembered at once.
const MAX_IMAGE_CALLS: usize = 256;

/// The image calls of a session's process. The finished call names only a file name; where the file
/// was saved follows in `cursor/generate_image`, so the call's completion waits for that request (or
/// for the end of the turn, which completes what is left open).
#[derive(Debug, Default)]
pub struct Images(Mutex<VecDeque<String>>);

fn is_image_call(input: Option<&Value>) -> bool {
    input.and_then(|input| text(input, &["_toolName"])) == Some("generateImage")
}

impl Images {
    /// Hold back the completion of an image call.
    pub fn hold(&self, params: &mut Value) {
        let Some(update) = params.get_mut("update").and_then(Value::as_object_mut) else {
            return;
        };
        if !matches!(
            update.get("sessionUpdate").and_then(Value::as_str),
            Some("tool_call" | "tool_call_update")
        ) {
            return;
        }
        let Some(call) = update.get("toolCallId").and_then(Value::as_str) else {
            return;
        };
        let mut calls = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if is_image_call(update.get("rawInput")) && !calls.iter().any(|known| known == call) {
            if calls.len() >= MAX_IMAGE_CALLS {
                calls.pop_front();
            }
            calls.push_back(call.to_owned());
        }
        if update.get("status").and_then(Value::as_str) == Some("completed")
            && calls.iter().any(|known| known == call)
        {
            update.insert("status".into(), json!("in_progress"));
        }
    }

    /// `cursor/generate_image`: complete the held call with the path of its file.
    pub(crate) fn request(&self, params: &Value, todos: &Todos) -> ExtRequest {
        let held = filled(params, &["toolCallId"]).filter(|call| {
            let mut calls = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            let at = calls.iter().position(|known| known == call);
            at.and_then(|at| calls.remove(at)).is_some()
        });
        let events = held
            .and_then(|call| Some((call, todos.session_of(call)?)))
            .map(|(call, session)| {
                let mut update = json!({"sessionUpdate":"tool_call_update","toolCallId":call,
                    "status":"completed"});
                if let Some(path) = filled(params, &["filePath"]) {
                    update["rawOutput"] = json!({"filePath":path});
                }
                FlavorEvent::SessionUpdate(json!({"sessionId":session,"update":update}))
            })
            .into_iter()
            .collect();
        ExtRequest::RespondWithEvents {
            response: json!({}),
            events,
        }
    }
}

/// The image a finished `generateImage` call saved, when it lies in the session's pinned workspace.
pub(crate) fn generated_image(
    tool: &ToolState,
    workspace: Option<(&Path, &PinnedRoot)>,
) -> Vec<Value> {
    let Some((written, root)) = workspace else {
        return Vec::new();
    };
    if tool.status.as_deref() != Some("completed") || !is_image_call(tool.raw_input.as_ref()) {
        return Vec::new();
    }
    let path = tool
        .raw_output
        .as_ref()
        .and_then(|output| filled(output, &["filePath", "path"]))
        .or_else(|| filled(tool.raw_input.as_ref()?, &["filename"]));
    path.and_then(|path| {
        tool_media::image_block_below(written, root, path, tool_media::MAX_IMAGE_BYTES)
    })
    .map(|(block, _)| block)
    .into_iter()
    .collect()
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
