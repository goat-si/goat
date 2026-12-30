use std::path::PathBuf;

use goat2_sandbox::{NetworkPolicy, SandboxError};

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
pub(super) fn parse_local_ports(raw: &str) -> Result<Vec<u16>, HostSandboxError> {
    raw.split(',')
        .map(str::trim)
        .filter(|port| !port.is_empty())
        .map(|port| port.parse())
        .collect::<Result<_, _>>()
        .map_err(|_| HostSandboxError::InvalidMode(format!("{SANDBOX_LOCAL_PORTS_ENV}={raw}")))
}
