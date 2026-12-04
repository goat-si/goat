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

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

#[cfg(unix)]
use goat2_sandbox::MAX_POLICY_BYTES;
use goat2_sandbox::{
    EnvPolicy, NetworkPolicy, ResourceLimits, SandboxError, SandboxPolicy, is_dangerous_env_key,
};

/// Environment variable controlling host command sandboxing mode.
pub const SANDBOX_MODE_ENV: &str = "GOAT2_SANDBOX_MODE";

/// Optional explicit path override for the `goat2-sandbox-exec` launcher binary.
pub const SANDBOX_EXEC_BIN_ENV: &str = "GOAT2_SANDBOX_EXEC_BIN";

/// Safe baseline environment keys preserved when `EnvPolicy.scrub_all` is enabled.
///
/// Host credentials, API keys, and auth tokens (such as `OPENAI_API_KEY`, `GOAT2_HOST_TOKEN`,
/// etc.) are intentionally excluded so sandboxed project scripts never inherit host secrets.
pub const DEFAULT_SANDBOX_ENV_ALLOW_KEYS: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TERM",
    "TMPDIR",
    "TEMP",
    "TMP",
    "TZ",
    "NO_COLOR",
    "FORCE_COLOR",
    "COLORTERM",
    "RUST_BACKTRACE",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "NVM_DIR",
    "GOAT_PROJECT_ID",
    "GOAT_PROJECT_ROOT",
    "GOAT_WORKTREE_PATH",
    "GOAT_SCRATCH",
    "T3CODE_PROJECT_ROOT",
    "T3CODE_WORKTREE_PATH",
];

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
    pub extra_env_allow_keys: Vec<String>,
    pub sandbox_temp_dir: Option<PathBuf>,
    /// Host-owned repository root (e.g. `project_root`) used to pin linked worktree `commondir`
    /// verification to `<trusted_repo_root>/.git`.
    pub trusted_repo_root: Option<PathBuf>,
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
            extra_env_allow_keys: Vec::new(),
            sandbox_temp_dir: None,
            trusted_repo_root: None,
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

/// Private per-run temporary directory owned by a sandboxed invocation and removed on drop.
#[derive(Debug)]
pub struct SandboxTempDir {
    path: PathBuf,
}

impl SandboxTempDir {
    /// Create a new private (`0700` on Unix) per-run directory under the system temp root.
    pub fn create() -> Result<Self, HostSandboxError> {
        let base = std::env::temp_dir();
        let candidate = base.join(format!(
            "goat2-sandbox-tmp-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&candidate)?;
        let path = std::fs::canonicalize(&candidate).unwrap_or(candidate);
        Ok(Self { path })
    }

    /// Path to the writable temporary directory.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for SandboxTempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn resolve_existing_canonical_dir(base: &Path, raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return None;
    }
    let raw_path = Path::new(trimmed);
    let candidate = if raw_path.is_absolute() {
        raw_path.to_path_buf()
    } else {
        base.join(raw_path)
    };
    let resolved = std::fs::canonicalize(&candidate).ok()?;
    if !resolved.is_absolute()
        || !resolved.is_dir()
        || resolved
            .components()
            .any(|c| matches!(c, Component::ParentDir))
        || resolved == Path::new("/")
    {
        return None;
    }
    Some(resolved)
}

fn read_small_regular_file(path: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() || meta.len() > 8 * 1024 {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

/// Verified git worktree metadata directories (`worktree_git_dir`, `common_git_dir`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedWorktreeGitDirs {
    /// Isolated per-worktree metadata directory (`<common>/worktrees/<name>`).
    pub worktree_git_dir: PathBuf,
    /// Shared main repository `.git` directory (`<common>`), granted read-only to protect
    /// `.git/hooks` and `.git/config` from sandboxed scripts.
    pub common_git_dir: PathBuf,
}

/// If `workspace_root/.git` is a regular gitfile (`gitdir: <path>`), verify mutual ownership
/// and non-writable ancestry before trusting the target:
///
/// 1. `<gitdir>` MUST exist as a real directory with the `<common>/worktrees/<name>` layout.
/// 2. Neither `<gitdir>` nor `<common>` may reside inside `workspace_root` or any other writable
///    path in `disallowed_write_roots` (preventing a concurrent sandboxed script from planting
///    `ws/evil/worktrees/a` and `RENAME_EXCHANGE`-swapping it with a symlink before launcher exec).
/// 3. When `trusted_repo_root` is provided (e.g. host's `project_root`), `<common>` MUST equal
///    the canonical `<trusted_repo_root>/.git` directory.
/// 4. `<gitdir>/gitdir` MUST exist as a regular non-symlink file whose canonical path points back
///    to `<workspace_root>/.git`.
/// 5. `<gitdir>/commondir` MUST exist as a regular non-symlink file whose canonical target equals
///    `<common>`.
pub fn resolve_verified_worktree_git_dirs_for(
    workspace_root: &Path,
    trusted_repo_root: Option<&Path>,
    disallowed_write_roots: &[PathBuf],
) -> Option<VerifiedWorktreeGitDirs> {
    let canonical_workspace = std::fs::canonicalize(workspace_root).ok()?;
    let dot_git = workspace_root.join(".git");
    let contents = read_small_regular_file(&dot_git)?;
    let canonical_dot_git = std::fs::canonicalize(&dot_git).ok()?;

    let gitdir_line = contents
        .lines()
        .find_map(|line| line.trim().strip_prefix("gitdir:"))?;
    let worktree_git_dir = resolve_existing_canonical_dir(workspace_root, gitdir_line)?;

    // Must match `<common>/worktrees/<name>`.
    let worktrees_parent = worktree_git_dir.parent()?;
    if worktrees_parent.file_name().and_then(|n| n.to_str()) != Some("worktrees") {
        return None;
    }
    let common_from_layout = worktrees_parent.parent()?.to_path_buf();
    if common_from_layout == Path::new("/") {
        return None;
    }

    // Never trust a gitdir or commondir located inside the workspace or any other writable path:
    // a concurrent sandboxed process could race-swap it with a symlink between host policy build
    // and launcher exec.
    if worktree_git_dir.starts_with(&canonical_workspace)
        || common_from_layout.starts_with(&canonical_workspace)
    {
        return None;
    }
    for root in disallowed_write_roots {
        let canon_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.clone());
        if worktree_git_dir.starts_with(&canon_root) || common_from_layout.starts_with(&canon_root)
        {
            return None;
        }
    }

    // When the host knows the owning repository root, strictly pin `commondir` to
    // `<trusted_repo_root>/.git`.
    if let Some(repo_root) = trusted_repo_root {
        let expected_common = std::fs::canonicalize(repo_root.join(".git")).ok()?;
        if !expected_common.is_dir() || common_from_layout != expected_common {
            return None;
        }
    }

    // Mutual back-pointer check: `<gitdir>/gitdir` must point back to `<workspace_root>/.git`.
    let back_pointer_raw = read_small_regular_file(&worktree_git_dir.join("gitdir"))?;
    let back_pointer_line = back_pointer_raw.lines().next()?.trim();
    if back_pointer_line.is_empty() || back_pointer_line.contains('\0') {
        return None;
    }
    let back_pointer_candidate = {
        let p = Path::new(back_pointer_line);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            worktree_git_dir.join(p)
        }
    };
    let canonical_back_pointer = std::fs::canonicalize(&back_pointer_candidate).ok()?;
    if canonical_back_pointer != canonical_dot_git {
        return None;
    }

    // `<gitdir>/commondir` must resolve back to `<common>`.
    let common_raw = read_small_regular_file(&worktree_git_dir.join("commondir"))?;
    let common_line = common_raw.lines().next()?;
    let common_git_dir = resolve_existing_canonical_dir(&worktree_git_dir, common_line)?;
    if common_git_dir != common_from_layout {
        return None;
    }

    Some(VerifiedWorktreeGitDirs {
        worktree_git_dir,
        common_git_dir,
    })
}

/// Convenience wrapper verifying worktree git metadata without an explicit `trusted_repo_root`.
pub fn resolve_verified_worktree_git_dirs(
    workspace_root: &Path,
) -> Option<VerifiedWorktreeGitDirs> {
    resolve_verified_worktree_git_dirs_for(workspace_root, None, &[])
}

/// If `workspace_root/.git` is a verified git worktree gitfile, return its isolated per-worktree
/// backing git directory (`<common>/worktrees/<name>`). Untrusted/planted `.git` targets and
/// standard `.git` directories return `None`.
pub fn resolve_worktree_git_dir(workspace_root: &Path) -> Option<PathBuf> {
    resolve_verified_worktree_git_dirs(workspace_root).map(|dirs| dirs.worktree_git_dir)
}

/// Build and eagerly validate a [`SandboxPolicy`] scoped to `workspace_root` (read/write) plus
/// minimal OS runtime read paths and explicit extra read/write paths.
pub fn build_workspace_policy(
    workspace_root: &Path,
    extra_read_paths: &[PathBuf],
    extra_write_paths: &[PathBuf],
    config: &HostSandboxConfig,
) -> Result<SandboxPolicy, HostSandboxError> {
    #[cfg(windows)]
    if config.mode.is_enabled() {
        return Err(HostSandboxError::Policy(SandboxError::PlatformUnsupported(
            "Windows filesystem/network sandbox enforcement is not yet implemented; leave GOAT2_SANDBOX_MODE=off",
        )));
    }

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

    let mut env_set = BTreeMap::new();
    if let Some(temp_dir) = &config.sandbox_temp_dir {
        if !write_paths.contains(temp_dir) {
            write_paths.push(temp_dir.clone());
        }
        let temp_str = temp_dir.to_string_lossy().into_owned();
        env_set.insert("TMPDIR".to_owned(), temp_str.clone());
        env_set.insert("TEMP".to_owned(), temp_str.clone());
        env_set.insert("TMP".to_owned(), temp_str);
    }

    // Verify worktree gitdir AFTER collecting all writable roots so any gitdir/commondir nested
    // under the workspace, temp dir, or another write path is rejected fail-closed.
    if let Some(git_dirs) = resolve_verified_worktree_git_dirs_for(
        workspace_root,
        config.trusted_repo_root.as_deref(),
        &write_paths,
    ) {
        if !write_paths.contains(&git_dirs.worktree_git_dir) {
            write_paths.push(git_dirs.worktree_git_dir);
        }
        // Keep shared main repo `.git` read-only so sandboxed scripts cannot tamper with
        // `.git/hooks` or `.git/config` executed by host-side git.
        if !read_paths.contains(&git_dirs.common_git_dir) {
            read_paths.push(git_dirs.common_git_dir);
        }
    }

    let mut allow_keys: Vec<String> = DEFAULT_SANDBOX_ENV_ALLOW_KEYS
        .iter()
        .map(|k| (*k).to_owned())
        .collect();
    for key in &config.extra_env_allow_keys {
        if !allow_keys.iter().any(|existing| existing == key) {
            allow_keys.push(key.clone());
        }
    }

    let policy = SandboxPolicy {
        version: goat2_sandbox::POLICY_VERSION,
        read_paths,
        write_paths,
        network: config.mode.network_policy(),
        env: EnvPolicy {
            // Scrub all inherited host environment variables by default except the explicit safe
            // baseline allowlist so host tokens and API keys never leak into sandboxed scripts.
            scrub_all: true,
            allow_keys,
            set: env_set,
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
        Err(HostSandboxError::Policy(SandboxError::PlatformUnsupported(
            "Windows filesystem/network sandbox enforcement is not yet implemented; leave GOAT2_SANDBOX_MODE=off",
        )))
    }
    #[cfg(not(windows))]
    {
        Ok(())
    }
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
        let candidates = [
            "/usr/local/bin",
            "/usr/local/Cellar",
            "/opt/homebrew",
            "/etc",
        ];
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let candidates: [&str; 0] = [];
        for dir in candidates {
            let p = PathBuf::from(dir);
            if p.exists() && !paths.contains(&p) {
                paths.push(p);
            }
        }
        #[cfg(target_os = "macos")]
        if let Some(home) = crate::config::home_dir() {
            for rel in [".cargo", ".rustup", ".nvm"] {
                let p = home.join(rel);
                if p.exists() && !paths.contains(&p) {
                    paths.push(p);
                }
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
    pub fn into_launch_status(self) -> LaunchStatus {
        LaunchStatus(self.status)
    }

    /// On Windows, attach a spawned child process to a fail-closed Job Object matching `policy`.
    #[cfg(windows)]
    #[allow(clippy::not_unsafe_ptr_arg_deref)]
    pub fn apply_windows_job_to_child_handle(
        &self,
        process_handle: *mut std::ffi::c_void,
    ) -> Result<goat2_sandbox::WindowsJobGuard, HostSandboxError> {
        Ok(goat2_sandbox::apply_windows_job_to_process(
            &self.policy,
            process_handle,
        )?)
    }
}

/// Whether `goat2-sandbox-exec` got as far as exec'ing the program (`--status-fd`).
#[cfg(unix)]
#[derive(Debug)]
pub struct LaunchStatus(Option<std::io::PipeReader>);

#[cfg(unix)]
impl LaunchStatus {
    /// Block until the launcher has exec'd the program (`Ok`) or stopped before it: its error text,
    /// or a note that it exited (or did not answer within `timeout`) without saying `exec`.
    pub fn wait(self, timeout: std::time::Duration) -> Result<(), String> {
        use std::io::Read;
        use std::os::fd::AsRawFd;
        let Some(mut reader) = self.0 else {
            return Ok(());
        };
        let deadline = std::time::Instant::now() + timeout;
        let mut said = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            let mut poll = libc::pollfd {
                fd: reader.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: polls one live descriptor owned by `reader`.
            let ready =
                unsafe { libc::poll(&mut poll, 1, left.as_millis().min(i32::MAX as u128) as i32) };
            if ready == 0 {
                return Err("the sandbox launcher did not start the program in time".into());
            }
            match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) if said.len() < 64 * 1024 => said.extend_from_slice(&chunk[..n]),
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(format!("reading the sandbox launcher status: {e}")),
            }
        }
        match said.as_slice() {
            b"exec\n" => Ok(()),
            b"" => Err("the sandbox launcher exited before starting the program".into()),
            text => Err(String::from_utf8_lossy(text).trim().to_owned()),
        }
    }
}

#[cfg(unix)]
fn create_unlinked_policy_file(payload: &[u8]) -> Result<std::fs::File, HostSandboxError> {
    if payload.len() > MAX_POLICY_BYTES {
        return Err(HostSandboxError::Policy(SandboxError::PolicyTooLarge {
            limit: MAX_POLICY_BYTES,
            actual: payload.len(),
        }));
    }
    // A sealed memfd (Linux) or a pipe (elsewhere): no name and no writer anyone else can reach.
    Ok(goat2_engine_api::process::sealed_payload_file(payload)?)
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
    validate_platform_plan(policy)?;

    #[cfg(unix)]
    {
        let launcher = resolve_launcher_binary(launcher_bin)?;
        let payload = serde_json::to_vec(policy)
            .map_err(|err| HostSandboxError::SerializePolicy(err.to_string()))?;
        // The policy (a sealed memfd or a pipe, CLOEXEC) goes in as stdin and the status pipe's
        // write end (CLOEXEC) as stdout: std places both with posix_spawn file actions, so they
        // reach this child only, and /bin/sh moves them onto 3 and 4, puts /dev/null on 0 and 1
        // and execs the launcher in the same process. A pre_exec dup2 would make std fork, which
        // on macOS can abort the child (goat2-engine-acp process.rs). The program therefore gets
        // /dev/null as stdin and stdout; callers set only stderr, the group and the like.
        let policy_file = create_unlinked_policy_file(&payload)?;
        let (status, status_writer) = std::io::pipe()?;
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

        Ok(PreparedSandboxedCommand {
            command: cmd,
            status: Some(status),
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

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

        #[cfg(windows)]
        {
            assert!(matches!(
                build_workspace_policy(&workspace, std::slice::from_ref(&extra_read), &[], &cfg),
                Err(HostSandboxError::Policy(SandboxError::PlatformUnsupported(
                    _
                )))
            ));
            let lb_cfg = HostSandboxConfig {
                mode: SandboxExecutionMode::EnforceLoopback,
                ..Default::default()
            };
            assert!(matches!(
                build_workspace_policy(&workspace, &[], &[], &lb_cfg),
                Err(HostSandboxError::Policy(SandboxError::PlatformUnsupported(
                    _
                )))
            ));
        }

        #[cfg(not(windows))]
        {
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
            assert!(policy.env.scrub_all);

            // Loopback mode succeeds on macOS and fails closed on Linux (where Landlock/seccomp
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
            #[cfg(target_os = "macos")]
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
    }

    #[cfg(unix)]
    #[test]
    fn build_workspace_policy_scrubs_host_secrets_and_preserves_safe_baseline_and_tmpdir() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();

        let temp_dir = SandboxTempDir::create().unwrap();
        let temp_path = temp_dir.path().to_path_buf();
        assert!(temp_path.is_dir());

        let cfg = HostSandboxConfig {
            mode: SandboxExecutionMode::Enforce,
            extra_env_allow_keys: vec!["CUSTOM_SAFE_FLAG".to_owned()],
            sandbox_temp_dir: Some(temp_path.clone()),
            ..Default::default()
        };
        let policy = build_workspace_policy(&workspace, &[], &[], &cfg).unwrap();
        assert!(policy.env.scrub_all);
        assert!(policy.write_paths.contains(&temp_path));
        assert_eq!(
            policy.env.set.get("TMPDIR").map(String::as_str),
            Some(temp_path.to_str().unwrap())
        );

        let inherited = vec![
            ("PATH".to_owned(), "/usr/bin:/bin".to_owned()),
            ("HOME".to_owned(), "/home/alice".to_owned()),
            (
                "GOAT_WORKTREE_PATH".to_owned(),
                workspace.to_string_lossy().into_owned(),
            ),
            ("CUSTOM_SAFE_FLAG".to_owned(), "enabled".to_owned()),
            ("OPENAI_API_KEY".to_owned(), "sk-secret-value".to_owned()),
            ("GOAT2_HOST_TOKEN".to_owned(), "tok-secret-value".to_owned()),
            (
                "ANTHROPIC_API_KEY".to_owned(),
                "sk-ant-secret-value".to_owned(),
            ),
            ("LD_PRELOAD".to_owned(), "/tmp/evil.so".to_owned()),
        ];

        let scrubbed = policy.scrub_environment(&inherited).unwrap();
        assert_eq!(
            scrubbed.get("PATH").map(String::as_str),
            Some("/usr/bin:/bin")
        );
        assert_eq!(
            scrubbed.get("HOME").map(String::as_str),
            Some("/home/alice")
        );
        assert_eq!(
            scrubbed.get("CUSTOM_SAFE_FLAG").map(String::as_str),
            Some("enabled")
        );
        assert_eq!(
            scrubbed.get("TMPDIR").map(String::as_str),
            Some(temp_path.to_str().unwrap())
        );
        assert_eq!(
            scrubbed.get("TEMP").map(String::as_str),
            Some(temp_path.to_str().unwrap())
        );
        assert_eq!(
            scrubbed.get("TMP").map(String::as_str),
            Some(temp_path.to_str().unwrap())
        );
        assert!(!scrubbed.contains_key("OPENAI_API_KEY"));
        assert!(!scrubbed.contains_key("GOAT2_HOST_TOKEN"));
        assert!(!scrubbed.contains_key("ANTHROPIC_API_KEY"));
        assert!(!scrubbed.contains_key("LD_PRELOAD"));

        drop(temp_dir);
        assert!(!temp_path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn build_workspace_policy_includes_verified_worktree_gitdir_and_keeps_commondir_readonly() {
        let dir = tempfile::tempdir().unwrap();
        let repo_git = dir.path().join("repo/.git");
        let worktree_git = repo_git.join("worktrees/wt1");
        let workspace = dir.path().join("wt1");
        std::fs::create_dir_all(&worktree_git).unwrap();
        std::fs::create_dir_all(&workspace).unwrap();
        let workspace_dot_git = workspace.join(".git");
        std::fs::write(
            &workspace_dot_git,
            format!("gitdir: {}\n", worktree_git.display()),
        )
        .unwrap();
        std::fs::write(
            worktree_git.join("gitdir"),
            format!("{}\n", workspace_dot_git.display()),
        )
        .unwrap();
        std::fs::write(worktree_git.join("commondir"), "../..\n").unwrap();

        let expected_git_dir = std::fs::canonicalize(&worktree_git).unwrap();
        let expected_common_dir = std::fs::canonicalize(&repo_git).unwrap();
        assert_eq!(
            resolve_worktree_git_dir(&workspace),
            Some(expected_git_dir.clone())
        );

        let cfg = HostSandboxConfig {
            mode: SandboxExecutionMode::Enforce,
            ..Default::default()
        };
        let policy = build_workspace_policy(&workspace, &[], &[], &cfg).unwrap();
        assert!(policy.write_paths.contains(&expected_git_dir));
        assert!(
            !policy.write_paths.contains(&expected_common_dir),
            "shared repo .git commondir must NOT be writable (protects hooks/ and config)"
        );
        assert!(
            policy.read_paths.contains(&expected_common_dir),
            "shared repo .git commondir should remain readable for git objects/refs"
        );

        // Standard `.git` directory (non-worktree checkout) returns None.
        let normal_repo = dir.path().join("normal");
        std::fs::create_dir_all(normal_repo.join(".git")).unwrap();
        assert_eq!(resolve_worktree_git_dir(&normal_repo), None);
    }

    #[cfg(unix)]
    #[test]
    fn planted_worktree_gitdir_pointing_at_home_or_without_backpointer_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("ws");
        std::fs::create_dir_all(&workspace).unwrap();

        // Attack 1: sandboxed script writes `gitdir: $HOME` (or arbitrary target folder) into `.git`.
        let fake_home = dir.path().join("fake-home");
        std::fs::create_dir_all(&fake_home).unwrap();
        let target_home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
            .unwrap_or_else(|| fake_home.clone());
        std::fs::write(
            workspace.join(".git"),
            format!("gitdir: {}\n", target_home.display()),
        )
        .unwrap();

        assert_eq!(resolve_worktree_git_dir(&workspace), None);
        let cfg = HostSandboxConfig {
            mode: SandboxExecutionMode::Enforce,
            ..Default::default()
        };
        let policy = build_workspace_policy(&workspace, &[], &[], &cfg).unwrap();
        let canon_home = std::fs::canonicalize(&target_home).unwrap();
        assert!(
            !policy.write_paths.contains(&canon_home),
            "planted gitdir pointing at HOME must never be added to write_paths"
        );

        // Attack 2: valid-looking `<common>/worktrees/evil` layout but missing back-pointer
        // `<gitdir>/gitdir` pointing back to `<workspace>/.git`.
        let spoof_common = dir.path().join("spoof");
        let spoof_wt = spoof_common.join("worktrees/evil");
        std::fs::create_dir_all(&spoof_wt).unwrap();
        std::fs::write(spoof_wt.join("commondir"), "../..\n").unwrap();
        std::fs::write(
            workspace.join(".git"),
            format!("gitdir: {}\n", spoof_wt.display()),
        )
        .unwrap();
        assert_eq!(resolve_worktree_git_dir(&workspace), None);

        // Attack 3: back-pointer points to a DIFFERENT workspace's `.git`.
        let other_ws = dir.path().join("other-ws");
        std::fs::create_dir_all(&other_ws).unwrap();
        let other_dot_git = other_ws.join(".git");
        std::fs::write(&other_dot_git, "gitdir: /nonexistent\n").unwrap();
        std::fs::write(
            spoof_wt.join("gitdir"),
            format!("{}\n", other_dot_git.display()),
        )
        .unwrap();
        assert_eq!(resolve_worktree_git_dir(&workspace), None);

        // Attack 4 (TOCTOU race): sandboxed script plants `ws/evil/worktrees/a` INSIDE its own
        // writable workspace with a valid back-pointer & commondir, intending to RENAME_EXCHANGE
        // it with a symlink to `$HOME` before launcher exec. Must be rejected!
        let in_ws_common = workspace.join("evil");
        let in_ws_wt = in_ws_common.join("worktrees/a");
        std::fs::create_dir_all(&in_ws_wt).unwrap();
        let ws_dot_git = workspace.join(".git");
        std::fs::write(&ws_dot_git, format!("gitdir: {}\n", in_ws_wt.display())).unwrap();
        std::fs::write(
            in_ws_wt.join("gitdir"),
            format!("{}\n", ws_dot_git.display()),
        )
        .unwrap();
        std::fs::write(in_ws_wt.join("commondir"), "../..\n").unwrap();
        assert_eq!(
            resolve_worktree_git_dir(&workspace),
            None,
            "gitdir planted inside workspace_root must be rejected to prevent symlink-swap TOCTOU"
        );
        let policy = build_workspace_policy(&workspace, &[], &[], &cfg).unwrap();
        let canon_in_ws_wt = std::fs::canonicalize(&in_ws_wt).unwrap();
        assert!(!policy.write_paths.contains(&canon_in_ws_wt));
    }

    #[cfg(unix)]
    #[test]
    fn trusted_repo_root_pins_worktree_commondir_to_project_git() {
        let dir = tempfile::tempdir().unwrap();
        let real_repo = dir.path().join("real-repo");
        let real_git = real_repo.join(".git");
        let real_wt_git = real_git.join("worktrees/wt1");
        let other_repo = dir.path().join("other-repo");
        let other_git = other_repo.join(".git");
        let other_wt_git = other_git.join("worktrees/wt1");
        let workspace = dir.path().join("wt1");
        std::fs::create_dir_all(&real_wt_git).unwrap();
        std::fs::create_dir_all(&other_wt_git).unwrap();
        std::fs::create_dir_all(&workspace).unwrap();

        let ws_dot_git = workspace.join(".git");

        // Pointing at `other-repo/.git/worktrees/wt1` is rejected when pinned to `real-repo`.
        std::fs::write(&ws_dot_git, format!("gitdir: {}\n", other_wt_git.display())).unwrap();
        std::fs::write(
            other_wt_git.join("gitdir"),
            format!("{}\n", ws_dot_git.display()),
        )
        .unwrap();
        std::fs::write(other_wt_git.join("commondir"), "../..\n").unwrap();

        let cfg = HostSandboxConfig {
            mode: SandboxExecutionMode::Enforce,
            trusted_repo_root: Some(real_repo.clone()),
            ..Default::default()
        };
        let policy_other = build_workspace_policy(&workspace, &[], &[], &cfg).unwrap();
        let canon_other_wt = std::fs::canonicalize(&other_wt_git).unwrap();
        let canon_other_git = std::fs::canonicalize(&other_git).unwrap();
        assert!(!policy_other.write_paths.contains(&canon_other_wt));
        assert!(!policy_other.read_paths.contains(&canon_other_git));

        // Pointing at `real-repo/.git/worktrees/wt1` succeeds with isolated wt gitdir writable
        // and `real-repo/.git` read-only.
        std::fs::write(&ws_dot_git, format!("gitdir: {}\n", real_wt_git.display())).unwrap();
        std::fs::write(
            real_wt_git.join("gitdir"),
            format!("{}\n", ws_dot_git.display()),
        )
        .unwrap();
        std::fs::write(real_wt_git.join("commondir"), "../..\n").unwrap();

        let policy_real = build_workspace_policy(&workspace, &[], &[], &cfg).unwrap();
        let canon_real_wt = std::fs::canonicalize(&real_wt_git).unwrap();
        let canon_real_git = std::fs::canonicalize(&real_git).unwrap();
        assert!(policy_real.write_paths.contains(&canon_real_wt));
        assert!(!policy_real.write_paths.contains(&canon_real_git));
        assert!(policy_real.read_paths.contains(&canon_real_git));
    }

    /// Writes an executable fake launcher script.
    #[cfg(unix)]
    fn fake_launcher(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[cfg(unix)]
    #[test]
    fn prepare_sandboxed_command_delivers_policy_on_fd_3_and_scrubs_dangerous_env() {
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

        // Fake launcher records its args, env, stdio and the policy on fd 3, then reports exec on fd 4.
        let report = dir.path().join("report");
        let launcher = fake_launcher(
            dir.path(),
            "fake-sandbox-exec",
            &format!(
                "set -eu\nn=\n[ -c /dev/fd/0 ] && [ -c /dev/fd/1 ] && n=NULL-STDIO\n{{ printf 'ARGS=%s\\n' \"$*\"\n\
                 printf 'SAFE=%s\\n' \"${{SAFE_TEST_VAR:-}}\"\n\
                 printf 'DANGEROUS=%s\\n' \"${{LD_PRELOAD:-}}\"\n\
                 echo \"$n\"\n\
                 cat <&3; }} > '{}'\nprintf 'exec\\n' >&4\n",
                report.display()
            ),
        );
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
            Some(&launcher),
        )
        .unwrap();
        let mut child = prepared.command_mut().spawn().unwrap();
        prepared
            .into_launch_status()
            .wait(Duration::from_secs(10))
            .unwrap();
        assert!(child.wait().unwrap().success());
        let text = std::fs::read_to_string(&report).unwrap();
        let mut lines = text.lines();
        assert_eq!(
            lines.next().unwrap(),
            "ARGS=--policy-fd 3 --status-fd 4 -- /bin/echo hello-sandbox"
        );
        assert_eq!(lines.next().unwrap(), "SAFE=allowed-value");
        assert_eq!(lines.next().unwrap(), "DANGEROUS=");
        assert_eq!(lines.next().unwrap(), "NULL-STDIO");
        let policy_json: String = lines.collect::<Vec<_>>().join("\n");
        assert_eq!(
            SandboxPolicy::from_json_slice(policy_json.as_bytes()).unwrap(),
            policy
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn prepare_sandboxed_tokio_command_runs_async_child_with_policy_fd() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("ws");
        std::fs::create_dir(&workspace).unwrap();
        let report = dir.path().join("policy");
        let launcher = fake_launcher(
            dir.path(),
            "fake-sandbox-exec-async",
            &format!("cat <&3 > '{}'\nprintf 'exec\\n' >&4\n", report.display()),
        );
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
            Some(&launcher),
        )
        .unwrap();
        let mut child = prepared.command_mut().spawn().unwrap();
        prepared
            .into_launch_status()
            .wait(Duration::from_secs(10))
            .unwrap();
        assert!(child.wait().await.unwrap().success());
        let parsed = SandboxPolicy::from_json_slice(&std::fs::read(&report).unwrap()).unwrap();
        assert_eq!(parsed.network, NetworkPolicy::Deny);
    }

    /// A launcher that stops before exec'ing the program is a failed start for the caller, with its
    /// own words when it has any.
    #[cfg(unix)]
    #[test]
    fn a_launcher_that_fails_before_exec_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = HostSandboxConfig {
            mode: SandboxExecutionMode::Enforce,
            ..Default::default()
        };
        let policy = build_workspace_policy(dir.path(), &[], &[], &cfg).unwrap();
        for (body, expected) in [
            (
                "echo 'goat2-sandbox-exec: policy load failed: bad' >&4\nexit 1\n",
                "policy load failed: bad",
            ),
            ("exit 2\n", "exited before starting the program"),
        ] {
            let launcher = fake_launcher(dir.path(), "failing", body);
            let mut prepared = prepare_sandboxed_std_command(
                Path::new("/bin/true"),
                Vec::<String>::new(),
                dir.path(),
                &[],
                &policy,
                Some(&launcher),
            )
            .unwrap();
            let mut child = prepared.command_mut().spawn().unwrap();
            let error = prepared
                .into_launch_status()
                .wait(Duration::from_secs(10))
                .unwrap_err();
            assert!(error.contains(expected), "{error}");
            assert!(!child.wait().unwrap().success());
        }
    }

    /// While a sandboxed launch is in flight, a child the host starts on another thread holds none of
    /// its descriptors (Linux names the policy memfd, so its fds can be read back).
    #[cfg(target_os = "linux")]
    #[test]
    fn a_concurrent_child_does_not_inherit_the_policy() {
        let dir = tempfile::tempdir().unwrap();
        let (ready, go) = (dir.path().join("ready"), dir.path().join("go"));
        // The fake launcher proves it started, then waits (bounded) for the test to let it go.
        let launcher = fake_launcher(
            dir.path(),
            "waiting",
            &format!(
                ": > '{r}'\ni=0\nwhile [ ! -e '{g}' ] && [ $i -lt 1000 ]; do sleep 0.01; i=$((i+1)); done\n\
                 printf 'exec\\n' >&4\n",
                r = ready.display(),
                g = go.display()
            ),
        );
        let cfg = HostSandboxConfig {
            mode: SandboxExecutionMode::Enforce,
            ..Default::default()
        };
        let policy = build_workspace_policy(dir.path(), &[], &[], &cfg).unwrap();
        let mut prepared = prepare_sandboxed_std_command(
            Path::new("/bin/true"),
            Vec::<String>::new(),
            dir.path(),
            &[],
            &policy,
            Some(&launcher),
        )
        .unwrap();
        let mut child = prepared.command_mut().spawn().unwrap();
        let started = std::time::Instant::now();
        while !ready.exists() {
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "fake launcher never started"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        let listing = std::thread::spawn(|| {
            std::process::Command::new("/bin/sh")
                .args(["-c", "for f in /proc/self/fd/*; do readlink \"$f\"; done"])
                .output()
                .unwrap()
        })
        .join()
        .unwrap();
        std::fs::write(&go, "").unwrap();
        prepared
            .into_launch_status()
            .wait(Duration::from_secs(10))
            .unwrap();
        assert!(child.wait().unwrap().success());
        let fds = String::from_utf8_lossy(&listing.stdout);
        assert!(!fds.contains("goat2-payload"), "{fds}");
    }
}
