//! Fleet > Routing for another Pen-linked machine (`fleet_routing`): what the home window asks that
//! machine's routing (`/api/fleet/runtime-status`, `/api/fleet/routing-settings`) and its Remote MCP
//! Connect (`/api/fleet/remote-mcp/*`). Each request is what the local route of the same name does.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// One Fleet > Routing step on the machine named by the frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum FleetRoutingRequest {
    /// Remote MCP Connect status and its client tokens (`GET /api/fleet/remote-mcp/status`).
    RemoteMcpStatus,
    /// Turn Remote MCP Connect on or off, or change its default scope
    /// (`POST /api/fleet/remote-mcp/settings`).
    RemoteMcpSettings {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        enabled: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(length(min = 1, max = 64))]
        default_scope: Option<String>,
    },
    /// Create one client token (`POST /api/fleet/remote-mcp/grants`). The answer carries the token
    /// once, for the person to paste into their MCP client.
    RemoteMcpGrant {
        #[schemars(length(min = 1, max = 256))]
        label: String,
        #[schemars(length(min = 1, max = 64))]
        scope: String,
        ttl_days: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        confirm_autonomous: Option<bool>,
    },
    /// Revoke one client token (`POST /api/fleet/remote-mcp/revoke`).
    RemoteMcpRevoke {
        #[schemars(length(min = 1, max = 256))]
        grant_id: String,
    },
    /// Turn Remote MCP Connect off and revoke every client token
    /// (`POST /api/fleet/remote-mcp/revoke-all`).
    RemoteMcpRevokeAll,
    /// Managed relay, Tailscale, OpenCodex and CLI proxy status (`GET /api/fleet/runtime-status`).
    RuntimeStatus,
    /// Tailscale proxy routing, the CLI proxy switch and its endpoint
    /// (`POST /api/fleet/routing-settings`). An empty `cliProxyEndpoint` clears it; the endpoint is
    /// checked there, fail-closed (loopback or Tailscale only).
    RoutingSettings {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        tailscale_proxy_routing: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        cli_proxy_enabled: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(length(max = 256))]
        cli_proxy_endpoint: Option<String>,
    },
}

impl FleetRoutingRequest {
    /// True for every step except reading a status.
    pub fn changes_setup(&self) -> bool {
        !matches!(self, Self::RemoteMcpStatus | Self::RuntimeStatus)
    }
}
