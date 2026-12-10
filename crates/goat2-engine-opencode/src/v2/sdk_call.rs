//! The request rules of the pinned `@opencode/client@2.0.28` promise client the helper used for
//! every OpenCode 2 call (`dist/chunks/service-probe-ecs5ftka.js` `make6`: `request`, `json`,
//! `declared`, `responseError`).
//!
//! A route answers one success status. A status the route declares (400, 401, 404, ...) is an error
//! carrying the answer's JSON body (the SDK's `declared(body)`: the body's fields on an `Error`,
//! `_tag` as its name); any other status, a body that is not `application/json` (or `+json`), an
//! empty or malformed body, or a transport failure is a plain failure. Bodies are kept only for
//! classification and are never displayed.

use serde_json::Value;

use crate::runtime::http::{Http, HttpError, Reply, Request};

/// Why an SDK call failed. `Debug` prints the kind only.
#[derive(Clone)]
pub(super) enum CallError {
    /// A status the route declares, with its JSON body. Never displayed.
    Declared(Value),
    /// The request did not answer within its own timeout.
    Timeout,
    /// Transport failure, an undeclared status, a wrong media type or a malformed body.
    Failed,
}

impl std::fmt::Debug for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Declared(_) => "Declared",
            Self::Timeout => "Timeout",
            Self::Failed => "Failed",
        })
    }
}

impl CallError {
    /// The declared error's body.
    pub(super) fn declared(&self) -> Option<&Value> {
        match self {
            Self::Declared(body) => Some(body),
            _ => None,
        }
    }
}

/// One route's answer rules.
#[derive(Debug, Clone, Copy)]
pub(super) struct Route {
    pub success: u16,
    pub declared: &'static [u16],
    /// The route answers no body (`empty: true`).
    pub empty: bool,
}

impl Route {
    /// Routes that answer `200` with JSON.
    pub(super) const fn json(declared: &'static [u16]) -> Self {
        Self {
            success: 200,
            declared,
            empty: false,
        }
    }

    /// Routes that answer `204` without a body.
    pub(super) const fn no_content(declared: &'static [u16]) -> Self {
        Self {
            success: 204,
            declared,
            empty: true,
        }
    }
}

/// `GET /api/info` (`server.info`).
pub(super) const INFO: Route = Route::json(&[400, 401]);
/// `GET /api/model` and `GET /api/provider` (`model.list`, `provider.list`).
pub(super) const INVENTORY: Route = Route::json(&[400, 401, 404, 503]);
/// `GET /api/skill` and `GET /api/command` (`skill.list`, `command.list`).
pub(super) const CATALOG: Route = Route::json(&[400, 401, 404]);
/// `POST /api/session` (`session.create`).
pub(super) const SESSION_CREATE: Route = Route::json(&[400, 401, 404]);
/// `POST /api/session/{id}/prompt` (`session.prompt`).
pub(super) const SESSION_PROMPT: Route = Route::json(&[400, 401, 404, 409]);
/// `POST /api/session/{id}/interrupt` (`session.interrupt`).
pub(super) const SESSION_INTERRUPT: Route = Route::json(&[400, 401, 404]);
/// `DELETE /api/session/{id}` (`session.remove`).
pub(super) const SESSION_REMOVE: Route = Route::no_content(&[400, 401, 404]);
/// `POST /api/session/{id}/permission/{request}/reply` (`permission.reply`).
pub(super) const PERMISSION_REPLY: Route = Route::no_content(&[400, 401, 404]);
/// `DELETE /api/session/{id}/form/{form}` (`session.form.cancel`).
pub(super) const FORM_CANCEL: Route = Route::no_content(&[400, 401, 404, 409]);

/// `encodeURIComponent` of one path segment, as the SDK builds `/api/session/<id>` paths.
pub(super) fn segment(value: &str) -> String {
    use std::fmt::Write as _;
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

/// The SDK's `location` query object (`appendQuery`: `location[directory]=<dir>`).
pub(super) fn located(request: Request, directory: Option<&str>) -> Request {
    match directory {
        Some(directory) => request.query("location[directory]", directory),
        None => request,
    }
}

/// Send `request` and apply `route`'s rules (the SDK's `request`).
pub(super) async fn call(http: &Http, request: Request, route: Route) -> Result<Value, CallError> {
    let reply = http.send(request).await.map_err(|error| match error {
        HttpError::Timeout => CallError::Timeout,
        _ => CallError::Failed,
    })?;
    if reply.status != route.success {
        if route.declared.contains(&reply.status) {
            return Err(CallError::Declared(json(&reply)?));
        }
        return Err(CallError::Failed);
    }
    if route.empty {
        return Ok(Value::Null);
    }
    json(&reply)
}

/// The SDK's `json(response)`: a JSON media type and a non-empty, well-formed body.
fn json(reply: &Reply) -> Result<Value, CallError> {
    let media = reply.content_type.as_deref().unwrap_or_default();
    if media != "application/json" && !media.contains("+json") {
        return Err(CallError::Failed);
    }
    if reply.body.is_empty() {
        return Err(CallError::Failed);
    }
    serde_json::from_slice(&reply.body).map_err(|_| CallError::Failed)
}

#[cfg(test)]
#[path = "sdk_call_tests.rs"]
mod tests;
