//! A host's outbound webhook service (B-07): the slot the host's event sources feed. It is empty
//! until [OutboundWebhooks::start] (production) or [OutboundWebhooks::install] (isolated
//! harnesses), and every feed is a no-op while it is empty or no subscription is enabled.
//!
//! Event sources: the host's live publish path ([OutboundWebhooks::noted], never replays), the
//! scheduler's accepted firings ([OutboundWebhooks::routine_fired]) and the board effect hub
//! ([OutboundWebhooks::board_post]). Free text goes through the host's approval value redactor.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use goat2_contracts::{BoardEvent, LogLine, ThreadCard, ThreadId};
use tokio::sync::mpsc;

use super::dispatcher::system_clock;
use super::{
    DispatcherConfig, NetGuard, OutboundEvent, OutboundEventBus, OutboundWebhookDispatcher,
    OutboundWebhookStore, RoutineFiring, board_alert_event, events_for_log_lines,
    routine_fired_event,
};
use crate::secrets::approval_values::ApprovalValues;
use crate::secrets::store::FileSecretStore;

/// The delivery log's file under the data dir.
pub const OUTBOUND_WEBHOOKS_DB: &str = "outbound_webhooks.sqlite";

/// One host's outbound webhooks.
#[derive(Default)]
pub struct OutboundWebhooks {
    installed: OnceLock<(Arc<OutboundWebhookDispatcher>, Arc<ApprovalValues>)>,
}

impl std::fmt::Debug for OutboundWebhooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutboundWebhooks")
            .field("installed", &self.installed.get().is_some())
            .finish()
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

impl OutboundWebhooks {
    /// Production: opens `<data_dir>/outbound_webhooks.sqlite` (URL and secret in
    /// `<data_dir>/secrets`) with the strict [NetGuard] and the system clock, and starts the worker.
    pub fn start(
        &self,
        data_dir: &Path,
        values: &Arc<ApprovalValues>,
    ) -> Result<Arc<OutboundWebhookDispatcher>, String> {
        let secrets = FileSecretStore::open(data_dir.join("secrets"))
            .map_err(|e| format!("outbound webhooks: {}", e.kind()))?;
        let store =
            OutboundWebhookStore::open(data_dir.join(OUTBOUND_WEBHOOKS_DB), Arc::new(secrets))
                .map_err(|e| format!("outbound webhooks: {}", e.kind()))?;
        let (dispatcher, rx) = OutboundWebhookDispatcher::new(
            Arc::new(store),
            NetGuard::strict(),
            system_clock(),
            DispatcherConfig::default(),
        )
        .map_err(|e| format!("outbound webhooks: {}", e.code()))?;
        self.install(Arc::clone(&dispatcher), rx, Arc::clone(values))?;
        Ok(dispatcher)
    }

    /// Installs `dispatcher` and starts its worker on `rx`; one per host.
    pub fn install(
        &self,
        dispatcher: Arc<OutboundWebhookDispatcher>,
        rx: mpsc::Receiver<OutboundEvent>,
        values: Arc<ApprovalValues>,
    ) -> Result<(), String> {
        self.installed
            .set((Arc::clone(&dispatcher), values))
            .map_err(|_| "outbound webhooks already installed".to_owned())?;
        dispatcher.spawn(rx);
        Ok(())
    }

    /// The installed service.
    pub fn dispatcher(&self) -> Option<&Arc<OutboundWebhookDispatcher>> {
        self.installed.get().map(|(dispatcher, _)| dispatcher)
    }

    /// The installed service's bus.
    pub fn bus(&self) -> Option<&OutboundEventBus> {
        self.dispatcher().map(|dispatcher| dispatcher.bus())
    }

    fn active(&self) -> Option<(&OutboundEventBus, &ApprovalValues)> {
        self.installed
            .get()
            .filter(|(dispatcher, _)| dispatcher.bus().is_active())
            .map(|(dispatcher, values)| (dispatcher.bus(), values.as_ref()))
    }

    /// Run and approval events in a live batch of one thread's log lines.
    pub fn noted(&self, id: &ThreadId, card: &ThreadCard, lines: &[LogLine]) {
        if let Some((bus, values)) = self.active() {
            for event in events_for_log_lines(id, card, lines, now_ms(), &|t| values.redact(t)) {
                bus.publish(event);
            }
        }
    }

    /// `routine.fired` for a firing that reached its thread.
    pub fn routine_fired(&self, firing: RoutineFiring<'_>) {
        if let Some((bus, values)) = self.active() {
            bus.publish(routine_fired_event(firing, now_ms(), &|t| values.redact(t)));
        }
    }

    /// `board.alert` for a new escalating board post (a replayed post sends nothing).
    pub fn board_post(&self, event: &BoardEvent, replayed: bool) {
        if replayed {
            return;
        }
        if let Some((bus, values)) = self.active()
            && let Some(event) = board_alert_event(event, now_ms(), &|t| values.redact(t))
        {
            bus.publish(event);
        }
    }

    /// Host shutdown: stops the worker and waits for it (see
    /// [OutboundWebhookDispatcher::shutdown]).
    pub async fn shutdown(&self) {
        if let Some(dispatcher) = self.dispatcher() {
            dispatcher.shutdown().await;
        }
    }
}
