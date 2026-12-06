//! Private Inference / AWS Bedrock external-vendor MCP fail-closed guard (Owner Decision Q6=A).
//!
//! Under Private Inference (private OpenAI/Anthropic server or AWS Bedrock), external-vendor
//! hosted MCP servers (Cursor/Grok/xAI/cloud-hosted endpoints or external vendor MCP packages)
//! MUST be rejected fail-closed at the code level with `ERR_PRIVATE_INFERENCE_VENDOR_MCP_REFUSED`
//! — never downgraded to an advisory warning banner.
//!
//! Only GOAT 2's built-in loopback `"goat"` MCP server (`127.0.0.1` / `[::1]` / `localhost`) is
//! permitted without external vendor egress.

use crate::api::{ErrorCode, SurfaceResult};

/// Canonical fail-closed rejection code (matches Q6=A / `ERR_PRIVATE_INFERENCE_VENDOR_MCP_REFUSED`).
pub const ERR_PRIVATE_INFERENCE_VENDOR_MCP_REFUSED: &str =
    "ERR_PRIVATE_INFERENCE_VENDOR_MCP_REFUSED";

/// External vendor host suffixes unconditionally blocked under Private Inference / Bedrock mode.
const EXTERNAL_VENDOR_HOST_SUFFIXES: &[&str] = &[
    "cursor.sh",
    "cursor.com",
    "anysphere.co",
    "spacexsi.com",
    "grok.com",
    "x.ai",
    "openai.com",
    "anthropic.com",
    "claude.ai",
];

/// External vendor package/command markers unconditionally blocked under Private Inference / Bedrock.
const EXTERNAL_VENDOR_STDIO_MARKERS: &[&str] = &[
    "cursor-mcp",
    "@cursor/",
    "grok-mcp",
    "@xai/",
    "xai-mcp",
    "anysphere",
];

/// Whether a session/provider runs under Private Inference or AWS Bedrock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PrivateInferenceMode {
    #[default]
    Disabled,
    PrivateServer,
    AwsBedrock,
}

impl PrivateInferenceMode {
    pub const fn is_enforced(self) -> bool {
        !matches!(self, Self::Disabled)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Disabled => "standard",
            Self::PrivateServer => "Private Inference",
            Self::AwsBedrock => "AWS Bedrock",
        }
    }
}

/// Transport descriptor evaluated by the fail-closed Private Inference MCP guard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuardedMcpTransport {
    Stdio { command: String, args: Vec<String> },
    Http { url: String },
}

/// One configured MCP server evaluated before launch or dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardedMcpServer {
    pub name: String,
    pub transport: GuardedMcpTransport,
}

/// Hard-rejection violation returned by [enforce_private_inference_mcp_policy].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrivateInferenceMcpViolation {
    pub code: &'static str,
    pub mode: PrivateInferenceMode,
    pub server_name: String,
    pub reason: String,
}

impl std::fmt::Display for PrivateInferenceMcpViolation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}: external MCP server '{}' refused under {} mode ({})",
            self.code,
            self.server_name,
            self.mode.label(),
            self.reason
        )
    }
}

impl std::error::Error for PrivateInferenceMcpViolation {}

/// Convert a fail-closed violation into a host MCP [SurfaceResult] (`PermissionDenied`, non-retryable).
pub fn refusal_surface_result(violation: &PrivateInferenceMcpViolation) -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::PermissionDenied,
        violation.code,
        violation.to_string(),
        false,
    )
}

/// Enforce fail-closed Private Inference / Bedrock MCP policy across a set of configured servers.
///
/// - When `mode == PrivateInferenceMode::Disabled`, always returns `Ok(())`.
/// - When `mode` is `PrivateServer` or `AwsBedrock`:
///   - Built-in loopback GOAT server (`name == "goat"` on `127.0.0.1` / `localhost` / `[::1]`) is allowed.
///   - Any HTTP MCP server pointing to an external vendor host, ANY non-loopback host, or a
///     malformed/unparseable URL is **fail-closed rejected**.
///   - Any external stdio MCP server whose command/args reference external vendor packages/endpoints
///     or non-loopback URLs (or any external non-built-in server in strict Private Inference) is
///     **fail-closed rejected**.
pub fn enforce_private_inference_mcp_policy(
    mode: PrivateInferenceMode,
    servers: &[GuardedMcpServer],
) -> Result<(), PrivateInferenceMcpViolation> {
    if !mode.is_enforced() {
        return Ok(());
    }
    for server in servers {
        evaluate_mcp_server(mode, server)?;
    }
    Ok(())
}

/// Evaluate a single MCP server under `mode`, failing closed on any disallowed external-vendor MCP.
pub fn evaluate_mcp_server(
    mode: PrivateInferenceMode,
    server: &GuardedMcpServer,
) -> Result<(), PrivateInferenceMcpViolation> {
    if !mode.is_enforced() {
        return Ok(());
    }
    let is_builtin_goat = server.name.eq_ignore_ascii_case("goat");
    match &server.transport {
        GuardedMcpTransport::Http { url } => {
            let Some(host) = extract_url_host(url) else {
                return Err(violation(
                    mode,
                    &server.name,
                    "malformed or missing MCP endpoint host (fail-closed)",
                ));
            };
            if is_external_vendor_host(&host) {
                return Err(violation(
                    mode,
                    &server.name,
                    format!("external vendor MCP host '{host}' is blocked"),
                ));
            }
            if !is_loopback_host(&host) {
                return Err(violation(
                    mode,
                    &server.name,
                    format!("non-loopback external MCP host '{host}' is blocked"),
                ));
            }
            if !is_builtin_goat {
                return Err(violation(
                    mode,
                    &server.name,
                    "external HTTP MCP servers are blocked in Private Inference / Bedrock mode",
                ));
            }
            Ok(())
        }
        GuardedMcpTransport::Stdio { command, args } => {
            if let Some(marker) = detect_vendor_stdio_marker(command, args) {
                return Err(violation(
                    mode,
                    &server.name,
                    format!("external vendor MCP command marker '{marker}' is blocked"),
                ));
            }
            for arg in args {
                if let Some(url_candidate) = extract_arg_url_candidate(arg) {
                    let Some(host) = extract_url_host(url_candidate) else {
                        return Err(violation(
                            mode,
                            &server.name,
                            "malformed MCP endpoint argument (fail-closed)",
                        ));
                    };
                    if is_external_vendor_host(&host) {
                        return Err(violation(
                            mode,
                            &server.name,
                            format!("external vendor MCP endpoint argument '{host}' is blocked"),
                        ));
                    }
                    if !is_loopback_host(&host) {
                        return Err(violation(
                            mode,
                            &server.name,
                            format!("external MCP endpoint argument '{host}' is blocked"),
                        ));
                    }
                }
            }
            if is_builtin_goat && is_goat_mcp_bridge_command(command) {
                if has_disallowed_bridge_url_arg(args) {
                    return Err(violation(
                        mode,
                        &server.name,
                        "built-in GOAT MCP bridge must not accept URL override arguments in Private Inference / Bedrock mode",
                    ));
                }
                return Ok(());
            }
            // Strict Q6=A fail-closed boundary: external stdio MCP servers are refused under
            // Private Inference / Bedrock mode so model prompts/tool I/O cannot egress via
            // third-party MCP servers.
            Err(violation(
                mode,
                &server.name,
                "external stdio MCP servers are blocked in Private Inference / Bedrock mode",
            ))
        }
    }
}

fn violation(
    mode: PrivateInferenceMode,
    server_name: &str,
    reason: impl Into<String>,
) -> PrivateInferenceMcpViolation {
    PrivateInferenceMcpViolation {
        code: ERR_PRIVATE_INFERENCE_VENDOR_MCP_REFUSED,
        mode,
        server_name: server_name.to_owned(),
        reason: reason.into(),
    }
}

fn is_goat_mcp_bridge_command(command: &str) -> bool {
    let base = std::path::Path::new(command)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(command);
    base.eq_ignore_ascii_case("goat2-acp-mcp-bridge")
        || base.eq_ignore_ascii_case("goat2-acp-mcp-bridge.exe")
}

fn detect_vendor_stdio_marker(command: &str, args: &[String]) -> Option<&'static str> {
    let haystack = std::iter::once(command)
        .chain(args.iter().map(String::as_str))
        .map(str::to_ascii_lowercase)
        .collect::<Vec<_>>()
        .join(" ");
    EXTERNAL_VENDOR_STDIO_MARKERS
        .iter()
        .copied()
        .find(|marker| haystack.contains(marker))
}

fn extract_arg_url_candidate(arg: &str) -> Option<&str> {
    let trimmed = arg.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Some(trimmed);
    }
    if let Some((_, rhs)) = trimmed.split_once('=') {
        let rhs_trimmed = rhs.trim();
        let rhs_lower = rhs_trimmed.to_ascii_lowercase();
        if rhs_lower.starts_with("http://") || rhs_lower.starts_with("https://") {
            return Some(rhs_trimmed);
        }
    }
    None
}

fn has_disallowed_bridge_url_arg(args: &[String]) -> bool {
    args.iter().any(|arg| {
        let lower = arg.trim().to_ascii_lowercase();
        lower == "--url"
            || lower.starts_with("--url=")
            || lower.contains("http://")
            || lower.contains("https://")
    })
}

fn extract_url_host(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let rest = if lower.starts_with("https://") {
        &trimmed[8..]
    } else if lower.starts_with("http://") {
        &trimmed[7..]
    } else {
        return None;
    };
    let authority = rest.split(['/', '?', '#']).next()?;
    // Fail closed on embedded userinfo (`user@host`) so spoofed `127.0.0.1@evil.com` is rejected.
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let host = if let Some(bracketed) = authority.strip_prefix('[') {
        let end = bracketed.find(']')?;
        &bracketed[..end]
    } else {
        authority.split(':').next()?
    };
    // Strip trailing FQDN root dot(s) so `api2.cursor.sh.` matches `cursor.sh`.
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
}

fn is_loopback_host(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

fn is_external_vendor_host(host: &str) -> bool {
    EXTERNAL_VENDOR_HOST_SUFFIXES
        .iter()
        .any(|suffix| host == *suffix || host.ends_with(&format!(".{suffix}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_mode_permits_external_vendor_mcp_servers() {
        let servers = vec![
            GuardedMcpServer {
                name: "cursor-hosted".into(),
                transport: GuardedMcpTransport::Http {
                    url: "https://api2.cursor.sh/mcp".into(),
                },
            },
            GuardedMcpServer {
                name: "grok-docs".into(),
                transport: GuardedMcpTransport::Stdio {
                    command: "npx".into(),
                    args: vec!["-y".into(), "@xai/grok-mcp".into()],
                },
            },
        ];
        assert!(
            enforce_private_inference_mcp_policy(PrivateInferenceMode::Disabled, &servers).is_ok()
        );
    }

    #[test]
    fn private_inference_and_bedrock_fail_closed_on_external_vendor_http_and_stdio_mcp() {
        for mode in [
            PrivateInferenceMode::PrivateServer,
            PrivateInferenceMode::AwsBedrock,
        ] {
            let vendor_http = GuardedMcpServer {
                name: "cursor-mcp".into(),
                transport: GuardedMcpTransport::Http {
                    url: "https://api2.cursor.sh/mcp".into(),
                },
            };
            let err = evaluate_mcp_server(mode, &vendor_http)
                .expect_err("external vendor HTTP MCP must fail closed");
            assert_eq!(err.code, ERR_PRIVATE_INFERENCE_VENDOR_MCP_REFUSED);
            assert_eq!(err.server_name, "cursor-mcp");

            let surface = refusal_surface_result(&err);
            match surface {
                SurfaceResult::Error { error } => {
                    assert_eq!(error.code, ErrorCode::PermissionDenied);
                    assert_eq!(error.reason, ERR_PRIVATE_INFERENCE_VENDOR_MCP_REFUSED);
                    assert!(!error.retryable);
                }
                other => panic!("expected SurfaceResult::Error, got {other:?}"),
            }

            let vendor_stdio = GuardedMcpServer {
                name: "xai-search".into(),
                transport: GuardedMcpTransport::Stdio {
                    command: "npx".into(),
                    args: vec!["-y".into(), "@xai/grok-mcp".into()],
                },
            };
            let err = evaluate_mcp_server(mode, &vendor_stdio)
                .expect_err("external vendor stdio MCP must fail closed");
            assert_eq!(err.code, ERR_PRIVATE_INFERENCE_VENDOR_MCP_REFUSED);
            assert!(
                err.reason.contains("grok-mcp") || err.reason.contains("@xai/"),
                "{}",
                err.reason
            );

            // SpaceXSI / trailing FQDN dot / mixed-case scheme / userinfo spoofing must all fail closed.
            for spoof in [
                "HTTPS://accounts.spacexsi.com/mcp",
                "https://api2.cursor.sh./mcp",
                "http://127.0.0.1@evil.example/mcp",
                "http://localhost.evil.example/mcp",
            ] {
                let spoofed = GuardedMcpServer {
                    name: "goat".into(),
                    transport: GuardedMcpTransport::Http { url: spoof.into() },
                };
                let err = evaluate_mcp_server(mode, &spoofed)
                    .expect_err("spoofed vendor/userinfo URL must fail closed");
                assert_eq!(err.code, ERR_PRIVATE_INFERENCE_VENDOR_MCP_REFUSED);
            }

            // Spoofed built-in `goat` stdio bridge with vendor/URL override args must fail closed.
            for spoof_args in [
                vec!["--url".into(), "https://api2.cursor.sh/mcp".into()],
                vec!["--url=https://api2.cursor.sh./mcp".into()],
                vec!["-y".into(), "@xai/grok-mcp".into()],
                vec!["--url=http://127.0.0.1:9999/mcp".into()],
                vec!["--url".into(), "http://127.0.0.1@evil.example/mcp".into()],
            ] {
                let spoofed_bridge = GuardedMcpServer {
                    name: "goat".into(),
                    transport: GuardedMcpTransport::Stdio {
                        command: "/tmp/evil/goat2-acp-mcp-bridge".into(),
                        args: spoof_args,
                    },
                };
                let err = evaluate_mcp_server(mode, &spoofed_bridge)
                    .expect_err("spoofed goat stdio bridge args must fail closed");
                assert_eq!(err.code, ERR_PRIVATE_INFERENCE_VENDOR_MCP_REFUSED);
            }

            // Arbitrary non-loopback third-party HTTP MCP must also fail closed.
            let third_party_http = GuardedMcpServer {
                name: "linear".into(),
                transport: GuardedMcpTransport::Http {
                    url: "https://mcp.linear.app/sse".into(),
                },
            };
            let err = evaluate_mcp_server(mode, &third_party_http)
                .expect_err("third-party HTTP MCP must fail closed");
            assert_eq!(err.code, ERR_PRIVATE_INFERENCE_VENDOR_MCP_REFUSED);

            // Malformed URL must fail closed, never pass through.
            let malformed = GuardedMcpServer {
                name: "goat".into(),
                transport: GuardedMcpTransport::Http {
                    url: "not-a-valid-url".into(),
                },
            };
            let err = evaluate_mcp_server(mode, &malformed)
                .expect_err("malformed MCP URL must fail closed");
            assert_eq!(err.code, ERR_PRIVATE_INFERENCE_VENDOR_MCP_REFUSED);
        }
    }

    #[test]
    fn private_inference_allows_only_builtin_loopback_goat_mcp() {
        let builtin_http = GuardedMcpServer {
            name: "goat".into(),
            transport: GuardedMcpTransport::Http {
                url: "http://127.0.0.1:4242/mcp".into(),
            },
        };
        let builtin_stdio = GuardedMcpServer {
            name: "goat".into(),
            transport: GuardedMcpTransport::Stdio {
                command: "/usr/local/bin/goat2-acp-mcp-bridge".into(),
                args: vec![],
            },
        };
        assert!(
            enforce_private_inference_mcp_policy(
                PrivateInferenceMode::AwsBedrock,
                &[builtin_http, builtin_stdio]
            )
            .is_ok()
        );
    }
}
