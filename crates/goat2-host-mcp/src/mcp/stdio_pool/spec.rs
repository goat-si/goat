//! Canonical isolation keys, launch specifications, configuration, errors, and secret-free
//! diagnostic snapshots for [`super::SharedMcpStdioPool`].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use goat2_contracts::{has_control_or_outer_whitespace, is_valid_env_key};
use hmac::{Hmac, Mac};
use serde::Serialize;
use sha2::Sha256;

use super::secret_env::StdioSecretSpawnContext;
use crate::mcp::process_supervisor::PythonProbeRejection;

type HmacSha256 = Hmac<Sha256>;

/// Default idle TTL before an unleased pooled stdio subprocess is stopped cleanly.
pub const DEFAULT_IDLE_TTL: Duration = Duration::from_secs(120);
/// Default time a stopping subprocess gets to react to each of the two stop requests before it is killed.
pub const DEFAULT_SHUTDOWN_GRACE: Duration = MAX_SHUTDOWN_GRACE;
/// Upper bound of `shutdown_grace`: a subprocess that ignores both requests is killed after at most 10 s.
pub const MAX_SHUTDOWN_GRACE: Duration = Duration::from_secs(5);
/// Default per-request JSON-RPC timeout.
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Default maximum concurrent live pooled subprocesses per [`super::SharedMcpStdioPool`].
pub const DEFAULT_MAX_POOLED_SERVERS: usize = 64;
/// Default maximum concurrent in-flight JSON-RPC calls per pooled subprocess.
pub const DEFAULT_MAX_IN_FLIGHT_PER_SERVER: usize = 64;
/// Default hard cap on a single stdout JSON-RPC line (16 MiB).
pub const DEFAULT_MAX_LINE_BYTES: usize = 16 * 1024 * 1024;

const ENV_DIGEST_DOMAIN: &[u8] = b"goat2-mcp-stdio-pool-env-v1";

/// Explicit security/isolation partition for a pooled stdio MCP server.
///
/// Subprocesses are NEVER shared across different `principal_id`, `workspace_scope`, or
/// `sandbox_profile` values. Every field must be non-empty.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TrustPartition {
    pub principal_id: String,
    pub workspace_scope: String,
    pub sandbox_profile: String,
}

impl TrustPartition {
    pub fn new(
        principal_id: impl Into<String>,
        workspace_scope: impl Into<String>,
        sandbox_profile: impl Into<String>,
    ) -> Self {
        Self {
            principal_id: principal_id.into(),
            workspace_scope: workspace_scope.into(),
            sandbox_profile: sandbox_profile.into(),
        }
    }

    pub(super) fn validate(&self) -> Result<(), StdioPoolError> {
        for (label, value) in [
            ("principal_id", self.principal_id.as_str()),
            ("workspace_scope", self.workspace_scope.as_str()),
            ("sandbox_profile", self.sandbox_profile.as_str()),
        ] {
            if value.trim().is_empty() || has_control_or_outer_whitespace(value) {
                return Err(StdioPoolError::InvalidSpec(format!(
                    "trust_partition.{label} must be non-empty without control characters or outer whitespace"
                )));
            }
        }
        Ok(())
    }
}

/// Launch specification for acquiring a lease on a shared stdio MCP server.
#[derive(Clone)]
pub struct StdioServerSpec {
    pub server_name: String,
    pub command: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: BTreeMap<String, String>,
    /// Opaque `secretRef` bindings (`env_key -> secret_ref`) resolved strictly at subprocess spawn
    /// time via the pool's `McpEnvSecretResolver`. Plaintext never enters this spec or pool keys.
    pub env_secret_refs: BTreeMap<String, String>,
    /// Caller & config revision context verified when `env_secret_refs` is non-empty.
    pub secret_spawn_context: Option<StdioSecretSpawnContext>,
    pub trust_partition: TrustPartition,
    /// When true, passes only a minimal secret-free OS base environment (`PATH`, temp dirs,
    /// locale) alongside `env`. Host tokens and `GOAT2_*` variables are NEVER inherited.
    pub inherit_minimal_env: bool,
}

impl std::fmt::Debug for StdioServerSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let env_keys: Vec<&str> = self.env.keys().map(String::as_str).collect();
        let secret_ref_keys: Vec<&str> = self.env_secret_refs.keys().map(String::as_str).collect();
        f.debug_struct("StdioServerSpec")
            .field("server_name", &self.server_name)
            .field("command", &self.command)
            .field("args_count", &self.args.len())
            .field("cwd", &self.cwd)
            .field("env_keys", &env_keys)
            .field("env_secret_ref_keys", &secret_ref_keys)
            .field("trust_partition", &self.trust_partition)
            .field("inherit_minimal_env", &self.inherit_minimal_env)
            .finish()
    }
}

/// Canonical, secret-free isolation key for [`super::SharedMcpStdioPool`].
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct StdioPoolKey {
    pub(super) command: String,
    pub(super) args: Vec<String>,
    pub(super) cwd: PathBuf,
    pub(super) trust_partition: TrustPartition,
    pub(super) inherit_minimal_env: bool,
    pub(super) env_digest: [u8; 32],
}

impl std::fmt::Debug for StdioPoolKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StdioPoolKey")
            .field("command", &self.command)
            .field("args_count", &self.args.len())
            .field("cwd", &self.cwd)
            .field("trust_partition", &self.trust_partition)
            .field("inherit_minimal_env", &self.inherit_minimal_env)
            .field("env_digest", &"<redacted-hmac-sha256>")
            .finish()
    }
}

/// Validated configuration for [`super::SharedMcpStdioPool`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StdioPoolConfig {
    pub idle_ttl: Duration,
    /// Time to react to each stop request, at most [MAX_SHUTDOWN_GRACE].
    pub shutdown_grace: Duration,
    pub request_timeout: Duration,
    pub max_pooled_servers: usize,
    pub max_in_flight_per_server: usize,
    pub max_line_bytes: usize,
}

impl Default for StdioPoolConfig {
    fn default() -> Self {
        Self {
            idle_ttl: DEFAULT_IDLE_TTL,
            shutdown_grace: DEFAULT_SHUTDOWN_GRACE,
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
            max_pooled_servers: DEFAULT_MAX_POOLED_SERVERS,
            max_in_flight_per_server: DEFAULT_MAX_IN_FLIGHT_PER_SERVER,
            max_line_bytes: DEFAULT_MAX_LINE_BYTES,
        }
    }
}

impl StdioPoolConfig {
    pub fn validate(&self) -> Result<(), StdioPoolError> {
        if self.shutdown_grace.is_zero() {
            return Err(StdioPoolError::InvalidConfig("shutdown_grace must be > 0"));
        }
        if self.shutdown_grace > MAX_SHUTDOWN_GRACE {
            return Err(StdioPoolError::InvalidConfig(
                "shutdown_grace must be <= 5 s",
            ));
        }
        if self.request_timeout.is_zero() {
            return Err(StdioPoolError::InvalidConfig("request_timeout must be > 0"));
        }
        if self.max_pooled_servers == 0 {
            return Err(StdioPoolError::InvalidConfig(
                "max_pooled_servers must be >= 1",
            ));
        }
        if self.max_in_flight_per_server == 0 {
            return Err(StdioPoolError::InvalidConfig(
                "max_in_flight_per_server must be >= 1",
            ));
        }
        if self.max_line_bytes < 1024 {
            return Err(StdioPoolError::InvalidConfig(
                "max_line_bytes must be >= 1024",
            ));
        }
        Ok(())
    }
}

/// Typed errors returned by [`super::SharedMcpStdioPool`] and [`super::PooledStdioLease`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StdioPoolError {
    #[error("invalid stdio pool config: {0}")]
    InvalidConfig(&'static str),
    #[error("invalid stdio server spec: {0}")]
    InvalidSpec(String),
    #[error("local python executable rejected before spawn: {0:?}")]
    PythonProbeRejected(PythonProbeRejection),
    #[error("shared stdio MCP pool reached capacity ({max_pooled_servers})")]
    CapacityExceeded { max_pooled_servers: usize },
    #[error("failed to spawn MCP stdio server '{server_name}': {message}")]
    SpawnFailed {
        server_name: String,
        message: String,
    },
    #[error("invalid JSON-RPC request: {0}")]
    InvalidRequest(&'static str),
    #[error("MCP stdio server '{server_name}' crashed: {reason}")]
    ProcessCrashed { server_name: String, reason: String },
    #[error("MCP stdio server '{server_name}' timed out after {timeout_ms} ms")]
    RequestTimedOut {
        server_name: String,
        timeout_ms: u64,
    },
    #[error("shared stdio MCP server pool is closed")]
    PoolClosed,
    #[error("MCP stdio server '{server_name}' secretRef for '{env_key}' unavailable: {reason}")]
    SecretRefUnavailable {
        server_name: String,
        env_key: String,
        reason: String,
    },
}

/// Secret-free diagnostic snapshot of one active pooled stdio server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PooledServerSnapshot {
    pub server_name: String,
    pub pid: Option<u32>,
    pub generation: u64,
    pub active_leases: usize,
    pub in_flight: usize,
    pub env_key_count: usize,
}

/// Secret-free aggregate diagnostic snapshot for [`super::SharedMcpStdioPool`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolStatsSnapshot {
    pub active_servers: usize,
    pub total_spawns: u64,
    pub total_reuses: u64,
    pub total_evictions: u64,
    pub total_idle_teardowns: u64,
    pub servers: Vec<PooledServerSnapshot>,
}

pub(super) fn validate_spec(spec: &StdioServerSpec) -> Result<(), StdioPoolError> {
    if spec.server_name.trim().is_empty() || has_control_or_outer_whitespace(&spec.server_name) {
        return Err(StdioPoolError::InvalidSpec(
            "server_name must be non-empty without control characters or outer whitespace"
                .to_owned(),
        ));
    }
    if spec.command.trim().is_empty() || has_control_or_outer_whitespace(&spec.command) {
        return Err(StdioPoolError::InvalidSpec(
            "command must be non-empty without control characters or outer whitespace".to_owned(),
        ));
    }
    if spec.args.iter().any(|arg| arg.contains('\0')) {
        return Err(StdioPoolError::InvalidSpec(
            "args must not contain NUL bytes".to_owned(),
        ));
    }
    if spec.cwd.as_os_str().is_empty() || spec.cwd.to_string_lossy().contains('\0') {
        return Err(StdioPoolError::InvalidSpec(
            "cwd must be a non-empty valid path without NUL bytes".to_owned(),
        ));
    }
    spec.trust_partition.validate()?;
    for (key, value) in &spec.env {
        if !is_valid_env_key(key) {
            return Err(StdioPoolError::InvalidSpec(
                "env contains an invalid environment variable name".to_owned(),
            ));
        }
        if value.contains('\0') {
            return Err(StdioPoolError::InvalidSpec(
                "env value must not contain NUL bytes".to_owned(),
            ));
        }
    }
    for (key, secret_ref) in &spec.env_secret_refs {
        if !is_valid_env_key(key) {
            return Err(StdioPoolError::InvalidSpec(
                "env_secret_refs contains an invalid environment variable name".to_owned(),
            ));
        }
        if secret_ref.trim().is_empty() || has_control_or_outer_whitespace(secret_ref) {
            return Err(StdioPoolError::InvalidSpec(
                "env_secret_refs value must be non-empty without control chars or outer whitespace"
                    .to_owned(),
            ));
        }
        if spec.env.contains_key(key) {
            return Err(StdioPoolError::InvalidSpec(
                "env_secret_refs key must not duplicate a plaintext env key".to_owned(),
            ));
        }
    }
    Ok(())
}

pub(super) fn canonicalize_existing_dir(cwd: &Path) -> Result<PathBuf, StdioPoolError> {
    let canon = std::fs::canonicalize(cwd)
        .map_err(|_| StdioPoolError::InvalidSpec("cwd must exist and be accessible".to_owned()))?;
    if !canon.is_dir() {
        return Err(StdioPoolError::InvalidSpec(
            "cwd must be an existing directory".to_owned(),
        ));
    }
    Ok(canon)
}

pub(super) fn compute_env_digest(
    hmac_key: &[u8; 32],
    env: &BTreeMap<String, String>,
    env_secret_refs: &BTreeMap<String, String>,
    spawn_ctx: Option<&StdioSecretSpawnContext>,
) -> [u8; 32] {
    let mut mac = match HmacSha256::new_from_slice(hmac_key) {
        Ok(m) => m,
        Err(_) => return [0u8; 32],
    };
    let mut feed = |bytes: &[u8]| {
        mac.update(&(bytes.len() as u64).to_le_bytes());
        mac.update(bytes);
    };
    feed(ENV_DIGEST_DOMAIN);
    feed(&(env.len() as u64).to_le_bytes());
    for (key, value) in env {
        feed(key.as_bytes());
        feed(value.as_bytes());
    }
    feed(&(env_secret_refs.len() as u64).to_le_bytes());
    for (key, secret_ref) in env_secret_refs {
        feed(key.as_bytes());
        feed(secret_ref.as_bytes());
    }
    if let Some(ctx) = spawn_ctx {
        feed(&[1]);
        feed(&ctx.config_revision.to_le_bytes());
        match &ctx.caller {
            goat2_host_secrets::mcp_env_ref::McpSpawnCaller::PersonStarted => feed(b"person"),
            goat2_host_secrets::mcp_env_ref::McpSpawnCaller::Bot(bot_id) => {
                feed(b"bot");
                feed(bot_id.as_bytes());
            }
            goat2_host_secrets::mcp_env_ref::McpSpawnCaller::Unknown => feed(b"unknown"),
        }
        if let Some(run_id) = &ctx.run_id {
            feed(run_id.as_bytes());
        } else {
            feed(b"");
        }
    } else {
        feed(&[0]);
    }
    let result = mac.finalize().into_bytes();
    let mut out = [0u8; 32];
    out.copy_from_slice(&result);
    out
}
