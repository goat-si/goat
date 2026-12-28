//! Asks an MCP endpoint, in at most two seconds, whether it answers, which protocol it speaks and whether the sign-in
//! is good. It sends one `initialize` and ends the session the server opens for it. It lists and calls nothing.

use crate::endpoint_url::canonical_http_url;
use reqwest::{
    Client, Response,
    header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderValue},
    redirect::Policy,
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// Longest a check takes, whatever limit the caller names.
pub const MAX_CHECK_TIME: Duration = Duration::from_secs(2);
const MAX_ANSWER_BYTES: usize = 256 * 1024;
const PROTOCOL_VERSION: &str = "2025-06-18";
const CHECK_ID: &str = "goat-health-check";
/// What is left of the limit for ending the session.
const CLOSE_SHARE: Duration = Duration::from_millis(200);

/// What the check found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Ready,
    /// The server wants a sign-in or refused this one (401).
    SignInRequired,
    /// The sign-in is known and may not use the server (403).
    Forbidden,
    /// Another HTTP error.
    HttpError,
    /// An answer that is no MCP handshake.
    NotMcp,
    Timeout,
    Unreachable,
    /// The address was refused and not called.
    InvalidUrl,
}

impl Outcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::SignInRequired => "sign_in_required",
            Self::Forbidden => "forbidden",
            Self::HttpError => "http_error",
            Self::NotMcp => "not_mcp",
            Self::Timeout => "timeout",
            Self::Unreachable => "unreachable",
            Self::InvalidUrl => "invalid_url",
        }
    }
}

/// The result of [check]. It holds neither the address nor anything the server wrote except a protocol version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Health {
    pub outcome: Outcome,
    pub status: Option<u16>,
    pub protocol_version: Option<String>,
    pub elapsed: Duration,
}

impl Health {
    pub fn is_ready(&self) -> bool {
        self.outcome == Outcome::Ready
    }

    pub fn to_json(&self) -> Value {
        let auth = match self.outcome {
            Outcome::Ready => "ready",
            Outcome::SignInRequired => "sign_in_required",
            Outcome::Forbidden => "forbidden",
            _ => "unknown",
        };
        json!({
            "outcome": self.outcome.as_str(),
            "reachable": self.status.is_some(),
            "status": self.status,
            "protocolVersion": self.protocol_version,
            "auth": auth,
            "elapsedMs": u64::try_from(self.elapsed.as_millis()).unwrap_or(u64::MAX),
        })
    }
}

/// Checks the MCP server at url. authorization is the whole header value. limit is cut to [MAX_CHECK_TIME].
pub async fn check(url: &str, authorization: Option<&str>, limit: Duration) -> Health {
    let started = Instant::now();
    let deadline = tokio::time::Instant::now() + limit.min(MAX_CHECK_TIME);
    let (mut status, mut version) = (None, None);
    let asked = ask(url, authorization, deadline, &mut status, &mut version);
    let outcome = tokio::time::timeout_at(deadline, asked)
        .await
        .unwrap_or(Outcome::Timeout);
    Health {
        outcome,
        status,
        protocol_version: version,
        elapsed: started.elapsed(),
    }
}

async fn ask(
    url: &str,
    authorization: Option<&str>,
    deadline: tokio::time::Instant,
    status: &mut Option<u16>,
    version: &mut Option<String>,
) -> Outcome {
    let Ok(url) = canonical_http_url(url) else {
        return Outcome::InvalidUrl;
    };
    let authorization = match authorization.map(HeaderValue::from_str) {
        Some(Err(_)) => return Outcome::SignInRequired,
        Some(Ok(mut value)) => {
            value.set_sensitive(true);
            Some(value)
        }
        None => None,
    };
    // The sign-in goes to this address only: a 3xx is an HTTP error.
    let Ok(client) = Client::builder().redirect(Policy::none()).build() else {
        return Outcome::Unreachable;
    };
    let body = json!({
        "jsonrpc": "2.0",
        "id": CHECK_ID,
        "method": "initialize",
        "params": {
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": {"name": "goat2-mcp-check", "version": env!("CARGO_PKG_VERSION")},
        },
    });
    let mut request = client
        .post(url.clone())
        .header(ACCEPT, "application/json, text/event-stream")
        .header(CONTENT_TYPE, "application/json")
        .body(body.to_string());
    if let Some(value) = &authorization {
        request = request.header(AUTHORIZATION, value.clone());
    }
    let Ok(response) = request.send().await else {
        return Outcome::Unreachable;
    };
    *status = Some(response.status().as_u16());
    match response.status().as_u16() {
        200..300 => {}
        401 => return Outcome::SignInRequired,
        403 => return Outcome::Forbidden,
        _ => return Outcome::HttpError,
    }
    let session = response.headers().get("mcp-session-id").cloned();
    *version = handshake_version(response).await;
    if let Some(session) = session {
        let mut end = client.delete(url).header("mcp-session-id", session);
        if let Some(version) = version.as_deref() {
            end = end.header("mcp-protocol-version", version);
        }
        if let Some(value) = authorization {
            end = end.header(AUTHORIZATION, value);
        }
        // Best effort: a server that does not end it here drops it by itself.
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        let _ = tokio::time::timeout(left.saturating_sub(CLOSE_SHARE), end.send()).await;
    }
    match version {
        Some(_) => Outcome::Ready,
        None => Outcome::NotMcp,
    }
}

/// The protocol version in the answer to the handshake. An event stream is read up to that answer.
async fn handshake_version(mut response: Response) -> Option<String> {
    let mut bytes = Vec::new();
    loop {
        let chunk = response.chunk().await.ok()?;
        let ended = chunk.is_none();
        bytes.extend_from_slice(&chunk.unwrap_or_default());
        if bytes.len() > MAX_ANSWER_BYTES {
            return None;
        }
        let text = String::from_utf8_lossy(&bytes);
        let whole = serde_json::from_str(&text).ok();
        let answer = whole.or_else(|| {
            let lines = text.split(['\r', '\n']);
            lines
                .filter_map(|line| serde_json::from_str(line.strip_prefix("data:")?).ok())
                .find(|message: &Value| message["id"] == CHECK_ID)
        });
        if let Some(answer) = answer {
            return version_of(&answer);
        }
        if ended {
            return None;
        }
    }
}

/// MCP versions are dates.
fn version_of(answer: &Value) -> Option<String> {
    if answer["jsonrpc"] != "2.0" || answer["id"] != CHECK_ID {
        return None;
    }
    let version = answer.pointer("/result/protocolVersion")?.as_str()?;
    let dated = version.len() == 10
        && version.bytes().enumerate().all(|(at, b)| match at {
            4 | 7 => b == b'-',
            _ => b.is_ascii_digit(),
        });
    dated.then(|| version.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_answer_to_this_handshake_with_a_dated_version_counts() {
        let answer = |id: &str, version: &str| json!({"jsonrpc": "2.0", "id": id, "result": {"protocolVersion": version}});
        assert_eq!(
            version_of(&answer(CHECK_ID, "2025-06-18")).as_deref(),
            Some("2025-06-18")
        );
        for other in [
            answer("other", "2025-06-18"),
            answer(CHECK_ID, "<script>"),
            answer(CHECK_ID, "2025-06-1x"),
            json!({"jsonrpc": "2.0", "id": CHECK_ID, "error": {}}),
            json!([]),
        ] {
            assert_eq!(version_of(&other), None, "{other}");
        }
    }
}
