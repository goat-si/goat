//! `goat2 cloud`: sends one `cloud_agent` step to the running host and prints the answer.
//!
//! A write can cost money. From the moment it is sent, a missing answer means that nobody knows whether it happened, so the output
//! says so and names the request id, which repeats the step safely.

use std::path::Path;
use std::time::Duration;

use goat2_contracts::{ClientFrame, CloudAgentRequest, CloudAgentResult, HostFrame};
use serde_json::{Value, json};

use crate::cli::args::CloudCommand;
use crate::cli::client::{COMMAND_TIMEOUT, HostClient};
use crate::cli::{CliOutcome, CliOutput, EXIT_ERROR, EXIT_OK};

const UNKNOWN: &str = "unknown_outcome";

#[derive(Debug)]
struct Failure {
    code: String,
    message: String,
    /// The session the host named with the failure.
    session: Option<String>,
    /// The host answered this step.
    answered: bool,
}

impl Failure {
    fn new(code: &str, message: impl Into<String>, answered: bool) -> Self {
        Self {
            code: code.to_owned(),
            message: message.into(),
            session: None,
            answered,
        }
    }

    fn unanswered(outcome: CliOutcome) -> Self {
        match outcome {
            CliOutcome::Error { code, message } => Self::new(&code, message, false),
            _ => Self::new("protocol_error", "goat2-host gave no answer", false),
        }
    }
}

pub async fn execute_output(data_dir: &Path, command: &CloudCommand, json: bool) -> CliOutput {
    let mut request = command.request.clone();
    if let (CloudAgentRequest::Spawn { input }, Some(path)) = (&mut request, &command.prompt_file) {
        match std::fs::read_to_string(path) {
            Ok(prompt) => input.prompt = prompt,
            Err(error) => {
                let message = format!("the prompt file could not be read: {error}");
                return failed(
                    &Failure::new("invalid_arguments", message, true),
                    None,
                    json,
                );
            }
        }
        // The contract's limits hold for the file's text too.
        let checked = serde_json::to_value(&request).and_then(serde_json::from_value);
        request = match checked {
            Ok(request) => request,
            Err(_) => {
                let message = "the prompt file is empty or too long";
                return failed(
                    &Failure::new("invalid_arguments", message, true),
                    None,
                    json,
                );
            }
        };
    }
    let mut client = match HostClient::connect(data_dir).await {
        Ok(client) => client,
        // Nothing was sent.
        Err(outcome) => {
            let failure = Failure::unanswered(outcome);
            return failed(&failure, None, json);
        }
    };
    let output = run(
        &mut client,
        request,
        command.request_id.clone(),
        COMMAND_TIMEOUT,
        json,
    )
    .await;
    client.close().await;
    output
}

async fn run(
    client: &mut HostClient,
    request: CloudAgentRequest,
    request_id: Option<String>,
    timeout: Duration,
    json: bool,
) -> CliOutput {
    let writes = request.is_write();
    let (id, shown) = match request_id {
        Some(id) => (id.clone(), ShownId::given(&id)),
        None => {
            let id = client.next_id("cloud");
            (id.clone(), ShownId::whole(id))
        }
    };
    let shown = writes.then_some(&shown);
    match exchange(client, request, &id, timeout).await {
        Ok(answer) => succeeded(&answer, shown, json),
        Err(mut failure) => {
            let unsure =
                !failure.answered || [UNKNOWN, "internal"].contains(&failure.code.as_str());
            if writes && unsure {
                failure.code = UNKNOWN.to_owned();
                failure.message = format!(
                    "{}. The step may have happened. Look with goat2 cloud status before you start anything again.",
                    failure.message.trim_end_matches('.')
                );
            }
            failed(&failure, shown, json)
        }
    }
}

async fn exchange(
    client: &mut HostClient,
    request: CloudAgentRequest,
    id: &str,
    timeout: Duration,
) -> Result<CloudAgentResult, Failure> {
    let frame = ClientFrame::CloudAgent {
        req_id: id.to_owned(),
        client_request_id: id.to_owned(),
        request: Box::new(request),
        machine: None,
    };
    let deadline = tokio::time::Instant::now() + timeout;
    client
        .send_frame(&frame)
        .await
        .map_err(Failure::unanswered)?;
    loop {
        let next = client.next_host_frame_opt(Some(deadline)).await;
        match next.map_err(Failure::unanswered)? {
            HostFrame::CommandResult {
                req_id,
                ok,
                value,
                error,
            } if req_id == id => {
                if let Some(answer) = value.filter(|_| ok).and_then(|value| value.cloud_agent) {
                    return Ok(*answer);
                }
                let Some(error) = error else {
                    let message = "goat2-host sent an answer this version cannot read";
                    return Err(Failure::new("protocol_error", message, false));
                };
                let session = error.details.as_ref().and_then(|details| details.get("id"));
                return Err(Failure {
                    session: session.and_then(Value::as_str).map(str::to_owned),
                    ..Failure::new(&error.reason, error.message, true)
                });
            }
            HostFrame::Error {
                req_id: Some(req_id),
                code,
                message,
                ..
            } if req_id == id => return Err(Failure::new(&code, message, true)),
            _ => {}
        }
    }
}

/// A request id as the answer prints it.
struct ShownId {
    text: String,
    is_whole: bool,
}

impl ShownId {
    /// One of ours. It holds no secret, and its random digits can read as a card number.
    fn whole(text: String) -> Self {
        let is_whole = true;
        Self { text, is_whole }
    }

    /// One the person gave, which can hold anything.
    fn given(id: &str) -> Self {
        let mut value = json!(id);
        redact(&mut value);
        let text = value.as_str().unwrap_or_default().to_owned();
        let is_whole = text == id;
        Self { text, is_whole }
    }
}

fn redact(value: &mut Value) {
    crate::control::redact_value(value, &[]);
    crate::auth::client_tokens::redact_client_tokens_value(value);
}

fn failed(failure: &Failure, request_id: Option<&ShownId>, json: bool) -> CliOutput {
    let mut answer = json!({ "status": "error", "code": failure.code, "message": failure.message });
    if let Some(id) = &failure.session {
        answer["sessionId"] = json!(id);
    }
    redact(&mut answer);
    if let Some(id) = request_id {
        answer["requestId"] = json!(id.text);
    }
    if json {
        return CliOutput {
            stdout: answer.to_string(),
            stderr: String::new(),
            exit_code: EXIT_ERROR,
        };
    }
    let text = |key: &str| answer.get(key).and_then(Value::as_str);
    let mut lines = vec![format!(
        "error: {} ({})",
        text("message").unwrap_or_default(),
        text("code").unwrap_or_default()
    )];
    if let Some(id) = text("sessionId") {
        lines.push(format!("Session: {id}"));
    }
    if let Some(ShownId { text: id, is_whole }) = request_id {
        lines.push(format!("Request id: {id}"));
        if failure.code == UNKNOWN {
            let repeat = if *is_whole {
                format!("--request-id {id}")
            } else {
                "the --request-id you gave".to_owned()
            };
            lines.push(format!(
                "The same command with {repeat} asks for its outcome and never runs it twice."
            ));
        }
    }
    CliOutput {
        stdout: String::new(),
        stderr: lines.join("\n"),
        exit_code: EXIT_ERROR,
    }
}

fn succeeded(answer: &CloudAgentResult, request_id: Option<&ShownId>, json: bool) -> CliOutput {
    let mut value = serde_json::to_value(answer).unwrap_or(Value::Null);
    redact(&mut value);
    let stdout = if json {
        value["status"] = json!("ok");
        if let Some(id) = request_id {
            value["requestId"] = json!(id.text);
        }
        value.to_string()
    } else {
        human(&value)
    };
    CliOutput {
        stdout,
        stderr: String::new(),
        exit_code: EXIT_OK,
    }
}

fn rows<'a>(value: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    (value.get(key).and_then(Value::as_array).into_iter()).flatten()
}

fn human(answer: &Value) -> String {
    let text = |value: &Value, key: &str| -> String {
        let found = value.get(key).and_then(Value::as_str);
        found.unwrap_or("-").to_owned()
    };
    match answer.get("kind").and_then(Value::as_str) {
        Some("overview") => {
            let lines = rows(answer, "providers").map(|provider| {
                let accounts: Vec<_> = rows(provider, "accounts")
                    .map(|account| {
                        let id = text(account, "providerInstanceId");
                        format!("{id} ({})", text(account, "state"))
                    })
                    .collect();
                format!(
                    "{}  {}  accounts: {}",
                    text(provider, "providerId"),
                    if provider["available"] == true {
                        "available"
                    } else {
                        "not available"
                    },
                    if accounts.is_empty() {
                        "none".to_owned()
                    } else {
                        accounts.join(", ")
                    }
                )
            });
            lines.collect::<Vec<_>>().join("\n")
        }
        Some("preflight") => {
            let preflight = &answer["preflight"];
            let mut lines = vec![format!(
                "{}  account {}",
                text(preflight, "providerId"),
                text(preflight, "providerInstanceId")
            )];
            for repo in rows(preflight, "repoResults") {
                let fix = repo.get("actionUrl").and_then(Value::as_str);
                lines.push(format!(
                    "  {}  {}{}",
                    text(repo, "repository"),
                    text(repo, "access"),
                    fix.map(|url| format!("  {url}")).unwrap_or_default()
                ));
            }
            for other in rows(preflight, "suggestedAlternatives") {
                if other["coversAll"] == true {
                    let id = text(other, "providerInstanceId");
                    lines.push(format!("  account {id} reaches every repository"));
                }
            }
            lines.join("\n")
        }
        Some("sessions") => {
            let row = |session: &Value| {
                let columns = ["id", "lifecycle", "providerId", "repository", "title"];
                columns.map(|key| text(session, key)).join("  ")
            };
            let mut lines: Vec<_> = rows(answer, "sessions").map(row).collect();
            if lines.is_empty() {
                lines.push("No cloud sessions.".to_owned());
            }
            if let Some(cursor) = answer.get("nextCursor").and_then(Value::as_str) {
                lines.push(format!("More: goat2 cloud list --cursor {cursor}"));
            }
            lines.join("\n")
        }
        Some("session") => {
            let session = &answer["session"];
            let shown = [
                ("Session", "id"),
                ("State", "lifecycle"),
                ("Provider", "providerId"),
                ("Account", "providerInstanceId"),
                ("Title", "title"),
                ("Repository", "repository"),
                ("Branch", "branch"),
                ("Page", "url"),
                ("Pull request", "pullRequestUrl"),
                ("Message", "message"),
                ("As of", "updatedAt"),
            ];
            let lines = shown.iter().filter_map(|(label, key)| {
                let value = session.get(*key).and_then(Value::as_str)?;
                Some(format!("{label}: {value}"))
            });
            lines.collect::<Vec<_>>().join("\n")
        }
        _ => answer.to_string(),
    }
}

#[cfg(test)]
#[path = "cloud_cmd_tests.rs"]
mod tests;
