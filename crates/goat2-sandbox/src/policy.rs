//! Unified cross-platform sandbox policy schema, validation, and environment scrubbing.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::SandboxError;

mod ask;
mod paths;
#[cfg(target_os = "linux")]
pub(crate) use ask::is_approved_path;
pub use ask::{FilesystemAskAccess, FilesystemAskRule, MAX_FILESYSTEM_ASK_RULES};
pub(crate) use ask::{refuse_protected, verify_approved_paths};
use paths::validate_policy_path;
pub(crate) use paths::{
    is_unix_absolute, is_windows_drive_absolute, validate_allowlist_host, windows_drive_path,
};

/// Current supported sandbox policy schema version.
pub const POLICY_VERSION: u32 = 1;

/// Maximum serialized policy size accepted by [`SandboxPolicy::from_json_slice`]
/// and `--policy-fd` (256 KiB).
pub const MAX_POLICY_BYTES: usize = 256 * 1024;

/// Exact environment variable names (matched ASCII case-insensitively) that can
/// inject code into dynamic linkers, shells, or language runtimes.
const FORBIDDEN_ENV_KEYS: &[&str] = &[
    "GIT_SSH_COMMAND",
    "OPENSSL_CONF",
    "OPENSSL_MODULES",
    "OPENSSL_ENGINES",
    "BASH_ENV",
    "BASHOPTS",
    "SHELLOPTS",
    "ENV",
    "FPATH",
    "IFS",
    "PROMPT_COMMAND",
    "ZDOTDIR",
    "NODE_OPTIONS",
    "NODE_PATH",
    "PYTHONPATH",
    "PYTHONSTARTUP",
    "RUBYOPT",
    "RUBYLIB",
    "PERL5OPT",
    "PERL5LIB",
    "JAVA_TOOL_OPTIONS",
];

/// Forbidden environment key prefixes (matched ASCII case-insensitively).
const FORBIDDEN_ENV_PREFIXES: &[&str] = &["GOAT2_SANDBOX_", "LD_", "DYLD_"];

fn default_policy_version() -> u32 {
    POLICY_VERSION
}

fn default_true() -> bool {
    true
}

/// Fail-closed network access configuration.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum NetworkPolicy {
    /// Block all network operations (default, fail-closed).
    #[default]
    Deny,
    /// Permit loopback communication only.
    LoopbackOnly {
        /// Loopback TCP ports that may be used. Empty means every loopback port.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        allow_local_ports: Vec<u16>,
    },
    /// Permit outbound connections exclusively through a local enforcing proxy
    /// (loopback TCP `proxy_port` and/or Unix domain `proxy_socket`).
    ProxyOnly {
        /// Loopback proxy TCP port (`1..=65535`), when routing via local TCP proxy.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        proxy_port: Option<u16>,
        /// Absolute path to a Unix domain socket served by an enforcing egress proxy.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        proxy_socket: Option<PathBuf>,
        /// Loopback TCP ports that may be used besides the proxy.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        allow_local_ports: Vec<u16>,
    },
    /// Permit outbound connections to specific hosts and ports, through the launcher's own HTTP proxy
    /// ([crate::egress_proxy]). The operating system opens nothing but that proxy.
    Allowlist {
        /// Allowed host names, "*.example.com" for every name below one, or public IP literals (must be
        /// non-empty).
        hosts: Vec<String>,
        /// Allowed TCP port numbers (must be non-empty, each > 0).
        ports: Vec<u16>,
    },
}

impl<'de> Deserialize<'de> for NetworkPolicy {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct RawNetworkPolicy {
            mode: String,
            hosts: Option<Vec<String>>,
            ports: Option<Vec<u16>>,
            proxy_port: Option<u16>,
            proxy_socket: Option<PathBuf>,
            #[serde(alias = "allowLocalPorts")]
            allow_local_ports: Option<Vec<u16>>,
        }

        let raw = RawNetworkPolicy::deserialize(deserializer)?;
        if raw.allow_local_ports.is_some()
            && !matches!(raw.mode.as_str(), "loopback_only" | "proxy_only")
        {
            return Err(serde::de::Error::custom(
                "`allow_local_ports` needs network mode `loopback_only` or `proxy_only`",
            ));
        }
        let allow_local_ports = raw.allow_local_ports.unwrap_or_default();
        match raw.mode.as_str() {
            "deny" => {
                if raw.hosts.is_some()
                    || raw.ports.is_some()
                    || raw.proxy_port.is_some()
                    || raw.proxy_socket.is_some()
                {
                    return Err(serde::de::Error::custom(
                        "network mode `deny` does not accept `hosts`, `ports`, `proxy_port`, or `proxy_socket`",
                    ));
                }
                Ok(Self::Deny)
            }
            "loopback_only" => {
                if raw.hosts.is_some()
                    || raw.ports.is_some()
                    || raw.proxy_port.is_some()
                    || raw.proxy_socket.is_some()
                {
                    return Err(serde::de::Error::custom(
                        "network mode `loopback_only` does not accept `hosts`, `ports`, `proxy_port`, or `proxy_socket`",
                    ));
                }
                Ok(Self::LoopbackOnly { allow_local_ports })
            }
            "proxy_only" => {
                if raw.hosts.is_some() || raw.ports.is_some() {
                    return Err(serde::de::Error::custom(
                        "network mode `proxy_only` does not accept `hosts` or `ports`",
                    ));
                }
                if raw.proxy_port.is_none() && raw.proxy_socket.is_none() {
                    return Err(serde::de::Error::custom(
                        "network mode `proxy_only` requires `proxy_port` and/or `proxy_socket`",
                    ));
                }
                Ok(Self::ProxyOnly {
                    proxy_port: raw.proxy_port,
                    proxy_socket: raw.proxy_socket,
                    allow_local_ports,
                })
            }
            "allowlist" => {
                if raw.proxy_port.is_some() || raw.proxy_socket.is_some() {
                    return Err(serde::de::Error::custom(
                        "network mode `allowlist` does not accept `proxy_port` or `proxy_socket`",
                    ));
                }
                let hosts = raw
                    .hosts
                    .ok_or_else(|| serde::de::Error::missing_field("hosts"))?;
                let ports = raw
                    .ports
                    .ok_or_else(|| serde::de::Error::missing_field("ports"))?;
                Ok(Self::Allowlist { hosts, ports })
            }
            other => Err(serde::de::Error::unknown_variant(
                other,
                &["deny", "loopback_only", "proxy_only", "allowlist"],
            )),
        }
    }
}

/// Environment variable scrubbing and override policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvPolicy {
    /// When `true` (default), drop all inherited environment variables except
    /// those explicitly named in `allow_keys`.
    #[serde(default = "default_true")]
    pub scrub_all: bool,
    /// Inherited environment variable keys preserved when `scrub_all` is `true`.
    #[serde(default)]
    pub allow_keys: Vec<String>,
    /// Explicit environment variable values set in the sandboxed process.
    #[serde(default)]
    pub set: BTreeMap<String, String>,
}

impl Default for EnvPolicy {
    fn default() -> Self {
        Self {
            scrub_all: true,
            allow_keys: Vec::new(),
            set: BTreeMap::new(),
        }
    }
}

/// Process resource limits enforced before executing untrusted workloads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResourceLimits {
    /// Maximum cumulative CPU time in seconds (`RLIMIT_CPU` / Job user time).
    #[serde(default)]
    pub max_cpu_seconds: Option<u64>,
    /// Maximum process memory in bytes (`RLIMIT_AS` on Linux / Job memory limit on Windows).
    #[serde(default)]
    pub max_memory_bytes: Option<u64>,
    /// Maximum open file descriptors (`RLIMIT_NOFILE`).
    #[serde(default)]
    pub max_open_files: Option<u64>,
    /// Maximum process count (`RLIMIT_NPROC` / Job active process limit).
    #[serde(default)]
    pub max_processes: Option<u64>,
    /// Maximum file size created by the process (`RLIMIT_FSIZE`).
    #[serde(default)]
    pub max_file_size_bytes: Option<u64>,
    /// Disable core dumps (`RLIMIT_CORE = 0`). Defaults to `true`.
    #[serde(default = "default_true")]
    pub disable_core_dumps: bool,
}

impl Default for ResourceLimits {
    fn default() -> Self {
        Self {
            max_cpu_seconds: None,
            max_memory_bytes: None,
            max_open_files: None,
            max_processes: None,
            max_file_size_bytes: None,
            disable_core_dumps: true,
        }
    }
}

/// Unified fail-closed OS sandbox policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxPolicy {
    /// Policy schema version; must equal [`POLICY_VERSION`].
    #[serde(default = "default_policy_version")]
    pub version: u32,
    /// Absolute paths granted read access.
    #[serde(default)]
    pub read_paths: Vec<PathBuf>,
    /// Absolute non-root paths granted read and write access.
    #[serde(default)]
    pub write_paths: Vec<PathBuf>,
    /// Network policy (defaults to [`NetworkPolicy::Deny`]).
    #[serde(default)]
    pub network: NetworkPolicy,
    /// Environment scrubbing and override policy (defaults to `scrub_all = true`).
    #[serde(default)]
    pub env: EnvPolicy,
    /// Process resource limits (defaults to `disable_core_dumps = true`).
    #[serde(default)]
    pub limits: ResourceLimits,
    /// Whether `exec` operations are permitted (defaults to `true` for the launcher).
    #[serde(default = "default_true")]
    pub allow_exec: bool,
    /// Whether creating child processes (`fork`/`clone`) is permitted (defaults to `false`).
    #[serde(default)]
    pub allow_fork: bool,
    /// Optional absolute working directory set prior to executing the target.
    #[serde(default)]
    pub working_dir: Option<PathBuf>,
    /// Mask known host credential files and directories inside the sandbox (defaults to `true`).
    #[serde(default = "default_true")]
    pub mask_credentials: bool,
    /// Additional absolute paths explicitly masked from sandbox read/write access.
    #[serde(default)]
    pub masked_paths: Vec<PathBuf>,
    /// Enforce POSIX exec hijacking protection (`PATH` & relative exec checks; defaults to `true`).
    #[serde(default = "default_true")]
    pub block_exec_hijacking: bool,
    /// Keep repository control files and agent settings folders in `write_paths` read-only
    /// ([crate::workspace_protect]). Defaults to `true`; the safety gate refuses `false`.
    #[serde(default = "default_true")]
    pub protect_workspace_control_paths: bool,
    /// The `write_paths` that are throwaway folders the host deletes after the run. They need no
    /// workspace protection and must not hold a repository.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scratch_paths: Vec<PathBuf>,
    /// Paths a person may approve for one run ([FilesystemAskRule]).
    #[serde(
        default,
        alias = "filesystemAsk",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub filesystem_ask: Vec<FilesystemAskRule>,
    /// Rules for the command itself ([crate::shell_policy]). The launcher refuses what they deny, and what they
    /// ask about without a person's approval.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<crate::shell_policy::ShellPolicy>,
}

impl Default for SandboxPolicy {
    fn default() -> Self {
        Self {
            version: POLICY_VERSION,
            read_paths: Vec::new(),
            write_paths: Vec::new(),
            network: NetworkPolicy::Deny,
            env: EnvPolicy::default(),
            limits: ResourceLimits::default(),
            allow_exec: true,
            allow_fork: false,
            working_dir: None,
            mask_credentials: true,
            masked_paths: Vec::new(),
            block_exec_hijacking: true,
            protect_workspace_control_paths: true,
            scratch_paths: Vec::new(),
            filesystem_ask: Vec::new(),
            shell: None,
        }
    }
}

impl SandboxPolicy {
    /// Refuse shell rules where nothing applies them. The launcher judges the command, takes the rules out and then
    /// puts the sandbox up, so rules that are still here were never looked at.
    pub(crate) fn refuse_unread_shell_rules(&self) -> Result<(), SandboxError> {
        if self.shell.is_none() {
            return Ok(());
        }
        Err(SandboxError::EnforcementFailed {
            stage: "shell_policy",
            detail: "only goat2-sandbox-exec applies shell rules".to_owned(),
        })
    }

    /// The policy the operating system enforces once an egress proxy for this allowlist listens on "port":
    /// that port and nothing else.
    pub fn with_egress_proxy(&self, port: u16) -> Result<Self, SandboxError> {
        if !matches!(self.network, NetworkPolicy::Allowlist { .. }) {
            return Err(SandboxError::InvalidNetworkPolicy(
                "only network mode allowlist takes an egress proxy".to_owned(),
            ));
        }
        let bound = Self {
            network: NetworkPolicy::ProxyOnly {
                proxy_port: Some(port),
                proxy_socket: None,
                allow_local_ports: Vec::new(),
            },
            ..self.clone()
        };
        bound.validate()?;
        Ok(bound)
    }

    /// Deserialize and strictly validate a policy from a UTF-8 JSON byte slice.
    ///
    /// Fails closed if `bytes.len() > MAX_POLICY_BYTES`, if JSON contains unknown
    /// fields, or if any semantic invariant fails [`SandboxPolicy::validate`].
    pub fn from_json_slice(bytes: &[u8]) -> Result<Self, SandboxError> {
        if bytes.len() > MAX_POLICY_BYTES {
            return Err(SandboxError::PolicyTooLarge {
                limit: MAX_POLICY_BYTES,
                actual: bytes.len(),
            });
        }
        let policy: Self =
            serde_json::from_slice(bytes).map_err(|e| SandboxError::PolicyParse(e.to_string()))?;
        policy.validate()?;
        Ok(policy)
    }

    /// Validate all security invariants of the policy.
    pub fn validate(&self) -> Result<(), SandboxError> {
        if self.version != POLICY_VERSION {
            return Err(SandboxError::UnsupportedVersion {
                expected: POLICY_VERSION,
                actual: self.version,
            });
        }

        for path in &self.read_paths {
            validate_policy_path("read_paths", path, false)?;
        }
        for path in &self.write_paths {
            validate_policy_path("write_paths", path, true)?;
        }
        if let Some(dir) = &self.working_dir {
            validate_policy_path("working_dir", dir, false)?;
        }
        for path in &self.masked_paths {
            validate_policy_path("masked_paths", path, false)?;
        }

        for path in &self.scratch_paths {
            validate_policy_path("scratch_paths", path, true)?;
        }
        crate::workspace_protect::validate_write_paths(self)?;
        ask::validate_filesystem_ask(self)?;
        if let Some(shell) = &self.shell {
            shell.validate()?;
        }

        validate_network_policy(&self.network)?;
        validate_env_policy(&self.env)?;
        crate::egress_fence::validate_managed_egress_env(&self.network, &self.env)?;
        validate_resource_limits(&self.limits, self.allow_fork)?;

        Ok(())
    }

    /// Compute the exact environment map to pass into the sandboxed child process.
    ///
    /// Always validates the policy first, drops dangerous loader/injection keys even
    /// when `scrub_all` is `false`, restricts inherited variables to `allow_keys` when
    /// `scrub_all` is `true`, and applies explicit `set` overrides last.
    pub fn scrub_environment(
        &self,
        inherited: &[(String, String)],
    ) -> Result<BTreeMap<String, String>, SandboxError> {
        self.validate()?;

        let mut result = BTreeMap::new();
        for (key, value) in inherited {
            if key.is_empty() || key.contains('=') || key.contains('\0') || value.contains('\0') {
                continue;
            }
            if is_dangerous_inherited_env_key(key) {
                continue;
            }
            if self.env.scrub_all && !self.env.allow_keys.iter().any(|allowed| allowed == key) {
                continue;
            }
            result.insert(key.clone(), value.clone());
        }

        for (key, value) in &self.env.set {
            result.insert(key.clone(), value.clone());
        }

        crate::egress_fence::apply_managed_egress_env_fence(
            &self.network,
            &self.env.set,
            &mut result,
        )?;

        Ok(result)
    }
}

/// Command overrides must never replace the host's executable search path.
pub fn is_dangerous_env_key(key: &str) -> bool {
    key.eq_ignore_ascii_case("PATH") || is_dangerous_inherited_env_key(key)
}

/// Keys forbidden even when inherited from the host. Inherited PATH remains
/// subject to the policy allowlist and POSIX executable lookup checks.
pub fn is_dangerous_inherited_env_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    if FORBIDDEN_ENV_KEYS.contains(&upper.as_str()) {
        return true;
    }
    if crate::safety_gate::is_prohibited_bypass_env_key(key) {
        return true;
    }
    FORBIDDEN_ENV_PREFIXES
        .iter()
        .any(|prefix| upper.starts_with(prefix))
}

fn validate_env_key(key: &str, forbidden: fn(&str) -> bool) -> Result<(), SandboxError> {
    if key.is_empty() {
        return Err(SandboxError::InvalidEnvKey {
            key: key.to_string(),
            reason: "environment key must not be empty",
        });
    }
    if key.contains('=') {
        return Err(SandboxError::InvalidEnvKey {
            key: key.to_string(),
            reason: "environment key must not contain '='",
        });
    }
    if key.contains('\0') {
        return Err(SandboxError::InvalidEnvKey {
            key: key.to_string(),
            reason: "environment key must not contain NUL bytes",
        });
    }
    if forbidden(key) {
        return Err(SandboxError::InvalidEnvKey {
            key: key.to_string(),
            reason: "unsafe environment key for this sandbox policy",
        });
    }
    Ok(())
}

fn validate_env_policy(env: &EnvPolicy) -> Result<(), SandboxError> {
    for key in &env.allow_keys {
        validate_env_key(key, is_dangerous_inherited_env_key)?;
    }
    for (key, value) in &env.set {
        validate_env_key(key, is_dangerous_env_key)?;
        if value.contains('\0') {
            return Err(SandboxError::InvalidEnvValue {
                key: key.clone(),
                reason: "environment value must not contain NUL bytes",
            });
        }
    }
    Ok(())
}

fn validate_resource_limits(limits: &ResourceLimits, allow_fork: bool) -> Result<(), SandboxError> {
    if limits.max_cpu_seconds == Some(0) {
        return Err(SandboxError::InvalidResourceLimit {
            field: "max_cpu_seconds",
            reason: "must be greater than 0",
        });
    }
    if limits.max_memory_bytes == Some(0) {
        return Err(SandboxError::InvalidResourceLimit {
            field: "max_memory_bytes",
            reason: "must be greater than 0",
        });
    }
    if limits.max_open_files == Some(0) {
        return Err(SandboxError::InvalidResourceLimit {
            field: "max_open_files",
            reason: "must be greater than 0",
        });
    }
    if limits.max_file_size_bytes == Some(0) {
        return Err(SandboxError::InvalidResourceLimit {
            field: "max_file_size_bytes",
            reason: "must be greater than 0",
        });
    }
    if limits.max_processes == Some(0) && allow_fork {
        return Err(SandboxError::InvalidResourceLimit {
            field: "max_processes",
            reason: "must be at least 1 when allow_fork is true",
        });
    }
    Ok(())
}

/// Most ports `allow_local_ports` may name.
pub const MAX_ALLOW_LOCAL_PORTS: usize = 64;

fn validate_local_ports(ports: &[u16]) -> Result<(), SandboxError> {
    let unique: std::collections::BTreeSet<u16> = ports.iter().copied().collect();
    if ports.len() > MAX_ALLOW_LOCAL_PORTS || unique.len() != ports.len() || unique.contains(&0) {
        return Err(SandboxError::InvalidNetworkPolicy(format!(
            "`allow_local_ports` takes at most {MAX_ALLOW_LOCAL_PORTS} different ports, none of them 0"
        )));
    }
    Ok(())
}

fn validate_network_policy(network: &NetworkPolicy) -> Result<(), SandboxError> {
    match network {
        NetworkPolicy::Deny => Ok(()),
        NetworkPolicy::LoopbackOnly { allow_local_ports } => {
            validate_local_ports(allow_local_ports)
        }
        NetworkPolicy::ProxyOnly {
            proxy_port,
            proxy_socket,
            allow_local_ports,
        } => {
            validate_local_ports(allow_local_ports)?;
            if proxy_port.is_none() && proxy_socket.is_none() {
                return Err(SandboxError::InvalidNetworkPolicy(
                    "proxy_only must specify `proxy_port` and/or `proxy_socket`".to_string(),
                ));
            }
            if *proxy_port == Some(0) {
                return Err(SandboxError::InvalidNetworkPolicy(
                    "proxy_only `proxy_port` must not be 0".to_string(),
                ));
            }
            if let Some(sock) = proxy_socket {
                validate_policy_path("network.proxy_socket", sock, false)?;
            }
            Ok(())
        }
        NetworkPolicy::Allowlist { hosts, ports } => {
            if hosts.is_empty() {
                return Err(SandboxError::InvalidNetworkPolicy(
                    "allowlist must specify at least one host".to_string(),
                ));
            }
            if ports.is_empty() {
                return Err(SandboxError::InvalidNetworkPolicy(
                    "allowlist must specify at least one port".to_string(),
                ));
            }
            for &port in ports {
                if port == 0 {
                    return Err(SandboxError::InvalidNetworkPolicy(
                        "allowlist port must not be 0".to_string(),
                    ));
                }
            }
            for host in hosts {
                validate_allowlist_host(host)?;
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod env_tests;
