//! Bounded `claude` child processes for probes: capped output, timeouts and process-group
//! cleanup.

use super::*;

/// Read a probe child's stdout keeping at most `max_bytes` in memory while draining any excess
/// bytes until EOF so finite noisy wrappers do not fail spuriously with `SIGPIPE`.
async fn read_bounded_stdout(
    stdout: Option<tokio::process::ChildStdout>,
    max_bytes: usize,
) -> String {
    let Some(mut stdout) = stdout else {
        return String::new();
    };
    let mut kept = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match stdout.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let remaining = max_bytes.saturating_sub(kept.len());
                if remaining > 0 {
                    kept.extend_from_slice(&buf[..n.min(remaining)]);
                }
            }
        }
    }
    String::from_utf8_lossy(&kept).into_owned()
}

#[derive(Debug, Clone)]
pub(super) enum ProbeRunError {
    NotFound(String),
    PermissionDenied(String),
    TimedOut(String),
    SpawnFailed(String),
    Broken(Option<String>),
}

impl ProbeRunError {
    /// The only part of a failed command's output suitable for a startup error
    /// is a fixed diagnostic returned by node_startup_cause.
    pub(super) fn startup_message(self) -> String {
        match self {
            Self::Broken(Some(cause)) => format!("Claude Code CLI failed to run: {cause}"),
            Self::Broken(None) => {
                "Claude Code CLI failed to run `--version`. Check its permissions and runtime PATH."
                    .into()
            }
            Self::PermissionDenied(_) => {
                "Claude Code CLI could not be executed (permission denied). Check file permissions."
                    .into()
            }
            Self::TimedOut(_) => "Claude Code CLI timed out while checking its version.".into(),
            Self::SpawnFailed(_) => {
                "Claude Code CLI failed to start. Check its installation and runtime PATH.".into()
            }
            Self::NotFound(_) => {
                "Claude Code CLI was not found. Install it or set the binary path.".into()
            }
        }
    }

    fn into_message(self) -> String {
        match self {
            Self::Broken(cause) => cause.unwrap_or_else(|| "Claude version check failed.".into()),
            Self::NotFound(m)
            | Self::PermissionDenied(m)
            | Self::TimedOut(m)
            | Self::SpawnFailed(m) => m,
        }
    }
}

/// Runs `claude <args>` with the instance's environment; (success, stdout, stderr).
pub(crate) async fn run_output(
    options: &LaunchOptions,
    args: &[&str],
) -> Result<(bool, String, String), String> {
    run_output_with_timeout(options, args, PROBE_TIMEOUT).await
}

pub(super) async fn run_output_with_timeout(
    options: &LaunchOptions,
    args: &[&str],
    timeout: Duration,
) -> Result<(bool, String, String), String> {
    run_output_detailed(options, args, timeout)
        .await
        .map_err(ProbeRunError::into_message)
}

pub(super) async fn run_output_detailed(
    options: &LaunchOptions,
    args: &[&str],
    timeout: Duration,
) -> Result<(bool, String, String), ProbeRunError> {
    let mut launch = crate::process::Launch::new(&options.binary);
    launch.args = args.iter().map(std::ffi::OsString::from).collect();
    launch.nice = options.nice;
    launch.kill_grace = Duration::from_secs(1);
    let (removed, set) = cli_env(options);
    launch.env_remove = removed;
    launch = launch
        .without_unrelated_provider_credentials(&crate::process::orphans::CLAUDE_CREDENTIAL_ENV);
    launch.env_remove_prefixes = crate::launch::REMOVED_ENV_PREFIXES
        .map(String::from)
        .to_vec();
    launch.env_set = set
        .into_iter()
        .map(|(k, v)| (std::ffi::OsString::from(k), std::ffi::OsString::from(v)))
        .collect();

    if args == ["--version"] {
        goat2_engine_api::cli::scrub_probe_credentials(&mut launch.env_set, &mut launch.env_remove);
    }
    let is_status = args == ["auth", "status"];
    let timed_out = || {
        ProbeRunError::TimedOut(format!(
            "{} {} timed out",
            options.binary.display(),
            args.join(" ")
        ))
    };
    let deadline = tokio::time::Instant::now() + timeout;
    if is_status {
        closed_network::close_env(&mut launch.env_set);
        let settings =
            tokio::time::timeout_at(deadline, closed_network::settings_override(options))
                .await
                .map_err(|_| timed_out())?;
        launch.args.splice(0..0, settings.into_iter().flatten());
    }
    let permit = if is_status {
        Some(
            rotation::acquire(options, deadline)
                .await
                .ok_or_else(timed_out)?,
        )
    } else {
        None
    };
    crate::fence::outside_projects(&mut launch.cwd);
    let started = match crate::fence::kind(options).await {
        Ok(kind) => {
            launch.fence = kind;
            crate::process::ChildProcess::start(&launch).await
        }
        Err(error) => Err(error),
    };
    let mut child = started.map_err(|error| {
        let msg = error.to_string();
        match error.kind() {
            std::io::ErrorKind::NotFound => ProbeRunError::NotFound(msg),
            std::io::ErrorKind::PermissionDenied => ProbeRunError::PermissionDenied(msg),
            _ => ProbeRunError::SpawnFailed(msg),
        }
    })?;

    if let Some(permit) = permit {
        // Dropping the join handle detaches the worker. It retains the permit
        // and the pipes until the CLI has finished persisting any new login.
        let worker = tokio::spawn(async move {
            let _permit = permit;
            let (stdout, status) = read_and_wait(&mut child).await;
            finish_output(child, stdout, status).await
        });
        return tokio::time::timeout_at(deadline, worker)
            .await
            .map_err(|_| timed_out())?
            .map_err(|_| ProbeRunError::SpawnFailed("Claude status worker stopped".into()));
    }
    match tokio::time::timeout(timeout, read_and_wait(&mut child)).await {
        Ok((stdout, status)) => Ok(finish_output(child, stdout, status).await),
        Err(_) => {
            child.terminate_group().await;
            Err(timed_out())
        }
    }
}

async fn read_and_wait(
    child: &mut crate::process::ChildProcess,
) -> (String, Option<std::process::ExitStatus>) {
    drop(child.take_stdin());
    let stdout = read_bounded_stdout(child.take_stdout(), MAX_PROBE_OUTPUT_BYTES).await;
    (stdout, child.wait().await)
}

async fn finish_output(
    mut child: crate::process::ChildProcess,
    stdout: String,
    status: Option<std::process::ExitStatus>,
) -> (bool, String, String) {
    let mut stderr_closed = child.stderr_closed();
    child.terminate_group().await;
    let _ = tokio::time::timeout(
        Duration::from_millis(250),
        stderr_closed.wait_for(|closed| *closed),
    )
    .await;
    let stderr = child.stderr_tail();
    (status.is_some_and(|s| s.success()), stdout, stderr)
}

/// Runs `claude <args>` with the instance's environment; (success, stdout).
pub(crate) async fn run(options: &LaunchOptions, args: &[&str]) -> Result<(bool, String), String> {
    let (ok, stdout, _stderr) = run_output(options, args).await?;
    Ok((ok, stdout))
}

/// RAII guard that kills the probe child's entire process group (Unix) or Job Object (Windows)
/// on drop (including timeout or cancelled futures) so a `get_usage` probe can never orphan child
/// processes.
pub(super) struct ProbeChildGuard {
    pub(super) child: tokio::process::Child,
    tree: goat2_engine_api::spawn_guard::ProcessTree,
    #[cfg(unix)]
    pgid: Option<u32>,
}

impl ProbeChildGuard {
    pub(super) fn new(
        child: tokio::process::Child,
        tree: goat2_engine_api::spawn_guard::ProcessTree,
    ) -> Self {
        #[cfg(unix)]
        let pgid = child.id();
        Self {
            child,
            tree,
            #[cfg(unix)]
            pgid,
        }
    }

    fn kill_now(&mut self) {
        #[cfg(unix)]
        if let Some(pgid) = self.pgid {
            // SAFETY: plain syscall on our own child's process group id (created via process_group(0)).
            unsafe {
                let _ = libc::kill(-(pgid as libc::pid_t), libc::SIGKILL);
            }
        }
        self.tree.kill(&mut self.child);
    }

    pub(super) async fn cleanup(mut self) {
        self.kill_now();
        let _ = self.child.wait().await;
        #[cfg(unix)]
        {
            self.pgid = None;
        }
    }
}

impl Drop for ProbeChildGuard {
    fn drop(&mut self) {
        self.kill_now();
    }
}

/// Read one `\n`-delimited line from `reader` with strict per-line and total byte caps so noisy
/// or malformed probe stdout cannot cause unbounded allocation.
pub(super) async fn read_capped_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    total_read: &mut usize,
    max_line: usize,
    max_total: usize,
) -> Result<Option<String>, String> {
    let mut buf = Vec::new();
    loop {
        let available = reader
            .fill_buf()
            .await
            .map_err(|e| format!("read probe stdout: {e}"))?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            break;
        }
        let newline_pos = available.iter().position(|&b| b == b'\n');
        let take = newline_pos.map_or(available.len(), |idx| idx + 1);
        *total_read = total_read.saturating_add(take);
        if *total_read > max_total {
            return Err("claude probe stdout exceeded total byte cap".to_string());
        }
        let slice = &available[..take];
        let content_len = if newline_pos.is_some() {
            take - 1
        } else {
            take
        };
        if buf.len().saturating_add(content_len) > max_line {
            return Err("claude probe stdout line exceeded maximum size".to_string());
        }
        buf.extend_from_slice(&slice[..content_len]);
        reader.consume(take);
        if newline_pos.is_some() {
            break;
        }
    }
    if buf.ends_with(b"\r") {
        buf.pop();
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|_| "claude probe stdout was not UTF-8".to_string())
}
