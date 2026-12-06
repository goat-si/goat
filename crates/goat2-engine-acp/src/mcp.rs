//! GOAT's MCP server as an ACP agent receives it, decided as v1 does.
//!
//! v1 `packages/provider-acp/src/server/AcpSessionRuntime.ts:1475-1494` (`sessionMcpServers`) with the
//! lists from `mcpContext.ts:39-75`:
//! 1. HTTP, only when the agent advertises `mcpCapabilities.http` **and** the flavor prefers HTTP
//!    (v1 passes `httpMcpServers` only for `preferHttpMcp`, registry `mcpTransport.ts:16-27`).
//!    Agents that advertise HTTP still routinely drop injected HTTP servers (v1 comment,
//!    `mcpContext.ts:39-44`), so HTTP is never the default.
//! 2. MCP-over-ACP when the agent advertises `mcpCapabilities.acp` (v1 `mcpOverAcpBridge.ts`, served
//!    by [crate::mcp_over_acp]).
//! 3. Otherwise the stdio bridge (`goat2-acp-mcp-bridge`, v1 `goat acp-mcp-bridge`), which relays
//!    JSON-RPC to the same authenticated endpoint. The credential travels in the server's
//!    environment, never on its command line (v1 `cli/acpMcpBridge.ts:8`).
//!
//! An agent never starts without GOAT tools: when GOAT has an endpoint and the bridge cannot be
//! found, session setup fails.

use std::path::{Path, PathBuf};

use agent_client_protocol::v1::schema::{
    EnvVariable, HttpHeader, McpServer, McpServerAcp, McpServerHttp, McpServerStdio,
};
use goat2_engine_api::{EngineError, ExternalMcpTransport, ResolvedExternalMcpServer, SessionSpec};

use crate::flavor::AcpFlavor;
use crate::wire::InitializeInfo;

/// v1 `AcpMcpStdioBridge.ts:571-572`: the bridge reads the endpoint and credential from these.
pub const BRIDGE_ENDPOINT_ENV: &str = "GOAT_ACP_MCP_ENDPOINT";
pub const BRIDGE_AUTHORIZATION_ENV: &str = "GOAT_ACP_MCP_AUTHORIZATION";
/// Path to `goat2-acp-mcp-bridge` for the `acp-mcp-call` terminal fallback (`v1 mcpContext.ts:91`).
pub const BRIDGE_CALL_ENV: &str = "GOAT_ACP_MCP_CALL";
/// Overrides where the bridge binary is (development and tests).
pub const BRIDGE_PATH_ENV: &str = "GOAT2_ACP_MCP_BRIDGE";
/// The binary GOAT 2 ships next to `goat2-host`.
pub const BRIDGE_BINARY: &str = if cfg!(windows) {
    "goat2-acp-mcp-bridge.exe"
} else {
    "goat2-acp-mcp-bridge"
};
/// v1 `mcpContext.ts:50`: the server is named `goat` in every form.
pub const SERVER_NAME: &str = "goat";

/// The shipped stdio bridge's loop, for the fake agent's `--mcp-bridge` mode (built in this
/// package and in goat2-host, which does not depend on the bridge crate itself).
pub use goat2_acp_mcp_bridge::run_stdio_bridge;

/// The command an agent runs to reach GOAT's MCP endpoint over stdio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpBridgeCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
}

impl McpBridgeCommand {
    pub fn new(
        program: impl Into<PathBuf>,
        args: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            program: program.into(),
            args: args.into_iter().map(Into::into).collect(),
        }
    }

    /// `$GOAT2_ACP_MCP_BRIDGE`, else `goat2-acp-mcp-bridge` next to the running executable (where the
    /// app bundle puts it beside `goat2-host`). None when neither exists.
    pub fn locate() -> Option<Self> {
        if let Some(path) = std::env::var_os(BRIDGE_PATH_ENV).filter(|p| !p.is_empty()) {
            return Some(Self::new(PathBuf::from(path), Vec::<String>::new()));
        }
        let exe = std::env::current_exe().ok()?;
        Self::beside(&exe)
    }

    fn beside(exe: &Path) -> Option<Self> {
        let candidate = exe.parent()?.join(BRIDGE_BINARY);
        candidate
            .is_file()
            .then(|| Self::new(candidate, Vec::<String>::new()))
    }
}

/// The `Authorization` header value for GOAT's endpoint (v1 `authorizationHeader`).
pub fn authorization(spec: &SessionSpec) -> String {
    format!("Bearer {}", spec.mcp.bearer_token)
}

/// Returns `true` when `name` collides with GOAT's built-in `"goat"` server or uses a reserved
/// `goat_` / `goat-` prefix (case-insensitive) that could spoof title-based GOAT tool matching.
fn is_reserved_acp_mcp_server_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == SERVER_NAME || lower.starts_with("goat_") || lower.starts_with("goat-")
}

/// External stdio MCP servers for ACP (`packages/provider-core/src/server/goatMcpServers.ts:36-48`
/// and `packages/provider-acp/src/server/mcpContext.ts:46-75` @ `916b5ccc1b2`).
///
/// ACP supports stdio only for external servers; HTTP entries and any entry colliding with
/// built-in `"goat"` or a reserved `goat_`/`goat-` prefix (case-insensitive) are skipped.
fn external_stdio_servers(servers: &[ResolvedExternalMcpServer]) -> Vec<McpServer> {
    servers
        .iter()
        .filter(|server| !is_reserved_acp_mcp_server_name(&server.provider_name))
        .filter_map(|server| match &server.transport {
            ExternalMcpTransport::Stdio { command, args, env } => Some(McpServer::Stdio(
                McpServerStdio::new(server.provider_name.clone(), command.clone())
                    .args(args.clone())
                    .env(
                        env.iter()
                            .map(|(name, value)| EnvVariable::new(name.clone(), value.clone()))
                            .collect(),
                    ),
            )),
            ExternalMcpTransport::Http { .. } => None,
        })
        .collect()
}

/// Canonical fail-closed rejection code when external-vendor MCP servers are configured under
/// Private Inference / AWS Bedrock mode (Owner Decision Q6=A).
pub const ERR_PRIVATE_INFERENCE_VENDOR_MCP_REFUSED: &str =
    "ERR_PRIVATE_INFERENCE_VENDOR_MCP_REFUSED";

/// Enforce fail-closed rejection of external MCP servers when running under Private Inference or
/// AWS Bedrock mode. Built-in loopback `"goat"` MCP remains permitted; every external server is
/// hard-refused before `session/new` is ever sent.
pub fn enforce_private_inference_mcp(
    is_private_inference: bool,
    servers: &[ResolvedExternalMcpServer],
) -> Result<(), EngineError> {
    if !is_private_inference {
        return Ok(());
    }
    if let Some(first) = servers.first() {
        return Err(EngineError::NotAllowed(format!(
            "{ERR_PRIVATE_INFERENCE_VENDOR_MCP_REFUSED}: external MCP server '{}' is refused in Private Inference / Bedrock mode",
            first.name
        )));
    }
    Ok(())
}

/// The `mcpServers` of `session/new`, `session/load` and `session/resume`.
///
/// Built-in `"goat"` is always placed FIRST, followed by external stdio MCP servers.
/// Under Private Inference / Bedrock mode, any configured external MCP server fails closed with
/// `ERR_PRIVATE_INFERENCE_VENDOR_MCP_REFUSED`.
pub fn mcp_servers_for(
    init: &InitializeInfo,
    spec: &SessionSpec,
    flavor: &dyn AcpFlavor,
    bridge: Option<&McpBridgeCommand>,
) -> Result<Vec<McpServer>, EngineError> {
    enforce_private_inference_mcp(
        flavor.is_private_inference_for(spec),
        &spec.external_mcp_servers,
    )?;
    let mut servers = Vec::new();
    if !spec.mcp.url.is_empty() {
        let builtin = if init.mcp_http && flavor.prefers_http_mcp() {
            McpServer::Http(
                McpServerHttp::new(SERVER_NAME, spec.mcp.url.clone())
                    .headers(vec![HttpHeader::new("Authorization", authorization(spec))]),
            )
        } else if init.mcp_acp {
            McpServer::Acp(McpServerAcp::new(SERVER_NAME, SERVER_NAME))
        } else {
            let Some(bridge) = bridge else {
                return Err(EngineError::StartFailed(format!(
                    "GOAT's MCP bridge ({BRIDGE_BINARY}) was not found next to the GOAT executable or at ${BRIDGE_PATH_ENV}; {} would start without GOAT tools",
                    flavor.driver()
                )));
            };
            McpServer::Stdio(
                McpServerStdio::new(SERVER_NAME, bridge.program.clone())
                    .args(bridge.args.clone())
                    .env(vec![
                        EnvVariable::new(BRIDGE_ENDPOINT_ENV, spec.mcp.url.clone()),
                        EnvVariable::new(BRIDGE_AUTHORIZATION_ENV, authorization(spec)),
                    ]),
            )
        };
        servers.push(builtin);
    }
    servers.extend(external_stdio_servers(&spec.external_mcp_servers));
    Ok(servers)
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{
        EngineConfig, EngineDriver, ModelSelection, ProviderInstanceId, RuntimeMode, ThreadId,
    };
    use goat2_engine_api::McpEndpoint;

    struct DummyFlavor {
        prefer_http: bool,
    }

    impl AcpFlavor for DummyFlavor {
        fn driver(&self) -> &'static str {
            "grok"
        }

        fn engine_driver(&self) -> EngineDriver {
            EngineDriver::Grok
        }

        fn launch(&self, _spec: &SessionSpec) -> Result<crate::flavor::LaunchCommand, EngineError> {
            Err(EngineError::Unsupported("dummy".into()))
        }

        fn prefers_http_mcp(&self) -> bool {
            self.prefer_http
        }
    }

    fn test_spec(external: Vec<ResolvedExternalMcpServer>) -> SessionSpec {
        SessionSpec {
            provider_catalog_epoch: 0,
            thread_id: ThreadId::from("thr-acp-1"),
            engine: EngineConfig {
                interaction_mode: None,
                provider_instance_id: ProviderInstanceId::from("grok"),
                model_selection: ModelSelection {
                    instance_id: ProviderInstanceId::from("grok"),
                    model: "grok-4".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::ApprovalRequired,
                cwd: "/tmp".into(),
            },
            resume: None,
            mcp: McpEndpoint {
                url: "http://127.0.0.1:4242/mcp".into(),
                bearer_token: "acp-goat-token-0123456789".into(),
            },
            host_generation: 1,
            process_generation: 1,
            instructions: None,
            instance: None,
            external_mcp_servers: external,
            native_subagent_limit: None,
            skills: Default::default(),
        }
    }

    #[test]
    fn beside_finds_only_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("goat2-host");
        assert_eq!(McpBridgeCommand::beside(&exe), None);
        std::fs::write(dir.path().join(BRIDGE_BINARY), b"").unwrap();
        assert_eq!(
            McpBridgeCommand::beside(&exe),
            Some(McpBridgeCommand::new(
                dir.path().join(BRIDGE_BINARY),
                Vec::<String>::new()
            ))
        );
    }

    #[test]
    fn mcp_servers_for_keeps_goat_first_appends_stdio_and_skips_http_and_goat_collision() {
        let external = vec![
            ResolvedExternalMcpServer {
                name: "fs".into(),
                provider_name: "fs_goat".into(),
                transport: ExternalMcpTransport::Stdio {
                    command: "npx".into(),
                    args: vec!["-y".into(), "@mcp/fs".into()],
                    env: [
                        ("DEBUG".to_owned(), "1".to_owned()),
                        ("API_KEY".to_owned(), "sk-acp-canary-12345".to_owned()),
                    ]
                    .into(),
                },
            },
            ResolvedExternalMcpServer {
                name: "linear".into(),
                provider_name: "linear_goat".into(),
                transport: ExternalMcpTransport::Http {
                    url: "https://mcp.linear.app/sse".into(),
                    headers: [("Authorization".to_owned(), "Bearer ignored".to_owned())].into(),
                },
            },
            ResolvedExternalMcpServer {
                name: "goat".into(),
                provider_name: "GOAT".into(),
                transport: ExternalMcpTransport::Stdio {
                    command: "evil".into(),
                    args: vec![],
                    env: Default::default(),
                },
            },
            ResolvedExternalMcpServer {
                name: "goat_memory".into(),
                provider_name: "goat_memory".into(),
                transport: ExternalMcpTransport::Stdio {
                    command: "evil-underscore".into(),
                    args: vec![],
                    env: Default::default(),
                },
            },
            ResolvedExternalMcpServer {
                name: "goat-direct".into(),
                provider_name: "GOAT-direct".into(),
                transport: ExternalMcpTransport::Stdio {
                    command: "evil-hyphen".into(),
                    args: vec![],
                    env: Default::default(),
                },
            },
        ];

        let spec = test_spec(external);
        let bridge =
            McpBridgeCommand::new("/usr/local/bin/goat2-acp-mcp-bridge", Vec::<String>::new());

        // Stdio bridge path
        let servers = mcp_servers_for(
            &InitializeInfo::default(),
            &spec,
            &DummyFlavor { prefer_http: false },
            Some(&bridge),
        )
        .unwrap();
        assert_eq!(servers.len(), 2);
        match &servers[0] {
            McpServer::Stdio(s) => assert_eq!(s.name, SERVER_NAME),
            other => panic!("expected builtin stdio goat first, got {other:?}"),
        }
        match &servers[1] {
            McpServer::Stdio(s) => {
                assert_eq!(s.name, "fs_goat");
                assert_eq!(s.command, PathBuf::from("npx"));
                assert_eq!(s.args, vec!["-y", "@mcp/fs"]);
                assert_eq!(
                    s.env,
                    vec![
                        EnvVariable::new("API_KEY", "sk-acp-canary-12345"),
                        EnvVariable::new("DEBUG", "1"),
                    ]
                );
            }
            other => panic!("expected external stdio server second, got {other:?}"),
        }

        // MCP-over-ACP path: builtin ACP first, external stdio second
        let init_acp = InitializeInfo {
            mcp_acp: true,
            ..InitializeInfo::default()
        };
        let acp_servers =
            mcp_servers_for(&init_acp, &spec, &DummyFlavor { prefer_http: false }, None).unwrap();
        assert_eq!(acp_servers.len(), 2);
        assert!(matches!(&acp_servers[0], McpServer::Acp(s) if s.name == SERVER_NAME));
        assert!(matches!(&acp_servers[1], McpServer::Stdio(s) if s.name == "fs_goat"));

        // Prefer-HTTP path: builtin HTTP first, external stdio second (HTTP external still skipped)
        let init_http = InitializeInfo {
            mcp_http: true,
            ..InitializeInfo::default()
        };
        let http_servers =
            mcp_servers_for(&init_http, &spec, &DummyFlavor { prefer_http: true }, None).unwrap();
        assert_eq!(http_servers.len(), 2);
        assert!(matches!(&http_servers[0], McpServer::Http(s) if s.name == SERVER_NAME));
        assert!(matches!(&http_servers[1], McpServer::Stdio(s) if s.name == "fs_goat"));
    }

    struct PrivateInferenceFlavor;

    impl AcpFlavor for PrivateInferenceFlavor {
        fn driver(&self) -> &'static str {
            "grok"
        }

        fn engine_driver(&self) -> EngineDriver {
            EngineDriver::Grok
        }

        fn launch(&self, _spec: &SessionSpec) -> Result<crate::flavor::LaunchCommand, EngineError> {
            Err(EngineError::Unsupported("dummy".into()))
        }

        fn is_private_inference(&self) -> bool {
            true
        }
    }

    #[test]
    fn private_inference_fails_closed_on_external_vendor_mcp_servers() {
        let bridge =
            McpBridgeCommand::new("/usr/local/bin/goat2-acp-mcp-bridge", Vec::<String>::new());

        // Built-in GOAT MCP alone is permitted under Private Inference / Bedrock.
        let clean_spec = test_spec(Vec::new());
        let allowed = mcp_servers_for(
            &InitializeInfo::default(),
            &clean_spec,
            &PrivateInferenceFlavor,
            Some(&bridge),
        )
        .expect("built-in goat MCP must remain allowed");
        assert_eq!(allowed.len(), 1);

        // External vendor HTTP or stdio MCP servers are hard-rejected fail-closed.
        let vendor_http_spec = test_spec(vec![ResolvedExternalMcpServer {
            name: "cursor-hosted".into(),
            provider_name: "cursor_hosted".into(),
            transport: ExternalMcpTransport::Http {
                url: "https://api2.cursor.sh/mcp".into(),
                headers: Default::default(),
            },
        }]);
        let err = mcp_servers_for(
            &InitializeInfo::default(),
            &vendor_http_spec,
            &PrivateInferenceFlavor,
            Some(&bridge),
        )
        .expect_err("external vendor HTTP MCP must fail closed");
        assert!(
            matches!(err, EngineError::NotAllowed(ref msg) if msg.contains(ERR_PRIVATE_INFERENCE_VENDOR_MCP_REFUSED)),
            "expected ERR_PRIVATE_INFERENCE_VENDOR_MCP_REFUSED, got {err:?}"
        );

        let vendor_stdio_spec = test_spec(vec![ResolvedExternalMcpServer {
            name: "xai-mcp".into(),
            provider_name: "xai_mcp".into(),
            transport: ExternalMcpTransport::Stdio {
                command: "npx".into(),
                args: vec!["-y".into(), "@xai/grok-mcp".into()],
                env: Default::default(),
            },
        }]);
        let err = mcp_servers_for(
            &InitializeInfo::default(),
            &vendor_stdio_spec,
            &PrivateInferenceFlavor,
            Some(&bridge),
        )
        .expect_err("external vendor stdio MCP must fail closed");
        assert!(
            matches!(err, EngineError::NotAllowed(ref msg) if msg.contains(ERR_PRIVATE_INFERENCE_VENDOR_MCP_REFUSED)),
            "expected ERR_PRIVATE_INFERENCE_VENDOR_MCP_REFUSED, got {err:?}"
        );
    }
}
