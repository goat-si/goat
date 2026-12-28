//! What moving webhooks between two computers needs from each of them.

#[cfg(test)]
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use goat2_host_core::gateway::store::GatewayStore;

use super::{
    ExportJournal, ExportJournalState, LivePenWebhookRelayControl, NodeSigner, PeerKeys,
    TransferError, WebhookRelayControl, live::now_ms, log_recovery, recovery,
};

#[derive(Clone)]
pub(in crate::bot::auto_hub) struct MovePorts {
    pub(in crate::bot::auto_hub) gateway: Arc<GatewayStore>,
    pub(in crate::bot::auto_hub) relay: Arc<dyn WebhookRelayControl + Send + Sync>,
    pub(in crate::bot::auto_hub) signer: Arc<dyn NodeSigner + Send + Sync>,
    pub(in crate::bot::auto_hub) keys: Arc<dyn PeerKeys + Send + Sync>,
    pub(in crate::bot::auto_hub) control: Option<LivePenWebhookRelayControl>,
    /// Tests: the Pen id of each device, which in production comes from the mesh.
    #[cfg(test)]
    pub(in crate::bot::auto_hub) pen_ids: BTreeMap<String, String>,
}

impl std::fmt::Debug for MovePorts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MovePorts").finish_non_exhaustive()
    }
}

impl MovePorts {
    pub(super) fn live(control: &LivePenWebhookRelayControl, gateway: Arc<GatewayStore>) -> Self {
        MovePorts {
            gateway,
            relay: Arc::new(control.clone()),
            signer: control.identity(),
            keys: control.identity(),
            control: Some(control.clone()),
            #[cfg(test)]
            pen_ids: BTreeMap::new(),
        }
    }

    pub(super) fn control(&self) -> Option<LivePenWebhookRelayControl> {
        self.control.clone()
    }

    /// Finish or undo what the relay already decided. Blocking.
    pub(in crate::bot::auto_hub) fn recover(&self, data_dir: &Path) {
        log_recovery(recovery::recover_with(
            data_dir,
            &self.gateway,
            &*self.relay,
            &*self.signer,
            &*self.keys,
            now_ms(),
        ));
    }

    /// How long the owner lets relays keep a webhook's deliveries, which moves with it.
    pub(in crate::bot::auto_hub) fn offline_ttl(&self, webhook_id: &str) -> Option<u32> {
        self.control.as_ref().map(|c| c.offline_ttl(webhook_id))
    }

    pub(in crate::bot::auto_hub) fn set_offline_ttl(
        &self,
        webhook_id: &str,
        ttl_secs: Option<u32>,
    ) -> Result<(), TransferError> {
        match (&self.control, ttl_secs) {
            (Some(control), Some(ttl_secs)) => control.set_offline_ttl(webhook_id, ttl_secs),
            _ => Ok(()),
        }
    }
}

/// A webhook that is on its way from this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::bot::auto_hub) struct OpenExport {
    pub(in crate::bot::auto_hub) transfer_id: String,
    pub(in crate::bot::auto_hub) webhook_id: String,
    pub(in crate::bot::auto_hub) target: String,
}

pub(in crate::bot::auto_hub) fn open_exports(
    data_dir: &Path,
) -> Result<Vec<OpenExport>, TransferError> {
    let journals = ExportJournal::list(data_dir)?;
    Ok(journals
        .into_iter()
        .filter(|j| {
            !matches!(
                j.state,
                ExportJournalState::Retired | ExportJournalState::Aborted
            )
        })
        .map(|j| OpenExport {
            transfer_id: j.transfer_id,
            webhook_id: j.webhook_id,
            target: j.target_hub_node_id,
        })
        .collect())
}
