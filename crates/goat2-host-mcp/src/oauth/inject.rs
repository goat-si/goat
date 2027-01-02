//! Session injection: the host resolves a session's external MCP servers here, and every HTTP
//! server with an OAuth record is handed to the engine as the gateway instead of the server.
//!
//! HTTP-capable engines (Codex, Claude, OpenCode, Pi, ...) get
//! `http://127.0.0.1:<port>/mcp/gateway/<name>` with a gateway bearer. Engines without HTTP MCP
//! (the ACP family) get the same entry; their driver runs it through `goat2-acp-mcp-bridge`
//! (`goat2_contracts::is_goat_mcp_gateway_url`). The upstream token never enters the session spec.

use std::collections::BTreeSet;
use std::sync::Arc;

use goat2_contracts::{
    HostSettings, MCP_OAUTH_GATEWAY_PREFIX, McpHttpAuthMode, McpServerConfig, SessionScope,
};
use goat2_engine_api::ExternalMcpTransport;
use goat2_host_gateway::mcp_servers::{McpServerStore, ResolvedExternalMcpBundle};
use goat2_host_ports::connectors::google_ai_transfer::workspace_connectors_of_config;
use goat2_host_secrets::ReferenceReader;
use goat2_host_secrets::approval_values::ApprovalValues;

use super::{McpOAuthBroker, RecordExt};

/// The session the servers are resolved for.
#[derive(Debug, Clone, Copy)]
pub struct GatewaySession<'a> {
    pub thread_id: &'a str,
    /// The host's MCP endpoint (`http://127.0.0.1:<port>/mcp`); the gateway shares its origin.
    pub mcp_url: &'a str,
}

/// `<origin of mcp_url>/mcp/gateway/<name>`.
pub fn gateway_url(mcp_url: &str, name: &str) -> Option<String> {
    let mut url = url::Url::parse(mcp_url).ok()?;
    if url.scheme() != "http" {
        return None;
    }
    url.set_path(&format!("{MCP_OAUTH_GATEWAY_PREFIX}{name}"));
    url.set_query(None);
    url.set_fragment(None);
    let out = url.to_string();
    goat2_contracts::is_goat_mcp_gateway_url(&out).then_some(out)
}

impl McpOAuthBroker {
    /// Configured HTTP servers holding an OAuth record for their current URL OR registered as
    /// managed HTTP connectors (so every managed HTTP connector passes through host policy,
    /// scoping, Draft->Send approval, and response redaction).
    pub fn gateway_servers(&self, settings: &HostSettings) -> BTreeSet<String> {
        let connectors = self.connectors_service();
        settings
            .mcp_servers
            .iter()
            .filter_map(|(name, cfg)| match cfg {
                McpServerConfig::Http { url, .. } => {
                    let acct_prefix = format!("{name}#account-");
                    let has_oauth = matches!(
                        self.store.load(name),
                        Ok(Some(rec)) if rec.resource_for(url)
                    ) || self
                        .store
                        .indexed_servers()
                        .ok()
                        .is_some_and(|keys| {
                            keys.iter().any(|k| {
                                k.starts_with(&acct_prefix)
                                    && matches!(self.store.load(k), Ok(Some(rec)) if rec.resource_for(url))
                            })
                        });
                    let is_managed_connector = connectors.as_ref().is_some_and(|svc| {
                        svc.registry.get(name).is_some() || svc.registry.is_corrupt(name)
                    }) || goat2_host_ports::connectors::catalog::reserves_server_name(name);
                    // The gateway refuses Google's servers under any other name.
                    let is_google = goat2_contracts::google_connector_of_url(url).is_some();
                    // A server with its own Authorization header does not use its sign-in.
                    let has_oauth =
                        has_oauth && cfg.http_auth_mode() == Some(McpHttpAuthMode::OAuth);
                    (has_oauth || is_managed_connector || is_google).then(|| name.clone())
                }
                McpServerConfig::Stdio { .. } => None,
            })
            .collect()
    }

    /// Resolves a session's external MCP servers and routes the OAuth-connected ones through the
    /// gateway. A server the thread's scope refuses is left out; so is one whose gateway address
    /// cannot be built. Each gateway token is registered with the approval values so approval
    /// prompts never show it.
    pub async fn resolve_session(
        &self,
        store: &McpServerStore,
        driver_kind: &str,
        settings: &HostSettings,
        secret_reader: Option<&dyn ReferenceReader>,
        approval_values: &Arc<ApprovalValues>,
        session: GatewaySession<'_>,
    ) -> ResolvedExternalMcpBundle {
        let scope = self.scope.read().unwrap_or_else(|e| e.into_inner()).clone();
        let project_overrides = scope
            .as_deref()
            .map(|s| s.project_mcp_overrides(session.thread_id))
            .unwrap_or_default();
        let effective_settings;
        let settings_for_gateway = if project_overrides.is_empty() {
            settings
        } else {
            effective_settings = HostSettings {
                mcp_servers: goat2_contracts::merge_project_mcp_servers(
                    &settings.mcp_servers,
                    &project_overrides,
                ),
                ..settings.clone()
            };
            &effective_settings
        };
        let gateway = self.gateway_servers(settings_for_gateway);
        // Fail closed for non-bot threads: `allows()` checks thread vault access, not whether the
        // pending run was started by a person vs. a schedule/webhook (`InputSource::System`), and
        // warm session reuse does not yet split by run origin. Bot identity is pinned to the
        // thread card and invariant across runs on that thread.
        let (caller, run_id) = match scope.as_deref() {
            Some(s) => {
                let caller = match s.bot_id(session.thread_id) {
                    Some(bot_id) => goat2_host_secrets::mcp_env_ref::McpSpawnCaller::Bot(bot_id),
                    None => goat2_host_secrets::mcp_env_ref::McpSpawnCaller::Unknown,
                };
                let run_id = s
                    .access_point(session.thread_id)
                    .run_id
                    .map(|r| r.as_str().to_owned());
                (caller, run_id)
            }
            None => (
                goat2_host_secrets::mcp_env_ref::McpSpawnCaller::Unknown,
                None,
            ),
        };
        let now_ms = i64::try_from(std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_millis()))
            .unwrap_or(i64::MAX);
        let caller_ctx = goat2_host_gateway::mcp_servers::ResolveCallerContext {
            caller,
            run_id: run_id.as_deref(),
            now_ms,
        };
        let mut bundle = store
            .resolve_for_driver_kind_with_project_overrides(
                driver_kind,
                settings,
                &project_overrides,
                secret_reader,
                approval_values,
                &gateway,
                &caller_ctx,
            )
            .await;
        let mut guards = Vec::new();
        let connectors_svc = self.connectors_service();
        bundle.servers.retain_mut(|server| {
            // Universal host scope enforcement: any server excluded by BotTools or BotConnectorBindings
            // is omitted from the session mount regardless of transport.
            let Some(limits) = self.limits_for(session.thread_id, &server.name) else {
                tracing::debug!(server = %server.name, "external MCP server outside this thread's scope");
                return false;
            };
            if !gateway.contains(&server.name)
                && unchecked_workspace_server(settings, connectors_svc.as_deref(), &server.name)
            {
                return false;
            }
            if !gateway.contains(&server.name) {
                // P1-5 / P1-8: Any managed connector (registered, corrupt manifest, catalog preset,
                // or when ConnectorService failed to open under a scoped bot) that cannot be
                // mediated through `/mcp/gateway/<server>` MUST be omitted fail-closed.
                let is_catalog =
                    goat2_host_ports::connectors::catalog::reserves_server_name(&server.name);
                let managed_or_corrupt = match &connectors_svc {
                    Some(svc) => {
                        svc.registry.get(&server.name).is_some()
                            || svc.registry.is_corrupt(&server.name)
                            || svc.registry.has_corrupt_manifests()
                            || is_catalog
                    }
                    None => {
                        self.connectors_init_failed()
                            || is_catalog
                            || limits.bindings.is_some()
                    }
                };
                if managed_or_corrupt {
                    tracing::debug!(
                        server = %server.name,
                        "omitting unmediated managed or corrupt-registry connector from direct engine mount"
                    );
                    return false;
                }
                // GOAT does not see what an engine calls on a server it reaches directly, so a limit there cannot be
                // kept: the server is left out.
                if !SessionScope::on_server(limits.bindings.as_ref(), &server.name, None, false)
                    .is_all()
                {
                    tracing::warn!(
                        server = %server.name,
                        "external MCP server left out: the bot's limits cannot be enforced on a direct connection"
                    );
                    return false;
                }
                return true;
            }
            if let Some(svc) = &connectors_svc
                && (svc.registry.is_corrupt(&server.name) || svc.registry.has_corrupt_manifests())
            {
                tracing::warn!(
                    server = %server.name,
                    "omitting connector while registry contains corrupt manifest(s)"
                );
                return false;
            }
            let ExternalMcpTransport::Http { url, headers } = &server.transport else {
                return true;
            };
            let Some(gateway_url) = gateway_url(session.mcp_url, &server.name) else {
                tracing::warn!(server = %server.name, "no host MCP endpoint for the OAuth gateway; leaving the server out");
                return false;
            };
            let short_lists = !goat2_host_gateway::mcp_servers::lazy::defers_mcp_tools(driver_kind);
            let token = self.mint_session_token(
                session.thread_id,
                &server.name,
                url,
                headers,
                short_lists,
            );
            if let Some(guard) = approval_values.register(&token) {
                guards.push(guard);
            }
            server.transport = ExternalMcpTransport::Http {
                url: gateway_url,
                headers: [("Authorization".to_owned(), format!("Bearer {token}"))].into(),
            };
            true
        });
        bundle.approval_guards.extend(guards);
        bundle
    }
}

/// A Google Workspace server the gateway does not carry. Its answers would reach the model without
/// the AI-transfer check, so it is left out of the session.
fn unchecked_workspace_server(
    settings: &HostSettings,
    connectors: Option<&goat2_host_ports::connectors::ConnectorService>,
    name: &str,
) -> bool {
    let preset = connectors
        .and_then(|svc| svc.registry.get(name))
        .and_then(|record| record.catalog_preset_id);
    let found = settings.mcp_servers.get(name).is_some_and(|config| {
        !workspace_connectors_of_config(name, preset.as_deref(), config).is_empty()
    });
    if found {
        tracing::warn!(
            server = %name,
            "leaving out a Google Workspace server GOAT cannot check; add it as a connector instead"
        );
    }
    found
}

/// The host's single entry for a session's external MCP servers: through the broker when it is
/// open; when the broker is absent, any managed connector registered in `connectors` is omitted
/// fail-closed so no managed connector ever mounts without host mediation (P1-5).
#[allow(clippy::too_many_arguments)] // -- host single-entry wrapper adds optional broker + ConnectorService over resolve_session
pub async fn resolve_session(
    broker: Option<&McpOAuthBroker>,
    connectors: Option<&goat2_host_ports::connectors::ConnectorService>,
    store: &McpServerStore,
    driver_kind: &str,
    settings: &HostSettings,
    secret_reader: Option<&dyn ReferenceReader>,
    approval_values: &Arc<ApprovalValues>,
    session: GatewaySession<'_>,
) -> ResolvedExternalMcpBundle {
    match broker {
        Some(broker) => {
            broker
                .resolve_session(
                    store,
                    driver_kind,
                    settings,
                    secret_reader,
                    approval_values,
                    session,
                )
                .await
        }
        None => {
            let mut bundle = store
                .resolve_for_driver_kind(driver_kind, settings, secret_reader, approval_values)
                .await;
            bundle.servers.retain(|server| {
                if unchecked_workspace_server(settings, connectors, &server.name) {
                    return false;
                }
                let is_catalog =
                    goat2_host_ports::connectors::catalog::reserves_server_name(&server.name);
                match connectors {
                    Some(svc) => {
                        !is_catalog
                            && !svc.registry.has_corrupt_manifests()
                            && svc.registry.get(&server.name).is_none()
                    }
                    None => false,
                }
            });
            bundle
        }
    }
}

#[cfg(all(test, unix))]
mod secret_ref_caller_tests {
    use super::*;
    use crate::oauth::McpOAuthScope;
    use goat2_contracts::{McpSecretInput, McpServerInput};
    use goat2_host_gateway::mcp_servers::SkipReason;
    use goat2_host_kit::settings::SettingsStore;
    use goat2_host_secrets::mcp_env_ref::{
        McpEnvSecretError, McpEnvSecretResolver, McpEnvSpawnContext, McpSpawnCaller,
    };
    use goat2_host_secrets::requests::ZeroizingString;
    use std::collections::BTreeMap;

    struct ScopeFixture {
        bot: Option<String>,
        disabled: Option<String>,
    }

    impl McpOAuthScope for ScopeFixture {
        fn allows(&self, _thread_id: &str, _server: &str) -> bool {
            true
        }

        fn bot_id(&self, _thread_id: &str) -> Option<String> {
            self.bot.clone()
        }

        fn project_mcp_overrides(
            &self,
            _thread_id: &str,
        ) -> BTreeMap<String, goat2_contracts::ProjectMcpServerEntry> {
            self.disabled
                .iter()
                .map(|n| (n.clone(), goat2_contracts::ProjectMcpServerEntry::Disabled))
                .collect()
        }
    }

    struct PolicyResolver {
        expected: McpSpawnCaller,
    }

    impl McpEnvSecretResolver for PolicyResolver {
        fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
            self
        }

        fn is_secret_ref_active_for_caller(
            &self,
            _secret_ref: &str,
            ctx: &McpEnvSpawnContext,
            _now_ms: i64,
        ) -> Result<(), McpEnvSecretError> {
            if ctx.caller == self.expected {
                Ok(())
            } else {
                Err(McpEnvSecretError::CallerNotAllowed)
            }
        }

        fn resolve_env_secret(
            &self,
            secret_ref: &str,
            ctx: &McpEnvSpawnContext,
            now_ms: i64,
        ) -> Result<ZeroizingString, McpEnvSecretError> {
            self.is_secret_ref_active_for_caller(secret_ref, ctx, now_ms)?;
            Ok(ZeroizingString::new("oauth-inject-canary-4411"))
        }
    }

    #[tokio::test]
    async fn non_bot_unattended_thread_fails_closed_for_person_started_while_named_bot_resolves() {
        let dir = tempfile::tempdir().unwrap();
        let settings = Arc::new(SettingsStore::open(dir.path()));
        let broker = McpOAuthBroker::open(dir.path(), Arc::clone(&settings)).unwrap();
        let store = McpServerStore::open(dir.path()).unwrap();
        let approvals = Arc::new(ApprovalValues::default());

        // 1. Non-bot thread (e.g. scheduled/webhook user thread with allows()==true, bot_id==None)
        //    MUST fail closed as McpSpawnCaller::Unknown and NEVER match PersonStarted!
        assert!(store.set_bound_resolver(Arc::new(PolicyResolver {
            expected: McpSpawnCaller::PersonStarted,
        })));
        store
            .upsert(
                settings.as_ref(),
                "sched-srv",
                McpServerInput::Stdio {
                    enabled: true,
                    command: "/bin/sh".into(),
                    args: vec!["-c".into(), "true".into()],
                    env: BTreeMap::from([(
                        "TOKEN".into(),
                        McpSecretInput::SecretRef {
                            secret_ref: "mcp-bound:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
                        },
                    )]),
                },
            )
            .unwrap();
        broker.set_scope(Arc::new(ScopeFixture {
            bot: None,
            disabled: None,
        }));
        let non_bot = broker
            .resolve_session(
                &store,
                "claudeAgent",
                &settings.get(),
                None,
                &approvals,
                GatewaySession {
                    thread_id: "thr_scheduled_user",
                    mcp_url: "http://127.0.0.1:41234/mcp",
                },
            )
            .await;
        assert!(
            non_bot.servers.is_empty(),
            "scheduled user thread must fail closed"
        );
        assert_eq!(non_bot.skipped[0].reason, SkipReason::SecretRefUnavailable);

        // 2. Named bot thread pinned on thread card resolves strictly for matching Bot(id).
        let bot_store = McpServerStore::open(dir.path()).unwrap();
        assert!(bot_store.set_bound_resolver(Arc::new(PolicyResolver {
            expected: McpSpawnCaller::Bot("bot_alpha".into()),
        })));
        broker.set_scope(Arc::new(ScopeFixture {
            bot: Some("bot_alpha".into()),
            disabled: None,
        }));
        let allowed_bot = broker
            .resolve_session(
                &bot_store,
                "claudeAgent",
                &settings.get(),
                None,
                &approvals,
                GatewaySession {
                    thread_id: "thr_bot_alpha",
                    mcp_url: "http://127.0.0.1:41234/mcp",
                },
            )
            .await;
        assert_eq!(allowed_bot.servers.len(), 1);
        match &allowed_bot.servers[0].transport {
            ExternalMcpTransport::Stdio { env, .. } => {
                assert_eq!(
                    env.get("TOKEN").map(String::as_str),
                    Some("oauth-inject-canary-4411")
                );
            }
            other => panic!("expected stdio, got {other:?}"),
        }

        // Wrong bot id fails closed.
        broker.set_scope(Arc::new(ScopeFixture {
            bot: Some("bot_beta".into()),
            disabled: None,
        }));
        let denied_bot = broker
            .resolve_session(
                &bot_store,
                "claudeAgent",
                &settings.get(),
                None,
                &approvals,
                GatewaySession {
                    thread_id: "thr_bot_beta",
                    mcp_url: "http://127.0.0.1:41234/mcp",
                },
            )
            .await;
        assert!(denied_bot.servers.is_empty());
        assert_eq!(
            denied_bot.skipped[0].reason,
            SkipReason::SecretRefUnavailable
        );

        // Project { disabled: true } tombstone suppresses the inherited server even for allowed bot.
        broker.set_scope(Arc::new(ScopeFixture {
            bot: Some("bot_alpha".into()),
            disabled: Some("bound-tool".into()),
        }));
        let suppressed = broker
            .resolve_session(
                &bot_store,
                "claudeAgent",
                &settings.get(),
                None,
                &approvals,
                GatewaySession {
                    thread_id: "thr_bot_alpha",
                    mcp_url: "http://127.0.0.1:41234/mcp",
                },
            )
            .await;
        assert!(suppressed.servers.is_empty() && suppressed.skipped.is_empty());
    }
}
