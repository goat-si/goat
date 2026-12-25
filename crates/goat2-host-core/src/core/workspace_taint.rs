//! Which Google Workspace connectors' data a thread holds. The set lives in the thread's own log, only
//! grows, and is written before the data arrives.

use goat2_contracts::{ThreadId, TurnItem};
use goat2_host_ports::connectors::google_ai_transfer::{
    KnownServers, WORKSPACE_CONNECTORS, unchecked_connectors_in_item,
};
pub use goat2_host_ports::core::google_ai_transfer::{TaintUnavailable, WorkspaceSet};
use goat2_host_ports::core::google_ai_transfer::{
    known_workspace_servers, scan_workspace_data, workspace_data_event,
};

use super::Host;

impl Host {
    /// The connectors whose data the thread holds. A thread older than the recorded set is looked
    /// through once, with the threads its content came from, and the answer is saved. Reads files:
    /// call it off the async threads when the thread may be old.
    pub fn workspace_data_of(&self, id: &ThreadId) -> Result<WorkspaceSet, TaintUnavailable> {
        let Some(fold) = self.inner.store.fold(id) else {
            return self.left_workspace_data(id).ok_or(TaintUnavailable);
        };
        if let Some(known) = fold.google_workspace_connectors {
            return Ok(known.into_iter().collect());
        }
        let store = self.inner.store.as_ref();
        let connectors = self.inner.mcp.connectors().map(AsRef::as_ref);
        let found = scan_workspace_data(store, &self.known_workspace_servers(), connectors, id)?;
        self.append(id, vec![workspace_data_event(&found, true)])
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
        self.append(id, vec![workspace_data_event(incoming, false)])
            .map_err(|_| TaintUnavailable)?;
        if let Some(svc) = self.inner.mcp.connectors() {
            svc.transfer_consents.note_change();
        }
        Ok(())
    }

    /// Marks the thread when an engine reports a Google Workspace tool of a server it loaded itself.
    /// The answer may already be in the session, so this only protects what follows.
    pub(crate) fn note_workspace_item(&self, id: &ThreadId, item: &TurnItem) {
        let found = unchecked_connectors_in_item(item, &self.known_workspace_servers());
        if !found.is_empty()
            && goat2_thread_store::off_async_workers(|| self.note_workspace_data(id, &found))
                .is_err()
        {
            tracing::warn!(thread = %id, "Google Workspace data of a tool call was not recorded");
        }
    }

    /// The starting set of a thread made from these threads. Empty for a thread made from none.
    pub(crate) fn inherited_workspace_data<'a>(
        &self,
        sources: impl IntoIterator<Item = &'a ThreadId>,
    ) -> Result<Vec<String>, TaintUnavailable> {
        let mut set = WorkspaceSet::new();
        for source in sources {
            // A source on another machine has no log here to read.
            match self.inner.store.card(source) {
                Some(card) if card.machine.is_some() => {}
                Some(_) => set.extend(self.workspace_data_of(source)?),
                None => set.extend(self.left_workspace_data(source).unwrap_or_default()),
            }
        }
        Ok(set.into_iter().collect())
    }

    /// What a deleted chat, or an artifact without its chat, held. None when nothing is known of it.
    pub(crate) fn left_workspace_data(&self, id: &ThreadId) -> Option<WorkspaceSet> {
        let left = (self.inner.mcp.connectors()?.transfer_consents).left_behind(id.as_str());
        (!left.is_empty()).then_some(left)
    }

    /// Keeps the chat's set for what outlives it, before it is deleted. One that cannot be looked
    /// through counts as holding everything, so a damaged chat can still be deleted.
    pub(crate) fn leave_workspace_data(
        &self,
        id: &ThreadId,
        held: Result<WorkspaceSet, TaintUnavailable>,
    ) -> Result<(), TaintUnavailable> {
        let all = || WORKSPACE_CONNECTORS.map(str::to_owned).into();
        let held = held.unwrap_or_else(|_| all());
        if held.is_empty() {
            return Ok(());
        }
        let svc = self.inner.mcp.connectors().ok_or(TaintUnavailable)?;
        (svc.transfer_consents.note_left_behind(id.as_str(), &held)).map_err(|_| TaintUnavailable)
    }

    /// Configured servers that point at Google Workspace, whatever they are called.
    pub(crate) fn known_workspace_servers(&self) -> KnownServers {
        known_workspace_servers(
            &self.settings_store().get(),
            self.inner.mcp.connectors().map(AsRef::as_ref),
        )
    }
}

#[cfg(test)]
#[path = "workspace_taint_tests.rs"]
mod tests;
