//! Session-time resolution of external MCP server configs and spawn-time `secretRef` env secrets.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    EngineDriver, HostSettings, McpSecretSlot, McpServerConfig, RESERVED_MCP_SERVER_NAME,
    SecretReference, has_control_or_outer_whitespace, is_forbidden_mcp_http_header,
    is_reserved_mcp_server_name, is_valid_env_key, is_valid_header_name, is_valid_mcp_server_name,
};
use goat2_engine_api::{ExternalMcpTransport, ResolvedExternalMcpServer};
use goat2_host_secrets::approval_values::ApprovalValues;
use goat2_host_secrets::mcp_env_ref::{
    McpEnvSpawnContext, McpSpawnCaller, hash_argv_sha256, resolve_and_hash_executable,
};
use goat2_host_secrets::{ReferenceReader, read_reference};

use super::{
    MCP_SECRET_REFERENCE_TIMEOUT, McpSecretKind, McpServerStore, McpTransportKind,
    ResolvedExternalMcpBundle, SkipReason, SkippedExternalMcpServer, StoredMcpSecret,
    goat_mcp_provider_name, has_duplicate_http_header_names, should_register_approval_secret,
    supported_transports_for_driver_kind, validate_mcp_server_url,
};

const MAX_PROJECT_MCP_JSON_BYTES: u64 = 2 * 1024 * 1024;

/// Reads project-level `{ "disabled": true }` tombstones from `.mcp.json` in `dir` and its git
/// root (strictly narrowing: only disables inherited servers, never injects untrusted commands or
/// URLs from repository files, and skips non-regular files such as FIFOs).
pub fn load_project_mcp_disabled_tombstones(
    dir: &std::path::Path,
) -> BTreeMap<String, goat2_contracts::ProjectMcpServerEntry> {
    use std::io::Read as _;
    let mut out = BTreeMap::new();
    if dir.as_os_str().is_empty() {
        return out;
    }
    let mut roots = vec![dir.to_path_buf()];
    if let Some(git_root) = dir.ancestors().find(|d| d.join(".git").exists())
        && git_root != dir
    {
        roots.push(git_root.to_path_buf());
    }
    for root in roots {
        let path = root.join(".mcp.json");
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() || meta.len() > MAX_PROJECT_MCP_JSON_BYTES {
            continue;
        }
        let Ok(file) = std::fs::File::open(&path) else {
            continue;
        };
        let mut buf = Vec::new();
        if file
            .take(MAX_PROJECT_MCP_JSON_BYTES + 1)
            .read_to_end(&mut buf)
            .is_err()
            || buf.len() as u64 > MAX_PROJECT_MCP_JSON_BYTES
        {
            continue;
        }
        let Ok(val) = serde_json::from_slice::<serde_json::Value>(&buf) else {
            continue;
        };
        let Some(map) = val
            .get("mcpServers")
            .and_then(serde_json::Value::as_object)
            .or_else(|| val.as_object())
        else {
            continue;
        };
        for (name, entry) in map {
            let is_disabled = entry
                .as_object()
                .is_some_and(|obj| obj.get("disabled") == Some(&serde_json::Value::Bool(true)));
            if is_disabled {
                out.insert(
                    name.clone(),
                    goat2_contracts::ProjectMcpServerEntry::Disabled,
                );
            }
        }
    }
    out
}

/// Caller and clock context used when resolving `StoredMcpSecret::SecretRef` entries.
#[derive(Debug, Clone)]
pub struct ResolveCallerContext<'a> {
    pub caller: McpSpawnCaller,
    pub run_id: Option<&'a str>,
    pub now_ms: i64,
}

impl Default for ResolveCallerContext<'_> {
    fn default() -> Self {
        let now_ms = goat2_host_kit::primitives::now_ms_i64();
        Self {
            caller: McpSpawnCaller::Unknown,
            run_id: None,
            now_ms,
        }
    }
}

struct StdioBindingInfo<'a> {
    config: &'a McpServerConfig,
    executable_sha256: Option<[u8; 32]>,
    argv_sha256: [u8; 32],
    caller_ctx: &'a ResolveCallerContext<'a>,
}

impl McpServerStore {
    /// Resolves enabled, valid, driver-supported external MCP servers for one engine session.
    pub async fn resolve_for_session(
        &self,
        driver: &EngineDriver,
        settings: &HostSettings,
        secret_reader: Option<&dyn ReferenceReader>,
        approval_values: &Arc<ApprovalValues>,
    ) -> ResolvedExternalMcpBundle {
        self.resolve_for_driver_kind(
            driver.driver_kind(),
            settings,
            secret_reader,
            approval_values,
        )
        .await
    }

    /// Resolves external MCP servers with an explicit [ResolveCallerContext] so bound `secretRef`
    /// env secrets can verify `AllowedCallers`, `run_id`, and revocation at session/spawn time.
    pub async fn resolve_for_session_with_caller(
        &self,
        driver: &EngineDriver,
        settings: &HostSettings,
        secret_reader: Option<&dyn ReferenceReader>,
        approval_values: &Arc<ApprovalValues>,
        caller_ctx: &ResolveCallerContext<'_>,
    ) -> ResolvedExternalMcpBundle {
        self.resolve_for_driver_kind_inner(
            driver.driver_kind(),
            settings,
            secret_reader,
            approval_values,
            MCP_SECRET_REFERENCE_TIMEOUT,
            &BTreeSet::new(),
            caller_ctx,
        )
        .await
    }

    /// Like [Self::resolve_for_session], keyed directly by `EngineDriver::driver_kind()` slug.
    pub async fn resolve_for_driver_kind(
        &self,
        driver_kind: &str,
        settings: &HostSettings,
        secret_reader: Option<&dyn ReferenceReader>,
        approval_values: &Arc<ApprovalValues>,
    ) -> ResolvedExternalMcpBundle {
        let caller_ctx = ResolveCallerContext::default();
        self.resolve_for_driver_kind_inner(
            driver_kind,
            settings,
            secret_reader,
            approval_values,
            MCP_SECRET_REFERENCE_TIMEOUT,
            &BTreeSet::new(),
            &caller_ctx,
        )
        .await
    }

    /// Like [Self::resolve_for_driver_kind], but the HTTP servers named in `gateway` (those signed
    /// in through the host's MCP OAuth gateway) are resolved even for a driver without HTTP MCP:
    /// the gateway reaches them for it (W4-5).
    pub async fn resolve_for_driver_kind_with_gateway(
        &self,
        driver_kind: &str,
        settings: &HostSettings,
        secret_reader: Option<&dyn ReferenceReader>,
        approval_values: &Arc<ApprovalValues>,
        gateway: &BTreeSet<String>,
    ) -> ResolvedExternalMcpBundle {
        let caller_ctx = ResolveCallerContext::default();
        self.resolve_for_driver_kind_with_gateway_and_caller(
            driver_kind,
            settings,
            secret_reader,
            approval_values,
            gateway,
            &caller_ctx,
        )
        .await
    }

    /// Resolves external MCP servers after applying project-level overrides (including bare
    /// `{ "disabled": true }` tombstones that suppress inherited servers).
    #[allow(clippy::too_many_arguments)] // -- mirrors resolve_for_driver_kind_with_gateway_and_caller plus project overrides
    pub async fn resolve_for_driver_kind_with_project_overrides(
        &self,
        driver_kind: &str,
        settings: &HostSettings,
        project_overrides: &BTreeMap<String, goat2_contracts::ProjectMcpServerEntry>,
        secret_reader: Option<&dyn ReferenceReader>,
        approval_values: &Arc<ApprovalValues>,
        gateway: &BTreeSet<String>,
        caller_ctx: &ResolveCallerContext<'_>,
    ) -> ResolvedExternalMcpBundle {
        let mut effective = settings.clone();
        effective.mcp_servers =
            goat2_contracts::merge_project_mcp_servers(&settings.mcp_servers, project_overrides);
        self.resolve_for_driver_kind_inner(
            driver_kind,
            &effective,
            secret_reader,
            approval_values,
            MCP_SECRET_REFERENCE_TIMEOUT,
            gateway,
            caller_ctx,
        )
        .await
    }

    /// Resolves a session's external MCP servers for `driver_kind`, passing both the OAuth
    /// gateway set and the real [`ResolveCallerContext`] (`McpSpawnCaller` + `run_id`) for
    /// `secretRef` env injection.
    pub async fn resolve_for_driver_kind_with_gateway_and_caller(
        &self,
        driver_kind: &str,
        settings: &HostSettings,
        secret_reader: Option<&dyn ReferenceReader>,
        approval_values: &Arc<ApprovalValues>,
        gateway: &BTreeSet<String>,
        caller_ctx: &ResolveCallerContext<'_>,
    ) -> ResolvedExternalMcpBundle {
        self.resolve_for_driver_kind_inner(
            driver_kind,
            settings,
            secret_reader,
            approval_values,
            MCP_SECRET_REFERENCE_TIMEOUT,
            gateway,
            caller_ctx,
        )
        .await
    }

    /// Test-friendly helper with explicit `reference_timeout` and `gateway` set.
    #[cfg(test)]
    pub(super) async fn resolve_for_driver_kind_with_timeout(
        &self,
        driver_kind: &str,
        settings: &HostSettings,
        secret_reader: Option<&dyn ReferenceReader>,
        approval_values: &Arc<ApprovalValues>,
        reference_timeout: Duration,
        gateway: &BTreeSet<String>,
    ) -> ResolvedExternalMcpBundle {
        let caller_ctx = ResolveCallerContext::default();
        self.resolve_for_driver_kind_inner(
            driver_kind,
            settings,
            secret_reader,
            approval_values,
            reference_timeout,
            gateway,
            &caller_ctx,
        )
        .await
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "internal session resolver threads driver, settings, secret readers, timeout, gateway set, and caller context"
    )]
    async fn resolve_for_driver_kind_inner(
        &self,
        driver_kind: &str,
        settings: &HostSettings,
        secret_reader: Option<&dyn ReferenceReader>,
        approval_values: &Arc<ApprovalValues>,
        reference_timeout: Duration,
        gateway: &BTreeSet<String>,
        caller_ctx: &ResolveCallerContext<'_>,
    ) -> ResolvedExternalMcpBundle {
        let supported = supported_transports_for_driver_kind(driver_kind);
        let mut servers = Vec::new();
        let mut approval_guards = Vec::new();
        let mut skipped = Vec::new();

        for (name, config) in &settings.mcp_servers {
            let provider_name = goat_mcp_provider_name(name);
            if is_reserved_mcp_server_name(name)
                || provider_name.eq_ignore_ascii_case(RESERVED_MCP_SERVER_NAME)
            {
                skipped.push(SkippedExternalMcpServer {
                    name: name.clone(),
                    reason: SkipReason::ReservedName,
                    detail: SkipReason::ReservedName.message().to_owned(),
                });
                continue;
            }
            if !is_valid_mcp_server_name(name) {
                skipped.push(SkippedExternalMcpServer {
                    name: name.clone(),
                    reason: SkipReason::InvalidConfig,
                    detail: SkipReason::InvalidConfig.message().to_owned(),
                });
                continue;
            }

            let (enabled, transport_kind) = match config {
                McpServerConfig::Stdio { enabled, .. } => (*enabled, McpTransportKind::Stdio),
                McpServerConfig::Http { enabled, .. } => (*enabled, McpTransportKind::Http),
            };
            if !enabled {
                skipped.push(SkippedExternalMcpServer {
                    name: name.clone(),
                    reason: SkipReason::Disabled,
                    detail: SkipReason::Disabled.message().to_owned(),
                });
                continue;
            }
            let via_gateway = transport_kind == McpTransportKind::Http && gateway.contains(name);
            if supported.is_empty() || (!supported.contains(&transport_kind) && !via_gateway) {
                skipped.push(SkippedExternalMcpServer {
                    name: name.clone(),
                    reason: SkipReason::UnsupportedTransport,
                    detail: SkipReason::UnsupportedTransport.message().to_owned(),
                });
                continue;
            }

            let (transport, approval_candidates) = match config {
                McpServerConfig::Stdio {
                    command, args, env, ..
                } => {
                    if command.trim().is_empty()
                        || has_control_or_outer_whitespace(command)
                        || args.iter().any(|arg| arg.contains('\0'))
                        || !env.keys().all(|k| is_valid_env_key(k))
                    {
                        skipped.push(SkippedExternalMcpServer {
                            name: name.clone(),
                            reason: SkipReason::InvalidConfig,
                            detail: SkipReason::InvalidConfig.message().to_owned(),
                        });
                        continue;
                    }
                    let has_secret_ref = env
                        .values()
                        .any(|slot| slot.source == goat2_contracts::McpSecretSource::SecretRef);
                    let (spawn_command, exe_hash) = if has_secret_ref {
                        match resolve_and_hash_executable(command) {
                            Ok((canon, digest)) => {
                                (canon.to_string_lossy().into_owned(), Some(digest))
                            }
                            Err(_) => {
                                skipped.push(SkippedExternalMcpServer {
                                    name: name.clone(),
                                    reason: SkipReason::SecretRefUnavailable,
                                    detail: SkipReason::SecretRefUnavailable.message().to_owned(),
                                });
                                continue;
                            }
                        }
                    } else {
                        (command.clone(), None)
                    };
                    let binding_info = StdioBindingInfo {
                        config,
                        executable_sha256: exe_hash,
                        argv_sha256: hash_argv_sha256(args),
                        caller_ctx,
                    };
                    match self
                        .resolve_secret_entries(
                            name,
                            McpSecretKind::Env,
                            env,
                            secret_reader,
                            reference_timeout,
                            Some(&binding_info),
                        )
                        .await
                    {
                        Ok((resolved_env, candidates)) => (
                            ExternalMcpTransport::Stdio {
                                command: spawn_command,
                                args: args.clone(),
                                env: resolved_env,
                            },
                            candidates,
                        ),
                        Err(reason) => {
                            skipped.push(SkippedExternalMcpServer {
                                name: name.clone(),
                                reason,
                                detail: reason.message().to_owned(),
                            });
                            continue;
                        }
                    }
                }
                McpServerConfig::Http { url, headers, .. } => {
                    if validate_mcp_server_url(url).is_err()
                        || !headers.keys().all(|k| is_valid_header_name(k))
                        || headers.keys().any(|k| is_forbidden_mcp_http_header(k))
                        || has_duplicate_http_header_names(headers.keys())
                    {
                        skipped.push(SkippedExternalMcpServer {
                            name: name.clone(),
                            reason: SkipReason::InvalidConfig,
                            detail: SkipReason::InvalidConfig.message().to_owned(),
                        });
                        continue;
                    }
                    match self
                        .resolve_secret_entries(
                            name,
                            McpSecretKind::Header,
                            headers,
                            secret_reader,
                            reference_timeout,
                            None,
                        )
                        .await
                    {
                        Ok((resolved_headers, candidates)) => {
                            if resolved_headers
                                .values()
                                .any(|v| goat2_contracts::contains_unresolved_secret_placeholder(v))
                            {
                                skipped.push(SkippedExternalMcpServer {
                                    name: name.clone(),
                                    reason: SkipReason::InvalidConfig,
                                    detail: SkipReason::InvalidConfig.message().to_owned(),
                                });
                                continue;
                            }
                            (
                                ExternalMcpTransport::Http {
                                    url: url.clone(),
                                    headers: resolved_headers,
                                },
                                candidates,
                            )
                        }
                        Err(reason) => {
                            skipped.push(SkippedExternalMcpServer {
                                name: name.clone(),
                                reason,
                                detail: reason.message().to_owned(),
                            });
                            continue;
                        }
                    }
                }
            };

            let resolved = ResolvedExternalMcpServer {
                name: name.clone(),
                provider_name,
                transport,
            };
            for secret in &approval_candidates {
                if let Some(guard) = approval_values.register(secret) {
                    approval_guards.push(guard);
                }
            }
            servers.push(resolved);
        }

        ResolvedExternalMcpBundle {
            servers,
            approval_guards,
            skipped,
        }
    }

    async fn resolve_secret_entries(
        &self,
        server_name: &str,
        kind: McpSecretKind,
        slots: &BTreeMap<String, McpSecretSlot>,
        secret_reader: Option<&dyn ReferenceReader>,
        reference_timeout: Duration,
        stdio_binding: Option<&StdioBindingInfo<'_>>,
    ) -> Result<(BTreeMap<String, String>, Vec<String>), SkipReason> {
        let mut resolved = BTreeMap::new();
        let mut approval_candidates = Vec::new();
        // Resolve all non-SecretRef slots FIRST and pre-check every SecretRef slot before
        // consuming any SecretRef (so a failure in a sibling slot never burns a Durability::Once
        // secret prematurely).
        let mut pending_secret_refs: Vec<(String, String, McpEnvSpawnContext)> = Vec::new();
        for (key, slot) in slots {
            if !slot.has_value {
                return Err(SkipReason::MissingSecret);
            }
            let stored = match self.read_secret(server_name, kind, key) {
                Ok(Some(secret)) => secret,
                Ok(None) | Err(_) => return Err(SkipReason::MissingSecret),
            };
            let (value, is_reference) = match stored {
                StoredMcpSecret::Value { value } => (value, false),
                StoredMcpSecret::Reference {
                    provider,
                    reference,
                } => {
                    let Some(reader) = secret_reader else {
                        return Err(SkipReason::ReferenceUnavailable);
                    };
                    let secret_ref = SecretReference {
                        provider,
                        reference,
                    };
                    match tokio::time::timeout(
                        reference_timeout,
                        read_reference(reader, &secret_ref),
                    )
                    .await
                    {
                        Ok(Ok(secret_value)) => {
                            let val = secret_value.into_inner();
                            if val.trim().is_empty() {
                                return Err(SkipReason::ReferenceUnavailable);
                            }
                            (val, true)
                        }
                        Ok(Err(())) | Err(_) => return Err(SkipReason::ReferenceUnavailable),
                    }
                }
                StoredMcpSecret::SecretRef { secret_ref } => {
                    if kind != McpSecretKind::Env {
                        return Err(SkipReason::SecretRefUnavailable);
                    }
                    let (Some(resolver), Some(info)) = (self.bound_resolver(), stdio_binding)
                    else {
                        return Err(SkipReason::SecretRefUnavailable);
                    };
                    let Some(executable_sha256) = info.executable_sha256 else {
                        return Err(SkipReason::SecretRefUnavailable);
                    };
                    let Ok(config_revision) =
                        self.config_revision_for_env_key(server_name, info.config, key)
                    else {
                        return Err(SkipReason::SecretRefUnavailable);
                    };
                    let ctx = McpEnvSpawnContext {
                        server_id: server_name.to_owned(),
                        env_key: key.clone(),
                        executable_sha256,
                        argv_sha256: info.argv_sha256,
                        config_revision,
                        caller: info.caller_ctx.caller.clone(),
                        run_id: info.caller_ctx.run_id.map(str::to_owned),
                    };
                    if resolver
                        .is_secret_ref_active_for_caller(&secret_ref, &ctx, info.caller_ctx.now_ms)
                        .is_err()
                    {
                        return Err(SkipReason::SecretRefUnavailable);
                    }
                    pending_secret_refs.push((key.clone(), secret_ref, ctx));
                    continue;
                }
            };
            let invalid_value = match kind {
                McpSecretKind::Env => value.contains('\0'),
                McpSecretKind::Header => value.contains(['\r', '\n', '\0']),
            };
            if invalid_value {
                return Err(SkipReason::InvalidConfig);
            }
            if should_register_approval_secret(kind, key, is_reference, &value) {
                approval_candidates.push(value.clone());
            }
            resolved.insert(key.clone(), value);
        }
        // Phase 2: all non-SecretRef slots succeeded and all SecretRef pre-checks passed; resolve now.
        if let (Some(resolver), Some(info)) = (self.bound_resolver(), stdio_binding) {
            for (key, secret_ref, ctx) in pending_secret_refs {
                let plain =
                    match resolver.resolve_env_secret(&secret_ref, &ctx, info.caller_ctx.now_ms) {
                        Ok(val) => {
                            let plain = val.into_inner_string();
                            if plain.is_empty() {
                                return Err(SkipReason::SecretRefUnavailable);
                            }
                            plain
                        }
                        Err(_) => return Err(SkipReason::SecretRefUnavailable),
                    };
                if plain.contains('\0') {
                    return Err(SkipReason::InvalidConfig);
                }
                if should_register_approval_secret(kind, &key, true, &plain) {
                    approval_candidates.push(plain.clone());
                }
                resolved.insert(key, plain);
            }
        }
        Ok((resolved, approval_candidates))
    }
}

#[cfg(test)]
#[tokio::test]
async fn project_disabled_tombstone_suppresses_inherited_and_placeholders_skip() {
    let dir = tempfile::tempdir().unwrap();
    let settings = crate::settings::SettingsStore::open(dir.path());
    let store = McpServerStore::open(dir.path()).unwrap();
    let mk = |u: &str| McpServerConfig::Http {
        enabled: true,
        url: u.into(),
        headers: BTreeMap::new(),
    };
    settings
        .update(|s| {
            s.mcp_servers
                .insert("inherited".into(), mk("http://127.0.0.1:9999/mcp"));
            s.mcp_servers
                .insert("bad-url".into(), mk("http://127.0.0.1:9999/${TOKEN}/mcp"));
        })
        .unwrap();
    let ov = BTreeMap::from([(
        "inherited".into(),
        goat2_contracts::ProjectMcpServerEntry::Disabled,
    )]);
    let b = store
        .resolve_for_driver_kind_with_project_overrides(
            "codex",
            &settings.get(),
            &ov,
            None,
            &Arc::new(ApprovalValues::default()),
            &Default::default(),
            &ResolveCallerContext::default(),
        )
        .await;
    assert!(
        b.servers
            .iter()
            .all(|s| s.name != "inherited" && s.name != "bad-url")
    );
    assert!(
        b.skipped
            .iter()
            .any(|s| s.name == "bad-url" && s.reason == SkipReason::InvalidConfig)
    );
}
