//! Spawn-time `secretRef` resolution for [`super::SharedMcpStdioPool`].
//!
//! Plaintext env values are resolved strictly immediately before child process spawn, injected
//! directly into the child's environment, and wiped via [`ZeroizingString`] as soon as
//! `Command::spawn` returns. They are never stored in [`super::StdioServerSpec`],
//! [`super::StdioPoolKey`], logs, errors, or diagnostic snapshots.

use std::path::PathBuf;

use goat2_host_secrets::mcp_env_ref::{
    McpEnvSecretResolver, McpEnvSpawnContext, McpSpawnCaller, hash_argv_sha256,
    resolve_and_hash_executable,
};
use goat2_host_secrets::requests::ZeroizingString;

use super::spec::{StdioPoolError, StdioServerSpec};

/// Caller and config binding context required when [`StdioServerSpec::env_secret_refs`] is non-empty.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StdioSecretSpawnContext {
    pub config_revision: u64,
    pub caller: McpSpawnCaller,
    pub run_id: Option<String>,
}

pub(super) type ResolvedSpawnSecretEnv = (Option<PathBuf>, Vec<(String, ZeroizingString)>);

/// Resolves all `spec.env_secret_refs` at spawn time, returning the canonical executable path
/// (closing PATH TOCTOU) and the resolved `(env_key, ZeroizingString)` pairs.
pub(super) fn resolve_spawn_secret_env(
    spec: &StdioServerSpec,
    resolver: Option<&dyn McpEnvSecretResolver>,
    now_ms: i64,
) -> Result<ResolvedSpawnSecretEnv, StdioPoolError> {
    if spec.env_secret_refs.is_empty() {
        return Ok((None, Vec::new()));
    }
    let Some(resolver) = resolver else {
        return Err(StdioPoolError::SecretRefUnavailable {
            server_name: spec.server_name.clone(),
            env_key: spec
                .env_secret_refs
                .keys()
                .next()
                .cloned()
                .unwrap_or_default(),
            reason: "no secretRef resolver configured on stdio pool".to_owned(),
        });
    };
    let Some(spawn_ctx) = spec.secret_spawn_context.as_ref() else {
        return Err(StdioPoolError::SecretRefUnavailable {
            server_name: spec.server_name.clone(),
            env_key: spec
                .env_secret_refs
                .keys()
                .next()
                .cloned()
                .unwrap_or_default(),
            reason: "missing caller and config revision context for secretRef spawn".to_owned(),
        });
    };
    let (canon_exe, executable_sha256) =
        resolve_and_hash_executable(&spec.command).map_err(|err| {
            StdioPoolError::SecretRefUnavailable {
                server_name: spec.server_name.clone(),
                env_key: spec
                    .env_secret_refs
                    .keys()
                    .next()
                    .cloned()
                    .unwrap_or_default(),
                reason: err.to_string(),
            }
        })?;
    let argv_sha256 = hash_argv_sha256(&spec.args);

    let mut pairs = Vec::with_capacity(spec.env_secret_refs.len());
    for (env_key, secret_ref) in &spec.env_secret_refs {
        let ctx = McpEnvSpawnContext {
            server_id: spec.server_name.clone(),
            env_key: env_key.clone(),
            executable_sha256,
            argv_sha256,
            config_revision: spawn_ctx.config_revision,
            caller: spawn_ctx.caller.clone(),
            run_id: spawn_ctx.run_id.clone(),
        };
        let value = resolver
            .resolve_env_secret(secret_ref, &ctx, now_ms)
            .map_err(|err| StdioPoolError::SecretRefUnavailable {
                server_name: spec.server_name.clone(),
                env_key: env_key.clone(),
                reason: err.to_string(),
            })?;
        if value.as_str().contains('\0') {
            return Err(StdioPoolError::SecretRefUnavailable {
                server_name: spec.server_name.clone(),
                env_key: env_key.clone(),
                reason: "resolved secretRef value contains NUL byte".to_owned(),
            });
        }
        pairs.push((env_key.clone(), value));
    }
    Ok((Some(canon_exe), pairs))
}

/// Non-consuming revocation/drift check before reusing an already-running pooled subprocess that
/// holds bound `env_secret_refs`.
pub(super) fn verify_secret_env_active(
    spec: &StdioServerSpec,
    resolver: Option<&dyn McpEnvSecretResolver>,
    now_ms: i64,
) -> Result<(), StdioPoolError> {
    if spec.env_secret_refs.is_empty() {
        return Ok(());
    }
    let Some(resolver) = resolver else {
        return Err(StdioPoolError::SecretRefUnavailable {
            server_name: spec.server_name.clone(),
            env_key: spec
                .env_secret_refs
                .keys()
                .next()
                .cloned()
                .unwrap_or_default(),
            reason: "no secretRef resolver configured on stdio pool".to_owned(),
        });
    };
    let Some(spawn_ctx) = spec.secret_spawn_context.as_ref() else {
        return Err(StdioPoolError::SecretRefUnavailable {
            server_name: spec.server_name.clone(),
            env_key: spec
                .env_secret_refs
                .keys()
                .next()
                .cloned()
                .unwrap_or_default(),
            reason: "missing caller and config revision context for secretRef reuse".to_owned(),
        });
    };
    let (_, executable_sha256) = resolve_and_hash_executable(&spec.command).map_err(|err| {
        StdioPoolError::SecretRefUnavailable {
            server_name: spec.server_name.clone(),
            env_key: spec
                .env_secret_refs
                .keys()
                .next()
                .cloned()
                .unwrap_or_default(),
            reason: err.to_string(),
        }
    })?;
    let argv_sha256 = hash_argv_sha256(&spec.args);
    for (env_key, secret_ref) in &spec.env_secret_refs {
        let ctx = McpEnvSpawnContext {
            server_id: spec.server_name.clone(),
            env_key: env_key.clone(),
            executable_sha256,
            argv_sha256,
            config_revision: spawn_ctx.config_revision,
            caller: spawn_ctx.caller.clone(),
            run_id: spawn_ctx.run_id.clone(),
        };
        resolver
            .is_secret_ref_active_for_caller(secret_ref, &ctx, now_ms)
            .map_err(|err| StdioPoolError::SecretRefUnavailable {
                server_name: spec.server_name.clone(),
                env_key: env_key.clone(),
                reason: err.to_string(),
            })?;
    }
    Ok(())
}
