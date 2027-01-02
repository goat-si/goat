//! Host-side OS sandbox execution hook backed by [`goat2_sandbox`].
//!
//! Opt-in via `GOAT2_SANDBOX_MODE`:
//! - Unset / `off` / `disabled` / `0` / `false`: sandbox wrapper disabled (default).
//! - `enforce` / `strict` / `on` / `1` / `true`: fail-closed OS sandbox with [`NetworkPolicy::Deny`].
//! - `loopback` / `loopback_only`: fail-closed OS sandbox with [`NetworkPolicy::LoopbackOnly`].
//! - Any other value fails closed with [`HostSandboxError::InvalidMode`].
//!
//! On Unix, sandboxed commands execute through `goat2-sandbox-exec --policy-fd <n> -- <program> <args...>`
//! with the serialized [`SandboxPolicy`] delivered via an unlinked anonymous file descriptor
//! (never via environment variables or world-readable temp paths).

#[cfg(unix)]
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

mod config;
mod policy;
mod worktree_git;

#[cfg(windows)]
use goat2_sandbox::NetworkPolicy;
/// Paths a person may approve for one run.
pub use goat2_sandbox::{
    ApprovalDecision as FilesystemAccessDecision, FilesystemAskAccess, FilesystemAskGrant,
    FilesystemAskOutcome, FilesystemAskRule,
};
pub use goat2_sandbox::{
    ContainerBindMountSpec, ContainerLifecycleGate, ContainerMountError, ContainerStartGuard,
    VerifiedBindMount,
};
#[cfg(unix)]
use goat2_sandbox::{MAX_POLICY_BYTES, is_dangerous_env_key};
use goat2_sandbox::{SandboxError, SandboxPolicy};

/// Re-export H-28 dynamic workflow sandbox engine under `sandbox::workflow_sandbox`.
pub use crate::{workflow_access, workflow_sandbox};
pub use config::{
    DEFAULT_SANDBOX_ENV_ALLOW_KEYS, HostSandboxConfig, HostSandboxError, SANDBOX_EXEC_BIN_ENV,
    SANDBOX_LOCAL_PORTS_ENV, SANDBOX_MODE_ENV, SANDBOX_PROXY_PORT_ENV, SandboxExecutionMode,
};
pub(crate) use policy::sandbox_temp_base;
pub use policy::{SandboxTempDir, build_workspace_policy, validate_platform_plan};
#[cfg(windows)]
use worktree_git::refuse_remote_path;
pub use worktree_git::{
    VerifiedWorktreeGitDirs, resolve_verified_worktree_git_dirs,
    resolve_verified_worktree_git_dirs_for, resolve_worktree_git_dir,
};

const LAUNCHER_NAME: &str = if cfg!(windows) {
    "goat2-sandbox-exec.exe"
} else {
    "goat2-sandbox-exec"
};

/// The launcher in the folder where the host program `exe` really lies. The folder of a link to it, such as
/// `~/.local/bin`, can be writable for agents.
pub fn launcher_beside_host(exe: &Path) -> Option<PathBuf> {
    look_beside_host(exe).ok().flatten()
}

/// [launcher_beside_host], and an error when nobody could look or the host itself is gone.
pub(crate) fn look_beside_host(exe: &Path) -> std::io::Result<Option<PathBuf>> {
    let launcher = std::fs::canonicalize(exe)?.with_file_name(LAUNCHER_NAME);
    match launcher.metadata() {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        found => Ok(found?.is_file().then_some(launcher)),
    }
}

/// Resolve the `goat2-sandbox-exec` launcher binary path, failing closed if missing.
pub fn resolve_launcher_binary(configured: Option<&Path>) -> Result<PathBuf, HostSandboxError> {
    if let Some(explicit) = configured {
        if explicit.is_file() {
            return Ok(explicit.to_path_buf());
        }
        return Err(HostSandboxError::LauncherNotFound(
            explicit.display().to_string(),
        ));
    }

    let bin_name = LAUNCHER_NAME;
    let exe = std::env::current_exe();
    if let Some(launcher) = exe.as_deref().ok().and_then(launcher_beside_host) {
        return Ok(launcher);
    }

    if let Ok(exe) = exe
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join(bin_name);
        if sibling.is_file() {
            return Ok(sibling);
        }
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in goat2_engine_api::path_env::executable_folders(&path_var) {
            let candidate = dir.join(bin_name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }

    Err(HostSandboxError::LauncherNotFound(bin_name.to_owned()))
}

/// A prepared sandboxed command and (Unix) the read end of its launcher's status pipe.
#[derive(Debug)]
pub struct PreparedSandboxedCommand<C> {
    command: C,
    /// The read end of the launcher's status pipe (see [LaunchStatus]).
    #[cfg(unix)]
    status: Option<std::io::PipeReader>,
    #[cfg(windows)]
    policy: SandboxPolicy,
}

impl<C> PreparedSandboxedCommand<C> {
    /// Mutable reference to the inner command so callers can configure stdio, process groups, etc.
    pub fn command_mut(&mut self) -> &mut C {
        &mut self.command
    }

    /// Reference to the inner command.
    pub fn command(&self) -> &C {
        &self.command
    }

    /// After the spawn: drop the command (the parent's copies of the child's descriptors) and
    /// return what tells whether the launcher started the program.
    #[cfg(unix)]
    pub fn into_launch_status(self) -> goat2_sandbox::LaunchStatus {
        goat2_sandbox::LaunchStatus::new(self.status)
    }

    /// On Windows, attach a spawned child process to a fail-closed Job Object matching `policy`.
    #[cfg(windows)]
    #[allow(clippy::not_unsafe_ptr_arg_deref)] // reason: goat2_sandbox only passes the raw child HANDLE to the Job Object API
    pub fn apply_windows_job_to_child_handle(
        &self,
        process_handle: *mut std::ffi::c_void,
    ) -> Result<goat2_sandbox::WindowsJobGuard, HostSandboxError> {
        Ok(goat2_sandbox::apply_windows_job_to_process(
            &self.policy,
            process_handle,
        )?)
    }

    /// On Windows, attach a fail-closed Job Object to a `CREATE_SUSPENDED` child process and then
    /// resume its primary thread so zero instructions run outside the Job Object (eliminates TOCTOU).
    #[cfg(windows)]
    #[allow(clippy::not_unsafe_ptr_arg_deref)] // reason: goat2_sandbox only passes the raw child HANDLE to the Job Object API
    pub fn attach_windows_job_and_resume(
        &self,
        process_handle: *mut std::ffi::c_void,
        pid: u32,
    ) -> Result<goat2_sandbox::WindowsJobGuard, HostSandboxError> {
        let guard = goat2_sandbox::apply_windows_job_to_process(&self.policy, process_handle)?;
        goat2_sandbox::resume_windows_process_threads(pid)?;
        Ok(guard)
    }
}

#[cfg(windows)]
impl PreparedSandboxedCommand<tokio::process::Command> {
    /// Configure `CREATE_NO_WINDOW | CREATE_SUSPENDED` so the caller can attach the Windows Job
    /// Object via [`Self::attach_windows_job_and_resume`] before the child executes any code.
    pub fn prepare_windows_suspended_launch(&mut self) {
        const CREATE_SUSPENDED: u32 = 0x0000_0004;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        self.command
            .creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
    }
}

/// After spawning a sandboxed command (its `into_launch_status`): the launcher's answer
/// ([goat2_sandbox::LaunchStatus::wait]), waited on the blocking pool so no runtime thread is held
/// (milliseconds; up to `wait` if it never comes).
#[cfg(unix)]
pub async fn wait_for_launch(
    launch: goat2_sandbox::LaunchStatus,
    wait: std::time::Duration,
) -> Result<(), String> {
    tokio::task::spawn_blocking(move || launch.wait(wait))
        .await
        .unwrap_or_else(|error| Err(format!("waiting for the sandbox launcher: {error}")))
}

#[cfg(unix)]
pub(crate) fn create_unlinked_policy_file(
    payload: &[u8],
) -> Result<std::fs::File, HostSandboxError> {
    if payload.len() > MAX_POLICY_BYTES {
        return Err(HostSandboxError::Policy(SandboxError::PolicyTooLarge {
            limit: MAX_POLICY_BYTES,
            actual: payload.len(),
        }));
    }
    // A sealed memfd (Linux) or a mode-0 unlinked POSIX shm object (elsewhere), CLOEXEC from the
    // start and openable by no other process.
    Ok(goat2_engine_api::process::sealed_payload_file(payload)?)
}

/// Keep what cmd.exe and PowerShell need to start when the environment is scrubbed.
#[cfg(windows)]
pub(crate) fn allow_windows_runtime_env(policy: &mut SandboxPolicy) {
    let keys = &mut policy.env.allow_keys;
    for required in [
        "SystemRoot",
        "WINDIR",
        "COMSPEC",
        "PATHEXT",
        "SystemDrive",
        "OS",
        "PROCESSOR_ARCHITECTURE",
        "NUMBER_OF_PROCESSORS",
    ] {
        if !keys.iter().any(|key| key.eq_ignore_ascii_case(required)) {
            keys.push(required.to_owned());
        }
    }
}

/// Prepare a sandboxed [`std::process::Command`] executing `program` with `args` under `policy`.
///
/// Spawn it through `.command_mut()` without changing stdin or stdout, then (Unix) call
/// [`PreparedSandboxedCommand::into_launch_status`] and wait on it before treating the program as
/// started: a launcher that fails before exec only reports there.
pub fn prepare_sandboxed_std_command<S, I>(
    program: &Path,
    args: I,
    cwd: &Path,
    env_overrides: &[(String, String)],
    policy: &SandboxPolicy,
    launcher_bin: Option<&Path>,
) -> Result<PreparedSandboxedCommand<std::process::Command>, HostSandboxError>
where
    S: AsRef<OsStr>,
    I: IntoIterator<Item = S>,
{
    #[cfg(not(windows))]
    validate_platform_plan(policy)?;
    #[cfg(windows)]
    {
        refuse_remote_path("program", program)?;
        refuse_remote_path("working_dir", cwd)?;
        policy.validate()?;
        if policy.network != NetworkPolicy::Deny {
            return Err(HostSandboxError::Policy(SandboxError::PlatformUnsupported(
                "Windows job/env isolation only accepts NetworkPolicy::Deny",
            )));
        }
        let _ = goat2_sandbox::build_windows_plan(policy)?;
    }

    #[cfg(unix)]
    {
        if policy.block_exec_hijacking {
            let mut check_env: BTreeMap<String, String> = policy.env.set.clone();
            for (k, v) in env_overrides {
                if !is_dangerous_env_key(k) {
                    check_env.insert(k.clone(), v.clone());
                }
            }
            if !check_env.contains_key("PATH")
                && let Ok(host_path) = std::env::var("PATH")
            {
                check_env.insert("PATH".to_owned(), host_path);
            }
            goat2_sandbox::validate_posix_exec_target(program, &check_env)?;
        }
        let telemetry_export_enabled = goat2_engine_api::process::is_telemetry_export_env_enabled();
        let effective_policy = if telemetry_export_enabled && !policy.env.scrub_all {
            let mut updated = policy.clone();
            for (key, _) in std::env::vars() {
                if goat2_sandbox::is_otel_env_key(&key)
                    && !goat2_sandbox::policy::is_dangerous_inherited_env_key(&key)
                    && !updated.env.allow_keys.iter().any(|k| k == &key)
                {
                    updated.env.allow_keys.push(key);
                }
            }
            updated
        } else {
            policy.clone()
        };
        let launcher = resolve_launcher_binary(launcher_bin)?;
        let payload = serde_json::to_vec(&effective_policy)
            .map_err(|err| HostSandboxError::SerializePolicy(err.to_string()))?;
        // The policy (sealed_payload_file, CLOEXEC) goes in as stdin and the status pipe's
        // write end (CLOEXEC) as stdout: std places both with posix_spawn file actions, so they
        // reach this child only, and /bin/sh moves them onto 3 and 4, puts /dev/null on 0 and 1
        // and execs the launcher in the same process. A pre_exec dup2 would make std fork, which
        // on macOS can abort the child (goat2-engine-acp process.rs). The program therefore gets
        // /dev/null as stdin and stdout; callers set only stderr, the group and the like.
        let policy_file = create_unlinked_policy_file(&payload)?;
        // Made under the host's spawn lock (goat2_engine_api::spawn_guard) until both ends are
        // close-on-exec, so no guarded spawn on another thread inherits the status pipe.
        let (status, status_writer) = goat2_engine_api::spawn_guard::create_locked(std::io::pipe)?;
        let mut cmd = std::process::Command::new("/bin/sh");
        cmd.args(["-c", r#"exec "$0" "$@" 3<&0 4>&1 0</dev/null 1>/dev/null"#])
            .arg(launcher)
            .args(["--policy-fd", "3", "--status-fd", "4", "--"])
            .arg(program)
            .args(args)
            .current_dir(cwd)
            .stdin(std::process::Stdio::from(policy_file))
            .stdout(std::process::Stdio::from(status_writer));
        for (k, v) in env_overrides {
            if !is_dangerous_env_key(k) {
                cmd.env(k, v);
            }
        }
        let telemetry_export_enabled = goat2_engine_api::process::is_telemetry_export_env_enabled();
        goat2_sandbox::scrub_inherited_agent_env(&mut cmd, telemetry_export_enabled);
        goat2_sandbox::apply_non_interactive_git_env(&mut cmd);
        goat2_sandbox::scrub_loader_env(&mut cmd);

        Ok(PreparedSandboxedCommand {
            command: cmd,
            status: Some(status),
        })
    }

    #[cfg(windows)]
    {
        let _ = launcher_bin;
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        let mut effective_policy = policy.clone();
        allow_windows_runtime_env(&mut effective_policy);
        if goat2_engine_api::process::is_telemetry_export_env_enabled()
            && !effective_policy.env.scrub_all
        {
            for (key, _) in std::env::vars() {
                if goat2_sandbox::is_otel_env_key(&key)
                    && !goat2_sandbox::is_dangerous_windows_env_key(&key)
                    && !effective_policy
                        .env
                        .allow_keys
                        .iter()
                        .any(|k| k.eq_ignore_ascii_case(&key))
                {
                    effective_policy.env.allow_keys.push(key);
                }
            }
        }
        for (k, v) in env_overrides {
            if !goat2_sandbox::is_dangerous_windows_env_key(k) {
                effective_policy.env.set.insert(k.clone(), v.clone());
            }
        }
        let inherited: Vec<(String, String)> = std::env::vars().collect();
        let env_plan = goat2_sandbox::scrub_windows_environment(&effective_policy, &inherited)?;

        let mut cmd = std::process::Command::new(program);
        cmd.no_console_window();
        cmd.args(args).current_dir(cwd).env_clear();
        for (k, v) in &env_plan.effective_env {
            cmd.env(k, v);
        }
        Ok(PreparedSandboxedCommand {
            command: cmd,
            policy: effective_policy,
        })
    }
}

/// Prepare a sandboxed [`tokio::process::Command`] executing `program` with `args` under `policy`.
///
/// Use it as [`prepare_sandboxed_std_command`] says.
pub fn prepare_sandboxed_tokio_command<S, I>(
    program: &Path,
    args: I,
    cwd: &Path,
    env_overrides: &[(String, String)],
    policy: &SandboxPolicy,
    launcher_bin: Option<&Path>,
) -> Result<PreparedSandboxedCommand<tokio::process::Command>, HostSandboxError>
where
    S: AsRef<OsStr>,
    I: IntoIterator<Item = S>,
{
    let std_prepared =
        prepare_sandboxed_std_command(program, args, cwd, env_overrides, policy, launcher_bin)?;
    #[cfg(unix)]
    {
        Ok(PreparedSandboxedCommand {
            command: tokio::process::Command::from(std_prepared.command),
            status: std_prepared.status,
        })
    }
    #[cfg(windows)]
    {
        Ok(PreparedSandboxedCommand {
            command: tokio::process::Command::from(std_prepared.command),
            policy: std_prepared.policy,
        })
    }
}

pub use crate::sandbox_capture::{
    captured_output_redactor, prepare_sandboxed_captured_tokio_command,
};

#[cfg(test)]
mod tests;
