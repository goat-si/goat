//! One start of a program that knows a sign-in (gh, glab, az), with a time limit and a limit for its output.

use std::ffi::OsString;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use goat2_engine_api::spawn_guard::ProcessTree;
use goat2_host_kit::fenced_start::{NEVER_RAN, never_ran};
use tokio::io::AsyncReadExt;
use tokio::process::Command;

use super::CliCredentialProblem;
use crate::forge::fenced_starts::{self, CredentialFolder};
use crate::worktree::git::GroupGuard;

const REAP_GRACE: Duration = Duration::from_secs(2);
const OUTPUT_CAP: u64 = 64 * 1024;

pub(in crate::forge) struct CliOutput {
    pub(in crate::forge) success: bool,
    pub(in crate::forge) stdout: Vec<u8>,
    pub(super) stderr: Vec<u8>,
}

pub(in crate::forge) enum RunError {
    NotFound,
    Failed,
    TimedOut,
    /// Not started because of the Vault fence, in words for the person.
    Fenced(String),
}

impl RunError {
    pub(super) fn problem(self, host: &str) -> CliCredentialProblem {
        let host = host.to_owned();
        match self {
            Self::NotFound => CliCredentialProblem::GhMissing { host },
            Self::Failed | Self::TimedOut => CliCredentialProblem::Failed { host },
            Self::Fenced(reason) => CliCredentialProblem::Fenced { reason },
        }
    }
}

/// `credential` is the folder for a token in `env`. Behind the Vault fence the program works in it and nobody else sees it.
pub(in crate::forge) async fn run(
    program: &Path,
    args: &[&str],
    env: Vec<(String, OsString)>,
    credential: Option<&CredentialFolder>,
    timeout: Duration,
) -> Result<CliOutput, RunError> {
    let hidden = credential
        .filter(|_| fenced_starts::is_on())
        .map(CredentialFolder::path);
    let folder = hidden.or_else(|| program.parent().filter(|dir| dir.is_dir()));
    let configure = |cmd: &mut std::process::Command| {
        cmd.env_clear()
            .envs(env.iter().map(|(name, value)| (name, value)));
        cmd.args(args);
        if let Some(folder) = folder {
            cmd.current_dir(folder);
        }
    };
    let plain = |cmd: &mut Command| {
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);
        // Windows: gh and all it starts share a job.
        ProcessTree::spawn(cmd, |cmd| {
            goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
        })
    };
    let scope = folder.map_or_else(fenced_starts::anywhere, Path::to_path_buf);
    let private: Vec<&Path> = hidden.into_iter().collect();
    let started = if credential.is_some() {
        let always = || true;
        fenced_starts::start_while(always, program, &scope, &private, false, configure, plain).await
    } else {
        fenced_starts::start(program, &scope, &private, false, configure, plain).await
    };
    let started = started.map_err(|e| match fenced_starts::refusal(&e) {
        Some(reason) => RunError::Fenced(reason),
        None if e.kind() == std::io::ErrorKind::NotFound => RunError::NotFound,
        None => RunError::Failed,
    })?;
    let is_fenced = started.is_fenced;
    let (mut child, tree) = (started.child, started.tree);
    let mut guard = GroupGuard::new(child.id());
    let mut stdout = child.stdout.take().ok_or(RunError::Failed)?;
    let mut stderr = child.stderr.take().ok_or(RunError::Failed)?;
    let deadline = tokio::time::Instant::now() + timeout;
    let mut out = Vec::new();
    let mut err = Vec::new();
    // Pipes first, then reap: until the leader is reaped its process group id stays reserved, so
    // the guard can never signal a reused group.
    let pipes = async {
        let mut limited_out = (&mut stdout).take(OUTPUT_CAP);
        let mut limited_err = (&mut stderr).take(OUTPUT_CAP);
        let (read_out, read_err) = tokio::join!(
            limited_out.read_to_end(&mut out),
            limited_err.read_to_end(&mut err)
        );
        read_out.and(read_err)
    };
    let failure = match tokio::time::timeout_at(deadline, pipes).await {
        Ok(Ok(_)) => None,
        Ok(Err(_)) => Some(RunError::Failed),
        Err(_) => Some(RunError::TimedOut),
    };
    if let Some(failure) = failure {
        stop(&mut child, &tree, &mut guard).await;
        return Err(failure);
    }
    match tokio::time::timeout_at(deadline, child.wait()).await {
        Ok(Ok(status)) => {
            guard.disarm();
            tree.release();
            if never_ran(is_fenced, status.code()) {
                return Err(RunError::Fenced(NEVER_RAN.to_owned()));
            }
            Ok(CliOutput {
                success: status.success(),
                stdout: out,
                stderr: err,
            })
        }
        Ok(Err(_)) => {
            guard.disarm();
            Err(RunError::Failed)
        }
        Err(_) => {
            stop(&mut child, &tree, &mut guard).await;
            Err(RunError::TimedOut)
        }
    }
}

/// Kill a gh child that overran or failed: its process group on Unix, its tree on Windows
/// (descendants included), the child itself, then a bounded reap. A child that is still not reaped
/// is left to the guard's drop (Unix group kill while the leader is unreaped) and kill_on_drop.
async fn stop(child: &mut tokio::process::Child, tree: &ProcessTree, guard: &mut GroupGuard) {
    guard.kill();
    tree.kill(child);
    if tokio::time::timeout(REAP_GRACE, child.wait()).await.is_ok() {
        guard.disarm();
    }
}
