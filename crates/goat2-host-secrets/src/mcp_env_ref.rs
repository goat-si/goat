//! Spawn-time `secretRef` resolution contract for external MCP stdio servers (UCP P2 PR-9).
//!
//! Plaintext MCP environment secrets never enter `settings.json`, `HostFrame::Settings`, logs,
//! `StdioPoolKey`, or agent prompts. Only an opaque `secret_ref` identifier is referenced by the
//! server configuration; at spawn time the host resolves the value through [McpEnvSecretResolver]
//! after verifying caller authorization, revocation, config revision, and executable/argv digests.

use std::path::{Path, PathBuf};

use goat2_contracts::McpServerConfig;
use sha2::{Digest, Sha256};

use crate::requests::ZeroizingString;

/// Who is requesting the spawn of an external MCP server.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum McpSpawnCaller {
    /// Interactive work directly initiated by a person.
    PersonStarted,
    /// Work owned by a named bot (`bot_id`).
    Bot(String),
    /// Unattended or unknown origin (fails closed against `PersonStarted` and `NamedBots`).
    Unknown,
}

/// Authoritative spawn-time context verified against the bound secret's metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpEnvSpawnContext {
    pub server_id: String,
    pub env_key: String,
    pub executable_sha256: [u8; 32],
    pub argv_sha256: [u8; 32],
    pub config_revision: u64,
    pub caller: McpSpawnCaller,
    pub run_id: Option<String>,
}

/// Secret-free failure classification for spawn-time `secretRef` resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum McpEnvSecretError {
    #[error("referenced MCP environment secret is missing")]
    Missing,
    #[error("referenced MCP environment secret has been revoked or its source is untrusted")]
    Revoked,
    #[error("caller is not permitted to use this MCP environment secret")]
    CallerNotAllowed,
    #[error("MCP server configuration changed since this secret was bound")]
    ConfigRevisionMismatch,
    #[error("MCP server executable or arguments changed since this secret was bound")]
    BinaryOrArgvMismatch,
    #[error("MCP environment secret is bound to a different server or environment key")]
    SinkMismatch,
    #[error("MCP environment secret is no longer valid for this run")]
    RunMismatch,
    #[error("MCP environment secret store is unavailable")]
    StoreUnavailable,
}

/// Spawn-time resolver for opaque MCP environment `secretRef` pointers.
///
/// Implemented in `goat2-host-mesh` by `McpEnvBoundSink` (backed by `SecretIntake` v2 revocation
/// and scoped storage) and injected into `McpServerStore` and `SharedMcpStdioPool`.
pub trait McpEnvSecretResolver: Send + Sync {
    /// Downcast hook so the host's peer RPC handler can commit directly into the shared sink
    /// installed on `McpServerStore` (never a throwaway instance).
    fn as_any(&self) -> &(dyn std::any::Any + Send + Sync);

    /// Resolve `secret_ref` strictly for `ctx` at `now_ms`. Implementations MUST fail closed on
    /// missing, revoked, wrong-caller, hash-mismatch, or revision-mismatch conditions, and MUST
    /// wipe temporary copies after returning.
    fn resolve_env_secret(
        &self,
        secret_ref: &str,
        ctx: &McpEnvSpawnContext,
        now_ms: i64,
    ) -> Result<ZeroizingString, McpEnvSecretError>;

    /// Non-consuming check for status reporting (`mcp_server.status`): returns `true` only when
    /// `secret_ref` exists and its source is currently trusted (not revoked / uncompared).
    fn is_secret_ref_available(&self, _secret_ref: &str, _now_ms: i64) -> bool {
        true
    }

    /// Non-consuming check for warm pooled child reuse (`SharedMcpStdioPool`): verifies that a
    /// running subprocess's `secret_ref` is still trusted, unrevoked, and matches `ctx` without
    /// consuming a `Durability::Once` value or decrypting plaintext.
    fn is_secret_ref_active_for_caller(
        &self,
        _secret_ref: &str,
        _ctx: &McpEnvSpawnContext,
        _now_ms: i64,
    ) -> Result<(), McpEnvSecretError> {
        Ok(())
    }

    /// Notify the sink that a server's `secretRef` slot was deleted or replaced so the stored
    /// value can be deleted and its `SecretIntake` scope unblocked.
    fn on_secret_ref_removed(&self, _secret_ref: &str, _now_ms: i64) {}
}

/// Durable, deterministic 64-bit config revision for an [McpServerConfig] bound to one target
/// environment variable `target_env_key`.
///
/// Excludes `target_env_key`'s own slot metadata (so saving the returned `secretRef` into that
/// slot does not invalidate the revision it was sealed against) while including all OTHER env
/// slots' metadata AND their stored-value digests (`other_env_value_digests`, e.g. `NODE_OPTIONS`
/// value changes immediately bump the revision).
pub fn mcp_server_config_revision_for_env_key(
    server_id: &str,
    config: &McpServerConfig,
    target_env_key: &str,
    other_env_value_digests: &std::collections::BTreeMap<String, [u8; 32]>,
) -> u64 {
    let mut hasher = Sha256::new();
    let mut feed = |bytes: &[u8]| {
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(bytes);
    };
    feed(b"goat2-mcp-config-revision-v2");
    feed(server_id.as_bytes());
    feed(target_env_key.as_bytes());
    match config {
        McpServerConfig::Stdio {
            enabled,
            command,
            args,
            env,
        } => {
            feed(b"stdio");
            feed(&[u8::from(*enabled)]);
            feed(command.as_bytes());
            feed(&(args.len() as u64).to_le_bytes());
            for arg in args {
                feed(arg.as_bytes());
            }
            let other_count = env.keys().filter(|k| k.as_str() != target_env_key).count() as u64;
            feed(&other_count.to_le_bytes());
            for (k, slot) in env {
                if k == target_env_key {
                    continue;
                }
                feed(k.as_bytes());
                feed(&[u8::from(slot.has_value)]);
                let src = serde_json::to_string(&slot.source).unwrap_or_default();
                feed(src.as_bytes());
                if let Some(provider) = &slot.reference_provider {
                    feed(provider.as_bytes());
                } else {
                    feed(b"");
                }
                if let Some(digest) = other_env_value_digests.get(k) {
                    feed(digest);
                } else {
                    feed(b"");
                }
            }
        }
        McpServerConfig::Http {
            enabled,
            url,
            headers,
        } => {
            feed(b"http");
            feed(&[u8::from(*enabled)]);
            feed(url.as_bytes());
            feed(&(headers.len() as u64).to_le_bytes());
            for (k, slot) in headers {
                feed(k.as_bytes());
                feed(&[u8::from(slot.has_value)]);
                let src = serde_json::to_string(&slot.source).unwrap_or_default();
                feed(src.as_bytes());
                if let Some(provider) = &slot.reference_provider {
                    feed(provider.as_bytes());
                } else {
                    feed(b"");
                }
            }
        }
    }
    let digest = hasher.finalize();
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&digest[..8]);
    u64::from_le_bytes(bytes)
}

/// Convenience wrapper for callers without per-slot sibling value digests.
pub fn mcp_server_config_revision(server_id: &str, config: &McpServerConfig) -> u64 {
    mcp_server_config_revision_for_env_key(
        server_id,
        config,
        "",
        &std::collections::BTreeMap::new(),
    )
}

/// Canonical length-prefixed SHA-256 of a stdio server's argument vector (before any host-side
/// wrapper such as Vault fence or lazy-stdio proxy).
pub fn hash_argv_sha256(args: &[String]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"goat2-mcp-argv-v1");
    hasher.update((args.len() as u64).to_le_bytes());
    for arg in args {
        hasher.update((arg.len() as u64).to_le_bytes());
        hasher.update(arg.as_bytes());
    }
    hasher.finalize().into()
}

/// Resolve `command` to an absolute path (checking explicit paths directly or searching `PATH` via
/// `goat2_engine_api::path_env::split_paths`) and hash its canonical target file bytes.
///
/// Returns the resolved (non-dereferenced) absolute path so Python virtualenvs and shim launchers
/// keep their expected `argv[0]` while still closing bare-`PATH` lookup TOCTOU and pinning the
/// underlying binary's SHA-256 digest.
pub fn resolve_and_hash_executable(
    command: &str,
) -> Result<(PathBuf, [u8; 32]), McpEnvSecretError> {
    let resolved =
        resolve_executable_path(command).ok_or(McpEnvSecretError::BinaryOrArgvMismatch)?;
    let spawn_path =
        std::path::absolute(&resolved).map_err(|_| McpEnvSecretError::BinaryOrArgvMismatch)?;
    let canon =
        std::fs::canonicalize(&resolved).map_err(|_| McpEnvSecretError::BinaryOrArgvMismatch)?;
    let bytes = std::fs::read(&canon).map_err(|_| McpEnvSecretError::BinaryOrArgvMismatch)?;
    let digest: [u8; 32] = Sha256::digest(&bytes).into();
    Ok((spawn_path, digest))
}

fn resolve_executable_path(command: &str) -> Option<PathBuf> {
    let path = Path::new(command);
    if path.components().count() > 1 || path.is_absolute() {
        return path.is_file().then(|| path.to_path_buf());
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in goat2_engine_api::path_env::split_paths(&path_var) {
        let candidate = dir.join(command);
        if candidate.is_file() {
            return Some(candidate);
        }
        #[cfg(windows)]
        {
            for ext in ["exe", "cmd", "bat"] {
                let with_ext = dir.join(format!("{command}.{ext}"));
                if with_ext.is_file() {
                    return Some(with_ext);
                }
            }
        }
    }
    None
}
