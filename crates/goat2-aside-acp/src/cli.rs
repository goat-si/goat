//! Official `aside` CLI fallback transport (`exec`, `session resume/steer/queue/stop/delete`, `usage`).
//!
//! Zero-polling streaming over non-JSON stdout/stderr pipes with explicit `--permission`,
//! `NO_COLOR=1`, `NO_UPDATE_NOTIFIER=1`, and `goat2_engine_api::spawn_guard`.

use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::SystemTime;

use goat2_engine_api::process::scrub_host_runtime_env;
use goat2_engine_api::spawn_guard::{NoConsoleWindow, spawn_locked};
use serde_json::{Map, Value, json};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use crate::catalog::{
    DEFAULT_MODEL_ID, MODE_FULL_ACCESS, MODE_GUARD, SPEED_FAST, SPEED_STANDARD, SPEED_ULTRAFAST,
    SessionSelection,
};
use crate::citations::CitationStreamFilter;
use crate::cli_args::{row_title, tool_input};
pub use crate::cli_discovery::{DiscoveredAccount, DiscoveredHost, DiscoveredProfile};
use crate::cli_discovery::{
    parse_accounts_json, parse_hosts_json, parse_profiles_json, validate_cli_selector,
};
use crate::cli_stderr::{StderrEvents, open_stderr};
use crate::config::AsideAcpConfig;
use crate::errors::AsideError;
use crate::prompt::CliPrompt;
use crate::remote_usage::usage_update;
use crate::steer::{CANCELLED, END_TURN, SteerIntake, raised};
use crate::usage::AsideUsageSummary;

/// Longest wait for `aside usage`: its billing reply can take 15 s.
const USAGE_TIMEOUT_SECS: u64 = 19;

/// An old CLI prints its whole help after its error.
const MAX_UNKNOWN_BYTES: usize = 4096;

/// Longest wait for `aside skills list`.
const SKILLS_TIMEOUT_SECS: u64 = 5;

/// Longest wait for read-only discovery commands (`account list`, `host list`, `host profiles`).
const DISCOVERY_TIMEOUT_SECS: u64 = 6;

/// Longest wait for the last output of a CLI that exited.
const LAST_OUTPUT_WAIT: std::time::Duration = std::time::Duration::from_secs(1);

/// Longest time its output is read then.
const LAST_OUTPUT_LIMIT: std::time::Duration = std::time::Duration::from_secs(10);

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
        /// The arguments, unless their text could not be read.
        fields: Option<Map<String, Value>>,
    },
    ToolResult {
        id: String,
        output: String,
        /// The change of a file that the CLI says this call made, as an ACP diff.
        change: Option<Value>,
        images: ResultImages,
        /// The text starts like an error, so the row must show it. How the call ended.
        error_status: Option<&'static str>,
    },
    ErrorLine(String),
    /// Text on stderr that belongs to no part of the turn, such as why the CLI did not start one.
    UnknownLine(String),
}

/// The images a result speaks of. Only a result whose call is certain has any.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum ResultImages {
    #[default]
    None,
    /// The files the CLI says it saved what the REPL displayed to.
    Displayed(Vec<String>),
    /// The file a call read as an image, and when it started.
    Read(String, SystemTime),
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
    let start = goat2_engine_api::aside_cli::launch(&cfg.aside_bin, &|name| std::env::var_os(name));
    let (program, first) =
        start.map_err(|e| AsideError::internal(format!("failed to start aside CLI: {e}")))?;
    let mut cmd = Command::new(program);
    cmd.args(first);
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
    }
    // The CLI reads the selector from here too (AsideAcpConfig::account_selector).
    if cfg.account_selector().is_none() {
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
pub(crate) async fn probe_usage(
    cfg: &AsideAcpConfig,
    account: Option<&str>,
) -> Result<AsideUsageSummary, AsideError> {
    let mut args = vec!["usage".to_owned(), "--json".to_owned()];
    if let Some(account) = account {
        args.extend(["--account".to_owned(), account.to_owned()]);
    }
    let output = run_query(cfg, &args, USAGE_TIMEOUT_SECS).await?;
    let reply: Value = serde_json::from_str(output.trim())
        .map_err(|_| AsideError::internal("aside usage did not answer with JSON"))?;
    AsideUsageSummary::from_cli(&reply)
        .map_err(|error| AsideError::classify(&cfg.without_token(&error.to_string())))
}

/// The size of a session's context as an ACP update, when this CLI and session name one.
pub(crate) async fn context_usage(cfg: &AsideAcpConfig, session_id: &str) -> Option<Value> {
    let mut args = vec!["session".to_owned(), "inspect".to_owned()];
    push_common_scope_flags(cfg, &mut args);
    args.extend(["--json".to_owned(), session_id.to_owned()]);
    let reply = run_query(cfg, &args, 10).await.ok()?;
    let reply: Value = serde_json::from_str(reply.trim()).ok()?;
    let context = reply.pointer("/session/contextWindow")?;
    let tokens = |key| context.get(key).and_then(Value::as_u64).filter(|n| *n > 0);
    Some(usage_update(tokens("usedTokens")?, tokens("totalTokens")))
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
    crate::status::app_open(cfg).await?;
    let output = run_query(cfg, &args, SKILLS_TIMEOUT_SECS).await?;
    serde_json::from_str(output.trim())
        .map_err(|_| AsideError::internal("aside skills list did not answer with JSON"))
}

/// Runs a script that only reads in Aside's REPL.
pub(crate) async fn run_repl(cfg: &AsideAcpConfig, code: &str) -> Result<String, AsideError> {
    let mut args = vec!["repl".to_owned()];
    push_common_scope_flags(cfg, &mut args);
    args.extend(["--".to_owned(), code.to_owned()]);
    run_query(cfg, &args, DISCOVERY_TIMEOUT_SECS).await
}

async fn run_discovery_json(cfg: &AsideAcpConfig, args: &[String]) -> Result<Value, AsideError> {
    crate::status::app_open(cfg).await?;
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

/// A command that only reads, so a slow one is stopped.
pub(crate) async fn run_query(
    cfg: &AsideAcpConfig,
    args: &[String],
    timeout_secs: u64,
) -> Result<String, AsideError> {
    let mut cmd = build_aside_command(cfg, None)?;
    cmd.args(args).kill_on_drop(true);
    finish_short_command(cfg, cmd, timeout_secs).await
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
    let (stderr, stderr_end, reads) = open_stderr()
        .map_err(|e| AsideError::internal(format!("aside CLI stderr pipe unavailable: {e}")))?;
    cmd.args(&args).stderr(stderr);

    let mut child = spawn_locked(|| cmd.spawn())
        .map_err(|e| AsideError::internal(format!("failed to start aside CLI: {e}")))?;
    // It holds stderr open too.
    drop(cmd);
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| AsideError::internal("aside CLI stdout pipe unavailable"))?;

    let observed_session_id = Arc::new(tokio::sync::Mutex::new(
        resume_session_id.map(str::to_owned),
    ));
    let observed_for_stderr = Arc::clone(&observed_session_id);
    let stderr_errors = Arc::new(tokio::sync::Mutex::new(Vec::<String>::new()));
    let stderr_errors_task = Arc::clone(&stderr_errors);
    let tx_stderr = events_tx.clone();
    let printed = Arc::new(watch::channel(()).0);
    let (answered_tx, answered) = watch::channel(());
    let turn_prompts = Arc::clone(&steers.prompts);
    let (exited_tx, mut exited) = watch::channel(false);
    let mut stderr_events = StderrEvents::new(
        reads,
        answered,
        Arc::clone(&printed),
        turn_prompts,
        resume_session_id.map(str::to_owned),
    );

    let scrub = cfg.clone();
    let mut stderr_task = tokio::spawn(async move {
        let mut unknown = String::new();
        while let Some(events) = stderr_events.next().await {
            for ev in events {
                match &ev {
                    CliStreamEvent::SessionId(id) => {
                        *observed_for_stderr.lock().await = Some(id.clone());
                    }
                    CliStreamEvent::ErrorLine(msg) => {
                        stderr_errors_task.lock().await.push(msg.clone());
                    }
                    CliStreamEvent::UnknownLine(line) if unknown.len() < MAX_UNKNOWN_BYTES => {
                        // Secrets go first: a cut one would not be recognised.
                        let line = scrub.without_token(line);
                        let end = line.floor_char_boundary(MAX_UNKNOWN_BYTES - unknown.len());
                        unknown.extend([&line[..end], "\n"]);
                    }
                    _ => {}
                }
                let _ = tx_stderr.send(ev);
            }
        }
        unknown
    });

    let tx_stdout = events_tx.clone();
    let printed_stdout = Arc::clone(&printed);
    let stdout_task = tokio::spawn(async move {
        let mut full_text = String::new();
        let mut citations = CitationStreamFilter::default();
        let mut buf = [0u8; 4096];
        let mut pending = Vec::<u8>::new();
        // All that the exited CLI wrote is in the pipe. A process it left behind may write on without an end.
        let (mut left_to_read, mut last_read) = (1024 * 1024_usize, None);
        loop {
            let n = tokio::select! {
                biased;
                read = stdout.read(&mut buf) => read.unwrap_or(0),
                () = output_left_open(&mut exited) => 0,
            };
            if *exited.borrow() {
                left_to_read = left_to_read.saturating_sub(n);
                last_read.get_or_insert_with(|| Instant::now() + LAST_OUTPUT_LIMIT);
            }
            if n == 0 || left_to_read == 0 || last_read.is_some_and(|last| Instant::now() > last) {
                break;
            }
            printed_stdout.send_replace(());
            pending.extend_from_slice(&buf[..n]);
            let valid_len = utf8_valid_prefix_len(&pending);
            if valid_len > 0 {
                if let Ok(chunk) = std::str::from_utf8(&pending[..valid_len]) {
                    if !chunk.trim().is_empty() {
                        answered_tx.send_replace(());
                    }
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

    exited_tx.send_replace(true);
    tokio::task::spawn_blocking(move || stderr_end.finish());

    // Always drain stderr BEFORE reading `observed_session_id` so buffered session IDs are captured.
    let unknown = match tokio::time::timeout(LAST_OUTPUT_LIMIT, &mut stderr_task).await {
        Ok(unknown) => unknown.unwrap_or_default(),
        Err(_) => {
            stderr_task.abort();
            String::new()
        }
    };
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
        let silent = errs.is_empty() && unknown.trim().is_empty();
        let error = if silent {
            AsideError::internal(format!("aside CLI exited with status {status}"))
        } else if errs.is_empty() {
            // Any text can stand here, so only the errors of an old CLI are recognised in it.
            let old = unknown.lines().find_map(AsideError::outdated);
            old.unwrap_or_else(|| AsideError::internal(unknown))
        } else {
            AsideError::classify(&cfg.without_token(&errs.join("\n")))
        };
        if (silent || matches!(error, AsideError::CliOutdated { .. }))
            && let Err(outdated @ AsideError::CliOutdated { .. }) =
                crate::status::current_cli(cfg).await
        {
            return Err(outdated);
        }
        return Err(error);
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

/// Waits until the CLI exited and then printed nothing more, though another process holds its output open.
async fn output_left_open(exited: &mut watch::Receiver<bool>) {
    raised(exited).await;
    tokio::time::sleep(LAST_OUTPUT_WAIT).await;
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
        CliStreamEvent::SessionId(_)
        | CliStreamEvent::ErrorLine(_)
        | CliStreamEvent::UnknownLine(_) => None,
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
            fields,
        } => {
            let (kind, input) = tool_input(name, args_preview, fields.as_ref());
            Some(json!({
                "sessionUpdate": "tool_call",
                "toolCallId": id,
                "name": name,
                "title": row_title(name, fields.as_ref()),
                "kind": kind,
                "status": "in_progress",
                "rawInput": input
            }))
        }
        CliStreamEvent::ToolResult {
            id,
            change: Some(diff),
            ..
        } => Some(json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": id,
            "status": "completed",
            "kind": "edit",
            "content": [diff]
        })),
        CliStreamEvent::ToolResult {
            id,
            output,
            error_status,
            ..
        } => {
            let mut update = json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": id,
                "status": "completed",
                "content": if output.is_empty() {
                    json!([])
                } else {
                    json!([{ "type": "content", "content": { "type": "text", "text": output } }])
                }
            });
            if let Some(status) = error_status {
                update["status"] = json!(status);
                update["kind"] = json!("other");
            }
            Some(update)
        }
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
            account: Some("u0".to_owned()),
            profile: Some("prof1".to_owned()),
            ..AsideAcpConfig::for_test()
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
            api_token: Some("test-rc-token".to_owned()),
            account: Some("u0".to_owned()),
            host: Some("local".to_owned()),
            ..AsideAcpConfig::for_test()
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
        cfg.account = Some(" Default ".to_owned());
        assert!(!has_account(&cfg, None) && account_env(&cfg) == Some(false));
    }
}
