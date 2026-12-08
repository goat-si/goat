//! Fleet > Routing's runtime status and Tailscale/CLI-proxy settings (`#264` / Lane B2), as pure
//! functions over this host's settings store and a Tailscale read: the local-UI routes
//! (`goat2-host-ws` `fleet_routing_http`) and another machine's request over Pen 2 (`fleet_routing`)
//! answer through the same code.
//!
//! Invariants:
//! - Managed relays ALWAYS report `allowProxy: false`.
//! - OpenCodex is primary (`tier: "primary"`, `envIsolated: true`) and NEVER receives CLI proxy
//!   environment variables.
//! - `cliProxyEndpoint` is strictly validated fail-closed: `http`/`https` only, no userinfo/query/
//!   fragment/control chars, `<= 256` chars, and host MUST be loopback or Tailscale. Tailscale
//!   endpoints require `tailscaleProxyRouting == true && tailscale.state == "running"` and fail
//!   closed with `routeClass: "blocked_tailnet_down"` when the tailnet is down.

use std::net::{Ipv4Addr, Ipv6Addr};

use goat2_contracts::TailscaleState;
use goat2_fleet::naming::{TailscaleRead, is_tailscale_cgnat_ipv4};
use serde::{Deserialize, Serialize};

use crate::settings::SettingsStore;

pub const DEFAULT_MANAGED_RELAY_ENDPOINT: &str = "https://relay.trygoat.ai";
const MAX_ENDPOINT_LEN: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndpointHostKind {
    Loopback,
    Tailnet,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedCliProxyEndpoint {
    pub canonical_url: String,
    pub host_kind: EndpointHostKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliProxyEndpointError {
    pub code: &'static str,
    pub message: &'static str,
}

fn is_valid_ts_net_domain(domain: &str) -> bool {
    if domain.is_empty()
        || domain.len() > 253
        || domain.ends_with('.')
        || domain.starts_with('.')
        || !domain.ends_with(".ts.net")
    {
        return false;
    }
    let labels: Vec<&str> = domain.split('.').collect();
    // Must have at least `<node>.ts.net` (>= 3 labels).
    if labels.len() < 3 {
        return false;
    }
    labels.iter().all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    })
}

/// Strictly validates an optional CLI proxy endpoint URL (fail-closed SSRF boundary).
pub fn validate_cli_proxy_endpoint(
    raw: &str,
) -> Result<ValidatedCliProxyEndpoint, CliProxyEndpointError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CliProxyEndpointError {
            code: "invalid_cli_proxy_endpoint",
            message: "CLI proxy endpoint must not be empty.",
        });
    }
    if trimmed.len() > MAX_ENDPOINT_LEN {
        return Err(CliProxyEndpointError {
            code: "endpoint_too_long",
            message: "CLI proxy endpoint must be at most 256 characters.",
        });
    }
    if trimmed.chars().any(char::is_control) {
        return Err(CliProxyEndpointError {
            code: "invalid_cli_proxy_endpoint",
            message: "CLI proxy endpoint must not contain control characters.",
        });
    }
    if trimmed.contains('@') || trimmed.contains('?') || trimmed.contains('#') {
        return Err(CliProxyEndpointError {
            code: "invalid_cli_proxy_endpoint",
            message: "CLI proxy endpoint must not contain userinfo, query, or fragment.",
        });
    }

    let parsed = url::Url::parse(trimmed).map_err(|_| CliProxyEndpointError {
        code: "invalid_cli_proxy_endpoint",
        message: "CLI proxy endpoint must be a valid http or https URL.",
    })?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(CliProxyEndpointError {
            code: "disallowed_scheme",
            message: "CLI proxy endpoint must use http or https.",
        });
    }
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(CliProxyEndpointError {
            code: "invalid_cli_proxy_endpoint",
            message: "CLI proxy endpoint must not contain userinfo, query, or fragment.",
        });
    }

    let host_kind = match parsed.host() {
        Some(url::Host::Ipv4(v4)) if v4 == Ipv4Addr::LOCALHOST => EndpointHostKind::Loopback,
        Some(url::Host::Ipv4(v4)) if is_tailscale_cgnat_ipv4(v4) => EndpointHostKind::Tailnet,
        Some(url::Host::Ipv6(v6)) if v6 == Ipv6Addr::LOCALHOST => EndpointHostKind::Loopback,
        Some(url::Host::Domain("localhost")) => EndpointHostKind::Loopback,
        Some(url::Host::Domain(domain)) if is_valid_ts_net_domain(domain) => {
            EndpointHostKind::Tailnet
        }
        _ => {
            return Err(CliProxyEndpointError {
                code: "disallowed_host",
                message: "CLI proxy endpoint host must be loopback (127.0.0.1, ::1, localhost) or Tailscale (100.64.0.0/10, *.ts.net).",
            });
        }
    };

    let mut canonical = parsed.as_str().to_owned();
    if parsed.path() == "/" && canonical.ends_with('/') {
        canonical.pop();
    }
    Ok(ValidatedCliProxyEndpoint {
        canonical_url: canonical,
        host_kind,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedRelayStatus {
    pub allow_proxy: bool,
    pub endpoint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TailscaleRuntimeStatus {
    pub state: &'static str,
    pub status_reason: &'static str,
    pub tailnet_ipv4: Option<String>,
    pub magic_dns_name: Option<String>,
    pub https_serve_enabled: bool,
    pub proxy_routing_enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodexRuntimeStatus {
    pub tier: &'static str,
    pub role: &'static str,
    pub healthy: bool,
    pub env_isolated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CliProxyRuntimeStatus {
    pub tier: &'static str,
    pub enabled: bool,
    pub configured: bool,
    pub endpoint: Option<String>,
    pub route_class: &'static str,
    pub healthy: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetRuntimeStatusPayload {
    pub managed_relay: ManagedRelayStatus,
    pub tailscale: TailscaleRuntimeStatus,
    pub open_codex: OpenCodexRuntimeStatus,
    pub cli_proxy: CliProxyRuntimeStatus,
}

fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateRoutingSettingsBody {
    #[serde(default)]
    pub tailscale_proxy_routing: Option<bool>,
    #[serde(default)]
    pub cli_proxy_enabled: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub cli_proxy_endpoint: Option<Option<String>>,
}

fn tailscale_state_str(state: TailscaleState) -> &'static str {
    match state {
        TailscaleState::Running => "running",
        TailscaleState::Stopped => "stopped",
        TailscaleState::Missing => "missing",
    }
}

fn managed_relay_endpoint() -> String {
    if let Ok(raw) = std::env::var("GOAT2_MANAGED_RELAY_URL") {
        let trimmed = raw.trim().trim_end_matches('/');
        if !trimmed.is_empty()
            && trimmed.len() <= MAX_ENDPOINT_LEN
            && url::Url::parse(trimmed).is_ok_and(|u| u.scheme() == "https")
        {
            return trimmed.to_owned();
        }
    }
    DEFAULT_MANAGED_RELAY_ENDPOINT.to_owned()
}

/// What the OpenCodex row reads from the host: whether its provider list is known and has an
/// enabled Codex, and whether it follows a home machine's updates (None: no auto-update state).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenCodexInputs {
    pub providers_known: bool,
    pub has_enabled_codex: bool,
    pub follows_home: Option<bool>,
}

fn build_open_codex_status(inputs: &OpenCodexInputs) -> OpenCodexRuntimeStatus {
    let has_codex = inputs.providers_known && inputs.has_enabled_codex;
    let role = match inputs.follows_home {
        Some(true) => "child",
        Some(false) => "home",
        None => {
            if has_codex {
                "home"
            } else {
                "standalone"
            }
        }
    };
    let healthy = if inputs.providers_known {
        has_codex
    } else {
        role != "standalone"
    };
    OpenCodexRuntimeStatus {
        tier: "primary",
        role,
        healthy,
        // Hard invariant: CLI proxy settings are never injected into OpenCodex spawn/sync env.
        env_isolated: true,
    }
}

/// The runtime status payload (`GET /api/fleet/runtime-status`).
pub fn build_runtime_status(
    codex: &OpenCodexInputs,
    settings: &goat2_contracts::HostSettings,
    tailscale: &TailscaleRead,
) -> FleetRuntimeStatusPayload {
    let validated = settings
        .cli_proxy_endpoint
        .as_deref()
        .and_then(|raw| validate_cli_proxy_endpoint(raw).ok());

    let (configured, endpoint, route_class) = match validated {
        None => (false, None, "none"),
        Some(ep) => {
            let route_class = match ep.host_kind {
                EndpointHostKind::Loopback => "loopback",
                EndpointHostKind::Tailnet => {
                    if settings.tailscale_proxy_routing
                        && tailscale.state == TailscaleState::Running
                    {
                        "tailnet"
                    } else {
                        "blocked_tailnet_down"
                    }
                }
            };
            (true, Some(ep.canonical_url), route_class)
        }
    };

    let healthy = if settings.cli_proxy_enabled && route_class == "blocked_tailnet_down" {
        Some(false)
    } else {
        None
    };

    FleetRuntimeStatusPayload {
        managed_relay: ManagedRelayStatus {
            allow_proxy: false,
            endpoint: managed_relay_endpoint(),
        },
        tailscale: TailscaleRuntimeStatus {
            state: tailscale_state_str(tailscale.state),
            status_reason: tailscale.status_reason.as_str(),
            tailnet_ipv4: tailscale.self_ipv4.clone(),
            magic_dns_name: tailscale.magic_dns.clone(),
            https_serve_enabled: tailscale.https_serve_enabled,
            proxy_routing_enabled: settings.tailscale_proxy_routing,
        },
        open_codex: build_open_codex_status(codex),
        cli_proxy: CliProxyRuntimeStatus {
            tier: "secondary",
            enabled: settings.cli_proxy_enabled,
            configured,
            endpoint,
            route_class,
            healthy,
        },
    }
}

/// A refused routing change: the HTTP status and the error the route answers with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutingUpdateError {
    pub status: u16,
    pub error: &'static str,
    pub message: String,
}

/// Apply a routing change (`POST /api/fleet/routing-settings`) to this host's settings, fail-closed:
/// a new endpoint is validated first, and a Tailscale endpoint needs proxy routing on and the
/// tailnet running. Answers the saved settings.
pub fn apply_routing_update(
    store: &SettingsStore,
    patch: UpdateRoutingSettingsBody,
    tailscale: &TailscaleRead,
) -> Result<goat2_contracts::HostSettings, RoutingUpdateError> {
    let current = store.get();
    let next_ts_routing = patch
        .tailscale_proxy_routing
        .unwrap_or(current.tailscale_proxy_routing);
    let next_cli_enabled = patch.cli_proxy_enabled.unwrap_or(current.cli_proxy_enabled);
    let (endpoint_updated, validated_new_endpoint) = match patch.cli_proxy_endpoint {
        None => (false, None),
        Some(None) => (true, None),
        Some(Some(raw)) if raw.trim().is_empty() => (true, None),
        Some(Some(raw)) => match validate_cli_proxy_endpoint(&raw) {
            Ok(ep) => (true, Some(ep)),
            Err(err) => {
                return Err(RoutingUpdateError {
                    status: 400,
                    error: err.code,
                    message: err.message.to_owned(),
                });
            }
        },
    };
    if let Some(ref ep) = validated_new_endpoint
        && ep.host_kind == EndpointHostKind::Tailnet
    {
        if !next_ts_routing {
            return Err(RoutingUpdateError {
                status: 400,
                error: "tailscale_routing_disabled",
                message: "Enable Tailscale proxy routing before configuring a Tailscale CLI proxy endpoint.".to_owned(),
            });
        }
        if tailscale.state != TailscaleState::Running {
            return Err(RoutingUpdateError {
                status: 409,
                error: "tailscale_unavailable",
                message: "Tailscale must be running to configure a Tailscale CLI proxy endpoint."
                    .to_owned(),
            });
        }
    }
    let next_endpoint_value = if endpoint_updated {
        Some(validated_new_endpoint.map(|ep| ep.canonical_url))
    } else {
        None
    };
    store
        .update(|s| {
            s.tailscale_proxy_routing = next_ts_routing;
            s.cli_proxy_enabled = next_cli_enabled;
            if let Some(ep) = next_endpoint_value {
                s.cli_proxy_endpoint = ep;
            }
        })
        .map_err(|message| RoutingUpdateError {
            status: 409,
            error: "settings_frozen",
            message,
        })
}
