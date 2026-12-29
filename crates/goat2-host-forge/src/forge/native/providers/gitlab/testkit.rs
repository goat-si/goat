//! Contract replay for the GitLab fixtures (tests only).
//!
//! A fixture (`tests/fixtures/forge-contract/gitlab/<name>.json`, written by `recorder/record.ts`)
//! holds one helper RPC, the real TypeScript helper's answer to it and every upstream exchange the
//! helper made. [run] serves those exchanges from a loopback server, runs the native backend's
//! answer for the same RPC and requires: every request matches one recorded exchange (method, path
//! and query, JSON body) with `Authorization: Bearer <token>`, none is left over, and the answer
//! equals the helper's JSON (`syncedAt` may differ) or fails with the host error the helper's code
//! becomes. The helper ran several glab children at once, so requests match regardless of order.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use serde_json::{Map, Value};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

use super::{
    Call, ContentsParams, DiffParams, GitLabBackend, ReadOp, admit, api::GitLabApi, cli_auth::Glab,
    read_value, status, to_forge_read, write_input, write_value,
};
use crate::forge::ForgeError;
use crate::forge::PullRequestRef;
use crate::forge::credentials::{CredentialMetadata, CredentialSnapshot};
use crate::secrets::SecretValue;

pub(crate) const TOKEN: &str = "replay-gitlab-token-CANARY";
const MAX_HEAD: usize = 64 * 1024;

#[derive(Clone, Debug)]
pub(crate) struct Exchange {
    method: String,
    path: String,
    json: Option<Value>,
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    content_type: Option<&'static str>,
    /// The helper may or may not have reached it (recorder `optional`); unused is fine.
    optional: bool,
    /// Tests only: match, then never answer (an operation left in flight).
    stall: bool,
}

impl Exchange {
    pub(crate) fn get_json(path: impl Into<String>, status: u16, json: Value) -> Self {
        Self {
            method: "GET".into(),
            path: path.into(),
            json: None,
            status,
            headers: Vec::new(),
            body: serde_json::to_vec(&json).expect("json body"),
            content_type: Some("application/json"),
            optional: false,
            stall: false,
        }
    }

    pub(crate) fn post_json(
        path: impl Into<String>,
        req_json: Value,
        status: u16,
        resp_json: Value,
    ) -> Self {
        Self {
            method: "POST".into(),
            path: path.into(),
            json: Some(req_json),
            status,
            headers: Vec::new(),
            body: serde_json::to_vec(&resp_json).expect("json body"),
            content_type: Some("application/json"),
            optional: false,
            stall: false,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Fixture {
    pub name: String,
    pub method: String,
    pub params: Value,
    pub result: Option<Value>,
    pub error: Option<String>,
    exchanges: Vec<Exchange>,
}

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/forge-contract/gitlab")
}

/// Every recorded fixture name, sorted.
pub(crate) fn fixture_names() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(fixtures_dir())
        .expect("gitlab fixture folder")
        .filter_map(|entry| {
            let name = entry.ok()?.file_name().into_string().ok()?;
            name.strip_suffix(".json").map(str::to_owned)
        })
        .collect();
    names.sort();
    names
}

fn fill(value: &Value, origin: &str, host: &str) -> Value {
    match value {
        Value::String(text) => Value::String(
            text.replace("{{origin}}", origin)
                .replace("{{host}}", host)
                .replace("{{token}}", TOKEN),
        ),
        Value::Array(items) => Value::Array(items.iter().map(|v| fill(v, origin, host)).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), fill(v, origin, host)))
                .collect(),
        ),
        other => other.clone(),
    }
}

impl Fixture {
    pub(crate) fn new(
        name: &str,
        method: &str,
        params: Value,
        result: Option<Value>,
        error: Option<&str>,
        exchanges: Vec<Exchange>,
    ) -> Self {
        Self {
            name: name.to_owned(),
            method: method.to_owned(),
            params,
            result,
            error: error.map(str::to_owned),
            exchanges,
        }
    }

    pub(crate) fn load(name: &str) -> Self {
        let text = std::fs::read_to_string(fixtures_dir().join(format!("{name}.json")))
            .unwrap_or_else(|_| panic!("fixture {name}"));
        for marker in ["glpat-", "gloas-", "ghp_", "github_pat_", "ATBB"] {
            assert!(
                !text.contains(marker),
                "{name}: fixture holds a token-like string"
            );
        }
        let raw: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{name}: JSON"));
        let rpc = &raw["rpc"];
        let exchanges = raw["exchanges"]
            .as_array()
            .unwrap_or_else(|| panic!("{name}: exchanges"))
            .iter()
            .map(|exchange| {
                let request = &exchange["request"];
                let response = &exchange["response"];
                let (body, content_type) = match (&response["json"], &response["body"]) {
                    (Value::Null, Value::String(body)) => (body.clone().into_bytes(), None),
                    (Value::Null, _) => (Vec::new(), None),
                    (json, _) => (
                        serde_json::to_vec(json).expect("json body"),
                        Some("application/json"),
                    ),
                };
                Exchange {
                    method: request["method"].as_str().expect("method").to_owned(),
                    path: request["path"].as_str().expect("path").to_owned(),
                    json: request.get("json").cloned(),
                    status: u16::try_from(response["status"].as_u64().expect("status"))
                        .expect("status"),
                    headers: response["headers"]
                        .as_array()
                        .map(|headers| {
                            headers
                                .iter()
                                .map(|pair| {
                                    (
                                        pair[0].as_str().expect("header").to_owned(),
                                        pair[1].as_str().expect("header").to_owned(),
                                    )
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                    body,
                    content_type,
                    optional: exchange["optional"] == Value::Bool(true),
                    stall: false,
                }
            })
            .collect();
        Self {
            name: raw["name"].as_str().unwrap_or(name).to_owned(),
            method: rpc["method"].as_str().expect("rpc method").to_owned(),
            params: rpc["params"].clone(),
            result: rpc.get("result").cloned(),
            error: rpc.get("error").and_then(Value::as_str).map(str::to_owned),
            exchanges,
        }
    }
}

#[derive(Default)]
struct State {
    exchanges: Vec<(Exchange, bool)>,
    problems: Vec<String>,
    served: usize,
    /// Runs with the served count after each matched request, before its answer is sent.
    on_served: Option<Box<dyn Fn(usize) + Send>>,
}

/// A loopback HTTP/1.1 server answering recorded exchanges in any order, one per connection.
pub(crate) struct Server {
    pub origin: String,
    pub host: String,
    state: Arc<Mutex<State>>,
    task: tokio::task::JoinHandle<()>,
}

impl Server {
    async fn start(exchanges: Vec<Exchange>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let host = listener.local_addr().expect("address").to_string();
        let state = Arc::new(Mutex::new(State {
            exchanges: exchanges.into_iter().map(|e| (e, false)).collect(),
            ..State::default()
        }));
        let shared = Arc::clone(&state);
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let state = Arc::clone(&shared);
                tokio::spawn(async move { serve(stream, state).await });
            }
        });
        Self {
            origin: format!("http://{host}"),
            host,
            state,
            task,
        }
    }

    /// Problems seen so far plus every exchange left unused.
    pub(crate) fn problems(&self) -> Vec<String> {
        self.finish()
    }

    /// A server for a fixture's exchanges, placeholders filled for its own origin.
    pub(crate) async fn start_fixture(fixture: &Fixture) -> Self {
        let server = Self::start(Vec::new()).await;
        let exchanges = fixture
            .exchanges
            .iter()
            .map(|exchange| Exchange {
                path: exchange
                    .path
                    .replace("{{origin}}", &server.origin)
                    .replace("{{host}}", &server.host),
                json: exchange
                    .json
                    .as_ref()
                    .map(|v| fill(v, &server.origin, &server.host)),
                body: String::from_utf8_lossy(&exchange.body)
                    .replace("{{origin}}", &server.origin)
                    .replace("{{host}}", &server.host)
                    .replace("{{token}}", TOKEN)
                    .into_bytes(),
                ..exchange.clone()
            })
            .collect::<Vec<_>>();
        server
            .state
            .lock()
            .expect("replay state")
            .exchanges
            .extend(exchanges.into_iter().map(|e| (e, false)));
        server
    }

    fn finish(&self) -> Vec<String> {
        let state = self.state.lock().expect("replay state");
        let mut problems = state.problems.clone();
        for (exchange, used) in &state.exchanges {
            if !used && !exchange.optional {
                problems.push(format!(
                    "unused exchange {} {}",
                    exchange.method, exchange.path
                ));
            }
        }
        problems
    }

    pub(crate) fn served(&self) -> usize {
        self.state.lock().expect("replay state").served
    }

    /// Run `hook` with the served count after each matched request, before it is answered.
    pub(crate) fn on_served(&self, hook: impl Fn(usize) + Send + 'static) {
        self.state.lock().expect("replay state").on_served = Some(Box::new(hook));
    }

    /// Also answer one bodiless `method path` request with `status`, which may go unused.
    pub(crate) fn allow(&self, method: &str, path: &str, status: u16) {
        let exchange = Exchange {
            method: method.to_owned(),
            path: path.to_owned(),
            json: None,
            status,
            headers: Vec::new(),
            body: Vec::new(),
            content_type: None,
            optional: true,
            stall: false,
        };
        self.state
            .lock()
            .expect("replay state")
            .exchanges
            .push((exchange, false));
    }

    /// Match `method path` but never answer it.
    pub(crate) fn stall(&self, method: &str, path: &str) {
        for (exchange, _) in &mut self.state.lock().expect("replay state").exchanges {
            if exchange.method == method && exchange.path == path {
                exchange.stall = true;
            }
        }
    }

    /// Whether a `method path` exchange was served.
    pub(crate) fn was_served(&self, method: &str, path: &str) -> bool {
        self.state
            .lock()
            .expect("replay state")
            .exchanges
            .iter()
            .any(|(e, used)| *used && e.method == method && e.path == path)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve(mut stream: TcpStream, state: Arc<Mutex<State>>) {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 8192];
    let head_end = loop {
        if let Some(at) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
        if buffer.len() > MAX_HEAD {
            return;
        }
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(n) => buffer.extend_from_slice(&chunk[..n]),
        }
    };
    let head = String::from_utf8_lossy(&buffer[..head_end]).to_string();
    let mut lines = head.split("\r\n");
    let mut request_line = lines.next().unwrap_or("").split(' ');
    let method = request_line.next().unwrap_or("").to_owned();
    let target = request_line.next().unwrap_or("").to_owned();
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            Some((name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        })
        .collect();
    let header = |name: &str| {
        headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    };
    let length: usize = header("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    while buffer.len() < head_end + length {
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(n) => buffer.extend_from_slice(&chunk[..n]),
        }
    }
    let body = &buffer[head_end..head_end + length];
    let json: Option<Value> = if body.is_empty() {
        None
    } else {
        serde_json::from_slice(body).ok()
    };
    let authorized = header("authorization") == Some(&format!("Bearer {TOKEN}"));
    let answer = {
        let mut state = state.lock().expect("replay state");
        if !authorized {
            state
                .problems
                .push(format!("{method} {target}: missing or wrong authorization"));
        }
        let found = state.exchanges.iter().position(|(exchange, used)| {
            !used && exchange.method == method && exchange.path == target && exchange.json == json
        });
        match found {
            Some(index) => {
                state.exchanges[index].1 = true;
                state.served += 1;
                if let Some(hook) = &state.on_served {
                    hook(state.served);
                }
                Some(state.exchanges[index].0.clone())
            }
            None => {
                state.problems.push(format!(
                    "unexpected request {method} {target} {}",
                    json.as_ref().map(Value::to_string).unwrap_or_default()
                ));
                None
            }
        }
    };
    if answer.as_ref().is_some_and(|exchange| exchange.stall) {
        std::future::pending::<()>().await;
    }
    let (status, extra, body, content_type) = match answer {
        Some(exchange) => (
            exchange.status,
            exchange.headers,
            exchange.body,
            exchange.content_type,
        ),
        None => (599, Vec::new(), Vec::new(), None),
    };
    let mut response = format!(
        "HTTP/1.1 {status} Replay\r\ncontent-length: {}\r\nconnection: close\r\n",
        body.len()
    );
    if let Some(content_type) = content_type {
        response.push_str(&format!("content-type: {content_type}\r\n"));
    }
    for (name, value) in extra {
        response.push_str(&format!("{name}: {value}\r\n"));
    }
    response.push_str("\r\n");
    let mut bytes = response.into_bytes();
    bytes.extend_from_slice(&body);
    let _ = stream.write_all(&bytes).await;
    let _ = stream.shutdown().await;
}

/// The host error a helper wire code reaches the host as (`helper/receive.rs`).
pub(crate) fn wire_error(code: &str) -> ForgeError {
    match code {
        "unavailable" => ForgeError::Unavailable,
        "not_found" => ForgeError::NotFound,
        "cancelled" => ForgeError::Cancelled,
        "busy" => ForgeError::Busy,
        "rate_limited" => ForgeError::RateLimited { retry_at: None },
        "unauthenticated" => ForgeError::Unauthenticated,
        "forbidden" => ForgeError::Forbidden,
        "write_precondition" => ForgeError::WritePrecondition,
        "payload_too_large" => ForgeError::PayloadTooLarge,
        "checkout_unsupported" => ForgeError::CheckoutUnsupported,
        "result_unknown" | "transport" | "bad_request" => ForgeError::Transport,
        other => panic!("unknown helper error code {other}"),
    }
}

fn same_error(left: &ForgeError, right: &ForgeError) -> bool {
    std::mem::discriminant(left) == std::mem::discriminant(right)
}

/// `syncedAt` is the helper's clock: accept any RFC 3339 instant where the fixture says
/// `{{syncedAt}}`.
fn normalize(actual: &mut Value, expected: &Value) {
    match (actual, expected) {
        (Value::Object(actual), Value::Object(expected)) => {
            for (key, value) in actual.iter_mut() {
                if let Some(want) = expected.get(key) {
                    if key == "syncedAt"
                        && want == "{{syncedAt}}"
                        && value
                            .as_str()
                            .is_some_and(|v| chrono::DateTime::parse_from_rfc3339(v).is_ok())
                    {
                        *value = want.clone();
                    } else {
                        normalize(value, want);
                    }
                }
            }
        }
        (Value::Array(actual), Value::Array(expected)) => {
            for (value, want) in actual.iter_mut().zip(expected) {
                normalize(value, want);
            }
        }
        _ => {}
    }
}

fn read_op(method: &str, params: &Map<String, Value>) -> Option<ReadOp> {
    let text = |key: &str| params.get(key).and_then(Value::as_str).map(str::to_owned);
    Some(match method {
        "pr.get" => ReadOp::Summary,
        "pr.detail" => ReadOp::Detail,
        "pr.checkout_info" => ReadOp::CheckoutInfo,
        "pr.timeline" => ReadOp::Timeline,
        "pr.diff" => ReadOp::Diff(DiffParams {
            cursor: text("cursor"),
            commit: text("commit"),
            path: text("path"),
            revision: params.get("revision").map(|r| {
                (
                    r["baseSha"].as_str().unwrap_or_default().to_owned(),
                    r["headSha"].as_str().unwrap_or_default().to_owned(),
                )
            }),
        }),
        "pr.diff_file_contents" => ReadOp::Contents(ContentsParams {
            commit: text("commit"),
            change_type: text("changeType")?,
            old_path: text("oldPath")?,
            new_path: text("newPath")?,
        }),
        _ => return None,
    })
}

/// Replay one fixture against the native backend built with `glab`.
pub(crate) async fn run_with(name: &str, glab: Glab) -> Result<(), String> {
    run_fixture_with(&Fixture::load(name), glab).await
}

/// Replay a programmatic fixture with no glab on hand.
pub(crate) async fn run_fixture(fixture: &Fixture) -> Result<(), String> {
    run_fixture_with(fixture, Glab::at(PathBuf::from("/nonexistent/glab"))).await
}

async fn run_fixture_with(fixture: &Fixture, glab: Glab) -> Result<(), String> {
    let server = Server::start_fixture(fixture).await;
    let backend = GitLabBackend::for_tests(glab);
    let params = fill(&fixture.params, &server.origin, &server.host);
    let params = params.as_object().cloned().unwrap_or_default();
    let snapshot = CredentialSnapshot::external(
        CredentialMetadata {
            provider: "gitlab".into(),
            origin: server.origin.clone(),
            account: Some("alice".into()),
            secret_kind: None,
        },
        SecretValue::new(TOKEN),
    )
    .map_err(|_| "snapshot".to_owned())?;
    let identity = snapshot.identity().clone();
    let request = PullRequestRef {
        cwd: "/replay/checkout".into(),
        host: params
            .get("host")
            .and_then(Value::as_str)
            .unwrap_or(&server.host)
            .to_owned(),
        repository: params
            .get("repository")
            .and_then(Value::as_str)
            .unwrap_or("status/status")
            .to_owned(),
        number: params
            .get("number")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .and_then(std::num::NonZeroU32::new)
            .unwrap_or(std::num::NonZeroU32::MIN),
    };
    let mut problems = Vec::new();
    let actual: Result<Value, ForgeError> = async {
        if fixture.method == "forge.providers" {
            let list = status::provider_status(
                &backend.shared,
                &request.cwd,
                &identity,
                Some(SecretValue::new(TOKEN)),
                None,
            )
            .await?;
            crate::forge::protocol::validate_providers(list.clone())?;
            return Ok(list);
        }
        let key = admit(&request, &identity)?;
        let client = backend.shared.client(&server.origin)?;
        let call = Call {
            api: GitLabApi::new(client, SecretValue::new(TOKEN), identity.clone()),
            key,
            cwd: request.cwd.to_string_lossy().into_owned(),
        };
        if let Some(op) = read_op(&fixture.method, &params) {
            let value = read_value(&call, &op).await?;
            if let Err(error) = to_forge_read(&op, value.clone(), &request) {
                problems.push(format!("the host refuses the native answer: {error:?}"));
            }
            return Ok(value);
        }
        let mut input = params.clone();
        for key in ["host", "repository", "number"] {
            input.remove(key);
        }
        let input = write_input::admit(&fixture.method, &Value::Object(input))?;
        write_value(&call, &fixture.method, &input).await
    }
    .await;
    problems.extend(server.finish());
    match (&fixture.result, &fixture.error, actual) {
        (Some(expected), _, Ok(mut actual)) => {
            let mut expected = fill(expected, &server.origin, &server.host);
            // The helper answered every provider's status; the native backend answers GitLab's.
            if fixture.method == "forge.providers"
                && let Value::Array(entries) = &mut expected
            {
                entries.retain(|entry| entry["kind"] == "gitlab");
            }
            if actual.to_string().contains(TOKEN) {
                problems.push("the answer contains the token".into());
            }
            if fixture.method == "forge.providers"
                && let Value::Array(entries) = &mut actual
            {
                entries.retain(|entry| entry["kind"] == "gitlab");
            }
            normalize(&mut actual, &expected);
            if actual != expected {
                problems.push(format!(
                    "answer differs:\n native {actual}\n helper {expected}"
                ));
            }
        }
        (Some(_), _, Err(error)) => {
            problems.push(format!(
                "native failed with {error:?} where the helper answered"
            ));
        }
        (None, Some(code), Ok(value)) => {
            problems.push(format!(
                "native answered {value} where the helper failed with {code}"
            ));
        }
        (None, Some(code), Err(error)) => {
            if !same_error(&error, &wire_error(code)) {
                problems.push(format!(
                    "native failed with {error:?} where the helper failed with {code}"
                ));
            }
        }
        (None, None, _) => problems.push("fixture has neither result nor error".into()),
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(format!("{}: {}", fixture.name, problems.join("; ")).replace(TOKEN, "<token>"))
    }
}

/// Replay one fixture with no glab on hand.
pub(crate) async fn run(name: &str) -> Result<(), String> {
    run_with(name, Glab::at(PathBuf::from("/nonexistent/glab"))).await
}

/// Replay every fixture whose name starts with one of `prefixes`; fail with all problems.
pub(crate) async fn run_prefixes(prefixes: &[&str]) {
    let names: Vec<String> = fixture_names()
        .into_iter()
        .filter(|name| prefixes.iter().any(|prefix| name.starts_with(prefix)))
        .collect();
    assert!(!names.is_empty(), "no fixtures for {prefixes:?}");
    let mut failures = Vec::new();
    for name in &names {
        if let Err(problem) = run(name).await {
            failures.push(problem);
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} fixtures failed:\n{}",
        failures.len(),
        names.len(),
        failures.join("\n\n")
    );
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::forge::native::ForgeMethod;

    fn api(backend: &GitLabBackend, server: &Server) -> GitLabApi {
        let snapshot = CredentialSnapshot::external(
            CredentialMetadata {
                provider: "gitlab".into(),
                origin: server.origin.clone(),
                account: Some("alice".into()),
                secret_kind: None,
            },
            SecretValue::new(TOKEN),
        )
        .unwrap();
        GitLabApi::new(
            backend.shared.client(&server.origin).unwrap(),
            SecretValue::new(TOKEN),
            snapshot.identity().clone(),
        )
    }

    #[tokio::test]
    async fn the_replay_server_serves_matches_and_reports_strays_and_leftovers() {
        let fixture = Fixture::load("comment-write");
        let server = Server::start(fixture.exchanges.clone()).await;
        let backend = GitLabBackend::for_tests(Glab::from_path());
        let api = api(&backend, &server);
        let answer = api
            .mutate(
                ForgeMethod::Post,
                "projects/team%2Frepo/merge_requests/7/notes",
                Some(&json!({"body": "Looks good"})),
            )
            .await
            .unwrap();
        assert_eq!(answer.json().unwrap()["id"], json!(19));
        assert!(server.finish().is_empty(), "{:?}", server.finish());
        let stray = api.get("projects/team%2Frepo").await;
        assert!(stray.is_err());
        assert!(
            server.finish()[0].starts_with("unexpected request GET /api/v4/projects/team%2Frepo")
        );

        let server = Server::start(fixture.exchanges).await;
        assert_eq!(server.finish().len(), 1, "an unused exchange is a problem");
        assert_eq!(server.served(), 0);
    }
}
