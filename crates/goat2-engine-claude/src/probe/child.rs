//! Bounded `claude` child processes for probes: capped output, timeouts and process-group
//! cleanup.

use super::*;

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
    let stdout = goat2_engine_api::output_cap::read_bounded_stdout(
        child.take_stdout(),
        MAX_PROBE_OUTPUT_BYTES,
    )
    .await;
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

/// Kills the probe child's process group (Unix) or Job Object (Windows) on cleanup or drop, so a probe
/// never orphans children. Once the leader is reaped its group id may be reused and is not signalled.
pub(super) struct ProbeChildGuard {
    pub(super) child: tokio::process::Child,
    tree: goat2_engine_api::spawn_guard::ProcessTree,
    group: goat2_engine_api::GroupGuard,
}

impl ProbeChildGuard {
    pub(super) fn new(
        child: tokio::process::Child,
        tree: goat2_engine_api::spawn_guard::ProcessTree,
    ) -> Self {
        let group = goat2_engine_api::GroupGuard::new(child.id());
        Self { child, tree, group }
    }

    fn kill_or_disarm(&mut self) {
        if self.child.id().is_some() {
            self.group.kill_now();
            self.tree.kill(&mut self.child);
        } else {
            self.group.disarm();
            self.tree.close();
        }
    }

    pub(super) async fn cleanup(mut self) {
        self.kill_or_disarm();
        let _ = self.child.wait().await;
    }
}

impl Drop for ProbeChildGuard {
    fn drop(&mut self) {
        self.kill_or_disarm();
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
    let remaining = max_total.saturating_sub(*total_read);
    let cap = max_line.min(remaining);
    match goat2_engine_api::process::read_capped_line(reader, cap)
        .await
        .map_err(|e| format!("read probe stdout: {e}"))?
    {
        goat2_engine_api::process::CappedLine::Eof => Ok(None),
        goat2_engine_api::process::CappedLine::Line(line) => {
            *total_read = total_read.saturating_add(line.len().saturating_add(1));
            if *total_read > max_total {
                return Err("claude probe stdout exceeded total byte cap".to_string());
            }
            Ok(Some(line))
        }
        goat2_engine_api::process::CappedLine::TooLong => {
            if remaining < max_line {
                Err("claude probe stdout exceeded total byte cap".to_string())
            } else {
                Err("claude probe stdout line exceeded maximum size".to_string())
            }
        }
    }
}

#[cfg(all(test, unix))]
mod guard_tests {
    use super::*;
    use std::process::Stdio;
    use tokio::io::AsyncWriteExt;

    fn guarded(script: &str) -> ProbeChildGuard {
        let mut cmd = tokio::process::Command::new("/bin/sh");
        cmd.args(["-c", script])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .process_group(0);
        let (child, tree) = goat2_engine_api::spawn_guard::ProcessTree::spawn(&mut cmd, |c| {
            goat2_engine_api::spawn_guard::spawn_locked(|| c.spawn())
        })
        .expect("spawn shell in own process group");
        ProbeChildGuard::new(child, tree)
    }

    async fn answers(cat: &mut ProbeChildGuard) -> bool {
        let mut reply = [0; 3];
        let _ = cat.child.stdin.as_mut().unwrap().write_all(b"hi\n").await;
        let read = cat.child.stdout.as_mut().unwrap().read_exact(&mut reply);
        let read = tokio::time::timeout(Duration::from_secs(10), read).await;
        matches!(read, Ok(Ok(_))) && &reply == b"hi\n"
    }

    #[tokio::test]
    async fn probe_child_guard_does_not_signal_reused_pgid_after_child_reaped() {
        for use_cleanup in [true, false] {
            let mut guard = guarded("exit 0");
            guard.child.wait().await.expect("reap the probe");
            let mut bystander = guarded("exec cat");
            assert!(answers(&mut bystander).await, "bystander started");
            guard.group.pgid = bystander.child.id();
            if use_cleanup {
                guard.cleanup().await;
            } else {
                drop(guard);
            }
            assert!(
                answers(&mut bystander).await,
                "killed, cleanup={use_cleanup}"
            );
        }
    }

    #[tokio::test]
    async fn probe_child_guard_kills_unreaped_process_group() {
        let mut guard = guarded("sleep 60 & echo up; wait");
        let mut stdout = guard.child.stdout.take().unwrap();
        let limit = Duration::from_secs(10);
        let started = tokio::time::timeout(limit, stdout.read_exact(&mut [0; 3])).await;
        started.expect("grandchild started").unwrap();
        guard.cleanup().await;
        // The grandchild holds the pipe too, so EOF proves the whole group is gone.
        let eof = tokio::time::timeout(limit, stdout.read(&mut [0; 1])).await;
        assert_eq!(eof.expect("grandchild survived cleanup").unwrap(), 0);
    }
}
