//! This host's side of the rules for Google Workspace data in its chats
//! ([goat2_host_ports::core::workspace_data]).

use goat2_contracts::{HostSettings, LogEvent, ModelSelection, ThreadCursor, ThreadId};
use goat2_host_ports::connectors::ConnectorService;
pub use goat2_host_ports::core::google_ai_transfer::{TaintUnavailable, WorkspaceSet};
use goat2_host_ports::core::workspace_data::WorkspaceData;

use super::Host;
use super::google_ai_transfer::TransferRefusal;
use crate::store::{StoreResult, ThreadStore};

impl WorkspaceData for Host {
    fn threads(&self) -> &dyn ThreadStore {
        self.inner.store.as_ref()
    }
    fn connector_service(&self) -> Option<&ConnectorService> {
        self.inner.mcp.connectors().map(AsRef::as_ref)
    }
    fn host_settings(&self) -> HostSettings {
        self.settings_store().get()
    }
    fn write_lines(&self, id: &ThreadId, lines: Vec<LogEvent>) -> StoreResult<()> {
        self.append(id, lines).map(drop)
    }
    fn write_lines_if(
        &self,
        id: &ThreadId,
        expected: &ThreadCursor,
        lines: Vec<LogEvent>,
    ) -> StoreResult<bool> {
        Ok(self.append_if(id, expected, lines)?.is_some())
    }
    fn data_refusal(
        &self,
        data: &WorkspaceSet,
        selection: &ModelSelection,
    ) -> Option<TransferRefusal> {
        self.transfer_refusal_for(data, selection)
    }
}

#[cfg(test)]
#[path = "workspace_taint_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "workspace_access_tests.rs"]
mod access_tests;
