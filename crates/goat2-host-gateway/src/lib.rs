//! GOAT 2 host: gateway and mcp_servers, moved out of goat2-host (PART_HOT Wave 1b,
//! `docs/structure/41_host_crates.md`). goat2-host re-exports both modules at their old paths
//! (`crate::gateway::...`, `crate::mcp_servers::...`); the gateway HTTP routes, which take a whole
//! `Host`, stay in the facade's `gateway/mod.rs`.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

/// External gateway primitives: read-only guest share links and authenticated inbound webhooks.
pub mod gateway {
    pub mod artifact_links;
    pub mod artifact_shares;
    pub mod bot_api;
    mod connections;
    pub mod edge;
    pub mod isolated_webhook_listener;
    pub mod outbound_webhooks;
    mod outbox;
    pub mod share_links;
    pub mod store;
    pub mod transfer;
    pub mod webhooks;

    #[cfg(test)]
    mod tests;
}
mod hmac_key;
pub mod mcp_servers;

// The old in-crate paths `crate::secrets::...` and `crate::settings::...` keep resolving.
pub(crate) use goat2_host_kit::settings;
pub(crate) use goat2_host_secrets as secrets;
