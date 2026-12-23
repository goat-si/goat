//! Which Google Workspace connectors' data a thread holds. The set lives in the thread's own log, only
//! grows, and is written before the data arrives.

use std::collections::BTreeSet;

use goat2_contracts::{GoogleWorkspaceData, LogEvent, ThreadId};
use goat2_host_ports::connectors::google_ai_transfer::{
    KnownServers, connectors_in_line, workspace_connectors_of,
};

use super::Host;

/// The set could not be read or saved. Callers refuse the transfer, never assume it is clean.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaintUnavailable;

pub type WorkspaceSet = BTreeSet<String>;

impl Host {
    /// The connectors whose data the thread holds. A thread older than the recorded set is looked
    /// through once, with the threads its content came from, and the answer is saved. Reads files:
    /// call it off the async threads when the thread may be old.
    pub fn workspace_data_of(&self, id: &ThreadId) -> Result<WorkspaceSet, TaintUnavailable> {
        let fold = self.inner.store.fold(id).ok_or(TaintUnavailable)?;
        if let Some(known) = fold.google_workspace_connectors {
            return Ok(known.into_iter().collect());
        }
        let found = self.scan_workspace_data(id)?;
        self.append(
            id,
            vec![LogEvent::GoogleWorkspaceData(GoogleWorkspaceData {
                connectors: found.iter().cloned().collect(),
                history_checked: true,
            })],
        )
        .map_err(|_| TaintUnavailable)?;
        Ok(found)
    }

    /// Records that data of these connectors is about to enter the thread. Nothing may be delivered
    /// when this fails.
    pub fn note_workspace_data(
        &self,
        id: &ThreadId,
        incoming: &WorkspaceSet,
    ) -> Result<(), TaintUnavailable> {
        let known = self.workspace_data_of(id)?;
        if incoming.is_subset(&known) {
            return Ok(());
        }
        self.append(
            id,
            vec![LogEvent::GoogleWorkspaceData(GoogleWorkspaceData {
                connectors: incoming.iter().cloned().collect(),
                history_checked: false,
            })],
        )
        .map(|_| ())
        .map_err(|_| TaintUnavailable)
    }

    /// The starting set of a thread made from these threads. Empty for a thread made from none.
    pub(crate) fn inherited_workspace_data<'a>(
        &self,
        sources: impl IntoIterator<Item = &'a ThreadId>,
    ) -> Result<Vec<String>, TaintUnavailable> {
        let mut set = WorkspaceSet::new();
        for source in sources {
            // A source on another machine, or deleted, has no log here to read.
            if self
                .inner
                .store
                .card(source)
                .is_some_and(|c| c.machine.is_none())
            {
                set.extend(self.workspace_data_of(source)?);
            }
        }
        Ok(set.into_iter().collect())
    }

    fn scan_workspace_data(&self, id: &ThreadId) -> Result<WorkspaceSet, TaintUnavailable> {
        let known = self.known_workspace_servers();
        let mut found = WorkspaceSet::new();
        let mut seen = BTreeSet::new();
        let mut waiting = vec![id.clone()];
        while let Some(id) = waiting.pop() {
            if !seen.insert(id.as_str().to_owned()) {
                continue;
            }
            let Some(card) = self.inner.store.card(&id) else {
                continue;
            };
            let recorded = self
                .inner
                .store
                .fold(&id)
                .and_then(|fold| fold.google_workspace_connectors);
            if let Some(recorded) = recorded {
                found.extend(recorded);
                continue;
            }
            let lines = self
                .inner
                .store
                .read_after(&id, 0)
                .map_err(|_| TaintUnavailable)?;
            for line in &lines {
                found.extend(connectors_in_line(line, &known));
                // Content that came from another thread leaves no tool call here.
                match &line.event {
                    LogEvent::ChildReported(report) => {
                        waiting.push(report.child_thread_id.clone());
                    }
                    LogEvent::InputAccepted(input) => {
                        waiting.extend(input.sender_thread_id.clone());
                    }
                    _ => {}
                }
            }
            waiting.extend(card.forked_from.map(|from| from.thread_id));
            waiting.extend(card.side_chat_of);
            waiting.extend(card.parent.map(|parent| parent.thread_id));
        }
        Ok(found)
    }

    /// Configured servers that point at Google Workspace, whatever they are called.
    pub(crate) fn known_workspace_servers(&self) -> KnownServers {
        let connectors = self.inner.mcp.connectors();
        self.settings_store()
            .get()
            .mcp_servers
            .iter()
            .filter_map(|(name, config)| {
                let url = match config {
                    goat2_contracts::McpServerConfig::Http { url, .. } => Some(url.as_str()),
                    goat2_contracts::McpServerConfig::Stdio { .. } => None,
                };
                let preset = connectors
                    .and_then(|svc| svc.registry.get(name))
                    .and_then(|record| record.catalog_preset_id);
                let set = workspace_connectors_of(name, preset.as_deref(), url);
                (!set.is_empty()).then(|| (name.clone(), set))
            })
            .collect()
    }
}

#[cfg(test)]
#[path = "workspace_taint_tests.rs"]
mod tests;
