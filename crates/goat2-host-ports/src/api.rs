//! The host's internal API: what the MCP and WebSocket modules call, implemented by the core.
//!
//! Keeping this seam narrow lets `mcp/` and `ws/` be built and tested against a test double,
//! and lets the core change without touching the transports.
//!
//! The data types (arguments, envelope, commands, live updates) live in goat2-host-api (PART_HOT
//! Wave 0b) and are re-exported here, so `crate::api::...` and `goat2_host::api::...` keep
//! resolving. WsHost and McpHost moved here from goat2-host (PART_HOT Wave 2 W2-ports).

pub use goat2_host_api::*;

mod mcp_host;
mod types;
mod ws_host;
mod ws_host_vault;

pub use mcp_host::McpHost;
pub use types::{
    ArtifactUpdate, ChannelOAuthCallbackApi, ChannelOAuthCallbackError, ChannelOAuthCallbackQuery,
    DismissReceiver, HostDiagnosticsArgs, HtmlRenderArgs, MediaCallerContext, OrchestrationUi,
    RemoteThreadView, STORAGE_CLEAN_MAX_ITEMS, SealedSender, StorageCleanArgs, StorageCleanItemArg,
    StorageCleanupRunWatch, StorageUsageArgs, TransferCommandError, TransferStates, UsageWatch,
    WorkspaceMarkError, thread_groups_not_served,
};
pub use ws_host::WsHost;
