//! Keeps content read through a Google Workspace connector out of automatic long-term memory.
//!
//! The connector service holds the marked threads
//! ([goat2_host_ports::connectors::provenance::private_output]). The gateway marks a thread before a
//! request leaves. Here the actor marks it from the engine's own tool items, follows the links between
//! threads when a run ends, and leaves the answer out of the memory digest.

use goat2_contracts::McpServerConfig;
use goat2_host_ports::connectors::provenance::private_output::{
    PrivateOutputStatus, is_google_workspace_source, names_google_workspace_tool,
};

use super::*;

/// Matches Codex (`<server>.<tool>`), Claude (`mcp__<server>__<tool>`), Gemini
/// (`mcp_<server>_<tool>`), and OpenCode (`<server>_<tool>`, including hyphen-to-underscore
/// server sanitization).
fn names_configured_server(tool_name: &str, server: &str) -> bool {
    if server.is_empty() {
        return false;
    }
    let opencode_matches = |prefix: &str| {
        tool_name
            .strip_prefix(prefix)
            .and_then(|rest| rest.strip_prefix('_'))
            .is_some_and(|tool| !tool.is_empty())
    };
    if crate::diagnostics::mcp_telemetry::names_server(tool_name, server)
        || opencode_matches(server)
    {
        return true;
    }
    if server.contains('-') {
        let underscored = server.replace('-', "_");
        return opencode_matches(&underscored);
    }
    false
}

impl Host {
    fn thread_links(&self) -> Vec<(String, String)> {
        let mut links = Vec::new();
        self.inner.store.any_card(&mut |card| {
            links.extend(linked(card).map(|to| (card.id.as_str().to_owned(), to)));
            false
        });
        links
    }

    fn linked_private_output_status(&self, thread: &ThreadId) -> PrivateOutputStatus {
        let Some(svc) = self.inner.mcp.connectors() else {
            return PrivateOutputStatus::Unreadable;
        };
        svc.linked_private_output_status(thread.as_str(), || self.thread_links())
    }

    /// Marks `from` and `to` when `from` (directly or through a linked parent/side-chat/fork)
    /// holds confirmed private connector content and is about to hand some over. While the mark
    /// file is temporarily unreadable, records bounded pending edges to replay on recovery.
    pub fn carry_private_output(&self, from: &ThreadId, to: &ThreadId) {
        let Some(svc) = self.inner.mcp.connectors() else {
            return;
        };
        match self.linked_private_output_status(from) {
            PrivateOutputStatus::Marked => {
                svc.mark_private_output([from.as_str(), to.as_str()]);
            }
            PrivateOutputStatus::Unreadable => {
                let near = adjacency(self.thread_links());
                let mut edges = vec![(from.as_str().to_owned(), to.as_str().to_owned())];
                for rel in connected_component(from.as_str(), &near) {
                    edges.push((rel, from.as_str().to_owned()));
                }
                svc.record_pending_private_output_edges(
                    edges.iter().map(|(a, b)| (a.as_str(), b.as_str())),
                );
            }
            PrivateOutputStatus::Clean => {}
        }
    }

    /// Marks `reader` when a tool result it is about to get names a thread that is directly or
    /// transitively linked to a marked thread. While the mark file is temporarily unreadable,
    /// records bounded pending edges from every known thread named in `value` to `reader`.
    pub fn note_private_output_read(&self, reader: &ThreadId, value: &serde_json::Value) {
        let Some(svc) = self.inner.mcp.connectors() else {
            return;
        };
        match svc.linked_names_private_output_status(value, reader.as_str(), || self.thread_links())
        {
            PrivateOutputStatus::Marked => {
                svc.mark_private_output([reader.as_str()]);
            }
            PrivateOutputStatus::Unreadable => {
                let mut known = std::collections::BTreeSet::new();
                let mut links = Vec::new();
                self.inner.store.any_card(&mut |card| {
                    let id = card.id.as_str().to_owned();
                    known.insert(id.clone());
                    for to in linked(card) {
                        known.insert(to.clone());
                        links.push((id.clone(), to));
                    }
                    false
                });
                let mut named = std::collections::BTreeSet::new();
                collect_known_thread_ids(value, reader.as_str(), &known, &mut named);
                if named.is_empty() {
                    return;
                }
                let near = adjacency(links);
                let mut edges = Vec::new();
                for src in named {
                    for rel in connected_component(&src, &near) {
                        edges.push((rel, src.clone()));
                    }
                    edges.push((src, reader.as_str().to_owned()));
                }
                svc.record_pending_private_output_edges(
                    edges.iter().map(|(a, b)| (a.as_str(), b.as_str())),
                );
            }
            PrivateOutputStatus::Clean => {}
        }
    }
}

fn adjacency(links: Vec<(String, String)>) -> std::collections::HashMap<String, Vec<String>> {
    let mut near: std::collections::HashMap<String, Vec<String>> = Default::default();
    for (a, b) in links {
        near.entry(a.clone()).or_default().push(b.clone());
        near.entry(b).or_default().push(a);
    }
    near
}

fn connected_component(
    seed: &str,
    near: &std::collections::HashMap<String, Vec<String>>,
) -> Vec<String> {
    let mut seen = std::collections::BTreeSet::from([seed.to_owned()]);
    let mut open = vec![seed.to_owned()];
    let mut others = Vec::new();
    while let Some(current) = open.pop() {
        if let Some(neighbors) = near.get(&current) {
            for next in neighbors {
                if seen.insert(next.clone()) {
                    others.push(next.clone());
                    open.push(next.clone());
                }
            }
        }
    }
    others
}

fn collect_known_thread_ids(
    value: &serde_json::Value,
    except: &str,
    known: &std::collections::BTreeSet<String>,
    out: &mut std::collections::BTreeSet<String>,
) {
    match value {
        serde_json::Value::String(text) if text != except && known.contains(text) => {
            out.insert(text.clone());
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_known_thread_ids(item, except, known, out);
            }
        }
        serde_json::Value::Object(fields) => {
            for item in fields.values() {
                collect_known_thread_ids(item, except, known, out);
            }
        }
        _ => {}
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
                    // Engines see it as `<name>_goat` (or `<name>` / OpenCode `<name>_goat_<tool>`).
                    && [&crate::mcp_servers::goat_mcp_provider_name(name), name]
                        .into_iter()
                        .any(|seen| names_configured_server(tool, seen))
            })
        };
        if names_google_workspace_tool(tool) || configured() {
            svc.mark_private_output([self.id.as_str()]);
        }
    }

    /// Whether the ending run's answer may repeat private connector content: this thread or one
    /// linked to it is marked, or the marks are not available. Persists marks for this thread and
    /// the ones its report goes to only on a confirmed mark (never on a transient read error).
    pub(super) fn settle_private_output(&self) -> bool {
        let status = self.host.linked_private_output_status(&self.id);
        if status.is_confirmed_mark()
            && let Some(svc) = self.host.inner.mcp.connectors()
            && let Some(card) = self.host.inner.store.card(&self.id)
        {
            let reports_to: Vec<String> = linked(&card).collect();
            svc.mark_private_output(
                std::iter::once(self.id.as_str()).chain(reports_to.iter().map(String::as_str)),
            );
        }
        status.blocks_memory()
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
