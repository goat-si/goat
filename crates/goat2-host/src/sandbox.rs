//! Host-side OS sandbox execution hook backed by [`goat2_sandbox`].
//!
//! Opt-in via `GOAT2_SANDBOX_MODE`:
//! - Unset / `off` / `disabled` / `0` / `false`: sandbox wrapper disabled (default).
//! - `enforce` / `strict` / `on` / `1` / `true`: fail-closed OS sandbox with [`NetworkPolicy::Deny`].
//! - `loopback` / `loopback_only`: fail-closed OS sandbox with [`NetworkPolicy::LoopbackOnly`].
//! - Any other value fails closed with [`HostSandboxError::InvalidMode`].
//!
//! On Unix, sandboxed commands execute through `goat2-sandbox-exec --policy-fd 3 -- <program> <args...>`
//! with the serialized [`SandboxPolicy`] delivered via an unlinked anonymous file descriptor
//! (never via environment variables or world-readable temp paths).

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use goat2_sandbox::{
    EnvPolicy, MAX_POLICY_BYTES, NetworkPolicy, ResourceLimits, SandboxError, SandboxPolicy,
    is_dangerous_env_key,
};

/// Environment variable controlling host command sandboxing mode.
pub const SANDBOX_MODE_ENV: &str = "GOAT2_SANDBOX_MODE";

/// Optional explicit path override for the `goat2-sandbox-exec` launcher binary.
pub const SANDBOX_EXEC_BIN_ENV: &str = "GOAT2_SANDBOX_EXEC_BIN";

/// Descriptor number on which `goat2-sandbox-exec` reads the serialized policy JSON.
#[cfg(unix)]
const POLICY_FD: i32 = 3;

/// Host command sandbox enforcement mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SandboxExecutionMode {
    /// Do not wrap spawned commands in an OS sandbox (default opt-in behavior).
    #[default]
    Off,
    /// Enforce OS sandbox with all network access denied.
    Enforce,
    /// Enforce OS sandbox allowing loopback networking only.
    EnforceLoopback,
}

impl SandboxExecutionMode {
    /// Parse a raw `GOAT2_SANDBOX_MODE` value fail-closed.
    pub fn parse(raw: &str) -> Result<Self, HostSandboxError> {
        let normalized = raw.trim().to_ascii_lowercase();
        match normalized.as_str() {
            "" | "off" | "disabled" | "0" | "false" => Ok(Self::Off),
            "enforce" | "strict" | "on" | "1" | "true" => Ok(Self::Enforce),
            "loopback" | "loopback_only" => Ok(Self::EnforceLoopback),
            _ => Err(HostSandboxError::InvalidMode(raw.trim().to_owned())),
        }
    }

    /// Read [`SANDBOX_MODE_ENV`] from the current process environment.
    pub fn from_env() -> Result<Self, HostSandboxError> {
        match std::env::var(SANDBOX_MODE_ENV) {
            Ok(raw) => Self::parse(&raw),
            Err(std::env::VarError::NotPresent) => Ok(Self::Off),
            Err(std::env::VarError::NotUnicode(_)) => {
                Err(HostSandboxError::InvalidMode("<non-utf8 value>".to_owned()))
            }
        }
    }

    /// Returns `true` when OS sandbox enforcement is enabled.
    pub const fn is_enabled(self) -> bool {
        !matches!(self, Self::Off)
    }

    /// Network policy corresponding to this enforcement mode.
    pub const fn network_policy(self) -> NetworkPolicy {
        match self {
            Self::Off | Self::Enforce => NetworkPolicy::Deny,
            Self::EnforceLoopback => NetworkPolicy::LoopbackOnly,
        }
    }
}

/// Errors produced while configuring, validating, or preparing a sandboxed host command.
#[derive(Debug, thiserror::Error)]
pub enum HostSandboxError {
    #[error("invalid {SANDBOX_MODE_ENV} value {0:?}: expected off, enforce, or loopback")]
    InvalidMode(String),
    #[error("sandbox policy error: {0}")]
    Policy(#[from] SandboxError),
    #[error("workspace path {path:?} is invalid for sandbox execution: {reason}")]
    InvalidWorkspacePath { path: PathBuf, reason: &'static str },
    #[error("sandbox launcher binary `{0}` was not found; refusing to run unsandboxed")]
    LauncherNotFound(String),
    #[error("failed to serialize sandbox policy: {0}")]
    SerializePolicy(String),
    #[error("sandbox preparation I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Host sandbox configuration applied to opted-in command execution paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostSandboxConfig {
    pub mode: SandboxExecutionMode,
    pub allow_fork: bool,
    pub max_cpu_seconds: Option<u64>,
    pub max_memory_bytes: Option<u64>,
    pub max_open_files: Option<u64>,
    pub max_processes: Option<u64>,
    pub extra_read_paths: Vec<PathBuf>,
    pub extra_write_paths: Vec<PathBuf>,
    pub launcher_bin: Option<PathBuf>,
}

impl Default for HostSandboxConfig {
    fn default() -> Self {
        Self {
            mode: SandboxExecutionMode::Off,
            allow_fork: true,
            max_cpu_seconds: None,
            max_memory_bytes: None,
            max_open_files: None,
            max_processes: None,
            extra_read_paths: Vec::new(),
            extra_write_paths: Vec::new(),
            launcher_bin: None,
        }
    }
}

impl HostSandboxConfig {
    /// Load host sandbox configuration from environment variables (`GOAT2_SANDBOX_MODE` and
    /// optional `GOAT2_SANDBOX_EXEC_BIN`).
    pub fn from_env() -> Result<Self, HostSandboxError> {
        let mode = SandboxExecutionMode::from_env()?;
        let launcher_bin = std::env::var_os(SANDBOX_EXEC_BIN_ENV)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        Ok(Self {
            mode,
            launcher_bin,
            ..Self::default()
        })
    }
}

/// Build and eagerly validate a [`SandboxPolicy`] scoped to `workspace_root` (read/write) plus
/// minimal OS runtime read paths and explicit extra read/write paths.
pub fn build_workspace_policy(
    workspace_root: &Path,
    extra_read_paths: &[PathBuf],
    extra_write_paths: &[PathBuf],
    config: &HostSandboxConfig,
) -> Result<SandboxPolicy, HostSandboxError> {
    if !workspace_root.is_absolute() {
        return Err(HostSandboxError::InvalidWorkspacePath {
            path: workspace_root.to_path_buf(),
            reason: "workspace_root must be an absolute path",
        });
    }

    let mut read_paths = default_runtime_read_paths();
    for path in extra_read_paths.iter().chain(&config.extra_read_paths) {
        if !read_paths.contains(path) {
            read_paths.push(path.clone());
        }
    }

    let mut write_paths = vec![workspace_root.to_path_buf()];
    for path in extra_write_paths.iter().chain(&config.extra_write_paths) {
        if !write_paths.contains(path) {
            write_paths.push(path.clone());
        }
    }

    let policy = SandboxPolicy {
        version: goat2_sandbox::POLICY_VERSION,
        read_paths,
        write_paths,
        network: config.mode.network_policy(),
        env: EnvPolicy {
            // Preserve normal command environment while goat2-sandbox still unconditionally
            // strips dangerous loader/runtime-injection variables (LD_PRELOAD, DYLD_*, etc.).
            scrub_all: false,
            allow_keys: Vec::new(),
            set: Default::default(),
        },
        limits: ResourceLimits {
            max_cpu_seconds: config.max_cpu_seconds,
            max_memory_bytes: config.max_memory_bytes,
            max_open_files: config.max_open_files,
            max_processes: config.max_processes,
            max_file_size_bytes: None,
            disable_core_dumps: true,
        },
        allow_exec: true,
        allow_fork: config.allow_fork,
        working_dir: Some(workspace_root.to_path_buf()),
    };

    policy.validate()?;
    validate_platform_plan(&policy)?;
    Ok(policy)
}

/// Eagerly compile and validate the current target OS's native sandbox plan so misconfigurations
/// fail closed before spawning any subprocess.
pub fn validate_platform_plan(policy: &SandboxPolicy) -> Result<(), HostSandboxError> {
    policy.validate()?;
    #[cfg(target_os = "macos")]
    {
        let _ = goat2_sandbox::compile_seatbelt_profile(policy)?;
    }
    #[cfg(target_os = "linux")]
    {
        #[cfg(target_arch = "x86_64")]
        let arch = goat2_sandbox::SeccompArch::X86_64;
        #[cfg(target_arch = "aarch64")]
        let arch = goat2_sandbox::SeccompArch::Aarch64;
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        return Err(HostSandboxError::Policy(SandboxError::PlatformUnsupported(
            "unsupported Linux architecture for seccomp",
        )));
        let _ = goat2_sandbox::build_linux_plan(policy, arch)?;
    }
    #[cfg(windows)]
    {
        let _ = goat2_sandbox::build_windows_plan(policy)?;
    }
    Ok(())
}

fn default_runtime_read_paths() -> Vec<PathBuf> {
    #[cfg(unix)]
    {
        let mut paths = vec![PathBuf::from("/bin"), PathBuf::from("/usr/bin")];
        #[cfg(target_os = "linux")]
        let candidates = [
            "/lib",
            "/lib64",
            "/usr/lib",
            "/usr/lib64",
            "/usr/libexec",
            "/etc",
            "/dev/null",
        ];
        #[cfg(target_os = "macos")]
        let candidates = ["/usr/local/bin", "/opt/homebrew", "/etc"];
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let candidates: [&str; 0] = [];
        for dir in candidates {
            let p = PathBuf::from(dir);
            if p.exists() && !paths.contains(&p) {
                paths.push(p);
            }
        }
        paths
    }
    #[cfg(windows)]
    {
        let mut paths = Vec::new();
        if let Some(root) = std::env::var_os("SystemRoot").filter(|v| !v.is_empty()) {
            paths.push(PathBuf::from(root));
        }
        paths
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

    let bin_name = if cfg!(windows) {
        "goat2-sandbox-exec.exe"
    } else {
        "goat2-sandbox-exec"
    };

    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join(bin_name);
        if sibling.is_file() {
            return Ok(sibling);
        }
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(bin_name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }

    Err(HostSandboxError::LauncherNotFound(bin_name.to_owned()))
}

/// A prepared command paired with OS resources (such as the open policy descriptor on Unix) that
/// MUST remain alive until `Command::spawn` completes.
#[derive(Debug)]
pub struct PreparedSandboxedCommand<C> {
    command: C,
    #[cfg(unix)]
    _policy_file: Option<std::fs::File>,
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

    /// On Windows, attach a spawned child process to a fail-closed Job Object matching `policy`.
    #[cfg(windows)]
    pub fn apply_windows_job_to_child_handle(
        &self,
        process_handle: *mut std::ffi::c_void,
    ) -> Result<goat2_sandbox::WindowsJobGuard, HostSandboxError> {
        Ok(goat2_sandbox::apply_windows_job(
            &self.policy,
            process_handle,
        )?)
    }
}

#[cfg(unix)]
fn create_unlinked_policy_file(payload: &[u8]) -> Result<std::fs::File, HostSandboxError> {
    use std::io::{Seek, SeekFrom, Write};
    use std::os::unix::fs::OpenOptionsExt;

    if payload.len() > MAX_POLICY_BYTES {
        return Err(HostSandboxError::Policy(SandboxError::PolicyTooLarge {
            limit: MAX_POLICY_BYTES,
            actual: payload.len(),
        }));
    }

    let tmp_dir = std::env::temp_dir();
    let file_name = format!(
        ".goat2-sandbox-policy-{}.json",
        uuid::Uuid::new_v4().simple()
    );
    let path = tmp_dir.join(file_name);
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)?;
    // Unlink immediately so the descriptor stays anonymous and leaves no file on disk.
    let _ = std::fs::remove_file(&path);
    file.write_all(payload)?;
    file.seek(SeekFrom::Start(0))?;
    Ok(file)
}

#[cfg(unix)]
fn configure_unix_policy_fd(cmd: &mut std::process::Command, src_fd: i32) {
    use std::os::unix::process::CommandExt;

    // SAFETY: `pre_exec` invokes only async-signal-safe `dup2` and `fcntl` to place the
    // read-only policy descriptor at `POLICY_FD` (3) with `FD_CLOEXEC` cleared.
    unsafe {
        cmd.pre_exec(move || {
            if src_fd != POLICY_FD && libc::dup2(src_fd, POLICY_FD) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            let flags = libc::fcntl(POLICY_FD, libc::F_GETFD);
            if flags < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::fcntl(POLICY_FD, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// Prepare a sandboxed [`std::process::Command`] executing `program` with `args` under `policy`.
///
/// The returned [`PreparedSandboxedCommand`] MUST be kept alive until after `.command_mut().spawn()`
/// returns so the policy file descriptor stays valid across `fork`/`exec`.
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
    validate_platform_plan(policy)?;

    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;

        let launcher = resolve_launcher_binary(launcher_bin)?;
        let payload = serde_json::to_vec(policy)
            .map_err(|err| HostSandboxError::SerializePolicy(err.to_string()))?;
        let policy_file = create_unlinked_policy_file(&payload)?;
        let src_fd = policy_file.as_raw_fd();

        let mut cmd = std::process::Command::new(launcher);
        cmd.arg("--policy-fd")
            .arg(POLICY_FD.to_string())
            .arg("--")
            .arg(program)
            .args(args)
            .current_dir(cwd);
        for (k, v) in env_overrides {
            if !is_dangerous_env_key(k) {
                cmd.env(k, v);
            }
        }
        configure_unix_policy_fd(&mut cmd, src_fd);

        Ok(PreparedSandboxedCommand {
            command: cmd,
            _policy_file: Some(policy_file),
        })
    }

    #[cfg(windows)]
    {
        let _ = launcher_bin;
        let mut cmd = std::process::Command::new(program);
        cmd.args(args).current_dir(cwd);
        for (k, v) in env_overrides {
            if !is_dangerous_env_key(k) {
                cmd.env(k, v);
            }
        }
        Ok(PreparedSandboxedCommand {
            command: cmd,
            policy: policy.clone(),
        })
    }
}

/// Prepare a sandboxed [`tokio::process::Command`] executing `program` with `args` under `policy`.
///
/// The returned [`PreparedSandboxedCommand`] MUST be kept alive until after `.command_mut().spawn()`
/// returns so the policy file descriptor stays valid across `fork`/`exec`.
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
            _policy_file: std_prepared._policy_file,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn execution_mode_parsing_accepts_known_values_and_fails_closed_on_unknown() {
        for raw in ["", "off", "OFF", "disabled", "0", "false"] {
            assert_eq!(
                SandboxExecutionMode::parse(raw).unwrap(),
                SandboxExecutionMode::Off
            );
        }
        for raw in ["enforce", "STRICT", "on", "1", "true"] {
            assert_eq!(
                SandboxExecutionMode::parse(raw).unwrap(),
                SandboxExecutionMode::Enforce
            );
        }
        for raw in ["loopback", "loopback_only", " LOOPBACK "] {
            assert_eq!(
                SandboxExecutionMode::parse(raw).unwrap(),
                SandboxExecutionMode::EnforceLoopback
            );
        }
        assert!(matches!(
            SandboxExecutionMode::parse("permissive"),
            Err(HostSandboxError::InvalidMode(val)) if val == "permissive"
        ));
    }

    #[test]
    fn build_workspace_policy_constructs_valid_policies_and_rejects_invalid_config() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace");
        let extra_read = dir.path().join("shared-read");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(&extra_read).unwrap();

        let cfg = HostSandboxConfig {
            mode: SandboxExecutionMode::Enforce,
            allow_fork: true,
            max_cpu_seconds: Some(60),
            max_open_files: Some(256),
            ..Default::default()
        };
        let policy =
            build_workspace_policy(&workspace, std::slice::from_ref(&extra_read), &[], &cfg)
                .unwrap();
        assert_eq!(policy.network, NetworkPolicy::Deny);
        assert_eq!(policy.working_dir.as_deref(), Some(workspace.as_path()));
        assert!(policy.write_paths.contains(&workspace));
        assert!(policy.read_paths.contains(&extra_read));
        assert!(policy.allow_exec);
        assert!(policy.allow_fork);
        assert!(policy.limits.disable_core_dumps);
        assert_eq!(policy.limits.max_cpu_seconds, Some(60));

        // Loopback mode succeeds on macOS/Windows and fails closed on Linux (where Landlock/seccomp
        // cannot enforce loopback-only egress without a dedicated loopback netns).
        let lb_cfg = HostSandboxConfig {
            mode: SandboxExecutionMode::EnforceLoopback,
            ..Default::default()
        };
        #[cfg(target_os = "linux")]
        assert!(matches!(
            build_workspace_policy(&workspace, &[], &[], &lb_cfg),
            Err(HostSandboxError::Policy(SandboxError::EnforcementFailed {
                stage: "linux_network",
                ..
            }))
        ));
        #[cfg(not(target_os = "linux"))]
        {
            let lb_policy = build_workspace_policy(&workspace, &[], &[], &lb_cfg).unwrap();
            assert_eq!(lb_policy.network, NetworkPolicy::LoopbackOnly);
        }

        // Relative workspace path rejected fail-closed.
        assert!(matches!(
            build_workspace_policy(Path::new("relative/ws"), &[], &[], &cfg),
            Err(HostSandboxError::InvalidWorkspacePath { .. })
        ));

        // Zero resource limit rejected fail-closed by SandboxPolicy::validate.
        let bad_limit = HostSandboxConfig {
            mode: SandboxExecutionMode::Enforce,
            max_cpu_seconds: Some(0),
            ..Default::default()
        };
        assert!(matches!(
            build_workspace_policy(&workspace, &[], &[], &bad_limit),
            Err(HostSandboxError::Policy(
                SandboxError::InvalidResourceLimit { .. }
            ))
        ));

        // Root write path rejected fail-closed.
        #[cfg(unix)]
        assert!(matches!(
            build_workspace_policy(Path::new("/"), &[], &[], &cfg),
            Err(HostSandboxError::Policy(SandboxError::InvalidPath { .. }))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn prepare_sandboxed_command_delivers_policy_on_fd_3_and_scrubs_dangerous_env() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("ws");
        std::fs::create_dir(&workspace).unwrap();

        // Missing launcher fails closed.
        let cfg = HostSandboxConfig {
            mode: SandboxExecutionMode::Enforce,
            ..Default::default()
        };
        let policy = build_workspace_policy(&workspace, &[], &[], &cfg).unwrap();
        let missing = dir.path().join("does-not-exist-launcher");
        assert!(matches!(
            prepare_sandboxed_std_command(
                Path::new("/bin/echo"),
                ["hi"],
                &workspace,
                &[],
                &policy,
                Some(&missing),
            ),
            Err(HostSandboxError::LauncherNotFound(_))
        ));

        // Fake launcher script inspects args, reads policy JSON from fd 3, and checks scrubbed env.
        let fake_launcher = dir.path().join("fake-sandbox-exec");
        std::fs::write(
            &fake_launcher,
            "#!/bin/sh\n\
             set -eu\n\
             printf 'ARGS=%s\\n' \"$*\"\n\
             printf 'SAFE=%s\\n' \"${SAFE_TEST_VAR:-}\"\n\
             printf 'DANGEROUS=%s\\n' \"${LD_PRELOAD:-}\"\n\
             cat <&3\n",
        )
        .unwrap();
        std::fs::set_permissions(&fake_launcher, std::fs::Permissions::from_mode(0o755)).unwrap();

        let env_overrides = vec![
            ("SAFE_TEST_VAR".to_owned(), "allowed-value".to_owned()),
            ("LD_PRELOAD".to_owned(), "/tmp/evil.so".to_owned()),
            ("GOAT2_SANDBOX_BYPASS".to_owned(), "1".to_owned()),
        ];

        let mut prepared = prepare_sandboxed_std_command(
            Path::new("/bin/echo"),
            ["hello-sandbox"],
            &workspace,
            &env_overrides,
            &policy,
            Some(&fake_launcher),
        )
        .unwrap();

        let output = prepared.command_mut().output().unwrap();
        assert!(
            output.status.success(),
            "stderr={}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8(output.stdout).unwrap();
        let mut lines = stdout.lines();
        assert_eq!(
            lines.next().unwrap(),
            "ARGS=--policy-fd 3 -- /bin/echo hello-sandbox"
        );
        assert_eq!(lines.next().unwrap(), "SAFE=allowed-value");
        assert_eq!(lines.next().unwrap(), "DANGEROUS=");
        let policy_json: String = lines.collect::<Vec<_>>().join("\n");
        let parsed = SandboxPolicy::from_json_slice(policy_json.as_bytes()).unwrap();
        assert_eq!(parsed, policy);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn prepare_sandboxed_tokio_command_runs_async_child_with_policy_fd() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("ws");
        std::fs::create_dir(&workspace).unwrap();

        let fake_launcher = dir.path().join("fake-sandbox-exec-async");
        std::fs::write(&fake_launcher, "#!/bin/sh\ncat <&3\n").unwrap();
        std::fs::set_permissions(&fake_launcher, std::fs::Permissions::from_mode(0o755)).unwrap();

        let cfg = HostSandboxConfig {
            mode: SandboxExecutionMode::Enforce,
            ..Default::default()
        };
        let policy = build_workspace_policy(&workspace, &[], &[], &cfg).unwrap();
        let mut prepared = prepare_sandboxed_tokio_command(
            Path::new("/bin/true"),
            Vec::<String>::new(),
            &workspace,
            &[],
            &policy,
            Some(&fake_launcher),
        )
        .unwrap();

        let output = prepared.command_mut().output().await.unwrap();
        assert!(output.status.success());
        let parsed = SandboxPolicy::from_json_slice(&output.stdout).unwrap();
        assert_eq!(parsed.network, NetworkPolicy::Deny);
    }
}
