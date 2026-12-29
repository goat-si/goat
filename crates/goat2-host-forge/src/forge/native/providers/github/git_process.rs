//! Stacked PR cascade (v1 `githubStackRebase.ts`). Drop the scratch repository after use. Pass
//! the pinned token only via `http.<remote>.extraheader` in each child's environment. Keep it
//! out of argv, URLs and on-disk config.
//! Apply [crate::forge::child_env::ALLOWED_ENV_VARS] and `apps/forge-helper/src/host/process.ts`
//! rules. Exclude repository selectors, prompts and askpass. Set `LANGUAGE=C`,
//! `GIT_OPTIONAL_LOCKS=0` and append `safe.bareRepository=explicit`, `maintenance.auto=false`
//! and `gc.auto=0` after caller settings.
//! Fence every spawn with [DispatchFence], including local steps, so rotation stops further use.
//! Kill the entire Unix process group or Windows job on timeout, read failure or RPC
//! cancellation so descendants cannot retain the token.

use std::process::Stdio;
use std::time::Duration;

use base64::Engine as _;
use goat2_engine_api::spawn_guard::{NoConsoleWindow, ProcessTree, spawn_locked};
use tokio::io::AsyncReadExt;
use zeroize::Zeroizing;

use super::transport::{Ctx, GhError};
use crate::forge::DispatchFence;
use crate::forge::child_env::ALLOWED_ENV_VARS;
use crate::forge::fenced_starts::{self, CredentialFolder};
use goat2_host_kit::fenced_start::never_ran;

#[cfg(test)]
#[path = "git_process_tests.rs"]
mod tests;

/// v1 `timeoutMs: 120_000` per git step.
const STEP_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_STDOUT: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GitOutput {
    pub exit_code: i32,
    pub stdout: String,
}

/// A scratch repository whose git children may talk to one remote with the pinned token.
pub(crate) struct CredentialedGit {
    directory: CredentialFolder,
    remote: String,
    config: Vec<(String, Zeroizing<String>)>,
    fence: Option<DispatchFence>,
}

impl std::fmt::Debug for CredentialedGit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CredentialedGit")
            .field("remote", &self.remote)
            .finish_non_exhaustive()
    }
}

impl CredentialedGit {
    /// v1 `remoteUrl`: `https://<host>/<owner>/<repo>.git`, or the caller's remote.
    pub fn remote_url(host: &str, repository: &str) -> String {
        format!(
            "https://{}/{repository}.git",
            host.trim().to_ascii_lowercase()
        )
    }

    pub fn remote(&self) -> &str {
        &self.remote
    }

    /// Discard stderr. Spawn failures and timeouts always fail, nonzero exits unless allowed.
    /// Credential changes return the fence error without spawning.
    pub async fn run(&self, args: &[&str], allow_nonzero: bool) -> Result<GitOutput, GhError> {
        let (mut running, is_fenced) = self.spawn(args).await?;
        let mut stdout = running.child.stdout.take().ok_or(GhError::Request)?;
        let work = async {
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 8192];
            loop {
                let read = stdout
                    .read(&mut chunk)
                    .await
                    .map_err(|_| GhError::Request)?;
                if read == 0 {
                    break;
                }
                if buffer.len() + read > MAX_STDOUT {
                    return Err(GhError::Request);
                }
                buffer.extend_from_slice(&chunk[..read]);
            }
            let status = running.finish().await.map_err(|_| GhError::Request)?;
            Ok((status, buffer))
        };
        let (status, buffer) = match tokio::time::timeout(STEP_TIMEOUT, work).await {
            Ok(Ok(done)) => done,
            Ok(Err(error)) => {
                running.end().await;
                return Err(error);
            }
            Err(_) => {
                running.end().await;
                return Err(GhError::Request);
            }
        };
        if never_ran(is_fenced, status.code()) {
            return Err(GhError::Request);
        }
        let exit_code = status.code().unwrap_or(-1);
        if exit_code != 0 && !allow_nonzero {
            return Err(GhError::Request);
        }
        Ok(GitOutput {
            exit_code,
            stdout: String::from_utf8_lossy(&buffer).into_owned(),
        })
    }

    /// Start a process tree under the dispatch fence when present. The flag indicates whether
    /// the Vault fence limits folder access to this start.
    async fn spawn(&self, args: &[&str]) -> Result<(Running, bool), GhError> {
        let refusal = std::sync::Mutex::new(None);
        let refuse = |error| {
            refusal
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .replace(error);
        };
        let plain = |command: &mut tokio::process::Command| {
            command
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            #[cfg(unix)]
            command.process_group(0);
            // On Windows the job must cover both the wrapper and the credentialed git it starts.
            let mut start =
                || ProcessTree::spawn(command, |command| spawn_locked(|| command.spawn()));
            match &self.fence {
                Some(fence) => fence.run(start).unwrap_or_else(|error| {
                    refuse(error);
                    Err(std::io::ErrorKind::Interrupted.into())
                }),
                None => start(),
            }
        };
        let is_current = || match self.fence.as_ref().map(|fence| fence.run(|| ())) {
            Some(Err(error)) => {
                refuse(error);
                false
            }
            _ => true,
        };
        let folder = self.directory.path();
        let private: Vec<&std::path::Path> = fenced_starts::is_on()
            .then_some(folder)
            .into_iter()
            .collect();
        let configure = |command: &mut std::process::Command| self.configure(command, args);
        let program = std::path::Path::new("git");
        let started = fenced_starts::start_while(
            is_current, program, folder, &private, false, configure, plain,
        )
        .await;
        let started = match (
            started,
            refusal
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take(),
        ) {
            (_, Some(error)) => return Err(GhError::Fence(error)),
            (started, None) => started.map_err(|_| GhError::Request)?.ignore_errors(),
        };
        let running = Running {
            child: started.child,
            tree: started.tree,
            reaped: false,
        };
        Ok((running, started.is_fenced))
    }

    fn configure(&self, command: &mut std::process::Command, args: &[&str]) {
        command
            .args(args)
            .current_dir(self.directory.path())
            .env_clear()
            .no_console_window();
        for name in ALLOWED_ENV_VARS {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
        for (name, value) in [
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_CONFIG_GLOBAL", null),
            ("LANGUAGE", "C"),
            ("GIT_OPTIONAL_LOCKS", "0"),
            ("GIT_TERMINAL_PROMPT", "0"),
            ("GCM_INTERACTIVE", "never"),
            ("GIT_ASKPASS", ""),
            ("SSH_ASKPASS", ""),
            ("SSH_ASKPASS_REQUIRE", "never"),
        ] {
            command.env(name, value);
        }
        let safe = [
            ("safe.bareRepository", "explicit"),
            ("maintenance.auto", "false"),
            ("gc.auto", "0"),
            ("core.hooksPath", null),
            ("core.fsmonitor", "false"),
            ("commit.gpgsign", "false"),
            ("tag.gpgsign", "false"),
            ("credential.helper", ""),
            ("protocol.allow", "user"),
            ("protocol.https.allow", "always"),
        ];
        for (index, (key, value)) in self.config.iter().enumerate() {
            command.env(format!("GIT_CONFIG_KEY_{index}"), key);
            command.env(format!("GIT_CONFIG_VALUE_{index}"), value.as_str());
        }
        for (offset, (key, value)) in safe.iter().enumerate() {
            let index = self.config.len() + offset;
            command.env(format!("GIT_CONFIG_KEY_{index}"), key);
            command.env(format!("GIT_CONFIG_VALUE_{index}"), value);
        }
        command.env(
            "GIT_CONFIG_COUNT",
            (self.config.len() + safe.len()).to_string(),
        );
    }
}

/// Even a successful exit can leave a hook with inherited authorization. Kill the whole tree on
/// every exit (`ProcessTree::spawn` sets `kill_on_drop`). Close the Windows job or signal the
/// Unix process group while its unreaped leader still pins the ID.
struct Running {
    child: tokio::process::Child,
    tree: ProcessTree,
    reaped: bool,
}

impl Running {
    /// SIGKILL the leader's process group if the leader is still ours to wait for.
    #[cfg(unix)]
    fn signal_group(&self) {
        if let Some(pid) = self.child.id()
            && leader_exited(pid).is_ok()
        {
            // SAFETY: plain syscall. The child was started with process_group(0) and is not
            // reaped, so -pid names only its own group.
            unsafe {
                libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
            }
        }
    }

    fn kill_tree(&mut self) {
        #[cfg(unix)]
        self.signal_group();
        self.tree.kill(&mut self.child);
    }

    /// The leader ended on its own (its stdout closed): wait for its exit without reaping it, end
    /// what is left of its group while the exited leader still pins the ID, then reap it.
    async fn finish(&mut self) -> std::io::Result<std::process::ExitStatus> {
        #[cfg(unix)]
        if let Some(pid) = self.child.id() {
            let mut pause = Duration::from_millis(1);
            while !leader_exited(pid)? {
                tokio::time::sleep(pause).await;
                pause = (pause * 2).min(Duration::from_millis(20));
            }
            self.signal_group();
        }
        let status = self.child.wait().await;
        self.reaped = true;
        self.tree.close();
        status
    }

    /// Kill the tree and reap the leader.
    async fn end(&mut self) {
        self.kill_tree();
        let _ = self.child.wait().await;
        self.reaped = true;
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if !self.reaped {
            self.kill_tree();
        }
    }
}

/// Whether our unreaped child `pid` has exited; an error once it is no longer ours to wait for
/// (reaped). WNOWAIT leaves it waitable, so its ID cannot be reused while this answers `Ok`.
#[cfg(unix)]
fn leader_exited(pid: u32) -> std::io::Result<bool> {
    // SAFETY: zero is a valid initial value for siginfo_t; waitid only writes into it.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    loop {
        // SAFETY: info is valid writable storage; WNOHANG | WNOWAIT neither blocks nor reaps.
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if result == 0 {
            // SAFETY: waitid initialized info; a zero si_pid means no waitable exit yet.
            return Ok(unsafe { info.si_pid() } != 0);
        }
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

impl Ctx {
    /// A scratch repository for git steps against `remote` under the pinned credential
    /// (`AUTHORIZATION: basic base64(x-access-token:<token>)` as the remote's extra header, and the
    /// committer GOAT <noreply@goat.invalid>). The folder is removed when the value drops.
    pub async fn credentialed_git(&self, remote: &str) -> Result<CredentialedGit, GhError> {
        let directory = CredentialFolder::new("goat-stack-rebase-")
            .await
            .map_err(|_| GhError::Request)?;
        let credential = Zeroizing::new(format!("x-access-token:{}", self.token().expose()));
        let authorization = Zeroizing::new(format!(
            "AUTHORIZATION: basic {}",
            base64::engine::general_purpose::STANDARD.encode(credential.as_bytes())
        ));
        Ok(CredentialedGit {
            directory,
            remote: remote.to_owned(),
            config: vec![
                (format!("http.{remote}.extraheader"), authorization),
                ("user.name".to_owned(), Zeroizing::new("GOAT".to_owned())),
                (
                    "user.email".to_owned(),
                    Zeroizing::new("noreply@goat.invalid".to_owned()),
                ),
            ],
            fence: self.dispatch_fence().cloned(),
        })
    }
}
