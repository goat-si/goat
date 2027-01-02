use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[cfg(windows)]
use goat2_sandbox::NetworkPolicy;
use goat2_sandbox::{EnvPolicy, ResourceLimits, SandboxError, SandboxPolicy};

use super::config::{
    DEFAULT_SANDBOX_ENV_ALLOW_KEYS, HostSandboxConfig, HostSandboxError, SandboxExecutionMode,
};
use super::worktree_git::{refuse_remote_path, resolve_verified_worktree_git_dirs_for};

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
    for (key, value) in goat2_sandbox::NON_INTERACTIVE_GIT_SHELL_ENV {
        env_set.insert(key.to_owned(), value.to_owned());
    }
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
