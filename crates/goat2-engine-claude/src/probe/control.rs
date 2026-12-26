//! Isolated stdio control probe (`initialize` and bounded `get_usage`) with explicit
//! cancellation on version failure and per-home OAuth rotation lock safety.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, ChildStdout, Command};

use super::*;

/// Independent bounded deadline for `get_usage` after `initialize` succeeds so a slow usage
/// query never stalls the probe envelope or discards discovered capabilities.
pub(super) const USAGE_PROBE_TIMEOUT: Duration = Duration::from_secs(8);

/// Bounded grace period for draining/reaping a timed-out or failed `initialize` probe child while
/// holding the per-home OAuth rotation lock. Long enough for an in-flight OAuth refresh to persist,
/// short enough that a hung child cannot leak FDs/processes or wedge the rotation lock forever.
pub(super) const CONTROL_DRAIN_TIMEOUT: Duration = Duration::from_secs(10);

/// Upper bound on reaping the child after `SIGKILL` in `ProbeChildGuard::cleanup` so even an
/// uninterruptible child cannot hold the per-home rotation lock indefinitely.
const CONTROL_CLEANUP_TIMEOUT: Duration = Duration::from_secs(2);

pub(super) enum UsageProbeError {
    TimedOut,
    Failed,
}

#[cfg(all(test, unix))]
pub(super) struct ControlProbeResult {
    pub(super) init: Option<Value>,
    pub(super) usage: Option<Result<Value, UsageProbeError>>,
}

/// Explicitly signalled cancellation (e.g. `--version` failure). Dropping the sender without
/// sending (such as an external task abort) intentionally does NOT trigger cancellation so an
/// in-flight OAuth refresh retains the per-home rotation lock until persistence finishes.
pub(super) struct CancelSignal {
    rx: Option<tokio::sync::oneshot::Receiver<()>>,
    cancelled: bool,
}

impl CancelSignal {
    fn new(rx: Option<tokio::sync::oneshot::Receiver<()>>) -> Self {
        Self {
            rx,
            cancelled: false,
        }
    }

    fn is_cancelled(&mut self) -> bool {
        if self.cancelled {
            return true;
        }
        if let Some(rx) = &mut self.rx {
            match rx.try_recv() {
                Ok(()) => {
                    self.cancelled = true;
                    self.rx = None;
                    return true;
                }
                Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                    self.rx = None;
                }
                Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {}
            }
        }
        false
    }

    async fn wait(&mut self) {
        if self.cancelled {
            return;
        }
        match &mut self.rx {
            Some(rx) => match rx.await {
                Ok(()) => {
                    self.cancelled = true;
                    self.rx = None;
                }
                Err(_) => {
                    self.rx = None;
                    std::future::pending::<()>().await;
                }
            },
            None => std::future::pending::<()>().await,
        }
    }
}

/// An isolated control child that has already completed `initialize` and released the startup
/// rotation permit. Reused for a bounded `get_usage` query when `auth status` confirms usage
/// checks apply, or closed immediately otherwise.
pub(super) struct ReadyControlChild {
    options: LaunchOptions,
    stdin: ChildStdin,
    reader: BufReader<ChildStdout>,
    guard: ProbeChildGuard,
    total_read: usize,
}

impl ReadyControlChild {
    pub(super) async fn close(self) {
        drop(self.stdin);
        self.guard.cleanup().await;
    }

    /// Run `get_usage { skip_behaviors: true }` on this already-initialized child under an
    /// independent bounded deadline. Re-acquires the per-home rotation lock for the exchange.
    pub(super) async fn fetch_usage(
        mut self,
        usage_timeout: Duration,
        envelope_deadline: tokio::time::Instant,
    ) -> Result<Value, UsageProbeError> {
        let now = tokio::time::Instant::now();
        let usage_deadline = (now + usage_timeout).min(envelope_deadline);
        if usage_deadline <= now {
            self.close().await;
            return Err(UsageProbeError::TimedOut);
        }
        let Some(permit) = rotation::acquire(&self.options, usage_deadline).await else {
            self.close().await;
            return Err(UsageProbeError::TimedOut);
        };
        let result = match tokio::time::timeout_at(
            usage_deadline,
            send_and_read_usage(&mut self.stdin, &mut self.reader, &mut self.total_read),
        )
        .await
        {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(_)) => Err(UsageProbeError::Failed),
            Err(_) => Err(UsageProbeError::TimedOut),
        };
        drop(self.stdin);
        self.guard.cleanup().await;
        drop(permit);
        result
    }
}

#[derive(Default)]
pub(super) struct InitProbeOutcome {
    pub(super) init: Option<Value>,
    pub(super) child: Option<ReadyControlChild>,
    pub(super) timed_out: bool,
}

enum InitPhase {
    Ok(Value),
    Failed,
    TimedOut,
    Cancelled,
}

async fn send_and_read_initialize(
    stdin: &mut ChildStdin,
    reader: &mut BufReader<ChildStdout>,
    total_read: &mut usize,
) -> Result<Value, String> {
    let init_req = protocol::control_request("probe_init", json!({"subtype": "initialize"}));
    stdin
        .write_all(format!("{init_req}\n").as_bytes())
        .await
        .map_err(|e| format!("write initialize: {e}"))?;
    stdin
        .flush()
        .await
        .map_err(|e| format!("flush initialize: {e}"))?;

    loop {
        let Some(line) = read_capped_line(
            reader,
            total_read,
            MAX_PROBE_LINE_BYTES,
            MAX_PROBE_TOTAL_BYTES,
        )
        .await?
        else {
            return Err("claude probe exited before initialize".to_string());
        };
        if line.trim().is_empty() {
            continue;
        }
        if let Ok(Inbound::ControlResponse { request_id, result }) = protocol::parse_line(&line)
            && request_id == "probe_init"
        {
            return result;
        }
    }
}

async fn send_and_read_usage(
    stdin: &mut ChildStdin,
    reader: &mut BufReader<ChildStdout>,
    total_read: &mut usize,
) -> Result<Value, String> {
    let usage_req = protocol::control_request(
        "probe_usage",
        json!({"subtype": "get_usage", "skip_behaviors": true}),
    );
    stdin
        .write_all(format!("{usage_req}\n").as_bytes())
        .await
        .map_err(|e| format!("write get_usage: {e}"))?;
    stdin
        .flush()
        .await
        .map_err(|e| format!("flush get_usage: {e}"))?;

    loop {
        let Some(line) = read_capped_line(
            reader,
            total_read,
            MAX_PROBE_LINE_BYTES,
            MAX_PROBE_TOTAL_BYTES,
        )
        .await?
        else {
            return Err("claude probe exited before get_usage".to_string());
        };
        if line.trim().is_empty() {
            continue;
        }
        if let Ok(Inbound::ControlResponse { request_id, result }) = protocol::parse_line(&line)
            && request_id == "probe_usage"
        {
            return result;
        }
    }
}

/// Spawn the isolated stdio `initialize` probe in a background task so it can run concurrently
/// with `--version` while preserving per-home OAuth rotation lock safety on external aborts.
pub(super) fn spawn_initialize_probe(
    options: LaunchOptions,
    init_timeout: Duration,
    cwd: Option<PathBuf>,
    cancel: Option<tokio::sync::oneshot::Receiver<()>>,
) -> tokio::task::JoinHandle<InitProbeOutcome> {
    tokio::spawn(async move {
        let mut cancel = CancelSignal::new(cancel);
        let init_deadline = tokio::time::Instant::now() + init_timeout;
        let permit = tokio::select! {
            biased;
            () = cancel.wait() => {
                return InitProbeOutcome::default();
            }
            permit = rotation::acquire(&options, init_deadline) => match permit {
                Some(permit) => permit,
                None => {
                    return InitProbeOutcome {
                        init: None,
                        child: None,
                        timed_out: true,
                    };
                }
            }
        };
        if cancel.is_cancelled() {
            return InitProbeOutcome::default();
        }
        run_initialize(options, init_deadline, cwd, permit, cancel).await
    })
}

async fn run_initialize(
    options: LaunchOptions,
    deadline: tokio::time::Instant,
    cwd: Option<PathBuf>,
    permit: tokio::sync::OwnedMutexGuard<()>,
    mut cancel: CancelSignal,
) -> InitProbeOutcome {
    let Ok((program, prefix)) = select::command_parts(&options) else {
        return InitProbeOutcome::default();
    };
    let mut args: Vec<std::ffi::OsString> =
        probe_args(crate::text_generation::has_managed_mcp_config())
            .into_iter()
            .map(Into::into)
            .collect();
    crate::fence::finish_args(&mut args);
    let mut command = Command::new(program);
    command.args(prefix);
    goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut command);
    command
        .args(args)
        .current_dir(cwd.unwrap_or_else(std::env::temp_dir));
    goat2_engine_api::process::scrub_inherited_env_for_provider(
        command.as_std_mut(),
        &crate::process::orphans::CLAUDE_CREDENTIAL_ENV,
    );
    let (removed, set) = cli_env(&options);
    for name in removed {
        command.env_remove(name);
    }
    for (key, value) in set {
        command.env(key, value);
    }
    // Applied after instance env so probe isolation cannot be defeated by instance variables.
    command.env("ENABLE_CLAUDEAI_MCP_SERVERS", "false");
    command.env("CLAUDE_CODE_AUTO_CONNECT_IDE", "0");
    command.env("CLAUDE_CODE_IDE_SKIP_AUTO_INSTALL", "1");
    goat2_engine_api::node_inspector::remove_inspector_node_options(command.as_std_mut(), true);
    let Ok(mut command) = crate::fence::open(&options, command).await else {
        return InitProbeOutcome::default();
    };
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);

    let (child, tree) =
        match goat2_engine_api::spawn_guard::ProcessTree::spawn(&mut command, |cmd| {
            goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
        }) {
            Ok(spawned) => spawned,
            Err(_) => return InitProbeOutcome::default(),
        };
    let mut guard = ProbeChildGuard::new(child, tree);
    if cancel.is_cancelled() {
        guard.cleanup().await;
        return InitProbeOutcome::default();
    }
    let Some(mut stdin) = guard.child.stdin.take() else {
        guard.cleanup().await;
        return InitProbeOutcome::default();
    };
    let Some(stdout) = guard.child.stdout.take() else {
        drop(stdin);
        guard.cleanup().await;
        return InitProbeOutcome::default();
    };

    let mut reader = BufReader::new(stdout);
    let mut total_read = 0usize;
    let phase = tokio::select! {
        biased;
        () = cancel.wait() => InitPhase::Cancelled,
        res = tokio::time::timeout_at(
            deadline,
            send_and_read_initialize(&mut stdin, &mut reader, &mut total_read),
        ) => match res {
            Ok(Ok(value)) => InitPhase::Ok(value),
            Ok(Err(_)) => InitPhase::Failed,
            Err(_) => InitPhase::TimedOut,
        }
    };

    match phase {
        InitPhase::Ok(value) => {
            // `initialize` has completed and the child is idle on stdin; release the rotation
            // permit so `auth status` can run without waiting on usage queries.
            drop(permit);
            InitProbeOutcome {
                init: Some(value),
                child: Some(ReadyControlChild {
                    options,
                    stdin,
                    reader,
                    guard,
                    total_read,
                }),
                timed_out: false,
            }
        }
        InitPhase::Cancelled => {
            drop(stdin);
            guard.cleanup().await;
            drop(permit);
            InitProbeOutcome::default()
        }
        InitPhase::Failed | InitPhase::TimedOut => {
            drop(stdin);
            // EOF asks the CLI to finish. Keep draining for a bounded grace window so an in-flight
            // OAuth refresh can persist before the next probe starts, then forcibly kill and drop
            // the rotation lock if the child stays hung.
            tokio::spawn(async move {
                let _permit = permit;
                let _ = tokio::time::timeout(CONTROL_DRAIN_TIMEOUT, async {
                    let _ = tokio::io::copy(&mut reader, &mut tokio::io::sink()).await;
                    let _ = guard.child.wait().await;
                })
                .await;
                drop(reader);
                let _ = tokio::time::timeout(CONTROL_CLEANUP_TIMEOUT, guard.cleanup()).await;
            });
            InitProbeOutcome {
                init: None,
                child: None,
                timed_out: matches!(phase, InitPhase::TimedOut),
            }
        }
    }
}

/// Short-lived stdio `initialize`-only probe used for workspace slash-command discovery.
pub(super) async fn probe_initialize_only(
    options: &LaunchOptions,
    timeout: Duration,
    cwd: Option<&std::path::Path>,
) -> Option<Value> {
    let outcome = spawn_initialize_probe(options.clone(), timeout, cwd.map(PathBuf::from), None)
        .await
        .unwrap_or_default();
    if let Some(child) = outcome.child {
        child.close().await;
    }
    outcome.init
}

/// Short-lived stdio control probe: `initialize` and, when `include_usage` is true, `get_usage`
/// over the same isolated child under an independent bounded usage deadline.
#[cfg(all(test, unix))]
pub(super) async fn probe_control_initialize_and_usage(
    options: &LaunchOptions,
    include_usage: bool,
    timeout: Duration,
    cwd: Option<&std::path::Path>,
) -> ControlProbeResult {
    let envelope_deadline = tokio::time::Instant::now() + timeout;
    let outcome = spawn_initialize_probe(options.clone(), timeout, cwd.map(PathBuf::from), None)
        .await
        .unwrap_or_default();
    let usage = if include_usage {
        match outcome.child {
            Some(child) => {
                let usage_timeout = timeout.min(USAGE_PROBE_TIMEOUT);
                Some(child.fetch_usage(usage_timeout, envelope_deadline).await)
            }
            None if outcome.timed_out => Some(Err(UsageProbeError::TimedOut)),
            None => Some(Err(UsageProbeError::Failed)),
        }
    } else {
        if let Some(child) = outcome.child {
            child.close().await;
        }
        None
    };
    ControlProbeResult {
        init: outcome.init,
        usage,
    }
}
