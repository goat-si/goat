//! Official `aside` CLI fallback transport (`exec`, `session resume/steer/queue/stop/delete`, `usage`).
//!
//! Zero-polling streaming over non-JSON stdout/stderr pipes with explicit `--permission`,
//! `NO_COLOR=1`, `NO_UPDATE_NOTIFIER=1`, and `goat2_engine_api::spawn_guard`.

use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;

use goat2_engine_api::process::scrub_host_runtime_env;
use goat2_engine_api::spawn_guard::{NoConsoleWindow, spawn_locked};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, watch};

use crate::catalog::{
    DEFAULT_MODEL_ID, MODE_FULL_ACCESS, MODE_GUARD, SPEED_FAST, SPEED_STANDARD, SPEED_ULTRAFAST,
    SessionSelection,
};
use crate::citations::CitationStreamFilter;
pub use crate::cli_discovery::{DiscoveredAccount, DiscoveredHost, DiscoveredProfile};
use crate::cli_discovery::{
    parse_accounts_json, parse_hosts_json, parse_profiles_json, validate_cli_selector,
};
pub use crate::cli_stderr::StderrLineParser;
use crate::config::AsideAcpConfig;
use crate::errors::AsideError;
use crate::prompt::CliPrompt;
use crate::steer::{CANCELLED, END_TURN, SteerIntake, raised};
use crate::usage::AsideUsageSummary;

/// Longest wait for `aside usage`: its billing reply can take 15 s. The host's status check of Aside
/// (goat2-engine-acp probe_aside.rs) waits longer than this and the Remote Control probe together.
const USAGE_TIMEOUT_SECS: u64 = 19;

/// Longest wait for `aside skills list`.
const SKILLS_TIMEOUT_SECS: u64 = 5;

/// Longest wait for read-only discovery commands (`account list`, `host list`, `host profiles`).
const DISCOVERY_TIMEOUT_SECS: u64 = 6;

/// Longest stderr line read; the rest of a longer one is dropped.
const MAX_STDERR_LINE_BYTES: u64 = 1024 * 1024;

/// Longest wait for the last output of a CLI that exited.
const LAST_OUTPUT_WAIT: std::time::Duration = std::time::Duration::from_secs(1);

/// Real-time events streamed from a single `aside` CLI turn.
#[derive(Debug, Clone)]
pub enum CliStreamEvent {
    SessionId(String),
    TextDelta(String),
    ThoughtDelta(String),
    ToolStart {
        id: String,
        name: String,
        args_preview: String,
    },
    ToolResult {
        id: String,
        output: String,
    },
    ErrorLine(String),
}

/// Completed outcome of one `aside` CLI turn.
#[derive(Debug, Clone)]
pub struct CliTurnResult {
    pub aside_session_id: Option<String>,
    pub assistant_text: String,
    pub stop_reason: String,
    /// True when nothing of the turn can still run in Aside: a cancelled turn was stopped (or had no
    /// session ID), and no steer was on its way when the CLI exited.
    pub stop_confirmed: bool,
}

fn build_aside_command(cfg: &AsideAcpConfig, cwd: Option<&str>) -> Result<Command, AsideError> {
    goat2_engine_api::vault_fence::refuse_unasked()
        .map_err(|e| AsideError::internal(e.to_string()))?;
    let mut cmd = Command::new(&cfg.aside_bin);
    scrub_host_runtime_env(cmd.as_std_mut());
    cmd.no_console_window();
    if let Some(dir) = cwd.map(str::trim).filter(|s| !s.is_empty()) {
        if !Path::new(dir).is_dir() {
            return Err(AsideError::invalid_selection(format!(
                "Workspace directory does not exist or is not accessible: {dir}"
            )));
        }
        cmd.current_dir(dir);
    }
    cmd.env("NO_COLOR", "1");
    cmd.env("NO_UPDATE_NOTIFIER", "1");
    cmd.env("ASIDE_CLI_UPDATE_CHECK", "0");
    if let Some(token) = cfg.active_token() {
        cmd.env("ASIDE_API_TOKEN", token);
        // The CLI reads the selector from here too (AsideAcpConfig::account_selector).
        cmd.env_remove("ASIDE_ACCOUNT");
    }
    if cfg.api_url != crate::config::DEFAULT_ASIDE_API_URL {
        cmd.env("ASIDE_API_URL", &cfg.api_url);
    }
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    Ok(cmd)
}

fn push_account_flag(cfg: &AsideAcpConfig, args: &mut Vec<String>) {
    if let Some(account) = cfg.account_selector() {
        args.push("--account".to_owned());
        args.push(account.to_owned());
    }
}

fn push_common_scope_flags(cfg: &AsideAcpConfig, args: &mut Vec<String>) {
    push_account_flag(cfg, args);
    if let Some(host) = &cfg.host {
        args.push("--host".to_owned());
        args.push(host.clone());
    }
}

/// Build the argv list for `aside exec` (new session) or `aside session resume`.
pub fn build_turn_args(
    cfg: &AsideAcpConfig,
    selection: &SessionSelection,
    resume_session_id: Option<&str>,
    prompt: &str,
) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(session_id) = resume_session_id {
        args.push("session".to_owned());
        args.push("resume".to_owned());
        push_common_scope_flags(cfg, &mut args);
        args.push(session_id.to_owned());
        args.push("--".to_owned());
        args.push(prompt.to_owned());
        return args;
    }

    args.push("exec".to_owned());
    push_common_scope_flags(cfg, &mut args);
    if let Some(profile) = &cfg.profile {
        args.push("--profile".to_owned());
        args.push(profile.clone());
    }
    args.push("--agent".to_owned());
    args.push(cfg.caller_agent.clone());

    let perm = if selection.mode == MODE_GUARD {
        MODE_GUARD
    } else {
        MODE_FULL_ACCESS
    };
    args.push("--permission".to_owned());
    args.push(perm.to_owned());

    // The CLI splits at the first "/" and prefers this over --provider, so a model id with slashes
    // must keep its provider in front.
    if selection.model != DEFAULT_MODEL_ID && !selection.model.trim().is_empty() {
        args.push("--model".to_owned());
        args.push(selection.model.clone());
    }
    if !selection.effort.trim().is_empty() && selection.effort != "default" {
        args.push("--effort".to_owned());
        args.push(selection.effort.clone());
    }
    match selection.speed.as_str() {
        SPEED_FAST | SPEED_ULTRAFAST => {
            args.push("--speed".to_owned());
            args.push(selection.speed.clone());
        }
        SPEED_STANDARD | "default" | "" => {}
        other => {
            args.push("--speed".to_owned());
            args.push(other.to_owned());
        }
    }

    args.push("--".to_owned());
    args.push(prompt.to_owned());
    args
}

/// Probe `aside usage --json` for the plan and what is left of it; an error says why there is no answer.
pub async fn probe_usage(cfg: &AsideAcpConfig) -> Result<AsideUsageSummary, AsideError> {
    let mut args = vec!["usage".to_owned(), "--json".to_owned()];
    push_account_flag(cfg, &mut args);
    let output = run_short_command(cfg, &args, USAGE_TIMEOUT_SECS).await?;
    let reply: Value = serde_json::from_str(output.trim())
        .map_err(|_| AsideError::internal("aside usage did not answer with JSON"))?;
    AsideUsageSummary::from_cli(&reply)
        .map_err(|error| AsideError::classify(&cfg.without_token(&error.to_string())))
}

/// Stop an in-flight Aside session via `aside session stop <id>`.
pub async fn stop_session(cfg: &AsideAcpConfig, session_id: &str) -> Result<(), AsideError> {
    let mut args = vec!["session".to_owned(), "stop".to_owned()];
    push_common_scope_flags(cfg, &mut args);
    args.push("--json".to_owned());
    args.push(session_id.to_owned());
    run_short_command(cfg, &args, 10).await.map(|_| ())
}

/// Interrupts the running turn of a session with a message via `aside session steer`. On an idle session
/// Aside starts a run nobody follows, so the caller makes sure that a turn runs.
pub async fn steer_session(
    cfg: &AsideAcpConfig,
    session_id: &str,
    prompt: &str,
) -> Result<(), AsideError> {
    let reply = message_session(cfg, "steer", session_id, prompt).await?;
    let reply: Value = serde_json::from_str(reply.trim()).unwrap_or_default();
    match reply.get("outcome").and_then(Value::as_str) {
        Some(outcome) if outcome != "steered" => Err(AsideError::internal(format!(
            "Aside did not take the message into the running turn: {outcome}"
        ))),
        _ => Ok(()),
    }
}

/// Queues a message behind the running turn of a session via `aside session queue`.
pub async fn queue_session(
    cfg: &AsideAcpConfig,
    session_id: &str,
    prompt: &str,
) -> Result<(), AsideError> {
    message_session(cfg, "queue", session_id, prompt)
        .await
        .map(|_| ())
}

async fn message_session(
    cfg: &AsideAcpConfig,
    verb: &str,
    session_id: &str,
    prompt: &str,
) -> Result<String, AsideError> {
    let mut args = vec!["session".to_owned(), verb.to_owned()];
    push_common_scope_flags(cfg, &mut args);
    args.push("--json".to_owned());
    args.push(session_id.to_owned());
    args.push("--".to_owned());
    args.push(prompt.to_owned());
    let mut cmd = build_aside_command(cfg, None)?;
    // A caller that stops waiting also stops the message.
    cmd.args(args).kill_on_drop(true);
    finish_short_command(cfg, cmd, 10).await
}

/// Delete a local Aside session via `aside session delete <id> --yes`.
pub async fn delete_session(cfg: &AsideAcpConfig, session_id: &str) -> Result<(), AsideError> {
    let mut args = vec!["session".to_owned(), "delete".to_owned()];
    push_common_scope_flags(cfg, &mut args);
    args.push("--yes".to_owned());
    args.push("--json".to_owned());
    args.push(session_id.to_owned());
    run_short_command(cfg, &args, 10).await.map(|_| ())
}

fn push_checked_account_flag(
    cfg: &AsideAcpConfig,
    args: &mut Vec<String>,
) -> Result<(), AsideError> {
    if let Some(account) = cfg.account_selector() {
        let safe = validate_cli_selector("account", account)?;
        args.push("--account".to_owned());
        args.push(safe.to_owned());
    }
    Ok(())
}

fn push_checked_host_flag(cfg: &AsideAcpConfig, args: &mut Vec<String>) -> Result<(), AsideError> {
    if let Some(host) = cfg.host.as_deref() {
        let safe = validate_cli_selector("host", host)?;
        args.push("--host".to_owned());
        args.push(safe.to_owned());
    }
    Ok(())
}

/// `aside skills list --json`, the skills Aside itself reports.
pub(crate) async fn list_skills(cfg: &AsideAcpConfig) -> Result<Value, AsideError> {
    let mut args = ["skills", "list", "--json"].map(str::to_owned).to_vec();
    push_account_flag(cfg, &mut args);
    let mut cmd = build_aside_command(cfg, None)?;
    // It only reads, so a slow one is stopped.
    cmd.args(args).kill_on_drop(true);
    let output = finish_short_command(cfg, cmd, SKILLS_TIMEOUT_SECS).await?;
    serde_json::from_str(output.trim())
        .map_err(|_| AsideError::internal("aside skills list did not answer with JSON"))
}

async fn run_discovery_json(cfg: &AsideAcpConfig, args: &[String]) -> Result<Value, AsideError> {
    let mut cmd = build_aside_command(cfg, None)?;
    // Scrub ambient Aside credentials/routing so discovery strictly reflects `cfg` alone.
    for key in [
        "ASIDE_API_TOKEN",
        "ASIDE_API_URL",
        "ASIDE_ACCOUNT",
        "ASIDE_PROFILE",
        "ASIDE_HOST",
    ] {
        cmd.env_remove(key);
    }
    if let Some(token) = cfg.active_token() {
        cmd.env("ASIDE_API_TOKEN", token);
    }
    cmd.env("ASIDE_API_URL", &cfg.api_url);
    cmd.args(args).kill_on_drop(true);
    let output = finish_short_command(cfg, cmd, DISCOVERY_TIMEOUT_SECS).await?;
    serde_json::from_str(output.trim())
        .map_err(|_| AsideError::internal("aside CLI discovery did not answer with JSON"))
}

/// Bounded read-only `aside account list --json`, returning strictly non-secret selectors/labels.
pub async fn list_accounts(cfg: &AsideAcpConfig) -> Result<Vec<DiscoveredAccount>, AsideError> {
    let args = ["account", "list", "--json"].map(str::to_owned);
    Ok(parse_accounts_json(&run_discovery_json(cfg, &args).await?))
}

/// Bounded read-only `aside host list --json`, returning strictly non-secret host IDs/labels.
pub async fn list_hosts(cfg: &AsideAcpConfig) -> Result<Vec<DiscoveredHost>, AsideError> {
    let mut args = ["host", "list", "--json"].map(str::to_owned).to_vec();
    push_checked_account_flag(cfg, &mut args)?;
    Ok(parse_hosts_json(&run_discovery_json(cfg, &args).await?))
}

/// Bounded read-only `aside host profiles --json`, returning strictly non-secret profile IDs/labels.
pub async fn list_profiles(cfg: &AsideAcpConfig) -> Result<Vec<DiscoveredProfile>, AsideError> {
    let mut args = ["host", "profiles", "--json"].map(str::to_owned).to_vec();
    push_checked_account_flag(cfg, &mut args)?;
    push_checked_host_flag(cfg, &mut args)?;
    Ok(parse_profiles_json(&run_discovery_json(cfg, &args).await?))
}

async fn run_short_command(
    cfg: &AsideAcpConfig,
    args: &[String],
    timeout_secs: u64,
) -> Result<String, AsideError> {
    let mut cmd = build_aside_command(cfg, None)?;
    cmd.args(args);
    finish_short_command(cfg, cmd, timeout_secs).await
}

async fn finish_short_command(
    cfg: &AsideAcpConfig,
    mut cmd: Command,
    timeout_secs: u64,
) -> Result<String, AsideError> {
    let child = spawn_locked(|| cmd.spawn())
        .map_err(|e| AsideError::internal(format!("failed to spawn aside CLI: {e}")))?;
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(timeout_secs),
        child.wait_with_output(),
    )
    .await
    .map_err(|_| AsideError::internal("aside CLI helper command timed out"))?
    .map_err(|e| AsideError::internal(format!("aside CLI command failed: {e}")))?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    if output.status.success() {
        Ok(stdout)
    } else {
        let msg = if !stderr.trim().is_empty() {
            stderr
        } else if !stdout.trim().is_empty() {
            stdout
        } else {
            format!("aside CLI exited with status {}", output.status)
        };
        Err(AsideError::classify(&cfg.without_token(&msg)))
    }
}

/// Parameters for executing a streaming CLI turn.
pub struct CliTurnRequest<'a> {
    pub selection: &'a SessionSelection,
    pub cwd: Option<&'a str>,
    pub resume_session_id: Option<&'a str>,
    pub prompt: &'a str,
    pub cancel_rx: watch::Receiver<bool>,
    pub events_tx: mpsc::UnboundedSender<CliStreamEvent>,
    pub(crate) steers: SteerIntake,
}

/// Execute one streaming turn via the official `aside` CLI.
pub async fn run_streaming_turn(
    cfg: &AsideAcpConfig,
    req: CliTurnRequest<'_>,
) -> Result<CliTurnResult, AsideError> {
    let CliTurnRequest {
        selection,
        cwd,
        resume_session_id,
        prompt,
        mut cancel_rx,
        events_tx,
        mut steers,
    } = req;
    if *cancel_rx.borrow() {
        return Ok(CliTurnResult {
            aside_session_id: resume_session_id.map(str::to_owned),
            assistant_text: String::new(),
            stop_reason: CANCELLED.to_owned(),
            stop_confirmed: true,
        });
    }
    let args = build_turn_args(cfg, selection, resume_session_id, prompt);
    let mut cmd = build_aside_command(cfg, cwd)?;
    cmd.args(&args);

    let mut child = spawn_locked(|| cmd.spawn())
        .map_err(|e| AsideError::internal(format!("failed to start aside CLI: {e}")))?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| AsideError::internal("aside CLI stdout pipe unavailable"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| AsideError::internal("aside CLI stderr pipe unavailable"))?;

    let observed_session_id = Arc::new(tokio::sync::Mutex::new(
        resume_session_id.map(str::to_owned),
    ));
    let observed_for_stderr = Arc::clone(&observed_session_id);
    let stderr_errors = Arc::new(tokio::sync::Mutex::new(Vec::<String>::new()));
    let stderr_errors_task = Arc::clone(&stderr_errors);
    let tx_stderr = events_tx.clone();
    let printed = Arc::new(watch::channel(()).0);
    let printed_stderr = Arc::clone(&printed);

    let stderr_task = tokio::spawn(async move {
        let mut reader = BufReader::new(stderr);
        let mut line = Vec::new();
        let mut parser = StderrLineParser::default();
        let mut open = true;
        let mut line_ended = true;
        while open {
            line.clear();
            open = (&mut reader)
                .take(MAX_STDERR_LINE_BYTES)
                .read_until(b'\n', &mut line)
                .await
                .is_ok_and(|n| n > 0);
            if open {
                printed_stderr.send_replace(());
            }
            let starts_line = std::mem::replace(&mut line_ended, line.ends_with(b"\n"));
            let events = if !open {
                parser.finish()
            } else if starts_line {
                parser.feed_line(&String::from_utf8_lossy(&line))
            } else {
                Vec::new()
            };
            for ev in events {
                match &ev {
                    CliStreamEvent::SessionId(id) => {
                        *observed_for_stderr.lock().await = Some(id.clone());
                    }
                    CliStreamEvent::ErrorLine(msg) => {
                        stderr_errors_task.lock().await.push(msg.clone());
                    }
                    _ => {}
                }
                let _ = tx_stderr.send(ev);
            }
        }
    });

    let tx_stdout = events_tx.clone();
    let printed_stdout = Arc::clone(&printed);
    let stdout_task = tokio::spawn(async move {
        let mut full_text = String::new();
        let mut citations = CitationStreamFilter::default();
        let mut buf = [0u8; 4096];
        let mut pending = Vec::<u8>::new();
        while let Ok(n) = stdout.read(&mut buf).await {
            if n == 0 {
                break;
            }
            printed_stdout.send_replace(());
            pending.extend_from_slice(&buf[..n]);
            let valid_len = utf8_valid_prefix_len(&pending);
            if valid_len > 0 {
                if let Ok(chunk) = std::str::from_utf8(&pending[..valid_len]) {
                    let clean = citations.push(chunk);
                    if !clean.is_empty() {
                        full_text.push_str(&clean);
                        let _ = tx_stdout.send(CliStreamEvent::TextDelta(clean));
                    }
                }
                pending.drain(..valid_len);
            }
        }
        if !pending.is_empty() {
            let tail = String::from_utf8_lossy(&pending).into_owned();
            let clean = citations.push(&tail);
            if !clean.is_empty() {
                full_text.push_str(&clean);
                let _ = tx_stdout.send(CliStreamEvent::TextDelta(clean));
            }
        }
        let rest = citations.finish();
        if !rest.is_empty() {
            full_text.push_str(&rest);
            let _ = tx_stdout.send(CliStreamEvent::TextDelta(rest));
        }
        full_text
    });

    let (over_tx, mut over) = watch::channel(false);
    let cancelled = cancel_rx.clone();
    let running = async {
        let exited = tokio::select! {
            res = child.wait() => Some(res),
            () = raised(&mut cancel_rx) => None,
        };
        let _ = over_tx.send(true);
        exited
    };
    // No steer command outlives this: what it started is stopped below or before the next turn.
    let steering = steer_while_running(
        cfg,
        &observed_session_id,
        &mut steers,
        printed.subscribe(),
        &mut over,
        cancelled,
    );
    // The readers hold the others, so the end of the output shows.
    drop(printed);
    let (exited, steering) = tokio::join!(running, steering);
    let cancelled = exited.is_none();
    let status = match exited {
        Some(res) => {
            res.map_err(|e| AsideError::internal(format!("failed waiting on aside CLI: {e}")))?
        }
        None => {
            terminate_child(&mut child).await;
            child.wait().await.map_err(|e| {
                AsideError::internal(format!("failed reaping cancelled aside CLI: {e}"))
            })?
        }
    };

    // Always drain stderr BEFORE reading `observed_session_id` so buffered session IDs are captured.
    let _ = stderr_task.await;
    let assistant_text = stdout_task.await.unwrap_or_default();
    let session_id = observed_session_id.lock().await.clone();

    if cancelled {
        let stop_confirmed = if let Some(ref id) = session_id {
            stop_session(cfg, id).await.is_ok()
        } else {
            true
        };
        if !stop_confirmed {
            return Err(AsideError::internal(
                "Cancelled locally, but `aside session stop` failed; session kept in recovery journal.",
            ));
        }
        return Ok(CliTurnResult {
            aside_session_id: session_id,
            assistant_text,
            stop_reason: CANCELLED.to_owned(),
            stop_confirmed: true,
        });
    }

    // Aside takes a steer on an idle session too, and works on it with nobody following.
    let left_nothing = match &session_id {
        Some(id) if steering.reached => stop_session(cfg, id).await.is_ok(),
        _ => true,
    };

    if !status.success() {
        let errs = stderr_errors.lock().await;
        let message = if !errs.is_empty() {
            errs.join("\n")
        } else {
            format!("aside CLI exited with status {status}")
        };
        return Err(AsideError::classify(&cfg.without_token(&message)));
    }

    Ok(CliTurnResult {
        aside_session_id: session_id,
        assistant_text,
        stop_reason: END_TURN.to_owned(),
        stop_confirmed: left_nothing,
    })
}

struct Steering {
    /// The files lent to the steers stay until the turn is over.
    _lent: Vec<CliPrompt>,
    /// Aside may have taken a steer.
    reached: bool,
}

/// Sends the steers of a running turn with `aside session steer`. The CLI that runs the turn stays
/// attached and prints what comes of them.
async fn steer_while_running(
    cfg: &AsideAcpConfig,
    session_id: &tokio::sync::Mutex<Option<String>>,
    steers: &mut SteerIntake,
    mut printed: watch::Receiver<()>,
    over: &mut watch::Receiver<bool>,
    cancel: watch::Receiver<bool>,
) -> Steering {
    let mut lent = Vec::new();
    let (mut reached, mut unconfirmed) = (false, false);
    loop {
        let steer = tokio::select! {
            biased;
            () = raised(over) => break,
            steer = steers.ready.recv() => steer,
        };
        let Some(steer) = steer else { break };
        let prompt = match steer.for_cli(cfg.on_this_machine()) {
            Ok(prompt) => prompt,
            Err(error) => {
                steers.prompts.refused(&error);
                continue;
            }
        };
        let Some(id) = session_id.lock().await.clone() else {
            steers.prompts.refused(&AsideError::offline(
                "Aside has not opened the session of the running turn yet.",
            ));
            continue;
        };
        let sent = tokio::select! {
            biased;
            sent = steer_session(cfg, &id, &prompt.text) => Some(sent),
            () = raised(over) => None,
        };
        lent.push(prompt);
        match sent {
            Some(Ok(())) => {}
            Some(Err(error)) => {
                steers.prompts.refused(&error);
                continue;
            }
            None => {
                (reached, unconfirmed) = (true, true);
                break;
            }
        }
        // Aside confirms a steer on an idle session too, and runs it unattached. What the attached CLI
        // prints from here shows that the turn went on.
        printed.mark_unchanged();
        steers.prompts.confirmed();
        reached = true;
        let went_on = tokio::select! {
            biased;
            changed = printed.changed() => changed.is_ok(),
            // The CLI may have exited before its last output was read.
            () = raised(over) => {
                !*cancel.borrow()
                    && tokio::time::timeout(LAST_OUTPUT_WAIT, printed.changed())
                        .await
                        .is_ok_and(|changed| changed.is_ok())
            }
        };
        if !went_on {
            unconfirmed = true;
            break;
        }
        steers.prompts.proven(Some(steer.summary()));
    }
    if unconfirmed {
        steers.prompts.leave_unconfirmed();
    }
    Steering {
        _lent: lent,
        reached,
    }
}

async fn terminate_child(child: &mut tokio::process::Child) {
    #[cfg(unix)]
    if let Some(pid) = child.id().and_then(|p| i32::try_from(p).ok()) {
        // SAFETY: sending SIGTERM to the child process spawned by us.
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
        if tokio::time::timeout(std::time::Duration::from_secs(3), child.wait())
            .await
            .is_ok()
        {
            return;
        }
    }
    let _ = child.kill().await;
}

fn utf8_valid_prefix_len(bytes: &[u8]) -> usize {
    match std::str::from_utf8(bytes) {
        Ok(_) => bytes.len(),
        Err(err) => err.valid_up_to(),
    }
}

/// Convert a CLI stream event into an ACP `session/update` payload.
pub fn cli_event_to_acp_update(event: &CliStreamEvent) -> Option<Value> {
    match event {
        CliStreamEvent::SessionId(_) | CliStreamEvent::ErrorLine(_) => None,
        CliStreamEvent::TextDelta(text) => Some(json!({
            "sessionUpdate": "agent_message_chunk",
            "content": { "type": "text", "text": text }
        })),
        CliStreamEvent::ThoughtDelta(text) => Some(json!({
            "sessionUpdate": "agent_thought_chunk",
            "content": { "type": "text", "text": text }
        })),
        CliStreamEvent::ToolStart {
            id,
            name,
            args_preview,
        } => Some(json!({
            "sessionUpdate": "tool_call",
            "toolCallId": id,
            "title": name,
            "kind": tool_kind_for_name(name),
            "status": "in_progress",
            "rawInput": { "args": args_preview }
        })),
        CliStreamEvent::ToolResult { id, output } => Some(json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": id,
            "status": "completed",
            "content": [{
                "type": "content",
                "content": { "type": "text", "text": output }
            }]
        })),
    }
}

pub fn tool_kind_for_name(name: &str) -> &'static str {
    let lower = name.to_lowercase();
    if lower.contains("bash") || lower.contains("shell") || lower.contains("exec") {
        "execute"
    } else if lower.contains("read") || lower.contains("view") || lower.contains("cat") {
        "read"
    } else if lower.contains("edit") || lower.contains("write") || lower.contains("patch") {
        "edit"
    } else if lower.contains("search") || lower.contains("find") || lower.contains("grep") {
        "search"
    } else if lower.contains("fetch") || lower.contains("browse") || lower.contains("web") {
        "fetch"
    } else {
        "other"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn always_passes_explicit_permission_on_exec() {
        let cfg = AsideAcpConfig {
            aside_bin: "aside".into(),
            api_token: None,
            api_url: crate::config::DEFAULT_ASIDE_API_URL.to_owned(),
            account: Some("u0".to_owned()),
            profile: Some("prof1".to_owned()),
            host: None,
            caller_agent: "other".to_owned(),
            state_dir: "/tmp/s".into(),
            models_config_path: "/tmp/m.toml".into(),
            aside_home: None,
        };
        let sel = SessionSelection {
            model: "opencodex/gpt-6.1-terra".to_owned(),
            effort: "ultrabrowse".to_owned(),
            speed: "fast".to_owned(),
            mode: "guard".to_owned(),
        };
        let args = build_turn_args(&cfg, &sel, None, "hello");
        assert!(args.windows(2).any(|w| w == ["--permission", "guard"]));
        assert!(
            args.windows(2)
                .any(|w| w == ["--model", "opencodex/gpt-6.1-terra"])
        );
        assert!(args.windows(2).any(|w| w == ["--effort", "ultrabrowse"]));
        assert!(args.windows(2).any(|w| w == ["--speed", "fast"]));
    }

    #[test]
    fn a_token_replaces_the_account_selector_in_flags_and_environment() {
        let mut cfg = AsideAcpConfig {
            aside_bin: "aside".into(),
            api_token: Some("test-rc-token".to_owned()),
            api_url: crate::config::DEFAULT_ASIDE_API_URL.to_owned(),
            account: Some("u0".to_owned()),
            profile: None,
            host: Some("local".to_owned()),
            caller_agent: "other".to_owned(),
            state_dir: "/tmp/s".into(),
            models_config_path: "/tmp/m.toml".into(),
            aside_home: None,
        };
        let selection = SessionSelection::default();
        let has_account = |cfg: &AsideAcpConfig, resume: Option<&str>| {
            let args = build_turn_args(cfg, &selection, resume, "hello");
            assert!(args.windows(2).any(|w| w == ["--host", "local"]));
            args.iter().any(|arg| arg == "--account")
        };
        let account_env = |cfg: &AsideAcpConfig| {
            build_aside_command(cfg, None)
                .expect("command")
                .as_std()
                .get_envs()
                .find(|(name, _)| *name == "ASIDE_ACCOUNT")
                .map(|(_, value)| value.is_some())
        };
        assert!(!has_account(&cfg, None) && !has_account(&cfg, Some("ses_1")));
        assert_eq!(account_env(&cfg), Some(false), "removed from the child");
        cfg.api_token = None;
        assert!(has_account(&cfg, None) && has_account(&cfg, Some("ses_1")));
        assert_eq!(account_env(&cfg), None, "left as inherited");
    }

    fn feed(text: &str) -> Vec<CliStreamEvent> {
        let mut parser = StderrLineParser::default();
        let mut events: Vec<_> = text
            .split_inclusive('\n')
            .flat_map(|l| parser.feed_line(l))
            .collect();
        events.extend(parser.finish());
        events
    }

    /// Every started tool: id, name, arguments and the last output reported for it.
    fn tools(text: &str) -> Vec<(String, String, String, String)> {
        let mut tools: Vec<(String, String, String, String)> = Vec::new();
        for event in feed(text) {
            match event {
                CliStreamEvent::ToolStart {
                    id,
                    name,
                    args_preview,
                } => {
                    tools.push((id, name, args_preview, String::new()));
                }
                CliStreamEvent::ToolResult { id, output } => {
                    tools.iter_mut().find(|t| t.0 == id).expect("started").3 = output;
                }
                _ => {}
            }
        }
        tools
    }

    fn tool(id: &str, name: &str, args: &str, output: &str) -> (String, String, String, String) {
        (id.into(), name.into(), args.into(), output.into())
    }

    #[test]
    fn a_call_and_an_output_over_several_lines_belong_together_without_an_id() {
        let text = concat!(
            "repl(code: const a = f(1)\n\n  console.log(\"(\", a)\n)\n",
            " > first\n >\n > third\nopen(url)\n > ok\n"
        );
        let code = "code: const a = f(1)\n\n  console.log(\"(\", a)";
        assert_eq!(
            tools(text),
            [
                tool("cli-tool-1", "repl", code, "first\n\nthird"),
                tool("cli-tool-2", "open", "url", "ok"),
            ]
        );
    }

    #[test]
    fn a_tool_call_over_several_lines_keeps_all_its_arguments() {
        assert_eq!(
            tools("open(\n  url: 'https://example.com',\n  wait: true\n) [tc_1]\n > opened\n"),
            [tool(
                "tc_1",
                "open",
                "url: 'https://example.com',\n  wait: true",
                "opened"
            )]
        );
        // Lines of code that end with ")" or are blank do not end the call.
        assert_eq!(
            tools("repl(code: const a = f()\n\nconsole.log(a)\ng(a))\n > 1\n"),
            [tool(
                "cli-tool-1",
                "repl",
                "code: const a = f()\n\nconsole.log(a)\ng(a)",
                "1"
            )]
        );
    }

    #[test]
    fn a_parenthesis_inside_a_string_does_not_keep_a_call_open() {
        assert_eq!(
            tools("type(text: ':(')\nopen(url)\n > ok\n"),
            [
                tool("cli-tool-1", "type", "text: ':('", ""),
                tool("cli-tool-2", "open", "url", "ok"),
            ]
        );
    }

    #[test]
    fn tool_output_over_several_lines_is_reported_whole() {
        assert_eq!(
            tools(
                "a(x) [1]\n > first\n   second\n\n   Error: quoted(page)\nplain\nb(y) [2]\n > one\n > two\n"
            ),
            [
                tool(
                    "1",
                    "a",
                    "x",
                    "first\n   second\n\n   Error: quoted(page)\nplain"
                ),
                tool("2", "b", "y", "one\ntwo"),
            ]
        );
    }

    #[test]
    fn an_unfinished_tool_call_neither_hides_later_events_nor_grows_without_bound() {
        let events = feed("type(text: ':('\nThinking: next\nopen(url) [tc_2]\n > ok\n");
        assert!(matches!(&events[0], CliStreamEvent::ToolStart { name, .. } if name == "type"));
        assert!(matches!(&events[1], CliStreamEvent::ThoughtDelta(t) if t == "next\n"));
        assert!(matches!(&events[2], CliStreamEvent::ToolStart { id, .. } if id == "tc_2"));

        let long = "é".repeat(200) + "\n";
        let text = format!(
            "run(\n{}) [tc_3]\n > {}",
            long.repeat(500),
            long.repeat(500)
        );
        let found = tools(&text);
        assert_eq!((found.len(), found[0].0.as_str()), (1, "tc_3"));
        assert!(found[0].2.len() < 20_000 && found[0].3.len() < 20_000);
        let one_line = tools(&format!("run({}) [tc_4]\n", "a".repeat(100_000)));
        assert!(one_line[0].2.len() < 20_000);

        // Prose that looks like the start of a call stays a thought.
        let events = feed("Thinking: compare\nfoo(bar and more\nError: stopped\n");
        assert!(
            matches!(&events[1], CliStreamEvent::ThoughtDelta(t) if t.contains("bar and more"))
        );
        assert!(matches!(&events[2], CliStreamEvent::ErrorLine(_)));
    }

    #[test]
    fn parses_non_json_stderr_session_thinking_and_tools() {
        let mut parser = StderrLineParser::default();
        let ev1 = parser.feed_line("created new session: ses_abc123456789\n");
        assert!(matches!(&ev1[0], CliStreamEvent::SessionId(id) if id == "ses_abc123456789"));

        let ev2 = parser.feed_line("Thinking: checking inbox\n");
        assert!(matches!(&ev2[0], CliStreamEvent::ThoughtDelta(t) if t.contains("checking inbox")));

        let ev3 = parser.feed_line("browser_open(url: 'https://example.com') [tc_1]\n");
        assert!(matches!(
            &ev3[0],
            CliStreamEvent::ToolStart { id, name, .. } if id == "tc_1" && name == "browser_open"
        ));

        let ev4 = parser.feed_line(" > opened tab\n");
        assert!(matches!(
            &ev4[0],
            CliStreamEvent::ToolResult { id, output } if id == "tc_1" && output == "opened tab"
        ));
    }
}
