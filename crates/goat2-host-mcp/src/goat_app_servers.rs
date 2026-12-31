//! The MCP servers of GOAT apps that run somewhere else, over Streamable HTTP. Each request goes through the guard of the
//! MCP sign-in: the name is resolved once, every address it has must be allowed, and no redirect or proxy is followed.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::SecretPlaintext;
use goat2_host_kit::primitives::sha256_hex;
use goat2_host_ports::apps::remote::{RemoteError, RemoteMcp, RemoteServer};
use goat2_host_ports::apps::secrets::Scrubs;
use serde_json::{Value, json};

use crate::oauth::NetGuard;
use crate::oauth::net_guard::{EndpointPolicy, GuardRefusal};
use crate::oauth::tools_list::{Session, Unopened, initialize, post, read_answer};

/// The whole request, a new session included. A tool that waits for something gets this long.
const PATIENCE: Duration = Duration::from_secs(60);

/// A session of the server at one address. It holds no secret, only which one it was opened with.
struct Open {
    url: String,
    bearer_sha256: String,
    session: Session,
}

type Kept = Arc<tokio::sync::Mutex<Option<Open>>>;

pub struct GoatAppServers {
    guard: NetGuard,
    /// By app. A server may count on one session for all calls of an app.
    sessions: Mutex<HashMap<String, Kept>>,
    next_id: AtomicU64,
}

impl Default for GoatAppServers {
    fn default() -> Self {
        Self::new(NetGuard::system())
    }
}

fn not_called(refusal: GuardRefusal) -> RemoteError {
    RemoteError::Address(match refusal {
        GuardRefusal::Shape => "it is not a plain web address",
        GuardRefusal::InsecureScheme => "it is not encrypted",
        GuardRefusal::Address => "it leads to a private network, to this computer or to nobody",
        GuardRefusal::Resolve => return RemoteError::Unreachable,
    })
}

fn unopened(why: Unopened) -> RemoteError {
    match why {
        Unopened::Unreachable => RemoteError::Unreachable,
        Unopened::Status(401 | 403) => RemoteError::Unauthorized,
        Unopened::Status(status) => {
            RemoteError::Protocol(format!("it refuses initialize with HTTP {status}"))
        }
        Unopened::Other(message) => RemoteError::Protocol(message),
    }
}

/// The `result` of a JSON-RPC answer, or the words of its `error`. An answer with neither does not say that anything was done.
pub(crate) fn outcome(mut answer: Value) -> Result<Result<Value, String>, &'static str> {
    if let Some(error) = answer.get("error").filter(|error| !error.is_null()) {
        let message = error["message"].as_str().unwrap_or("no message");
        return Ok(Err(message.to_owned()));
    }
    let result = answer.get_mut("result").map(Value::take);
    let result = result.filter(Value::is_object);
    result.map(Ok).ok_or(
        "its answer has neither a result nor an error, so nobody knows whether it did what you asked for",
    )
}

impl GoatAppServers {
    pub fn new(guard: NetGuard) -> Self {
        Self {
            guard,
            sessions: Mutex::default(),
            next_id: AtomicU64::new(1),
        }
    }

    async fn ask(
        &self,
        server: &RemoteServer,
        method: &str,
        params: Value,
    ) -> Result<Value, RemoteError> {
        let policy = EndpointPolicy {
            allow_private: false,
            allow_loopback: server.on_this_computer,
        };
        let checked = self.guard.check(&server.url, policy).await;
        let checked = checked.map_err(not_called)?;
        let client = self.guard.streaming_client_for(&checked);
        let client = client.map_err(not_called)?;
        let (url, bearer) = (&checked.url, format!("Bearer {}", server.bearer.as_str()));
        let bearer = SecretPlaintext::new(bearer);
        let bearer_sha256 = sha256_hex(bearer.as_str().as_bytes());
        let kept = {
            let mut sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
            sessions.entry(server.app_id.clone()).or_default().clone()
        };
        let mut is_retry = false;
        loop {
            let session = {
                let mut kept = kept.lock().await;
                let same =
                    |open: &&Open| open.url == server.url && open.bearer_sha256 == bearer_sha256;
                match kept.as_ref().filter(same) {
                    Some(open) => open.session.clone(),
                    None => {
                        let session = initialize(&client, url, bearer.as_str()).await;
                        let session = session.map_err(unopened)?;
                        *kept = Some(Open {
                            url: server.url.clone(),
                            bearer_sha256: bearer_sha256.clone(),
                            session: session.clone(),
                        });
                        session
                    }
                }
            };
            let id = format!("goat-app-{}", self.next_id.fetch_add(1, Ordering::Relaxed));
            let body = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
            let answer = post(&client, url, bearer.as_str(), Some(&session), &body).await;
            let answer = answer.map_err(|_| RemoteError::Unreachable)?;
            // Another call may have opened a new one already.
            let forget = async || {
                let mut kept = kept.lock().await;
                if (kept.as_ref()).is_some_and(|open| open.session.id == session.id) {
                    *kept = None;
                }
            };
            match answer.status().as_u16() {
                200..=299 => {}
                // The server has ended the session, so it did not look at the request. Nothing else is sent twice: a
                // tool may have run although its answer got lost.
                404 if session.id.is_some() && !is_retry => {
                    is_retry = true;
                    forget().await;
                    continue;
                }
                401 | 403 => return Err(RemoteError::Unauthorized),
                300..=399 => {
                    let why = "it sends GOAT to another address, which is not followed";
                    return Err(RemoteError::Protocol(why.into()));
                }
                status => {
                    // Many servers say this about a session they have forgotten. The next call opens another one.
                    if matches!(status, 400 | 410) {
                        forget().await;
                    }
                    return Err(RemoteError::Protocol(format!("HTTP {status}")));
                }
            }
            let answer = read_answer(answer, &id).await;
            let answer = answer.map_err(RemoteError::Protocol)?;
            let outcome = outcome(answer).map_err(|why| RemoteError::Protocol(why.into()))?;
            return outcome.map_err(RemoteError::Refused);
        }
    }
}

#[async_trait]
impl RemoteMcp for GoatAppServers {
    async fn request(
        &self,
        server: &RemoteServer,
        method: &'static str,
        params: Value,
    ) -> Result<Value, RemoteError> {
        let asked = tokio::time::timeout(PATIENCE, self.ask(server, method, params));
        let answer = asked.await.unwrap_or(Err(RemoteError::Timeout));
        let scrubs = Scrubs::of([&server.bearer]);
        match answer {
            Ok(result) => Ok(scrubs.json(result)),
            Err(RemoteError::Refused(message)) => Err(RemoteError::Refused(scrubs.text(&message))),
            Err(RemoteError::Protocol(why)) => Err(RemoteError::Protocol(scrubs.text(&why))),
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
#[path = "goat_app_servers_tests.rs"]
mod tests;
