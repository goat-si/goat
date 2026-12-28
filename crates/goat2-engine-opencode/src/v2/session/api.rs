//! The OpenCode 2 HTTP routes the session calls, with the SDK's success and declared statuses.
//!
//! What `@opencode/client@2.0.28` (`dist/chunks/*ecs5ftka.js` `make6`) did for the helper's
//! session (`apps/engine-helper/src/engines/opencode2/session.ts`): each operation expects one exact
//! success status; a declared error status turns the answer's JSON body into an error that carries
//! the body's `_tag` (`declared()`), any other status is a `ClientError` "UnexpectedStatus", a
//! non-JSON answer is "UnsupportedContentType" and an empty or unparsable one "MalformedResponse".
//! Object query values flatten to `key[child]=value` (`appendQuery`), so a location is
//! `location[directory]=<cwd>`. Errors never print a body: it can quote a prompt or a path.

use serde_json::{Value, json};

use crate::runtime::http::{Http, HttpError, Reply, Request};

/// Error tags the TS session treats as a clear refusal (`session.ts:31` `clearRejections`).
const CLEAR_REJECTIONS: [&str; 6] = [
    "InvalidRequestError",
    "CommandExecutionError",
    "ConflictError",
    "UnauthorizedError",
    "CommandNotFoundError",
    "SkillNotFoundError",
];

/// Why an operation failed, shaped like the SDK's errors. `Debug` never prints a body.
#[derive(Clone)]
pub(crate) enum ApiError {
    /// A declared error status with its JSON body (`declared()`: the body's `_tag` names it).
    Declared { status: u16, body: Value },
    /// `ClientError` "UnexpectedStatus".
    Unexpected { status: u16 },
    /// `ClientError` "UnsupportedContentType".
    UnsupportedContentType,
    /// `ClientError` "MalformedResponse".
    Malformed,
    /// `ClientError` "Transport" (the request did not complete).
    Transport,
    /// The session's bound or shutdown ended the wait (`bounded`).
    Cancelled,
}

impl std::fmt::Debug for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Declared { status, body } => f
                .debug_struct("Declared")
                .field("status", status)
                .field("tag", &tag_of(body))
                .finish(),
            Self::Unexpected { status } => f
                .debug_struct("Unexpected")
                .field("status", status)
                .finish(),
            Self::UnsupportedContentType => f.write_str("UnsupportedContentType"),
            Self::Malformed => f.write_str("Malformed"),
            Self::Transport => f.write_str("Transport"),
            Self::Cancelled => f.write_str("Cancelled"),
        }
    }
}

impl From<super::super::timing::Cancelled> for ApiError {
    fn from(_: super::super::timing::Cancelled) -> Self {
        Self::Cancelled
    }
}

/// The error name a declared body gives (`_tag`, else an own `name` field).
fn tag_of(body: &Value) -> Option<&str> {
    body.get("_tag")
        .and_then(Value::as_str)
        .or_else(|| body.get("name").and_then(Value::as_str))
}

impl ApiError {
    /// `session.ts:32-36` `rejected`: the server clearly refused (nothing was admitted).
    pub(crate) fn rejected(&self) -> bool {
        match self {
            Self::Declared { body, .. } => {
                tag_of(body).is_some_and(|tag| CLEAR_REJECTIONS.contains(&tag))
            }
            _ => false,
        }
    }

    /// The command itself refused what it was asked; it changed nothing.
    pub(crate) fn command_refused(&self) -> bool {
        matches!(self, Self::Declared { body, .. } if tag_of(body) == Some("CommandExecutionError"))
    }

    /// `goatEntry.ts:21-31` `isMissingEntryEndpoint`: the server answered without an instructions
    /// entry endpoint (a non-JSON or malformed answer, an undeclared 404/405/501, or a declared
    /// answer whose body carries no OpenCode error tag).
    pub(crate) fn missing_entry_endpoint(&self) -> bool {
        match self {
            Self::UnsupportedContentType | Self::Malformed => true,
            Self::Unexpected { status } => matches!(status, 404 | 405 | 501),
            Self::Declared { body, .. } => {
                body.get("_tag").is_none()
                    && body
                        .get("name")
                        .is_none_or(|name| name.as_str() == Some("Error"))
            }
            Self::Transport | Self::Cancelled => false,
        }
    }

    /// `session.ts:972`: the server says the session form `key` no longer exists.
    pub(crate) fn form_not_found(&self, key: &str) -> bool {
        matches!(self, Self::Declared { body, .. }
            if body.get("_tag").and_then(Value::as_str) == Some("FormNotFoundError")
                && body.get("id").and_then(Value::as_str) == Some(key))
    }
}

/// One operation's descriptor (the SDK's `successStatus`, `declaredStatuses`, `empty`).
struct Op {
    request: Request,
    success: u16,
    declared: &'static [u16],
    empty: bool,
}

/// `json()`: a JSON media type (or `+json`), non-empty, parsable.
fn json_body(reply: &Reply) -> Result<Value, ApiError> {
    let json_type = reply
        .content_type
        .as_deref()
        .is_some_and(|kind| kind == "application/json" || kind.contains("+json"));
    if !json_type {
        return Err(ApiError::UnsupportedContentType);
    }
    if reply.body.is_empty() {
        return Err(ApiError::Malformed);
    }
    serde_json::from_slice(&reply.body).map_err(|_| ApiError::Malformed)
}

/// `value.data` of a wrapped answer (`Value::Null` when absent).
fn data(value: Value) -> Value {
    match value {
        Value::Object(mut object) => object.remove("data").unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

fn segment(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

const D_400_401: &[u16] = &[400, 401];
const D_404: &[u16] = &[400, 401, 404];
const D_409: &[u16] = &[400, 401, 404, 409];
const D_413: &[u16] = &[400, 401, 404, 413];
const D_500: &[u16] = &[400, 401, 404, 500];
const D_503: &[u16] = &[400, 401, 404, 503];

/// The OpenCode 2 routes one session uses, bound to its server.
#[derive(Clone, Debug)]
pub(crate) struct Api {
    http: Http,
}

impl Api {
    pub(crate) fn new(http: Http) -> Self {
        Self { http }
    }

    async fn run(&self, op: Op) -> Result<Value, ApiError> {
        let reply = self
            .http
            .send(op.request)
            .await
            .map_err(|error| match error {
                HttpError::Timeout => ApiError::Cancelled,
                _ => ApiError::Transport,
            })?;
        if reply.status != op.success {
            if op.declared.contains(&reply.status) {
                return Err(ApiError::Declared {
                    status: reply.status,
                    body: json_body(&reply)?,
                });
            }
            return Err(ApiError::Unexpected {
                status: reply.status,
            });
        }
        if op.empty {
            return Ok(Value::Null);
        }
        json_body(&reply)
    }

    fn session_path(id: &str, rest: &str) -> String {
        format!("/api/session/{}{rest}", segment(id))
    }

    /// `model.list({location: {directory}})` (the whole answer; the catalog is its `data`).
    pub(crate) async fn model_list(&self, directory: &str) -> Result<Value, ApiError> {
        let request = Request::get("/api/model").query("location[directory]", directory);
        self.run(Op {
            request,
            success: 200,
            declared: D_503,
            empty: false,
        })
        .await
    }

    /// `session.create(...)` -> `data`.
    pub(crate) async fn session_create(&self, body: Value) -> Result<Value, ApiError> {
        let request = Request::post("/api/session").json(body);
        self.run(Op {
            request,
            success: 200,
            declared: D_404,
            empty: false,
        })
        .await
        .map(data)
    }

    /// `session.get({sessionID})` -> `data`.
    pub(crate) async fn session_get(&self, id: &str) -> Result<Value, ApiError> {
        let request = Request::get(Self::session_path(id, ""));
        self.run(Op {
            request,
            success: 200,
            declared: D_404,
            empty: false,
        })
        .await
        .map(data)
    }

    /// `session.active()` -> `data` (a record keyed by running session id).
    pub(crate) async fn session_active(&self) -> Result<Value, ApiError> {
        let request = Request::get("/api/session/active");
        self.run(Op {
            request,
            success: 200,
            declared: D_400_401,
            empty: false,
        })
        .await
        .map(data)
    }

    /// `session.update({sessionID, permissions})`.
    pub(crate) async fn session_update(
        &self,
        id: &str,
        permissions: Value,
    ) -> Result<(), ApiError> {
        let request =
            Request::patch(Self::session_path(id, "")).json(json!({ "permissions": permissions }));
        self.run(Op {
            request,
            success: 204,
            declared: D_404,
            empty: true,
        })
        .await
        .map(drop)
    }

    /// `session.move({sessionID, directory})`.
    pub(crate) async fn session_move(&self, id: &str, directory: &str) -> Result<(), ApiError> {
        let request =
            Request::post(Self::session_path(id, "/move")).json(json!({ "directory": directory }));
        self.run(Op {
            request,
            success: 204,
            declared: D_404,
            empty: true,
        })
        .await
        .map(drop)
    }

    /// `session.fork({sessionID, before})` -> `data`, the new session. `before` is the first message left out.
    pub(crate) async fn session_fork(
        &self,
        id: &str,
        before: Option<&str>,
    ) -> Result<Value, ApiError> {
        let body = before.map_or_else(|| json!({}), |before| json!({ "before": before }));
        let request = Request::post(Self::session_path(id, "/fork")).json(body);
        self.run(Op {
            request,
            success: 200,
            declared: D_404,
            empty: false,
        })
        .await
        .map(data)
    }

    /// `session.remove({sessionID})`.
    pub(crate) async fn session_remove(&self, id: &str) -> Result<(), ApiError> {
        let request = Request::delete(Self::session_path(id, ""));
        self.run(Op {
            request,
            success: 204,
            declared: D_404,
            empty: true,
        })
        .await
        .map(drop)
    }

    /// `session.switchModel({sessionID, model})`.
    pub(crate) async fn session_switch_model(
        &self,
        id: &str,
        model: Value,
    ) -> Result<(), ApiError> {
        let request =
            Request::post(Self::session_path(id, "/model")).json(json!({ "model": model }));
        self.run(Op {
            request,
            success: 204,
            declared: D_404,
            empty: true,
        })
        .await
        .map(drop)
    }

    /// `session.prompt({sessionID, id, text, files?, delivery?})` (body without `sessionID`).
    pub(crate) async fn session_prompt(&self, id: &str, body: Value) -> Result<Value, ApiError> {
        let request = Request::post(Self::session_path(id, "/prompt")).json(body);
        self.run(Op {
            request,
            success: 200,
            declared: D_409,
            empty: false,
        })
        .await
        .map(data)
    }

    /// `session.command({sessionID, name, text})`: run a command of the server's own.
    pub(crate) async fn session_command(
        &self,
        id: &str,
        name: &str,
        text: &str,
    ) -> Result<(), ApiError> {
        let request = Request::post(Self::session_path(id, "/command"))
            .json(json!({ "name": name, "text": text }));
        self.run(Op {
            request,
            success: 204,
            declared: D_500,
            empty: true,
        })
        .await
        .map(drop)
    }

    /// `rpc.call({rpcID: "opencode.goal", method: "get"})` -> `output`: the session's goal, or null.
    pub(crate) async fn goal_get(&self, id: &str, directory: &str) -> Result<Value, ApiError> {
        let request = Request::post("/api/rpc/opencode.goal/get")
            .query("location[directory]", directory)
            .json(json!({ "input": { "sessionID": id } }));
        let answer = self
            .run(Op {
                request,
                success: 200,
                declared: D_500,
                empty: false,
            })
            .await?;
        answer.get("output").cloned().ok_or(ApiError::Malformed)
    }

    /// `session.compact({sessionID, id})`.
    pub(crate) async fn session_compact(
        &self,
        id: &str,
        prompt_id: &str,
    ) -> Result<Value, ApiError> {
        let request =
            Request::post(Self::session_path(id, "/compact")).json(json!({ "id": prompt_id }));
        self.run(Op {
            request,
            success: 200,
            declared: D_409,
            empty: false,
        })
        .await
        .map(data)
    }

    /// `session.interrupt({sessionID})` (the raw answer, `{interrupted}`).
    pub(crate) async fn session_interrupt(&self, id: &str) -> Result<Value, ApiError> {
        let request = Request::post(Self::session_path(id, "/interrupt"));
        self.run(Op {
            request,
            success: 200,
            declared: D_404,
            empty: false,
        })
        .await
    }

    /// `session.inbox.list({sessionID})` -> `data`.
    pub(crate) async fn inbox_list(&self, id: &str) -> Result<Value, ApiError> {
        let request = Request::get(Self::session_path(id, "/inbox"));
        self.run(Op {
            request,
            success: 200,
            declared: D_404,
            empty: false,
        })
        .await
        .map(data)
    }

    /// `session.inbox.cancel({sessionID, inboxID})`.
    pub(crate) async fn inbox_cancel(&self, id: &str, inbox_id: &str) -> Result<(), ApiError> {
        let request = Request::delete(Self::session_path(
            id,
            &format!("/inbox/{}", segment(inbox_id)),
        ));
        self.run(Op {
            request,
            success: 204,
            declared: D_404,
            empty: true,
        })
        .await
        .map(drop)
    }

    /// `session.form.list({sessionID})` -> `data`.
    pub(crate) async fn form_list(&self, id: &str) -> Result<Value, ApiError> {
        let request = Request::get(Self::session_path(id, "/form"));
        self.run(Op {
            request,
            success: 200,
            declared: D_404,
            empty: false,
        })
        .await
        .map(data)
    }

    /// `session.form.cancel({sessionID, formID})`.
    pub(crate) async fn form_cancel(&self, id: &str, form_id: &str) -> Result<(), ApiError> {
        let request = Request::delete(Self::session_path(
            id,
            &format!("/form/{}", segment(form_id)),
        ));
        self.run(Op {
            request,
            success: 204,
            declared: D_409,
            empty: true,
        })
        .await
        .map(drop)
    }

    /// `session.form.reply({sessionID, formID, answer})`.
    pub(crate) async fn form_reply(
        &self,
        id: &str,
        form_id: &str,
        answer: Value,
    ) -> Result<(), ApiError> {
        let request = Request::post(Self::session_path(
            id,
            &format!("/form/{}/reply", segment(form_id)),
        ))
        .json(json!({ "answer": answer }));
        self.run(Op {
            request,
            success: 204,
            declared: D_409,
            empty: true,
        })
        .await
        .map(drop)
    }

    /// `session.instructions.entry.put({sessionID, key, value})`.
    pub(crate) async fn instructions_put(
        &self,
        id: &str,
        key: &str,
        value: &str,
    ) -> Result<(), ApiError> {
        let path = format!(
            "/api/experimental/session/{}/instructions/entries/{}",
            segment(id),
            segment(key)
        );
        let request = Request::put(path).json(json!({ "value": value }));
        self.run(Op {
            request,
            success: 204,
            declared: D_413,
            empty: true,
        })
        .await
        .map(drop)
    }

    /// `message.list({sessionID, limit, cursor | order})` (the raw page: `data` and `cursor`).
    pub(crate) async fn message_list(
        &self,
        id: &str,
        limit: u32,
        cursor: Option<&str>,
    ) -> Result<Value, ApiError> {
        let mut request =
            Request::get(Self::session_path(id, "/message")).query("limit", limit.to_string());
        request = match cursor {
            Some(cursor) => request.query("cursor", cursor),
            None => request.query("order", "desc"),
        };
        self.run(Op {
            request,
            success: 200,
            declared: D_500,
            empty: false,
        })
        .await
    }

    /// `permission.request.list({location: {directory}})` (the whole answer; requests in `data`).
    pub(crate) async fn permission_list(&self, directory: &str) -> Result<Value, ApiError> {
        let request =
            Request::get("/api/permission/request").query("location[directory]", directory);
        self.run(Op {
            request,
            success: 200,
            declared: D_404,
            empty: false,
        })
        .await
    }

    /// `permission.reply(reply)`: `reply` holds `sessionID`, `requestID`, `decision`, `message?`.
    pub(crate) async fn permission_reply(&self, reply: &Value) -> Result<(), ApiError> {
        let text = |key: &str| reply.get(key).and_then(Value::as_str).unwrap_or_default();
        let path = Self::session_path(
            text("sessionID"),
            &format!("/permission/{}/reply", segment(text("requestID"))),
        );
        let mut body = json!({ "decision": reply.get("decision").cloned().unwrap_or(Value::Null) });
        if let Some(message) = reply.get("message") {
            body["message"] = message.clone();
        }
        let request = Request::post(path).json(body);
        self.run(Op {
            request,
            success: 204,
            declared: D_404,
            empty: true,
        })
        .await
        .map(drop)
    }

    /// `mcp.add({server, location: {directory}, config})`.
    pub(crate) async fn mcp_add(
        &self,
        server: &str,
        directory: &str,
        config: Value,
    ) -> Result<(), ApiError> {
        let request = Request::put(format!("/api/experimental/mcp/{}", segment(server)))
            .query("location[directory]", directory)
            .json(json!({ "config": config }));
        self.run(Op {
            request,
            success: 204,
            declared: D_404,
            empty: true,
        })
        .await
        .map(drop)
    }

    /// `mcp.remove({server, location: {directory}})`.
    pub(crate) async fn mcp_remove(&self, server: &str, directory: &str) -> Result<(), ApiError> {
        let request = Request::delete(format!("/api/experimental/mcp/{}", segment(server)))
            .query("location[directory]", directory);
        self.run(Op {
            request,
            success: 204,
            declared: D_404,
            empty: true,
        })
        .await
        .map(drop)
    }
}

#[cfg(test)]
#[path = "api_tests.rs"]
mod tests;
