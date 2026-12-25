//! `goat2 dispatch <message>`: start a thread from a shell or script outside GOAT, as the MCP client whose token is in
//! `GOAT_CLIENT_TOKEN`. It is `thread.launch` over the local `/mcp`, so that token's mode and scopes decide what it may
//! do. The agent and session names only label and group the thread.

use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

use goat2_host_ports::external_jobs::origin::CALLER_TRANSPORT_HEADER;
use serde_json::{Value, json};

use crate::cli::CliOutcome;
use crate::cli::args::ParseError;
use crate::cli::client::{discover_verified_host, scrub_text};

/// The client token (`goat2 auth client create`). Read from the environment so it is in no process list.
pub const TOKEN_ENV: &str = "GOAT_CLIENT_TOKEN";
/// The caller's name for its agent, when `--agent` is absent.
pub const AGENT_ENV: &str = "GOAT_CALLER_AGENT";
/// The caller's session, when `--session` is absent.
pub const SESSION_ENV: &str = "GOAT_CALLER_SESSION";

const USAGE: &str = "usage: goat2 dispatch <message> [--title <text>] [--cwd <dir>] [--host <machine>] [--agent <name>] [--session <id>] [--key <id>]";
const TITLE_MAX_CHARS: usize = 80;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DispatchCli {
    pub message: String,
    pub title: Option<String>,
    pub cwd: Option<String>,
    pub host: Option<String>,
    pub agent: Option<String>,
    pub session: Option<String>,
    pub key: Option<String>,
}

pub fn parse(tail: &[String], json: bool) -> Result<DispatchCli, ParseError> {
    let bad = |message: String| ParseError::new("invalid_arguments", message, json);
    let mut parsed = DispatchCli::default();
    let mut message: Option<String> = None;
    let mut rest = tail.iter();
    while let Some(arg) = rest.next() {
        if !arg.starts_with("--") {
            if message.replace(arg.clone()).is_some() {
                return Err(bad(USAGE.into()));
            }
            continue;
        }
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, value)) => (flag, Some(value.to_owned())),
            None => (arg.as_str(), None),
        };
        let slot = match flag {
            "--title" => &mut parsed.title,
            "--cwd" => &mut parsed.cwd,
            "--host" => &mut parsed.host,
            "--agent" => &mut parsed.agent,
            "--session" => &mut parsed.session,
            "--key" => &mut parsed.key,
            _ => return Err(bad(format!("unknown option for dispatch: {flag}; {USAGE}"))),
        };
        let value = inline
            .or_else(|| rest.next().cloned())
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| bad(format!("{flag} requires a value")))?;
        *slot = Some(value);
    }
    parsed.message = message
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| bad(USAGE.into()))?;
    Ok(parsed)
}

fn env_text(env: &dyn Fn(&str) -> Option<OsString>, name: &str) -> Option<String> {
    env(name)
        .and_then(|value| value.into_string().ok())
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// The `thread.launch` arguments of the command.
fn launch_args(cmd: &DispatchCli, env: &dyn Fn(&str) -> Option<OsString>, here: &Path) -> Value {
    let first_line = cmd.message.trim().lines().next().unwrap_or_default();
    let title = cmd
        .title
        .clone()
        .unwrap_or_else(|| first_line.chars().take(TITLE_MAX_CHARS).collect());
    let mut args = json!({ "title": title, "message": cmd.message });
    // A folder of another machine is that machine's: only a local one can start from here.
    let cwd = match (&cmd.cwd, &cmd.host) {
        (Some(dir), None) => Some(here.join(dir).display().to_string()),
        (None, None) => Some(here.display().to_string()),
        (dir, Some(_)) => dir.clone(),
    };
    let agent = cmd.agent.clone().or_else(|| env_text(env, AGENT_ENV));
    let session = cmd.session.clone().or_else(|| env_text(env, SESSION_ENV));
    for (name, value) in [
        ("cwd", cwd),
        ("host", cmd.host.clone()),
        ("agent", agent),
        ("sessionKey", session),
        ("clientRequestId", cmd.key.clone()),
    ] {
        if let Some(value) = value {
            args[name] = json!(value);
        }
    }
    args
}

pub async fn execute(data_dir: &Path, cmd: &DispatchCli) -> CliOutcome {
    execute_with_env(data_dir, cmd, &|name| std::env::var_os(name)).await
}

async fn execute_with_env(
    data_dir: &Path,
    cmd: &DispatchCli,
    env: &(dyn Fn(&str) -> Option<OsString> + Sync),
) -> CliOutcome {
    let Some(token) = env_text(env, TOKEN_ENV) else {
        return CliOutcome::error(
            "missing_client_token",
            format!(
                "set {TOKEN_ENV} to a client token (goat2 auth client create); an agent in a GOAT thread uses its GOAT tools instead"
            ),
        );
    };
    let here = match std::env::current_dir() {
        Ok(here) => here,
        Err(e) => return CliOutcome::error("invalid_cwd", format!("the current folder: {e}")),
    };
    let args = launch_args(cmd, env, &here);
    let port = match discover_verified_host(data_dir).await {
        Ok((port, _)) => port,
        Err(outcome) => return outcome,
    };
    post(port, token, args).await
}

async fn post(port: u16, token: String, args: Value) -> CliOutcome {
    let secrets = [token.clone()];
    let failed =
        |code: &str, message: String| CliOutcome::error(code, scrub_text(&message, &secrets));
    let client = match reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(120))
        .build()
    {
        Ok(client) => client,
        Err(e) => return failed("connection_failed", format!("local HTTP client: {e}")),
    };
    let sent = client
        .post(format!("http://127.0.0.1:{port}/mcp"))
        .header("accept", "application/json, text/event-stream")
        .header(CALLER_TRANSPORT_HEADER, "cli")
        .bearer_auth(&token)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "goat_call",
                "arguments": { "path": "thread.launch", "args": args },
            },
        }))
        .send()
        .await;
    let answer = match sent {
        Ok(answer) => answer,
        Err(e) => {
            return failed(
                "connection_failed",
                format!("the local host did not answer: {e}"),
            );
        }
    };
    if answer.status() == reqwest::StatusCode::UNAUTHORIZED {
        return failed(
            "unauthorized",
            format!("the local host refused the token in {TOKEN_ENV}"),
        );
    }
    let body: Value = match answer.json().await {
        Ok(body) => body,
        Err(e) => return failed("invalid_response", format!("the local host's answer: {e}")),
    };
    let envelope = body["result"]["content"][0]["text"]
        .as_str()
        .map(goat2_contracts::untrusted::untrusted_tool_json_text)
        .and_then(|text| serde_json::from_str::<Value>(text).ok());
    match envelope {
        Some(envelope) if envelope["status"] == "ok" => {
            CliOutcome::Applied(envelope["value"].clone())
        }
        Some(envelope) => failed(
            envelope["error"]["reason"].as_str().unwrap_or("error"),
            envelope["error"]["message"]
                .as_str()
                .unwrap_or("the launch was refused")
                .to_owned(),
        ),
        None => failed(
            "invalid_response",
            body["error"]["message"]
                .as_str()
                .unwrap_or("the local host gave no answer")
                .to_owned(),
        ),
    }
}

/// The launched thread and its job, for a person.
pub fn render(value: &Value) -> Option<String> {
    let mut text = format!("Started {}", value["threadId"].as_str()?);
    if let Some(host) = value["host"].as_str() {
        text.push_str(&format!(" on {host}"));
    }
    if let Some(job) = value["job"]["title"].as_str() {
        text.push_str(&format!(" in job \"{job}\""));
    }
    Some(text)
}

#[cfg(test)]
#[path = "dispatch_cmd_tests.rs"]
mod tests;
