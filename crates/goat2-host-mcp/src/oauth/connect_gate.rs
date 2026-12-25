//! Connecting a Google Workspace app: refused until a person agreed that its data may go to an AI set
//! up here, and that agreement ends when the app is disconnected.

use std::collections::BTreeSet;

use goat2_host_ports::connectors::google_ai_transfer::{
    workspace_connectors_of, workspace_connectors_of_config,
};
use goat2_host_ports::core::google_ai_transfer::TransferRefusal;

use super::McpOAuthBroker;

impl McpOAuthBroker {
    /// The Google Workspace connectors a configured server stands for, whatever it is called.
    fn workspace_connectors(&self, server: &str) -> BTreeSet<String> {
        let preset = self
            .connectors_service()
            .and_then(|svc| svc.registry.get(server))
            .and_then(|record| record.catalog_preset_id);
        let preset = preset.as_deref();
        let settings = self.settings.get();
        let found = match settings.mcp_servers.get(server) {
            Some(config) => workspace_connectors_of_config(server, preset, config),
            None => workspace_connectors_of(server, preset, None),
        };
        found.into_iter().map(str::to_owned).collect()
    }

    /// Why nobody may sign in to this server now. None for any server that is not Google Workspace.
    pub(super) fn workspace_connect_refusal(&self, server: &str) -> Option<TransferRefusal> {
        let connectors = self.workspace_connectors(server);
        if connectors.is_empty() {
            return None;
        }
        let scope = self.scope.read().unwrap_or_else(|e| e.into_inner()).clone();
        scope.map_or(Some(TransferRefusal::Unavailable), |scope| {
            scope.connect_refusal(&connectors)
        })
    }

    /// The person disconnects this server. Call it while the server is still configured.
    pub fn forget_transfer_consent(&self, server: &str) -> Result<(), String> {
        let connectors = self.workspace_connectors(server);
        if connectors.is_empty() {
            return Ok(());
        }
        let Some(svc) = self.connectors_service() else {
            return if self.connectors_init_failed() {
                Err("the connector service is not available".to_owned())
            } else {
                Ok(())
            };
        };
        svc.transfer_consents
            .forget_consents(&connectors)
            .map_err(|e| e.to_string())?;
        let scope = self.scope.read().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(scope) = scope {
            scope.transfer_consent_withdrawn();
        }
        Ok(())
    }
}
