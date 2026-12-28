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

/// Paths a person may approve for one run.
pub use goat2_sandbox::{
    ApprovalDecision as FilesystemAccessDecision, FilesystemAskAccess, FilesystemAskGrant,
    FilesystemAskOutcome, FilesystemAskRule,
};
pub use goat2_sandbox::{
    ContainerBindMountSpec, ContainerLifecycleGate, ContainerMountError, ContainerStartGuard,
    VerifiedBindMount,
};
use goat2_sandbox::{EnvPolicy, NetworkPolicy, ResourceLimits, SandboxError, SandboxPolicy};
#[cfg(unix)]
use goat2_sandbox::{MAX_POLICY_BYTES, is_dangerous_env_key};

/// Re-export H-28 dynamic workflow sandbox engine under `sandbox::workflow_sandbox`.
pub use crate::{workflow_access, workflow_sandbox};

/// Environment variable controlling host command sandboxing mode.
pub const SANDBOX_MODE_ENV: &str = "GOAT2_SANDBOX_MODE";

/// Optional proxy port used when `GOAT2_SANDBOX_MODE=proxy_only`.
pub const SANDBOX_PROXY_PORT_ENV: &str = "GOAT2_SANDBOX_PROXY_PORT";

/// Optional comma-separated loopback ports; without it `loopback` mode opens every loopback port.
pub const SANDBOX_LOCAL_PORTS_ENV: &str = "GOAT2_SANDBOX_ALLOW_LOCAL_PORTS";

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
    /// Enforce OS sandbox permitting outbound connections only through a local proxy port.
    EnforceProxyOnly { proxy_port: u16 },
    /// Windows-only process/resource/environment isolation (JobObject + scrubbed environment,
    /// without AppContainer filesystem/network confinement).
    WindowsJobEnv,
}

impl SandboxExecutionMode {
    /// Parse a raw `GOAT2_SANDBOX_MODE` value fail-closed.
    pub fn parse(raw: &str) -> Result<Self, HostSandboxError> {
        let trimmed = raw.trim();
        let normalized = trimmed.to_ascii_lowercase();
        if let Some(port_raw) = normalized.strip_prefix("proxy_only:") {
            let port = port_raw
                .parse::<u16>()
                .ok()
                .filter(|&p| p > 0)
                .ok_or_else(|| HostSandboxError::InvalidMode(trimmed.to_owned()))?;
            return Ok(Self::EnforceProxyOnly { proxy_port: port });
        }
        match normalized.as_str() {
            "" | "off" | "disabled" | "0" | "false" => Ok(Self::Off),
            "enforce" | "strict" | "on" | "1" | "true" => Ok(Self::Enforce),
            "loopback" | "loopback_only" => Ok(Self::EnforceLoopback),
            "job_env" | "windows_job_env" => Ok(Self::WindowsJobEnv),
            _ => Err(HostSandboxError::InvalidMode(trimmed.to_owned())),
        }
    }

    /// Read [`SANDBOX_MODE_ENV`] (and optional [`SANDBOX_PROXY_PORT_ENV`]) from the environment.
    pub fn from_env() -> Result<Self, HostSandboxError> {
        match std::env::var(SANDBOX_MODE_ENV) {
            Ok(raw) => {
                if raw.trim().eq_ignore_ascii_case("proxy_only") {
                    let port_raw = std::env::var(SANDBOX_PROXY_PORT_ENV).map_err(|_| {
                        HostSandboxError::InvalidMode(
                            "proxy_only requires GOAT2_SANDBOX_PROXY_PORT".to_owned(),
                        )
                    })?;
                    let port = port_raw
                        .trim()
                        .parse::<u16>()
                        .ok()
                        .filter(|&p| p > 0)
                        .ok_or_else(|| HostSandboxError::InvalidMode(raw.trim().to_owned()))?;
                    return Ok(Self::EnforceProxyOnly { proxy_port: port });
                }
                Self::parse(&raw)
            }
            Err(std::env::VarError::NotPresent) => Ok(Self::Off),
            Err(std::env::VarError::NotUnicode(_)) => {
                Err(HostSandboxError::InvalidMode("<non-utf8 value>".to_owned()))
            }
        }
    }

    /// Returns `true` when OS sandbox or Windows Job+Env isolation is enabled.
    pub const fn is_enabled(self) -> bool {
        !matches!(self, Self::Off)
    }

    /// Network policy corresponding to this enforcement mode. Loopback is limited to
    /// `allow_local_ports` when there are any.
    pub fn network_policy(self, allow_local_ports: Vec<u16>) -> NetworkPolicy {
        match self {
            Self::Off | Self::Enforce | Self::WindowsJobEnv => NetworkPolicy::Deny,
            Self::EnforceLoopback => NetworkPolicy::LoopbackOnly { allow_local_ports },
            Self::EnforceProxyOnly { proxy_port } => NetworkPolicy::ProxyOnly {
                proxy_port: Some(proxy_port),
                proxy_socket: None,
                allow_local_ports,
            },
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
    /// Loopback ports for the loopback and proxy modes; empty opens every loopback port.
    pub allow_local_ports: Vec<u16>,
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
            allow_local_ports: Vec::new(),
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
        let allow_local_ports = match std::env::var(SANDBOX_LOCAL_PORTS_ENV) {
            Ok(raw) => parse_local_ports(&raw)?,
            Err(std::env::VarError::NotPresent) => Vec::new(),
            Err(err) => return Err(HostSandboxError::InvalidMode(err.to_string())),
        };
        Ok(Self {
            mode,
            launcher_bin,
            allow_local_ports,
            ..Self::default()
        })
    }
}

/// `raw` as comma-separated port numbers; the policy checks their count and values.
fn parse_local_ports(raw: &str) -> Result<Vec<u16>, HostSandboxError> {
    raw.split(',')
        .map(str::trim)
        .filter(|port| !port.is_empty())
        .map(|port| port.parse())
        .collect::<Result<_, _>>()
        .map_err(|_| HostSandboxError::InvalidMode(format!("{SANDBOX_LOCAL_PORTS_ENV}={raw}")))
}

/// Private per-run temporary directory owned by a sandboxed invocation and removed on drop.
#[derive(Debug)]
pub struct SandboxTempDir {
    path: PathBuf,
}

/// Pick a temp base directory whose child directories are valid sandbox `write_paths`.
///
/// When a parent harness points `TMPDIR` inside a protected GOAT data directory (e.g.,
/// `~/.goat2/...`), `goat2-sandbox` rightly forbids `write_paths` there. Falling back to `/tmp` on
/// Unix keeps sandboxed scratch/staging directories outside protected home roots.
pub(crate) fn sandbox_temp_base() -> PathBuf {
    let default = std::env::temp_dir();
    #[cfg(unix)]
    {
        let canonical = std::fs::canonicalize(&default).unwrap_or_else(|_| default.clone());
        let probe_child = canonical.join("goat2-sandbox-probe");
        let probe = goat2_sandbox::SandboxPolicy {
            write_paths: vec![probe_child],
            ..goat2_sandbox::SandboxPolicy::default()
        };
        if goat2_sandbox::validate_os_sandbox_plan(&probe).is_ok() {
            return canonical;
        }
        let fallback = PathBuf::from("/tmp");
        if fallback.is_dir() {
            return std::fs::canonicalize(&fallback).unwrap_or(fallback);
        }
    }
    default
}

impl SandboxTempDir {
    /// Create a new private (`0700` on Unix) per-run directory under a sandbox-safe temp root.
    pub fn create() -> Result<Self, HostSandboxError> {
        let base = sandbox_temp_base();
        let candidate = base.join(format!(
            "goat2-sandbox-tmp-{}",
            uuid::Uuid::new_v4().simple()
        ));
        #[cfg_attr(not(unix), allow(unused_mut))]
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

/// Refuses a network share or a Git Bash drive by its text alone. The first look at a share already sends the user's
/// NTLM credentials to its server. Other systems have neither.
fn refuse_remote_path(field: &'static str, path: &Path) -> Result<(), SandboxError> {
    if cfg!(windows) {
        // A path that is no UTF-8 is refused by the policy.
        goat2_sandbox::validate_windows_file_link_target(field, &path.to_string_lossy())?;
    }
    Ok(())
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
    refuse_remote_path("gitdir", &candidate).ok()?;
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
    let given = (disallowed_write_roots.iter().map(PathBuf::as_path))
        .chain(trusted_repo_root)
        .chain([workspace_root]);
    for path in given {
        refuse_remote_path("workspace_root", path).ok()?;
    }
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
    refuse_remote_path("gitdir", &back_pointer_candidate).ok()?;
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
    if config.mode.is_enabled() && !matches!(config.mode, SandboxExecutionMode::WindowsJobEnv) {
        return Err(HostSandboxError::Policy(SandboxError::PlatformUnsupported(
            "Windows filesystem/network sandbox enforcement is not yet implemented; use GOAT2_SANDBOX_MODE=job_env for JobObject+env isolation or leave GOAT2_SANDBOX_MODE=off",
        )));
    }
    #[cfg(not(windows))]
    if matches!(config.mode, SandboxExecutionMode::WindowsJobEnv) {
        return Err(HostSandboxError::Policy(SandboxError::PlatformUnsupported(
            "GOAT2_SANDBOX_MODE=job_env is Windows-only; use enforce, loopback, or proxy_only on Unix",
        )));
    }

    if !workspace_root.is_absolute() {
        return Err(HostSandboxError::InvalidWorkspacePath {
            path: workspace_root.to_path_buf(),
            reason: "workspace_root must be an absolute path",
        });
    }
    // Before anything looks one of them up. The policy checks the paths it gets once more.
    refuse_remote_path("workspace_root", workspace_root)?;
    if let Some(root) = &config.trusted_repo_root {
        refuse_remote_path("trusted_repo_root", root)?;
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
    if let SandboxExecutionMode::EnforceProxyOnly { proxy_port } = config.mode {
        let proxy_url = goat2_sandbox::managed_egress_proxy_url(proxy_port);
        for &key in goat2_sandbox::MANAGED_EGRESS_PROXY_KEYS {
            env_set.insert(key.to_owned(), proxy_url.clone());
        }
    }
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
    for path in &write_paths {
        refuse_remote_path("write_paths", path)?;
    }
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
        network: config.mode.network_policy(config.allow_local_ports.clone()),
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
        mask_credentials: true,
        masked_paths: Vec::new(),
        block_exec_hijacking: true,
        // Deleted by the host after the run, so nothing planted there is ever used.
        scratch_paths: config.sandbox_temp_dir.iter().cloned().collect(),
        ..SandboxPolicy::default()
    };

    policy.validate()?;
    #[cfg(windows)]
    if matches!(config.mode, SandboxExecutionMode::WindowsJobEnv) {
        let _ = goat2_sandbox::build_windows_plan(&policy)?;
        return Ok(policy);
    }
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
        // The launcher enforces a host list, with a container and its own proxy.
        if matches!(policy.network, NetworkPolicy::Allowlist { .. }) {
            return Ok(goat2_sandbox::check_windows_launch(policy)?);
        }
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
            // Git names its temporary files with it.
            "/dev/urandom",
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
        if let Some(home) = goat2_host_service::config::home_dir() {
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
        let launcher = resolve_launcher_binary(launcher_bin)?;
        let payload = serde_json::to_vec(policy)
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
