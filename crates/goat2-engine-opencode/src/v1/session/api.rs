//! The OpenCode 1.x server routes the session calls, as `@opencode-ai/sdk@1.15.13` (`/v2` client)
//! sent them: paths and bodies from its `dist/v2/gen/sdk.gen.js`. The `x-opencode-directory` header
//! is on the [Http] client ([crate::v1::server]).

use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::Instant;

use crate::runtime::http::{Http, HttpError, Request};

/// The bound the TS put on reads with `AbortSignal.timeout(10_000)`.
pub(super) const READ_TIMEOUT: Duration = Duration::from_secs(10);

/// One path segment, encoded as `encodeURIComponent`.
fn segment(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            use std::fmt::Write as _;
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

/// Run `call` until `deadline` (the TS shared one `AbortSignal` across a walk of calls).
pub(super) async fn within<T>(
    deadline: Instant,
    call: impl std::future::Future<Output = Result<T, HttpError>>,
) -> Result<T, HttpError> {
    tokio::time::timeout_at(deadline, call)
        .await
        .unwrap_or(Err(HttpError::Timeout))
}

/// How a prompt submission failed (`promptRejected`, `session.ts:36-42`): an HTTP rejection or a
/// connection that never reached the server is definite; anything else may have been admitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Submission {
    Rejected,
    Uncertain,
}

impl Submission {
    pub(super) fn of(error: &HttpError) -> Self {
        match error {
            // A status answer (a redirect is one), or no connection at all. Prompts carry no
            // request timeout, so a timeout is the connect timeout (UND_ERR_CONNECT_TIMEOUT).
            HttpError::Status { .. }
            | HttpError::Redirect
            | HttpError::Connect
            | HttpError::Timeout
            | HttpError::InvalidUrl => Self::Rejected,
            HttpError::Interrupted | HttpError::TooLarge | HttpError::Decode => Self::Uncertain,
        }
    }
}

/// The session's view of one server.
#[derive(Debug, Clone)]
pub(super) struct Api {
    http: Http,
}

impl Api {
    pub(super) fn new(http: Http) -> Self {
        Self { http }
    }

    /// `session.get`: `GET /session/{id}`.
    pub(super) async fn session_get(&self, id: &str) -> Result<Value, HttpError> {
        self.http
            .call(Request::get(format!("/session/{}", segment(id))))
            .await
    }

    /// `session.children`: `GET /session/{id}/children`.
    pub(super) async fn children(&self, id: &str) -> Result<Value, HttpError> {
        self.http
            .call(Request::get(format!("/session/{}/children", segment(id))))
            .await
    }

    /// `session.status`: `GET /session/status`, every session's status by id.
    pub(super) async fn status(&self) -> Result<Value, HttpError> {
        self.http.call(Request::get("/session/status")).await
    }

    /// `session.create`: `POST /session`.
    pub(super) async fn create(&self, body: Value) -> Result<Value, HttpError> {
        self.http.call(Request::post("/session").json(body)).await
    }

    /// `session.update`: `PATCH /session/{id}` with `permission` and `metadata`.
    pub(super) async fn update(
        &self,
        id: &str,
        permission: Value,
        metadata: Value,
    ) -> Result<Value, HttpError> {
        self.http
            .call(
                Request::patch(format!("/session/{}", segment(id)))
                    .json(json!({"permission": permission, "metadata": metadata})),
            )
            .await
    }

    /// `session.messages`: `GET /session/{id}/message`, the history with parts.
    pub(super) async fn messages(&self, id: &str) -> Result<Value, HttpError> {
        self.http
            .call(Request::get(format!("/session/{}/message", segment(id))))
            .await
    }

    /// `session.promptAsync`: `POST /session/{id}/prompt_async`.
    pub(super) async fn prompt_async(&self, id: &str, body: Value) -> Result<Value, HttpError> {
        self.http
            .call(Request::post(format!("/session/{}/prompt_async", segment(id))).json(body))
            .await
    }

    /// `session.summarize`: `POST /session/{id}/summarize`.
    pub(super) async fn summarize(
        &self,
        id: &str,
        provider_id: &str,
        model_id: &str,
    ) -> Result<Value, HttpError> {
        self.http
            .call(
                Request::post(format!("/session/{}/summarize", segment(id)))
                    .json(json!({"providerID": provider_id, "modelID": model_id, "auto": false})),
            )
            .await
    }

    /// `session.abort`: `POST /session/{id}/abort`.
    pub(super) async fn abort(&self, id: &str) -> Result<Value, HttpError> {
        self.http
            .call(Request::post(format!("/session/{}/abort", segment(id))))
            .await
    }

    /// `mcp.add`: `POST /mcp` with `name` and `config`; answers every server's status by name.
    pub(super) async fn mcp_add(&self, name: &str, config: Value) -> Result<Value, HttpError> {
        self.http
            .call(Request::post("/mcp").json(json!({"name": name, "config": config})))
            .await
    }

    /// `provider.list`: `GET /provider`.
    pub(super) async fn providers(&self) -> Result<Value, HttpError> {
        self.http.call(Request::get("/provider")).await
    }

    /// `permission.reply`: `POST /permission/{id}/reply`.
    pub(super) async fn permission_reply(&self, id: &str, reply: &str) -> Result<Value, HttpError> {
        self.http
            .call(
                Request::post(format!("/permission/{}/reply", segment(id)))
                    .json(json!({"reply": reply})),
            )
            .await
    }

    /// `question.reply`: `POST /question/{id}/reply`.
    pub(super) async fn question_reply(
        &self,
        id: &str,
        answers: Vec<Vec<String>>,
    ) -> Result<Value, HttpError> {
        self.http
            .call(
                Request::post(format!("/question/{}/reply", segment(id)))
                    .json(json!({"answers": answers})),
            )
            .await
    }

    /// `question.reject`: `POST /question/{id}/reject`.
    pub(super) async fn question_reject(&self, id: &str) -> Result<Value, HttpError> {
        self.http
            .call(Request::post(format!("/question/{}/reject", segment(id))))
            .await
    }

    /// `event.subscribe`: `GET /event`, resuming after `last_event_id` as the SDK's SSE client did.
    pub(super) async fn subscribe(
        &self,
        last_event_id: Option<&str>,
    ) -> Result<crate::runtime::sse::SseStream, HttpError> {
        let mut request = Request::get("/event");
        if let Some(id) = last_event_id {
            request = request.header("Last-Event-ID", id);
        }
        self.http.sse(request).await
    }
}
