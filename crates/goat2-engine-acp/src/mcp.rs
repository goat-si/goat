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
//! An agent that consumes per-session stdio MCP servers never starts without GOAT tools: when GOAT
//! has an endpoint and the bridge cannot be found, session setup fails. Flavors that do not
//! consume per-session stdio `mcpServers` (such as `EngineDriver::Aside`) do not require or inject
//! `goat2-acp-mcp-bridge` unless they opt into HTTP or MCP-over-ACP transport.

use std::path::{Path, PathBuf};

use agent_client_protocol::v1::schema::{
    EnvVariable, HttpHeader, McpServer, McpServerAcp, McpServerHttp, McpServerSse, McpServerStdio,
};
use goat2_contracts::EngineDriver;
use goat2_engine_api::{EngineError, ExternalMcpTransport, ResolvedExternalMcpServer, SessionSpec};

use crate::flavor::AcpFlavor;
use crate::wire::InitializeInfo;

/// How GOAT's built-in `"goat"` MCP server is delivered to an ACP agent during session setup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinMcpTransport {
    /// Direct HTTP MCP (`mcpCapabilities.http` and `AcpFlavor::prefers_http_mcp`).
    Http,
    /// Tunneled over ACP (`mcpCapabilities.acp`).
    Acp,
    /// Relayed through `goat2-acp-mcp-bridge` over stdio.
    StdioBridge,
    /// Per-session ACP `mcpServers` injection is not used (for example `EngineDriver::Aside`
    /// without opt-in HTTP or MCP-over-ACP transport).
    None,
}

/// Whether this ACP flavor consumes per-session stdio MCP servers (GOAT's `goat2-acp-mcp-bridge`,
/// external stdio servers, and stdio gateway relays) in `session/new`.
pub fn supports_stdio_mcp_injection(flavor: &dyn AcpFlavor) -> bool {
    flavor.engine_driver() != EngineDriver::Aside
}

/// Selects the ACP `mcpServers` transport for GOAT's built-in `"goat"` server.
pub fn builtin_mcp_transport(init: &InitializeInfo, flavor: &dyn AcpFlavor) -> BuiltinMcpTransport {
    if init.mcp_http && flavor.prefers_http_mcp() {
        BuiltinMcpTransport::Http
    } else if init.mcp_acp {
        BuiltinMcpTransport::Acp
    } else if supports_stdio_mcp_injection(flavor) {
        BuiltinMcpTransport::StdioBridge
    } else {
        BuiltinMcpTransport::None
    }
}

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
pub use goat2_acp_mcp_bridge::{ready::ToolsReady, run_stdio_bridge};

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
/// HTTP entries are handled separately; names reserved for GOAT are skipped.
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

/// Admit user endpoints only when transport and headers cannot expose credentials in transit
/// or inject additional HTTP header lines.
fn admit_user_remote_mcp(server: &ResolvedExternalMcpServer) -> Option<url::Url> {
    let ExternalMcpTransport::Http { url, headers } = &server.transport else {
        return None;
    };
    if is_reserved_acp_mcp_server_name(&server.provider_name)
        || headers
            .iter()
            .any(|(k, v)| k.contains(['\r', '\n']) || v.contains(['\r', '\n']))
    {
        return None;
    }
    let parsed = url::Url::parse(url).ok()?;
    if url.split_once("://").is_some_and(|(_, tail)| {
        tail.split(['/', '?', '#'])
            .next()
            .is_some_and(|authority| authority.contains('@'))
    }) || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return None;
    }
    match parsed.scheme() {
        "https" => {}
        "http"
            if parsed
                .host_str()
                .is_some_and(goat2_contracts::is_loopback_hostname) => {}
        _ => return None,
    }
    Some(parsed)
}

fn external_http_servers(
    servers: &[ResolvedExternalMcpServer],
    init: &InitializeInfo,
) -> Vec<McpServer> {
    servers
        .iter()
        .filter_map(|server| {
            let parsed = admit_user_remote_mcp(server)?;
            let ExternalMcpTransport::Http { url, headers } = &server.transport else {
                return None;
            };
            let headers = headers
                .iter()
                .map(|(k, v)| HttpHeader::new(k.clone(), v.clone()))
                .collect();
            // A legacy `/sse` endpoint goes as SSE whenever the agent speaks it, also when it
            // speaks streamable HTTP too; every other endpoint needs HTTP.
            if init.mcp_sse && parsed.path().ends_with("/sse") {
                Some(McpServer::Sse(
                    McpServerSse::new(server.provider_name.clone(), url.clone()).headers(headers),
                ))
            } else if init.mcp_http {
                Some(McpServer::Http(
                    McpServerHttp::new(server.provider_name.clone(), url.clone()).headers(headers),
                ))
            } else {
                None
            }
        })
        .collect()
}

/// A host MCP OAuth gateway entry (W4-5): HTTP to `/mcp/gateway/<name>` on loopback with the
/// gateway bearer. ACP agents reach it through the stdio bridge like GOAT's own server.
fn is_gateway_entry(server: &ResolvedExternalMcpServer) -> bool {
    matches!(&server.transport, ExternalMcpTransport::Http { url, .. }
        if goat2_contracts::is_goat_mcp_gateway_url(url))
}

/// Gateway entries as stdio bridge servers: the bridge relays to the gateway URL with the gateway
/// bearer in its environment (never on its command line). Without a bridge they are left out.
fn gateway_bridge_servers(
    servers: &[ResolvedExternalMcpServer],
    bridge: Option<&McpBridgeCommand>,
) -> Vec<McpServer> {
    servers
        .iter()
        .filter(|server| !is_reserved_acp_mcp_server_name(&server.provider_name))
        .filter_map(|server| {
            let ExternalMcpTransport::Http { url, headers } = &server.transport else {
                return None;
            };
            let authorization = headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("authorization"))
                .map(|(_, v)| v.clone())?;
            // Without the bridge GOAT's own server already fails session setup (above).
            let bridge = bridge?;
            Some(McpServer::Stdio(
                McpServerStdio::new(server.provider_name.clone(), bridge.program.clone())
                    .args(bridge.args.clone())
                    .env(vec![
                        EnvVariable::new(BRIDGE_ENDPOINT_ENV, url.clone()),
                        EnvVariable::new(BRIDGE_AUTHORIZATION_ENV, authorization),
                    ]),
            ))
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
/// Built-in `"goat"` is placed first, followed by stdio, admitted HTTP/SSE, and gateways.
/// Under Private Inference / Bedrock mode, any configured external MCP server fails closed with
/// `ERR_PRIVATE_INFERENCE_VENDOR_MCP_REFUSED`.
pub fn mcp_servers_for(
    init: &InitializeInfo,
    spec: &SessionSpec,
    flavor: &dyn AcpFlavor,
    bridge: Option<&McpBridgeCommand>,
) -> Result<Vec<McpServer>, EngineError> {
    let private = flavor.is_private_inference_for(spec);
    let stdio_supported = supports_stdio_mcp_injection(flavor);
    let (gateway, direct): (Vec<_>, Vec<_>) = spec
        .external_mcp_servers
        .iter()
        .cloned()
        .partition(is_gateway_entry);
    enforce_private_inference_mcp(private, &direct)?;
    let mut servers = Vec::new();
    if !spec.mcp.url.is_empty() {
        let builtin_meta = flavor.builtin_mcp_meta();
        match builtin_mcp_transport(init, flavor) {
            BuiltinMcpTransport::Http => {
                servers.push(McpServer::Http(
                    McpServerHttp::new(SERVER_NAME, spec.mcp.url.clone())
                        .headers(vec![HttpHeader::new("Authorization", authorization(spec))])
                        .meta(builtin_meta),
                ));
            }
            BuiltinMcpTransport::Acp => {
                servers.push(McpServer::Acp(
                    McpServerAcp::new(SERVER_NAME, SERVER_NAME).meta(builtin_meta),
                ));
            }
            BuiltinMcpTransport::StdioBridge => {
                let Some(bridge) = bridge else {
                    return Err(EngineError::StartFailed(format!(
                        "GOAT's MCP bridge ({BRIDGE_BINARY}) was not found next to the GOAT executable or at ${BRIDGE_PATH_ENV}; {} would start without GOAT tools",
                        flavor.driver()
                    )));
                };
                servers.push(McpServer::Stdio(
                    McpServerStdio::new(SERVER_NAME, bridge.program.clone())
                        .args(bridge.args.clone())
                        .env(vec![
                            EnvVariable::new(BRIDGE_ENDPOINT_ENV, spec.mcp.url.clone()),
                            EnvVariable::new(BRIDGE_AUTHORIZATION_ENV, authorization(spec)),
                        ])
                        .meta(builtin_meta),
                ));
            }
            BuiltinMcpTransport::None => {}
        }
    }
    if stdio_supported {
        servers.extend(external_stdio_servers(&direct));
    }
    servers.extend(external_http_servers(&direct, init));
    // Private Inference / Bedrock: no external egress, so OAuth gateway servers stay out (as HTTP
    // servers always did for these agents) instead of refusing the session.
    if !private && stdio_supported {
        servers.extend(gateway_bridge_servers(&gateway, bridge));
    }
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
            external_mcp_servers: external,
            ..SessionSpec::new(
                ThreadId::from("thr-acp-1"),
                EngineConfig {
                    additional_workspace_roots: None,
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
                McpEndpoint {
                    url: "http://127.0.0.1:4242/mcp".into(),
                    bearer_token: "acp-goat-token-0123456789".into(),
                },
            )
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
    fn mcp_servers_for_keeps_goat_first_appends_stdio_and_http_and_skips_goat_collision() {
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

        // Prefer-HTTP path: builtin HTTP first, external stdio second, external HTTP last.
        let init_http = InitializeInfo {
            mcp_http: true,
            ..InitializeInfo::default()
        };
        let http_servers =
            mcp_servers_for(&init_http, &spec, &DummyFlavor { prefer_http: true }, None).unwrap();
        assert_eq!(http_servers.len(), 3);
        assert!(matches!(&http_servers[2], McpServer::Http(s) if s.name == "linear_goat"));
        assert!(matches!(&http_servers[0], McpServer::Http(s) if s.name == SERVER_NAME));
        assert!(matches!(&http_servers[1], McpServer::Stdio(s) if s.name == "fs_goat"));
    }

    #[test]
    fn remote_admission_and_transport_negotiation() {
        let server = |url: &str, header: (&str, &str)| ResolvedExternalMcpServer {
            name: "remote".into(),
            provider_name: "remote".into(),
            transport: ExternalMcpTransport::Http {
                url: url.into(),
                headers: [(header.0.into(), header.1.into())].into(),
            },
        };
        let init = InitializeInfo {
            mcp_http: true,
            ..Default::default()
        };
        for url in [
            "https://example.org/mcp",
            "http://127.0.0.1/mcp",
            "http://[::1]/mcp",
        ] {
            assert_eq!(
                external_http_servers(&[server(url, ("Authorization", "opaque"))], &init).len(),
                1
            );
        }
        for url in [
            "http://example.org/mcp",
            "https://user@example.org/mcp",
            "https://@example.org/mcp",
            "ftp://example.org/mcp",
        ] {
            assert!(external_http_servers(&[server(url, ("x", "v"))], &init).is_empty());
        }
        for header in [("bad\nname", "v"), ("x", "bad\rvalue")] {
            assert!(
                external_http_servers(&[server("https://example.org/mcp", header)], &init)
                    .is_empty()
            );
        }
        let sse = InitializeInfo {
            mcp_sse: true,
            ..Default::default()
        };
        assert!(matches!(
            &external_http_servers(&[server("https://example.org/sse?x=1", ("x", "v"))], &sse)[0],
            McpServer::Sse(_)
        ));
        assert!(
            external_http_servers(&[server("https://example.org/mcp", ("x", "v"))], &sse)
                .is_empty()
        );
        assert!(
            external_http_servers(
                &[server("https://example.org/sse", ("x", "v"))],
                &InitializeInfo::default()
            )
            .is_empty()
        );
        // An agent that speaks both: a legacy /sse endpoint goes as SSE, anything else as HTTP.
        let both = InitializeInfo {
            mcp_http: true,
            mcp_sse: true,
            ..Default::default()
        };
        assert!(matches!(
            &external_http_servers(&[server("https://example.org/sse", ("x", "v"))], &both)[0],
            McpServer::Sse(_)
        ));
        assert!(matches!(
            &external_http_servers(&[server("https://example.org/mcp", ("x", "v"))], &both)[0],
            McpServer::Http(_)
        ));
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

    fn gateway_entry() -> ResolvedExternalMcpServer {
        ResolvedExternalMcpServer {
            name: "linear".into(),
            provider_name: "linear_goat".into(),
            transport: ExternalMcpTransport::Http {
                url: "http://127.0.0.1:4242/mcp/gateway/linear".into(),
                headers: [(
                    "Authorization".to_owned(),
                    "Bearer g2gw_canary-gateway-token".to_owned(),
                )]
                .into(),
            },
        }
    }

    #[test]
    fn oauth_gateway_entries_reach_acp_agents_through_the_stdio_bridge() {
        let bridge =
            McpBridgeCommand::new("/usr/local/bin/goat2-acp-mcp-bridge", Vec::<String>::new());
        let spec = test_spec(vec![gateway_entry()]);
        let servers = mcp_servers_for(
            &InitializeInfo::default(),
            &spec,
            &DummyFlavor { prefer_http: false },
            Some(&bridge),
        )
        .unwrap();
        assert_eq!(servers.len(), 2, "goat + the gateway server");
        let McpServer::Stdio(gw) = &servers[1] else {
            panic!("gateway entry must be a stdio bridge: {:?}", servers[1]);
        };
        assert_eq!(gw.name, "linear_goat");
        assert_eq!(
            gw.command,
            std::path::PathBuf::from("/usr/local/bin/goat2-acp-mcp-bridge")
        );
        assert!(
            gw.args.is_empty(),
            "the bearer never rides on the command line"
        );
        let env: std::collections::BTreeMap<_, _> = gw
            .env
            .iter()
            .map(|e| (e.name.clone(), e.value.clone()))
            .collect();
        assert_eq!(
            env[BRIDGE_ENDPOINT_ENV],
            "http://127.0.0.1:4242/mcp/gateway/linear"
        );
        assert_eq!(
            env[BRIDGE_AUTHORIZATION_ENV],
            "Bearer g2gw_canary-gateway-token"
        );
    }

    #[test]
    fn private_inference_leaves_gateway_entries_out_without_refusing_the_session() {
        let bridge =
            McpBridgeCommand::new("/usr/local/bin/goat2-acp-mcp-bridge", Vec::<String>::new());
        let spec = test_spec(vec![gateway_entry()]);
        let servers = mcp_servers_for(
            &InitializeInfo::default(),
            &spec,
            &PrivateInferenceFlavor,
            Some(&bridge),
        )
        .expect("gateway entries never make Private Inference refuse the session");
        assert_eq!(servers.len(), 1, "only GOAT's own server");

        // A direct external server still fails closed beside it.
        let mut both = vec![gateway_entry()];
        both.push(ResolvedExternalMcpServer {
            name: "vendor".into(),
            provider_name: "vendor_goat".into(),
            transport: ExternalMcpTransport::Http {
                url: "https://api2.cursor.sh/mcp".into(),
                headers: Default::default(),
            },
        });
        assert!(
            mcp_servers_for(
                &InitializeInfo::default(),
                &test_spec(both),
                &PrivateInferenceFlavor,
                Some(&bridge),
            )
            .is_err()
        );
    }

    struct AsideTestFlavor {
        prefer_http: bool,
    }

    impl AcpFlavor for AsideTestFlavor {
        fn driver(&self) -> &'static str {
            "aside"
        }

        fn engine_driver(&self) -> EngineDriver {
            EngineDriver::Aside
        }

        fn launch(&self, _spec: &SessionSpec) -> Result<crate::flavor::LaunchCommand, EngineError> {
            Err(EngineError::Unsupported("dummy".into()))
        }

        fn prefers_http_mcp(&self) -> bool {
            self.prefer_http
        }
    }

    #[test]
    fn aside_does_not_require_or_inject_stdio_mcp_bridge_and_keeps_opt_in_http() {
        let external = vec![
            ResolvedExternalMcpServer {
                name: "fs".into(),
                provider_name: "fs_goat".into(),
                transport: ExternalMcpTransport::Stdio {
                    command: "npx".into(),
                    args: vec!["-y".into(), "@mcp/fs".into()],
                    env: [("API_KEY".to_owned(), "sk-aside-unused".to_owned())].into(),
                },
            },
            gateway_entry(),
        ];
        let spec = test_spec(external);
        let bridge =
            McpBridgeCommand::new("/usr/local/bin/goat2-acp-mcp-bridge", Vec::<String>::new());

        // Without goat2-acp-mcp-bridge: Aside starts cleanly with empty mcpServers.
        let no_bridge = mcp_servers_for(
            &InitializeInfo::default(),
            &spec,
            &AsideTestFlavor { prefer_http: false },
            None,
        )
        .expect("Aside must not fail when goat2-acp-mcp-bridge is absent");
        assert!(no_bridge.is_empty(), "got {no_bridge:?}");

        // Even when goat2-acp-mcp-bridge exists, Aside receives no ignored stdio bridge or
        // external stdio / gateway bridge entries.
        let with_bridge = mcp_servers_for(
            &InitializeInfo::default(),
            &spec,
            &AsideTestFlavor { prefer_http: false },
            Some(&bridge),
        )
        .expect("Aside with bridge present must succeed");
        assert!(with_bridge.is_empty(), "got {with_bridge:?}");

        // Opt-in HTTP MCP (when advertised + preferred) still works without goat2-acp-mcp-bridge.
        let init_http = InitializeInfo {
            mcp_http: true,
            ..InitializeInfo::default()
        };
        assert_eq!(
            builtin_mcp_transport(&init_http, &AsideTestFlavor { prefer_http: false }),
            BuiltinMcpTransport::None
        );
        let http_not_preferred = mcp_servers_for(
            &init_http,
            &test_spec(Vec::new()),
            &AsideTestFlavor { prefer_http: false },
            None,
        )
        .expect("Aside advertising HTTP without prefers_http_mcp must not require stdio bridge");
        assert!(http_not_preferred.is_empty(), "got {http_not_preferred:?}");

        let http_servers = mcp_servers_for(
            &init_http,
            &spec,
            &AsideTestFlavor { prefer_http: true },
            None,
        )
        .expect("Aside opt-in HTTP MCP must work without stdio bridge");
        assert_eq!(http_servers.len(), 1);
        assert!(matches!(&http_servers[0], McpServer::Http(s) if s.name == SERVER_NAME));

        // MCP-over-ACP still works if advertised without goat2-acp-mcp-bridge.
        let init_acp = InitializeInfo {
            mcp_acp: true,
            ..InitializeInfo::default()
        };
        let acp_servers = mcp_servers_for(
            &init_acp,
            &spec,
            &AsideTestFlavor { prefer_http: false },
            None,
        )
        .expect("Aside MCP-over-ACP must work without stdio bridge");
        assert_eq!(acp_servers.len(), 1);
        assert!(matches!(&acp_servers[0], McpServer::Acp(s) if s.name == SERVER_NAME));

        // Non-Aside ACP drivers must still fail closed when goat2-acp-mcp-bridge is missing.
        let err = mcp_servers_for(
            &InitializeInfo::default(),
            &test_spec(Vec::new()),
            &DummyFlavor { prefer_http: false },
            None,
        )
        .expect_err("non-Aside ACP driver without bridge must still fail closed");
        assert!(
            matches!(err, EngineError::StartFailed(ref msg) if msg.contains(BRIDGE_BINARY)),
            "expected StartFailed mentioning bridge, got {err:?}"
        );
    }
}
