//! The tools each external server listed last. A call is checked against them before it leaves, and a tool whose schema
//! no model can use is left out alone.

use std::collections::HashMap;
use std::sync::Mutex;

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use goat2_acp_mcp_bridge::tool_preflight::{self, INVALID_PARAMS, Refusal, ToolIndex};
use goat2_contracts::oauth_storage_key;
use serde_json::{Value, json};

use super::McpOAuthBroker;
use super::gateway::refusal;
use super::message_filter::{EventReader, event_data};
use super::refusal_text::server_label;

/// Accounts whose lists are kept. Past them all are forgotten, and a call is unchecked until the next list.
const MAX_LISTS: usize = 256;

/// By storage key: the address that sent the list, and the list.
#[derive(Default)]
pub(super) struct ToolLists(Mutex<HashMap<String, (String, ToolIndex)>>);

/// The server a list or a call belongs to.
#[derive(Clone, Copy)]
pub(super) struct ListOf<'a> {
    pub(super) server: &'a str,
    pub(super) account_id: Option<&'a str>,
    pub(super) url: &'a str,
}

impl ToolLists {
    fn with<T>(&self, of: ListOf<'_>, read: impl FnOnce(&ToolIndex) -> T) -> T {
        let lists = self.0.lock().unwrap_or_else(|e| e.into_inner());
        match lists.get(&oauth_storage_key(of.server, of.account_id)) {
            Some((url, index)) if url == of.url => read(index),
            _ => read(&ToolIndex::default()),
        }
    }
}

impl McpOAuthBroker {
    /// Takes one page of a server's full tool list and leaves unusable tools out of it. Whether it changed.
    pub(super) fn ingest_tools(&self, of: ListOf<'_>, page: &mut Value, first_page: bool) -> bool {
        if !page.get("tools").is_some_and(Value::is_array) {
            return false;
        }
        let left_out = {
            let mut lists = self.tool_lists.0.lock().unwrap_or_else(|e| e.into_inner());
            let key = oauth_storage_key(of.server, of.account_id);
            if lists.len() >= MAX_LISTS && !lists.contains_key(&key) {
                lists.clear();
            }
            let (url, index) = lists.entry(key).or_default();
            if url != of.url {
                *url = of.url.to_owned();
                index.clear();
            }
            tool_preflight::ingest_page(index, page, first_page)
        };
        for tool in &left_out {
            let details = tool.details();
            tracing::warn!(server = %server_label(of.server), %details, "an MCP tool with an impossible input schema was left out");
            super::session_loss::publish(of.server, details);
        }
        !left_out.is_empty()
    }

    /// The server says that its list changed: no call is checked against the old one.
    pub(super) fn forget_tools(&self, of: ListOf<'_>) {
        let mut lists = self.tool_lists.0.lock().unwrap_or_else(|e| e.into_inner());
        lists.remove(&oauth_storage_key(of.server, of.account_id));
    }

    /// Takes GOAT's own keys out of the calls in message. Whether it changed.
    pub(super) fn strip_internal_arguments(&self, of: ListOf<'_>, message: &mut Value) -> bool {
        self.tool_lists
            .with(of, |index| index.strip_internal(message))
    }

    /// The answers to a message with a call the server is certain to refuse, None when it may leave. A batch goes out
    /// whole or not at all.
    pub(super) fn refused_calls(&self, of: ListOf<'_>, message: &Value) -> Option<Refused> {
        let items = match message {
            Value::Array(items) => items.as_slice(),
            item => std::slice::from_ref(item),
        };
        let refusals: Vec<Option<Refusal>> = self.tool_lists.with(of, |index| {
            items.iter().map(|item| index.check(item).err()).collect()
        });
        let first = refusals.iter().flatten().next()?.message();
        let answers = items
            .iter()
            .zip(refusals)
            .filter_map(|(item, refusal)| {
                let id = item.get("id").filter(|id| !id.is_null())?.clone();
                Some(match refusal {
                    Some(refusal) => refusal.answer(id),
                    None => held_back(id),
                })
            })
            .collect();
        Some(Refused {
            answers,
            batch: message.is_array(),
            first,
        })
    }

    /// What to answer when message leaves and no answer comes back. None when a second try does no harm.
    pub(super) fn lost_call(&self, of: ListOf<'_>, message: Option<&Value>) -> Option<LostCall> {
        let message = message?;
        let changes = self
            .tool_lists
            .with(of, |index| index.changes_something(message));
        changes.then(|| LostCall {
            server: server_label(of.server).into_owned(),
            ids: super::message_filter::requests_in(Some(message)),
            batch: message.is_array(),
        })
    }
}

fn held_back(id: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {
        "code": INVALID_PARAMS,
        "message": "Nothing was sent, because another call of this batch has wrong arguments.",
        "data": {"reason": "batch_not_sent", "nothingSent": true}}})
}

/// JSON-RPC answers as one response body: the array of a batch, or the one.
fn as_body(mut answers: Vec<Value>, batch: bool) -> Option<Value> {
    if answers.is_empty() {
        return None;
    }
    Some(if batch {
        Value::Array(answers)
    } else {
        answers.swap_remove(0)
    })
}

fn answered(body: Value) -> Response {
    let mut resp = (StatusCode::OK, axum::Json(body)).into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

/// Calls that were not sent.
pub(super) struct Refused {
    answers: Vec<Value>,
    batch: bool,
    first: String,
}

impl Refused {
    /// The JSON-RPC answer, or in words when nobody waits for one.
    pub(super) fn body(self) -> Result<Value, String> {
        as_body(self.answers, self.batch).ok_or(self.first)
    }

    pub(super) fn response(self) -> Response {
        match self.body() {
            Ok(body) => answered(body),
            Err(message) => refusal(StatusCode::BAD_REQUEST, "invalid_arguments", message),
        }
    }
}

/// A call that left and may have run. GOAT never sends it again by itself.
#[derive(Clone)]
pub(super) struct LostCall {
    server: String,
    ids: Vec<Value>,
    batch: bool,
}

impl LostCall {
    pub(super) fn message(&self) -> String {
        format!(
            "No whole answer came from the MCP server '{}'. The call may have run and was not sent again. Check its effect first.",
            self.server
        )
    }

    /// The JSON-RPC answer, or in words when nobody waits for one.
    pub(super) fn body(&self) -> Result<Value, String> {
        let answers = self.ids.iter().map(|id| self.answer(id)).collect();
        as_body(answers, self.batch).ok_or_else(|| self.message())
    }

    /// The answer to one request of the call.
    pub(super) fn answer(&self, id: &Value) -> Value {
        json!({"jsonrpc": "2.0", "id": id, "error": {
            "code": -32603,
            "message": self.message(),
            "data": {"reason": "unknown_outcome", "server": self.server, "mayHaveStarted": true}}})
    }

    /// The body of an answer, JSON or an event stream, with an answer to every request of the call: those in text, and
    /// the unknown outcome for the others. None when text has them all as JSON already.
    pub(super) fn complete(&self, text: &str) -> Result<Option<Value>, String> {
        if self.ids.is_empty() {
            return Ok(None);
        }
        let json = serde_json::from_str::<Value>(text).ok();
        let whole = json.is_some();
        let messages = match json {
            Some(message) => vec![message],
            None => {
                let mut events = EventReader::default();
                events.push(text);
                let mut found: Vec<String> = std::iter::from_fn(|| events.next_event()).collect();
                found.push(events.rest());
                let read = |event: &String| serde_json::from_str(&event_data(event)?).ok();
                found.iter().filter_map(read).collect()
            }
        };
        let items: Vec<Value> = messages
            .into_iter()
            .flat_map(|message| match message {
                Value::Array(items) => items,
                item => vec![item],
            })
            .collect();
        // The server refused the request as a whole and could not name it.
        let refused = items.iter().find_map(|item| {
            let unnamed = item.get("id").is_none_or(Value::is_null) && item.get("method").is_none();
            item.get("error").filter(|_| unnamed).cloned()
        });
        let answers =
            |item: &Value, id: &Value| item.get("method").is_none() && item.get("id") == Some(id);
        let missing: Vec<Value> = self
            .ids
            .iter()
            .filter(|id| !items.iter().any(|item| answers(item, id)))
            .map(|id| match &refused {
                Some(error) => json!({"jsonrpc": "2.0", "id": id, "error": error}),
                None => self.answer(id),
            })
            .collect();
        if whole && missing.is_empty() {
            return Ok(None);
        }
        let mut out: Vec<Value> = items
            .into_iter()
            .filter(|item| {
                // Of a stream only the answers are left, since nobody can answer its requests any more.
                let asks = whole && item.get("method").is_some();
                asks || self.ids.iter().any(|id| answers(item, id))
            })
            .collect();
        out.extend(missing);
        let batch = self.batch || out.len() > 1;
        as_body(out, batch).map(Some).ok_or_else(|| self.message())
    }

    pub(super) fn response(&self) -> Response {
        match self.body() {
            Ok(body) => answered(body),
            Err(message) => refusal(StatusCode::BAD_GATEWAY, "unknown_outcome", message),
        }
    }
}

/// Whether a request that failed with error may have reached the server.
pub(super) fn may_have_arrived(error: &reqwest::Error) -> bool {
    !error.is_connect() && !error.is_builder()
}
