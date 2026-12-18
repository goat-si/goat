//! Unified cross-platform sandbox policy schema, validation, and environment scrubbing.

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::SandboxError;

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
    LoopbackOnly,
    /// Permit outbound connections exclusively through a local enforcing proxy
    /// (loopback TCP `proxy_port` and/or Unix domain `proxy_socket`).
    ProxyOnly {
        /// Loopback proxy TCP port (`1..=65535`), when routing via local TCP proxy.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        proxy_port: Option<u16>,
        /// Absolute path to a Unix domain socket served by an enforcing egress proxy.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        proxy_socket: Option<PathBuf>,
    },
    /// Permit outbound connections restricted to specific hosts and ports.
    Allowlist {
        /// Allowed hostnames or IP literals (must be non-empty).
        hosts: Vec<String>,
        /// Allowed TCP/UDP port numbers (must be non-empty, each > 0).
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
        }

        let raw = RawNetworkPolicy::deserialize(deserializer)?;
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
                Ok(Self::LoopbackOnly)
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
        }
    }
}

impl SandboxPolicy {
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

fn validate_network_policy(network: &NetworkPolicy) -> Result<(), SandboxError> {
    match network {
        NetworkPolicy::Deny | NetworkPolicy::LoopbackOnly => Ok(()),
        NetworkPolicy::ProxyOnly {
            proxy_port,
            proxy_socket,
        } => {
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

pub(crate) fn validate_allowlist_host(host: &str) -> Result<(), SandboxError> {
    if host.is_empty() || host.len() > 253 {
        return Err(SandboxError::InvalidNetworkPolicy(format!(
            "invalid allowlist host {host:?}: length must be 1..=253"
        )));
    }
    if host
        .bytes()
        .any(|b| b < 0x20 || b == 0x7f || b.is_ascii_whitespace())
    {
        return Err(SandboxError::InvalidNetworkPolicy(format!(
            "invalid allowlist host {host:?}: contains control or whitespace characters"
        )));
    }
    // Accept valid IPv4/IPv6 literals directly.
    if host.parse::<IpAddr>().is_ok() {
        return Ok(());
    }
    // Otherwise require a strict RFC 1123 hostname (no wildcards, quotes, slashes, or ports).
    if host.starts_with('.') || host.ends_with('.') {
        return Err(SandboxError::InvalidNetworkPolicy(format!(
            "invalid allowlist host {host:?}: leading or trailing dot is forbidden"
        )));
    }
    for label in host.split('.') {
        if label.is_empty() || label.len() > 63 {
            return Err(SandboxError::InvalidNetworkPolicy(format!(
                "invalid allowlist host {host:?}: invalid DNS label length"
            )));
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err(SandboxError::InvalidNetworkPolicy(format!(
                "invalid allowlist host {host:?}: DNS label must not start or end with '-'"
            )));
        }
        if !label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(SandboxError::InvalidNetworkPolicy(format!(
                "invalid allowlist host {host:?}: contains forbidden characters"
            )));
        }
    }
    Ok(())
}

/// Checks whether a string represents a Windows drive-qualified absolute path
/// such as `C:\work` or `C:/work`.
pub(crate) fn is_windows_drive_absolute(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

/// Checks whether a string represents a Unix absolute path (leading `/`).
pub(crate) fn is_unix_absolute(raw: &str) -> bool {
    raw.starts_with('/')
}

fn validate_policy_path(
    field: &'static str,
    path: &Path,
    reject_root: bool,
) -> Result<(), SandboxError> {
    let Some(raw) = path.to_str() else {
        return Err(SandboxError::InvalidPath {
            field,
            path: path.to_string_lossy().into_owned(),
            reason: "path must be valid UTF-8",
        });
    };

    if raw.is_empty() {
        return Err(SandboxError::InvalidPath {
            field,
            path: raw.to_string(),
            reason: "path must not be empty",
        });
    }

    if raw.contains('\0') {
        return Err(SandboxError::InvalidPath {
            field,
            path: raw.to_string(),
            reason: "path must not contain NUL bytes",
        });
    }

    let is_unix = is_unix_absolute(raw);
    let is_win = is_windows_drive_absolute(raw);
    if !is_unix && !is_win {
        return Err(SandboxError::InvalidPath {
            field,
            path: raw.to_string(),
            reason: "path must be absolute",
        });
    }

    // Reject parent-directory traversal both via `std::path::Component` and
    // cross-platform separator splitting so Windows paths are checked on Unix
    // and Unix paths are checked on Windows.
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(SandboxError::InvalidPath {
            field,
            path: raw.to_string(),
            reason: "path must not contain parent-directory traversal (`..`)",
        });
    }
    let remainder = if is_win { &raw[3..] } else { &raw[1..] };
    if remainder.split(['/', '\\']).any(|seg| seg == "..") {
        return Err(SandboxError::InvalidPath {
            field,
            path: raw.to_string(),
            reason: "path must not contain parent-directory traversal (`..`)",
        });
    }

    if reject_root {
        let has_non_trivial_segment = remainder
            .split(['/', '\\'])
            .any(|seg| !seg.is_empty() && seg != ".");
        if !has_non_trivial_segment {
            return Err(SandboxError::InvalidPath {
                field,
                path: raw.to_string(),
                reason: "filesystem or drive root is forbidden for write access",
            });
        }
        if is_unix {
            let normalized = crate::unix_paths::normalize_lexical_unix(raw);
            if crate::unix_paths::is_static_forbidden_write_root(&normalized) {
                return Err(SandboxError::InvalidPath {
                    field,
                    path: raw.to_string(),
                    reason: "system or top-level root is forbidden for write access",
                });
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_policy_is_fail_closed_and_valid() {
        let policy = SandboxPolicy::default();
        assert_eq!(policy.version, POLICY_VERSION);
        assert_eq!(policy.network, NetworkPolicy::Deny);
        assert!(policy.env.scrub_all);
        assert!(policy.limits.disable_core_dumps);
        assert!(policy.allow_exec);
        assert!(!policy.allow_fork);
        assert!(policy.validate().is_ok());
    }

    #[test]
    fn json_rejects_unknown_fields_at_every_level() {
        let top_level = br#"{"version": 1, "unknown_switch": true}"#;
        assert!(matches!(
            SandboxPolicy::from_json_slice(top_level),
            Err(SandboxError::PolicyParse(_))
        ));

        let env_level = br#"{"version": 1, "env": {"scrub_all": true, "extra": 1}}"#;
        assert!(matches!(
            SandboxPolicy::from_json_slice(env_level),
            Err(SandboxError::PolicyParse(_))
        ));

        let limits_level = br#"{"version": 1, "limits": {"bogus": 42}}"#;
        assert!(matches!(
            SandboxPolicy::from_json_slice(limits_level),
            Err(SandboxError::PolicyParse(_))
        ));

        let net_level = br#"{"version": 1, "network": {"mode": "deny", "extra": true}}"#;
        assert!(matches!(
            SandboxPolicy::from_json_slice(net_level),
            Err(SandboxError::PolicyParse(_))
        ));

        let net_deny_hosts = br#"{"version": 1, "network": {"mode": "deny", "hosts": ["a.com"]}}"#;
        assert!(matches!(
            SandboxPolicy::from_json_slice(net_deny_hosts),
            Err(SandboxError::PolicyParse(_))
        ));

        let net_allowlist_extra = br#"{"version": 1, "network": {"mode": "allowlist", "hosts": ["a.com"], "ports": [443], "extra": 1}}"#;
        assert!(matches!(
            SandboxPolicy::from_json_slice(net_allowlist_extra),
            Err(SandboxError::PolicyParse(_))
        ));
    }

    #[test]
    fn json_round_trip_all_network_modes_and_working_dir_validation() {
        for network in [
            NetworkPolicy::Deny,
            NetworkPolicy::LoopbackOnly,
            NetworkPolicy::ProxyOnly {
                proxy_port: Some(8080),
                proxy_socket: Some(PathBuf::from("/run/goat2/proxy.sock")),
            },
            NetworkPolicy::Allowlist {
                hosts: vec!["api.example.com".to_string()],
                ports: vec![443],
            },
        ] {
            let policy = SandboxPolicy {
                network,
                working_dir: Some(PathBuf::from("/tmp/work")),
                ..Default::default()
            };
            let json = serde_json::to_vec(&policy).unwrap();
            let decoded = SandboxPolicy::from_json_slice(&json).unwrap();
            assert_eq!(decoded, policy);
        }

        // Cross-variant & invalid proxy_only JSON payloads fail closed.
        for bad in [
            &br#"{"version": 1, "network": {"mode": "proxy_only"}}"#[..],
            &br#"{"version": 1, "network": {"mode": "proxy_only", "proxy_port": 0}}"#[..],
            &br#"{"version": 1, "network": {"mode": "proxy_only", "proxy_port": 8080, "hosts": ["a.com"]}}"#[..],
            &br#"{"version": 1, "network": {"mode": "proxy_only", "proxy_socket": "relative.sock"}}"#[..],
            &br#"{"version": 1, "network": {"mode": "deny", "proxy_port": 8080}}"#[..],
            &br#"{"version": 1, "network": {"mode": "allowlist", "hosts": ["a.com"], "ports": [443], "proxy_port": 8080}}"#[..],
        ] {
            assert!(
                SandboxPolicy::from_json_slice(bad).is_err(),
                "expected invalid network payload to fail closed"
            );
        }

        let bad_wd = SandboxPolicy {
            working_dir: Some(PathBuf::from("../escape")),
            ..Default::default()
        };
        assert!(matches!(
            bad_wd.validate(),
            Err(SandboxError::InvalidPath {
                field: "working_dir",
                ..
            })
        ));
    }

    #[test]
    fn rejects_unsupported_version_and_oversized_payload() {
        let bad_ver = br#"{"version": 2}"#;
        assert!(matches!(
            SandboxPolicy::from_json_slice(bad_ver),
            Err(SandboxError::UnsupportedVersion {
                expected: 1,
                actual: 2
            })
        ));

        let oversized = vec![b' '; MAX_POLICY_BYTES + 1];
        assert!(matches!(
            SandboxPolicy::from_json_slice(&oversized),
            Err(SandboxError::PolicyTooLarge { .. })
        ));
    }

    #[test]
    fn rejects_invalid_paths_and_root_writes() {
        let cases = [
            ("relative", PathBuf::from("relative/path"), false),
            ("dot_relative", PathBuf::from("./local"), false),
            ("traversal_unix", PathBuf::from("/tmp/../etc"), false),
            ("traversal_win", PathBuf::from(r"C:\work\..\secret"), false),
            ("nul_byte", PathBuf::from("/tmp/a\0b"), false),
            ("empty", PathBuf::from(""), false),
            ("unix_root_write", PathBuf::from("/"), true),
            ("unix_root_dot_write", PathBuf::from("/./"), true),
            ("win_root_write", PathBuf::from(r"C:\"), true),
            ("win_root_slash_write", PathBuf::from("D:/"), true),
        ];

        for (label, path, as_write) in cases {
            let mut policy = SandboxPolicy::default();
            if as_write {
                policy.write_paths.push(path);
            } else {
                policy.read_paths.push(path);
            }
            assert!(
                matches!(policy.validate(), Err(SandboxError::InvalidPath { .. })),
                "expected InvalidPath for case `{label}`"
            );
        }
    }

    #[test]
    fn rejects_dangerous_and_malformed_env_keys() {
        let forbidden = [
            "LD_PRELOAD",
            "ld_preload",
            "LD_LIBRARY_PATH",
            "LD_AUDIT",
            "DYLD_INSERT_LIBRARIES",
            "DYLD_LIBRARY_PATH",
            "DYLD_FRAMEWORK_PATH",
            "DYLD_FALLBACK_LIBRARY_PATH",
            "BASH_ENV",
            "ENV",
            "IFS",
            "PROMPT_COMMAND",
            "ZDOTDIR",
            "NODE_OPTIONS",
            "PYTHONPATH",
            "RUBYOPT",
            "PERL5OPT",
            "GOAT2_SANDBOX_DISABLE",
            "goat2_sandbox_policy",
            "",
            "BAD=KEY",
            "BAD\0KEY",
        ];

        for key in forbidden {
            let mut p_allow = SandboxPolicy::default();
            p_allow.env.allow_keys.push(key.to_string());
            assert!(
                matches!(p_allow.validate(), Err(SandboxError::InvalidEnvKey { .. })),
                "allow_keys should reject {key:?}"
            );

            let mut p_set = SandboxPolicy::default();
            p_set.env.set.insert(key.to_string(), "v".to_string());
            assert!(
                matches!(p_set.validate(), Err(SandboxError::InvalidEnvKey { .. })),
                "set should reject {key:?}"
            );
        }

        let mut p_nul_val = SandboxPolicy::default();
        p_nul_val
            .env
            .set
            .insert("SAFE_KEY".to_string(), "bad\0val".to_string());
        assert!(matches!(
            p_nul_val.validate(),
            Err(SandboxError::InvalidEnvValue { .. })
        ));
    }

    #[test]
    fn scrub_environment_enforces_allowlist_and_strips_dangerous_keys() {
        let inherited = vec![
            ("PATH".to_string(), "/usr/bin:/bin".to_string()),
            ("SECRET_TOKEN".to_string(), "top-secret".to_string()),
            ("LD_PRELOAD".to_string(), "/tmp/evil.so".to_string()),
            (
                "DYLD_INSERT_LIBRARIES".to_string(),
                "/tmp/evil.dylib".to_string(),
            ),
            ("GOAT2_SANDBOX_BYPASS".to_string(), "1".to_string()),
        ];

        // Default scrub_all = true
        let mut policy = SandboxPolicy::default();
        policy.env.allow_keys.push("PATH".to_string());
        policy
            .env
            .set
            .insert("APP_MODE".to_string(), "sandboxed".to_string());

        let env = policy.scrub_environment(&inherited).unwrap();
        assert_eq!(env.get("PATH").map(String::as_str), Some("/usr/bin:/bin"));
        assert_eq!(env.get("APP_MODE").map(String::as_str), Some("sandboxed"));
        assert!(!env.contains_key("SECRET_TOKEN"));
        assert!(!env.contains_key("LD_PRELOAD"));
        assert!(!env.contains_key("DYLD_INSERT_LIBRARIES"));
        assert!(!env.contains_key("GOAT2_SANDBOX_BYPASS"));

        // Even with scrub_all = false, dangerous loader keys are still stripped
        let mut passthrough = SandboxPolicy::default();
        passthrough.env.scrub_all = false;
        let env2 = passthrough.scrub_environment(&inherited).unwrap();
        assert_eq!(env2.get("PATH").map(String::as_str), Some("/usr/bin:/bin"));
        assert_eq!(
            env2.get("SECRET_TOKEN").map(String::as_str),
            Some("top-secret")
        );
        assert!(!env2.contains_key("LD_PRELOAD"));
        assert!(!env2.contains_key("DYLD_INSERT_LIBRARIES"));
        assert!(!env2.contains_key("GOAT2_SANDBOX_BYPASS"));
    }

    #[test]
    fn resource_limits_validation_rules() {
        let mut p = SandboxPolicy::default();
        p.limits.max_processes = Some(0);
        assert!(p.validate().is_ok()); // valid when allow_fork is false

        p.allow_fork = true;
        assert!(matches!(
            p.validate(),
            Err(SandboxError::InvalidResourceLimit {
                field: "max_processes",
                ..
            })
        ));

        for (field, mutator) in [
            (
                "max_cpu_seconds",
                (|l: &mut ResourceLimits| l.max_cpu_seconds = Some(0)) as fn(&mut ResourceLimits),
            ),
            ("max_memory_bytes", |l| l.max_memory_bytes = Some(0)),
            ("max_open_files", |l| l.max_open_files = Some(0)),
            ("max_file_size_bytes", |l| l.max_file_size_bytes = Some(0)),
        ] {
            let mut pol = SandboxPolicy::default();
            mutator(&mut pol.limits);
            assert!(matches!(
                pol.validate(),
                Err(SandboxError::InvalidResourceLimit { field: f, .. }) if f == field
            ));
        }
    }

    #[test]
    fn network_allowlist_validation() {
        let p = SandboxPolicy {
            network: NetworkPolicy::Allowlist {
                hosts: vec!["api.example.com".to_string(), "127.0.0.1".to_string()],
                ports: vec![443],
            },
            ..Default::default()
        };
        assert!(p.validate().is_ok());

        for bad in [
            NetworkPolicy::Allowlist {
                hosts: vec![],
                ports: vec![443],
            },
            NetworkPolicy::Allowlist {
                hosts: vec!["example.com".to_string()],
                ports: vec![],
            },
            NetworkPolicy::Allowlist {
                hosts: vec!["example.com".to_string()],
                ports: vec![0],
            },
            NetworkPolicy::Allowlist {
                hosts: vec!["bad\"host".to_string()],
                ports: vec![443],
            },
            NetworkPolicy::Allowlist {
                hosts: vec!["*.example.com".to_string()],
                ports: vec![443],
            },
        ] {
            let pol = SandboxPolicy {
                network: bad,
                ..Default::default()
            };
            assert!(matches!(
                pol.validate(),
                Err(SandboxError::InvalidNetworkPolicy(_))
            ));
        }
    }
}

#[cfg(test)]
mod env_tests;
