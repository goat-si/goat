//! The `cloud.*` tools. A call becomes one `cloud_agent` command of this machine, so its receipt, its unknown outcome and the wake rule are
//! the ones every other client gets.

use goat2_contracts::{ClientFrame, CloudAgentControl, CloudAgentRequest, CommandError};
use goat2_host_core::projects::repository_identity::repository_key_from_remote;
use goat2_host_ports::core::workspace_data::WorkspaceData as _;
use goat2_host_ports::mcp::cloud::{CloudStep, is_write, step};
use goat2_host_ports::mcp::failure_classes;

use super::*;
use crate::control::{command_error_to_surface, command_key, redact_host_value};

/// Characters of a session's message in a list. One session answers its whole message.
const LIST_MESSAGE_CHARS: usize = 200;
/// Characters of one value on an approval card. The 16 repositories of a start fit on it.
const CARD_TEXT_CHARS: usize = 200;
const NEW_KEY: &str = "Nothing more was sent. To try again, use a new clientRequestId.";
const LOOK_FIRST: &str = "The step may have happened. Look with cloud.status before anything else, and do not send it again with a new clientRequestId before that.";

fn parse(path: &str, args: &Value) -> Result<CloudStep, Box<SurfaceResult>> {
    match step(path, args) {
        Some(Ok(step)) => Ok(step),
        Some(Err(error)) => Err(Box::new(invalid_params(error.to_string()))),
        None => Err(Box::new(invalid_params("Unknown cloud tool."))),
    }
}

pub(super) async fn handle(host: &Host, caller: &Caller, path: &str, args: Value) -> SurfaceResult {
    let CloudStep {
        request,
        client_request_id,
        lacks_allow_wake,
    } = match parse(path, &args) {
        Ok(step) => step,
        Err(refused) => return *refused,
    };
    if lacks_allow_wake {
        return would_wake();
    }
    // Asked again here: the chat can have received data while a person looked at the card.
    if let Some(refused) = workspace_refusal(host, caller, &request) {
        return refused;
    }
    let key = match &client_request_id {
        Some(_) if !extra_write_caller_live(host, caller) => return no_active_run(),
        Some(id) => command_key(caller, path, id),
        None => goat2_host_kit::util::new_id("cloud"),
    };
    let lists = matches!(request, CloudAgentRequest::Sessions { .. });
    let frame = ClientFrame::CloudAgent {
        req_id: key.clone(),
        client_request_id: key,
        request: Box::new(request),
        machine: None,
    };
    let answer = match host.command(frame).await {
        Ok(value) => value.cloud_agent,
        Err(error) => return refused(host, path, error),
    };
    let Some(Ok(mut value)) = answer.map(|answer| serde_json::to_value(*answer)) else {
        return refused(
            host,
            path,
            crate::api::command_error(
                crate::api::Reason::Internal,
                "The answer could not be read.",
            ),
        );
    };
    if lists {
        shorten(&mut value);
    }
    redact_host_value(host, &mut value);
    SurfaceResult::ok(value)
}

fn shorten(answer: &mut Value) {
    let sessions = answer.get_mut("sessions").and_then(Value::as_array_mut);
    for session in sessions.into_iter().flatten() {
        if let Some(Value::String(message)) = session.get_mut("message") {
            *message = clamp_chars(message, LIST_MESSAGE_CHARS);
        }
    }
}

/// A cloud account is no receiver of the AI-transfer policy, so nobody can agree to it. What a chat
/// with Google Workspace data writes stays here.
fn workspace_refusal(
    host: &Host,
    caller: &Caller,
    request: &CloudAgentRequest,
) -> Option<SurfaceResult> {
    let sends_text = matches!(
        request,
        CloudAgentRequest::Spawn { .. }
            | CloudAgentRequest::Control {
                control: CloudAgentControl::Send { .. },
                ..
            }
    );
    (sends_text && host.keeps_workspace_data(&caller.thread_id)).then(|| {
        SurfaceResult::err(
            ErrorCode::PermissionDenied,
            goat2_contracts::GOOGLE_AI_TRANSFER_BLOCKED,
            "This chat holds Google Workspace data, so it cannot write to a cloud session. Start the session from another chat.",
            false,
        )
    })
}

fn would_wake() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::FailedPrecondition,
        "would_wake",
        "This step can start the session's machine and cost money. Pass allowWake: true when that is wanted.",
        false,
    )
}

fn no_active_run() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::FailedPrecondition,
        "no_active_run",
        "The run that asked has ended, so nothing was sent.",
        false,
    )
}

/// The command keeps the outcome of a write for its key, a refusal too. The router decides from the code and the reason whether a key
/// can run again, so both are chosen here to make it keep the same outcome.
fn refused(host: &Host, path: &str, error: CommandError) -> SurfaceResult {
    let mut result = command_error_to_surface(host, error);
    let SurfaceResult::Error { error } = &mut result else {
        return result;
    };
    if !is_write(path) {
        return result;
    }
    error.retryable = false;
    if matches!(error.code, ErrorCode::UnknownOutcome | ErrorCode::Internal) {
        error.code = ErrorCode::UnknownOutcome;
        error.message = format!("{} {LOOK_FIRST}", error.message);
        return result;
    }
    // Without a class of its own, a reason counts as its code. This code is kept as the final outcome.
    if failure_classes::class_of(&error.reason).is_some() {
        error.reason = format!("cloud_{}", error.reason);
    }
    error.code = ErrorCode::FailedPrecondition;
    error.message = format!("{} {NEW_KEY}", error.message);
    result
}

/// Asks a person before a write, when the thread's mode and the step call for it. Runs before the key is taken.
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' refusal type
pub(super) async fn authorize(
    host: &Host,
    caller: &Caller,
    path: &str,
    args: &Value,
) -> Result<(), SurfaceResult> {
    let step = parse(path, args).map_err(|refused| *refused)?;
    if step.lacks_allow_wake {
        return Err(would_wake());
    }
    if let Some(refused) = workspace_refusal(host, caller, &step.request) {
        return Err(refused);
    }
    let (ask, policy) = policy(path, &step);
    enforce_extra_write(host, caller, path, policy, ask).await
}

fn money(cents: u32) -> String {
    format!("{}.{:02} US dollars", cents / 100, cents % 100)
}

/// An agent's value for the card. Only what ids and addresses are made of stays, so a value cannot read as another line of the card.
fn card_text(text: &str) -> String {
    let plain = |c: char| {
        if c.is_alphanumeric() || "-_.:/@+".contains(c) {
            c
        } else {
            '?'
        }
    };
    clamp_chars(
        &text.chars().map(plain).collect::<String>(),
        CARD_TEXT_CHARS,
    )
}

/// The repository as the runtime names it, such as `github.com/acme/app`. No sign-in data of the address reaches the card.
pub(super) fn repo_name(address: Option<&str>) -> String {
    match address {
        Some(address) => card_text(&repository_key_from_remote(address)),
        None => "a folder without a remote".to_owned(),
    }
}

/// What the card says. It is kept in the thread's log, so the prompt is not in it.
fn policy(path: &str, step: &CloudStep) -> (ExtraWriteAsk, ExtraWritePolicy) {
    let (ask, summary, detail) = match &step.request {
        CloudAgentRequest::Spawn { input } => {
            let provider = goat2_contracts::CloudAgentProviderId::from(input.provider_id);
            let account = input.provider_instance_id.as_ref();
            let repos: Vec<_> = (input.repos.iter())
                .map(|repo| repo_name(repo.remote_url.as_deref()))
                .collect();
            let size = input.vm_preset.as_deref().map(card_text);
            // What it costs comes first, so a long list of repositories never cuts it off.
            let detail = format!(
                "The session can cost money. Cost limit: {}. Machine size: {}. Provider: {}. Account: {}. Repositories: {}.",
                input.max_cost_cents.map_or("none".to_owned(), money),
                size.as_deref().unwrap_or("the provider's default"),
                provider.as_str(),
                account.map_or("the default one".to_owned(), |id| card_text(id.as_str())),
                if repos.is_empty() {
                    "none".to_owned()
                } else {
                    repos.join(", ")
                },
            );
            (
                ExtraWriteAsk::UnlessPersonFullAccess,
                "Allow this agent to start a cloud session?",
                detail,
            )
        }
        CloudAgentRequest::Control { id, control } => match control {
            CloudAgentControl::Wake {} => (
                ExtraWriteAsk::UnlessPersonFullAccess,
                "Allow this agent to wake a cloud session?",
                format!("Session: {id}. Its machine starts and can cost money."),
            ),
            CloudAgentControl::RaiseBudgetAndResume { max_cost_cents } => (
                ExtraWriteAsk::UnlessPersonFullAccess,
                "Allow this agent to raise the cost limit of a cloud session?",
                format!(
                    "Session: {id}. New cost limit: {}. The session goes on.",
                    money(*max_cost_cents)
                ),
            ),
            CloudAgentControl::KeepAwake {} => (
                ExtraWriteAsk::UnlessPersonFullAccess,
                "Allow this agent to keep a cloud session awake?",
                format!("Session: {id}. Its machine stays on and can cost money."),
            ),
            CloudAgentControl::Stop {} => (
                ExtraWriteAsk::UnlessFullAccess,
                "Allow this agent to stop a cloud session?",
                format!("Session: {id}. Its work ends."),
            ),
            _ => (
                ExtraWriteAsk::ApprovalRequired,
                "Allow this agent to let cloud sessions sleep?",
                format!("The agent wants to run {path} on session {id}."),
            ),
        },
        // Reads never reach the gate. Asking is the safe answer if one ever does.
        _ => (
            ExtraWriteAsk::UnlessPersonFullAccess,
            "Allow this agent to use a cloud session?",
            format!("The agent wants to run {path}."),
        ),
    };
    let shared = ask == ExtraWriteAsk::ApprovalRequired;
    let scope = if shared {
        "cloud.control".to_owned()
    } else {
        // The key is part of it, so one approval covers one call.
        let request = serde_json::to_string(&step.request).unwrap_or_default();
        let key = step.client_request_id.as_deref().unwrap_or_default();
        format!("{path}:{}", crate::util::stable_id(&[&request, key]))
    };
    let policy = ExtraWritePolicy {
        scope,
        allow_session: shared,
        summary: summary.to_owned(),
        detail: clamp_chars(&detail, REQUEST_CONTEXT_MAX_CHARS),
        handoff_title: format!(
            "This needs a person's approval for {path}. GOAT asked them on the needs-you card; call again with the same arguments once they answer."
        ),
    };
    (ask, policy)
}
