//! The host's scope check for the MCP OAuth gateway (W4-5): a thread may use an OAuth-connected
//! server only while its capability ceiling includes personal vaults (as for every external MCP
//! server) and, for a bot's thread, only when the bot's `tools.mcpServers` allowlist names the
//! server. An orphaned bot's thread is refused. The broker asks at session start and on every
//! gateway call.

use std::sync::{Arc, Weak};

use goat2_contracts::{BotToolAllowlist, ThreadId};
use goat2_host_mcp::oauth::McpOAuthScope;

use super::actor::{OwningBotResolution, resolve_owning_bot_status};
use super::{Host, Inner};

struct HostOAuthScope(Weak<Inner>);

impl McpOAuthScope for HostOAuthScope {
    fn allows(&self, thread_id: &str, server: &str) -> bool {
        let Some(inner) = self.0.upgrade() else {
            return false;
        };
        let host = Host { inner };
        let id = ThreadId::from(thread_id);
        let Some(card) = host.inner.store.card(&id) else {
            return false;
        };
        if !crate::bot::capabilities::effective_thread_capabilities(&host, &id).personal_vaults {
            return false;
        }
        match resolve_owning_bot_status(&host, &card) {
            OwningBotResolution::NotABot => true,
            OwningBotResolution::OrphanedBot => false,
            OwningBotResolution::Found(bot) => match bot.tools.as_ref().map(|t| &t.mcp_servers) {
                None | Some(BotToolAllowlist::All(_)) => true,
                Some(BotToolAllowlist::Only(names)) => {
                    let provider = crate::mcp_servers::goat_mcp_provider_name(server);
                    names.iter().any(|n| n == server || *n == provider)
                }
            },
        }
    }
}

/// Installs the scope check on the host's broker (no-op when the broker did not open).
pub(super) fn install(host: &Host) {
    if let Some(broker) = host.inner.mcp.oauth() {
        broker.set_scope(Arc::new(HostOAuthScope(Arc::downgrade(&host.inner))));
    }
}
