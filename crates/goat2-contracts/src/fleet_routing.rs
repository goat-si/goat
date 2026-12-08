//! Fleet > Routing for another Pen-linked machine (`fleet_routing`): what the home window asks that
//! machine's Remote MCP Connect. Each request is what the local `/api/fleet/remote-mcp/*` route of the
//! same name does.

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
}

impl FleetRoutingRequest {
    /// True for every step except reading the status.
    pub fn changes_setup(&self) -> bool {
        !matches!(self, Self::RemoteMcpStatus)
    }
}
