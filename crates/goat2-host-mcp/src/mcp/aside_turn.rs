//! Which Aside turn a call belongs to, and the tool list Aside keeps.
//!
//! An agent that Aside runs for GOAT names its turn in the top-level `goatTurn` argument
//! ([goat2_engine_api::goat_turn]). The argument is taken out here, before anything else reads the arguments. A call
//! without it is an outside client's. A call with an id that names no running turn runs nothing.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::http::{HeaderMap, HeaderValue};
use goat2_contracts::tool_output::compact_tool_output;
use goat2_engine_api::goat_turn::{GOAT_TURN_KEY, without_goat_turns};
use goat2_host_ports::mcp::aside_answers::AsideAnswer;
use rmcp::model::CallToolResult;
use serde_json::{Map, Value, json};

use super::http::is_from_this_computer;
use super::{McpGrant, McpHost, SurfaceResult, entry, resolve_call_args};
use crate::api::{AsideTurnMatch, ErrorCode};

/// The tools that show the argument in Aside's list. Every tool takes it.
const TOOLS_WITH_TURN: &[&str] = &["surface.call", "surface.describe", "code.run", "screen.run"];

/// How Aside names itself in `initialize`.
const ASIDE_CLIENT: &str = "aside-browser";
const SESSION_HEADER: &str = "mcp-session-id";
/// Starts the session id of a connection Aside opened. The host keeps nothing about it, so it counts after a restart
/// too. It only picks the tool list.
const ASIDE_SESSION: &str = "goat-aside-";

const RAN_OUTSIDE: &str = "GOAT note: this call named no goatTurn, so it ran as a client outside GOAT threads. If your \
     current message gives a goatTurn, pass it as the top-level goatTurn argument of every GOAT tool call.";
const NOT_ALLOWED: &str = "GOAT note: this call ran as a client outside GOAT threads. Its token or its account may not act \
     as the GOAT thread of the goatTurn it named.";

/// Code or text that needed an id must not fail in silence.
pub(super) const TAKEN_OUT: &str = "GOAT note: a goatTurn inside the arguments was replaced by a turnref- name, which calls \
     nothing. It belongs only in the top-level goatTurn argument. Calls inside goat_run code already run as the thread \
     of the call and need none. GOAT threads and tasks get their own.";

/// Says in the answer of a read that the file holds something else than the text shown. Saving that text is refused.
pub(super) fn note_hidden_text(path: &str, value: &mut Value) {
    if path == "workspace.read"
        && let Some(contents) = value["contents"].as_str()
        && without_goat_turns(contents) != contents
    {
        value["note"] = json!(
            "[goatTurn] stands for text of the file that has the form of a goatTurn. workspace.write refuses to save it so."
        );
    }
}

/// Who a call acts as, and what its answer tells the caller about that.
pub(super) struct CallAs {
    pub(super) grant: McpGrant,
    pub(super) note: Option<&'static str>,
}

/// Aside's own connection may do nothing by itself, not even read.
const NAME_THE_TURN: &str = "This connection acts only for a GOAT turn: put the goatTurn of the most recent GOAT message next to path \
     and args. Nothing was run.";
const NOT_SHARED: &str =
    "The person turned off sharing the active GOAT thread with Aside. Nothing was run.";

fn not_running(message: &str) -> Box<SurfaceResult> {
    Box::new(SurfaceResult::err(
        ErrorCode::InvalidRequest,
        "goat_turn_invalid",
        message,
        false,
    ))
}

/// Takes `goatTurn` out of the arguments and answers who the call acts as. Err: the call runs nothing.
pub(super) fn call_as(
    host: &dyn McpHost,
    grant: McpGrant,
    tool: &str,
    args: &mut Map<String, Value>,
    headers: &HeaderMap,
) -> Result<CallAs, Box<SurfaceResult>> {
    let named = args.remove(GOAT_TURN_KEY);
    // A thread's own token says who calls.
    let Some(client) = grant.client.clone() else {
        return Ok(CallAs { grant, note: None });
    };
    let local = is_from_this_computer(headers);
    if is_misplaced(tool, args) {
        return Err(not_running(
            "goatTurn belongs next to path and args, not inside args. Nothing was run.",
        ));
    }
    let is_connection = client.is_aside_connection();
    let Some(named) = named else {
        if is_connection {
            return Err(not_running(NAME_THE_TURN));
        }
        let note = (local && host.aside_turn_open_to(&client) && is_write(tool, args))
            .then_some(RAN_OUTSIDE);
        return Ok(CallAs { grant, note });
    };
    let found = named.as_str().map_or(AsideTurnMatch::NotRunning, |id| {
        host.aside_turn_grant(&client, id)
    });
    match found {
        AsideTurnMatch::Thread(thread) if local => Ok(CallAs {
            grant: *thread,
            note: None,
        }),
        AsideTurnMatch::Thread(_) | AsideTurnMatch::NotAllowed if is_connection => {
            Err(not_running(NOT_SHARED))
        }
        AsideTurnMatch::Thread(_) | AsideTurnMatch::NotAllowed => Ok(CallAs {
            note: is_write(tool, args).then_some(NOT_ALLOWED),
            grant,
        }),
        AsideTurnMatch::NotRunning => Err(not_running(
            "This goatTurn names no running turn. Nothing was run. Use only the goatTurn from the most recent message.",
        )),
    }
}

/// Keeps what a call of an Aside turn was answered ([goat2_host_ports::mcp::aside_answers]).
pub(super) fn note_answer(
    host: &dyn McpHost,
    grant: &McpGrant,
    tool: &str,
    path: String,
    answer: &CallToolResult,
) {
    let text = answer.content.first().and_then(|block| block.as_text());
    let (Some(turn), Some(text)) = (&grant.aside_turn, text) else {
        return;
    };
    let output =
        json!({ "content": [{ "type": "text", "text": text.text }], "isError": answer.is_error });
    let answer = AsideAnswer {
        thread: grant.thread_id.clone(),
        run: turn.run_id.clone(),
        tool: tool.to_owned(),
        path,
        text: text.text.clone(),
        meta: compact_tool_output(Some(&output)),
    };
    host.note_aside_answer(turn, answer);
}

fn is_write(tool: &str, args: &Map<String, Value>) -> bool {
    let called = entry(tool).and_then(|called| {
        if called["path"] != "surface.call" {
            return Some(called);
        }
        let (path, _) = resolve_call_args(&Value::Object(args.clone())).ok()?;
        entry(&path)
    });
    called.is_some_and(|called| called["effect"] != "read")
}

/// The id sits in the arguments of the called path, where nothing would read it.
fn is_misplaced(tool: &str, args: &Map<String, Value>) -> bool {
    ["args", "arguments", "input"]
        .iter()
        .filter(|_| entry(tool).is_some_and(|called| called["path"] == "surface.call"))
        .any(|key| {
            args.get(*key)
                .is_some_and(|args| args.get(GOAT_TURN_KEY).is_some())
        })
}

/// Adds the argument to a tool of Aside's list.
pub(super) fn show_argument(tool: &mut rmcp::model::Tool) {
    let shown = entry(tool.name.as_ref())
        .and_then(|e| e["path"].as_str())
        .is_some_and(|path| TOOLS_WITH_TURN.contains(&path));
    if !shown {
        return;
    }
    let mut schema = (*tool.input_schema).clone();
    let properties = schema.entry("properties").or_insert_with(|| json!({}));
    if let Some(properties) = properties.as_object_mut() {
        let description = "Which GOAT turn makes this call. If GOAT gave a goatTurn value in the current message, pass \
             that value unchanged. Otherwise leave this out.";
        properties.insert(
            GOAT_TURN_KEY.to_owned(),
            json!({ "type": "string", "description": description }),
        );
    }
    tool.input_schema = Arc::new(schema);
}

/// Set by `initialize` when Aside opens the connection, and read by the HTTP layer when it answers.
#[derive(Clone, Default)]
pub(super) struct OpenedByAside(Arc<AtomicBool>);

impl OpenedByAside {
    pub(super) fn note(&self, client_name: &str) {
        self.0.store(client_name == ASIDE_CLIENT, Ordering::Release);
    }

    /// Gives the connection its session id, which Aside sends with every later request.
    pub(super) fn mark(&self, answer: &mut HeaderMap) {
        if self.0.load(Ordering::Acquire) {
            let id = format!("{ASIDE_SESSION}{}", uuid::Uuid::new_v4().simple());
            if let Ok(id) = HeaderValue::from_str(&id) {
                answer.insert(SESSION_HEADER, id);
            }
        }
    }
}

/// Whether Aside opened the connection of this request. A client may claim it: it only gets another tool list.
pub(super) fn is_opened_by_aside(headers: &HeaderMap) -> bool {
    let session = headers.get(SESSION_HEADER).and_then(|id| id.to_str().ok());
    session.is_some_and(|id| id.starts_with(ASIDE_SESSION))
}
