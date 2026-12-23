//! Keeps content read through a Google Workspace connector out of automatic long-term memory.
//!
//! The connector service holds the marked threads
//! ([goat2_host_ports::connectors::provenance::private_output]). The gateway marks a thread before a
//! request leaves. Here the actor marks it from the engine's own tool items, follows the links between
//! threads when a run ends, and leaves the answer out of the memory digest.

use goat2_contracts::McpServerConfig;
use goat2_host_ports::connectors::provenance::private_output::{
    is_google_workspace_source, names_google_workspace_tool,
};

use super::*;

impl Host {
    /// Marks `to` when `from` holds private connector content and is about to hand some over.
    pub fn carry_private_output(&self, from: &ThreadId, to: &ThreadId) {
        if let Some(svc) = self.inner.mcp.connectors()
            && svc.has_private_output(from.as_str())
        {
            svc.mark_private_output([to.as_str()]);
        }
    }

    /// Marks `reader` when a tool result it is about to get names a thread that is marked.
    pub fn note_private_output_read(&self, reader: &ThreadId, value: &serde_json::Value) {
        if let Some(svc) = self.inner.mcp.connectors()
            && svc.names_private_output(value, reader.as_str())
        {
            svc.mark_private_output([reader.as_str()]);
        }
    }
}

impl Actor {
    /// Marks the thread when an engine reports a Google Workspace tool, GOAT's or the engine's own.
    pub(super) fn note_private_tool(&self, item: &TurnItem) {
        let TurnItemBody::DynamicTool {
            tool_name: Some(tool),
            ..
        } = &item.body
        else {
            return;
        };
        let Some(svc) = self.host.inner.mcp.connectors() else {
            return;
        };
        let configured = || {
            let settings = self.host.inner.settings.get();
            settings.mcp_servers.iter().any(|(name, server)| {
                matches!(server, McpServerConfig::Http { url, .. }
                    if is_google_workspace_source(name, Some(url), None))
                    // Engines see it as `<name>_goat`.
                    && [&crate::mcp_servers::goat_mcp_provider_name(name), name]
                        .into_iter()
                        .any(|seen| crate::diagnostics::mcp_telemetry::names_server(tool, seen))
            })
        };
        if names_google_workspace_tool(tool) || configured() {
            svc.mark_private_output([self.id.as_str()]);
        }
    }

    /// Whether the ending run's answer may repeat private connector content: this thread or one
    /// linked to it is marked, or the marks are not available. Also marks this thread and the ones
    /// its report goes to, so the answer holds after a linked thread is deleted.
    pub(super) fn settle_private_output(&self) -> bool {
        let Some(svc) = self.host.inner.mcp.connectors() else {
            return true;
        };
        let store = &self.host.inner.store;
        let private = svc.has_linked_private_output(self.id.as_str(), || {
            let mut links = Vec::new();
            store.any_card(&mut |card| {
                links.extend(linked(card).map(|to| (card.id.as_str().to_owned(), to)));
                false
            });
            links
        });
        if private && let Some(card) = store.card(&self.id) {
            let reports_to: Vec<String> = linked(&card).collect();
            svc.mark_private_output(
                std::iter::once(self.id.as_str()).chain(reports_to.iter().map(String::as_str)),
            );
        }
        private
    }
}

/// The threads a card names as its parent, launcher, fork source and side chat owner. Content moves
/// both ways over each: tasks and history down, results and merge-backs up.
fn linked(card: &ThreadCard) -> impl Iterator<Item = String> + use<> {
    [
        card.parent
            .as_ref()
            .map(|p| p.thread_id.as_str().to_owned()),
        card.launched_by
            .as_ref()
            .map(|l| l.thread_id.as_str().to_owned()),
        card.forked_from
            .as_ref()
            .map(|f| f.thread_id.as_str().to_owned()),
        card.side_chat_of.as_ref().map(|t| t.as_str().to_owned()),
    ]
    .into_iter()
    .flatten()
}
