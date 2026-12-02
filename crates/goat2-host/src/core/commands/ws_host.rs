use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::{BotProfile, ThreadCard, ThreadId};
use serde_json::Value;
use tokio::sync::broadcast;

use crate::api::{
    CardUpdate, Command, CommandReply, CommandValue, Reason, StreamingItem, ThreadLive, WsHost,
    command_error,
};
use crate::core::Host;
use crate::store::ThreadStore;

use super::dedupe::{DedupeEntry, REFRESH_ADMISSION, digest_of};
use super::dispatch::{handle, handle_for_connection};

#[async_trait]
impl WsHost for Host {
    fn ui_token(&self) -> String {
        self.inner.opts.ui_token.clone()
    }
    fn serves_computer_use_permissions(&self) -> bool {
        crate::cua::status::serves()
    }
    fn serves_computer_use_apps(&self) -> bool {
        self.cua_desk().is_some()
    }
    fn serves_desktop_apps(&self) -> bool {
        Host::serves_desktop_apps(self)
    }
    fn overlaid_threads(&self) -> Vec<ThreadId> {
        self.fenced_threads()
    }
    fn search_index(&self) -> Option<Arc<crate::search::SearchIndex>> {
        Host::search_index(self).cloned()
    }
    fn forge(&self) -> Option<Arc<crate::forge::host::ForgeHost>> {
        Some(self.inner.forge.clone())
    }
    fn serves_forge(&self) -> bool {
        self.inner.forge.serves_forge()
    }
    fn memory(&self) -> Option<Arc<crate::memory::MemoryService>> {
        Some(self.inner.memory.clone())
    }
    fn remote_update(&self) -> Option<Arc<crate::remote_update::RemoteUpdateCoordinator>> {
        Some(self.remote_update())
    }
    fn remote_update_executor(
        &self,
    ) -> Arc<dyn crate::remote_update_dispatch::RemoteUpdateExecutor> {
        self.remote_update_executor()
    }
    fn watch_memory_status(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<goat2_contracts::MemoryStatusSnapshot>> {
        Some(self.inner.memory.watch_status())
    }
    fn peer_device_id(&self, pen_node_id: &str) -> Option<String> {
        let links = self
            .inner
            .pen_links
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()?;
        links
            .bound_members()
            .into_iter()
            .find(|(nid, _, _)| nid == pen_node_id)
            .map(|(_, dev, _)| dev)
    }
    fn files_internal_dir(&self) -> Option<std::path::PathBuf> {
        Some(self.inner.opts.data_dir.clone())
    }
    /// Lane P3-F reads (`workspace_read_file`, `workspace_asset_url`): the key is reserved with a
    /// keyed digest of the arguments, as `handoff_take_over` reserves its key, and an identical
    /// repeat runs again; nothing of the answer is cached. Admitted under the command lock (and the
    /// refresh admission lock), as every command is: a command holding the lock has either cached
    /// its key or registered it in flight before a read can look, so the two never both run on one
    /// key (lane C review on be147f7).
    #[allow(clippy::result_large_err)]
    async fn reserve_read(
        &self,
        client_request_id: &str,
        args: Value,
    ) -> Result<(), crate::api::CommandError> {
        if client_request_id.is_empty() {
            return Err(command_error(
                Reason::InvalidRequest,
                "clientRequestId is empty",
            ));
        }
        let args = digest_of(&args);
        let _admission = self.inner.command_lock.lock().await;
        let _refresh = REFRESH_ADMISSION.lock().unwrap_or_else(|e| e.into_inner());
        let conflict = || {
            Err(command_error(
                Reason::IdempotencyConflict,
                "clientRequestId was already used with different arguments",
            ))
        };
        if self
            .inner
            .in_flight
            .lock()
            .expect("in flight")
            .get(client_request_id)
            .is_some_and(|running| running.args != args)
        {
            return conflict();
        }
        let mut dedupe = self.inner.dedupe.lock().expect("dedupe");
        match dedupe.get(client_request_id) {
            Some(entry) if entry.rerun && entry.args.as_ref() == Some(&args) => Ok(()),
            Some(_) => conflict(),
            None => {
                dedupe.insert(
                    client_request_id.to_owned(),
                    DedupeEntry {
                        args: Some(args),
                        rebuilt: None,
                        reply: Ok(CommandValue::default()),
                        rerun: true,
                    },
                );
                Ok(())
            }
        }
    }

    fn store(&self) -> Arc<dyn ThreadStore> {
        self.inner.store.clone()
    }

    fn bots(&self) -> Vec<BotProfile> {
        self.inner.bots.lock().expect("bots").clone()
    }

    fn serve_card(&self, card: ThreadCard) -> ThreadCard {
        crate::bot::attention::serve(self, self.with_fence(card))
    }

    fn watch_cards(&self) -> broadcast::Receiver<CardUpdate> {
        self.inner.cards_tx.subscribe()
    }

    fn watch_thread(
        &self,
        thread_id: &ThreadId,
    ) -> (broadcast::Receiver<ThreadLive>, Vec<StreamingItem>) {
        self.watch(thread_id)
    }

    fn live_streams(
        &self,
        thread_id: &ThreadId,
        streams: &[u64],
    ) -> std::collections::HashSet<u64> {
        Host::live_streams(self, thread_id, streams)
    }

    fn running_items(&self, thread_id: &ThreadId) -> Vec<Arc<goat2_contracts::TurnItem>> {
        let order = self.publish_order(thread_id);
        let _ordered = order.lock().expect("publish order");
        self.inner
            .live
            .lock()
            .expect("live")
            .get(thread_id)
            .map(|live| live.running_items.values().cloned().collect())
            .unwrap_or_default()
    }

    fn item_is_running(&self, thread_id: &ThreadId, item: &Arc<goat2_contracts::TurnItem>) -> bool {
        // No publish-order lock: appends hold it across the store write, and this runs per live
        // frame per subscriber. A completion appended but not yet published can let one start
        // through; its item.completed line follows in the same queue and the web drops the row.
        self.inner
            .live
            .lock()
            .expect("live")
            .get(thread_id)
            .and_then(|live| live.running_items.get(&item.id))
            .is_some_and(|current| Arc::ptr_eq(current, item))
    }

    async fn command(&self, command: Command) -> CommandReply {
        handle(self, command).await
    }

    async fn command_from_connection(
        &self,
        conn_id: u64,
        conn_alive: Arc<std::sync::atomic::AtomicBool>,
        command: Command,
    ) -> CommandReply {
        handle_for_connection(self, conn_id, Some(conn_alive), command).await
    }

    fn disconnect_ui(&self, conn_id: u64) {
        if let Some(links) = self.inner.pen_links.lock().expect("pen links").clone() {
            links.disconnect_ui(conn_id);
        }
    }

    fn watch_providers(&self) -> tokio::sync::watch::Receiver<crate::providers::ProviderList> {
        self.providers_subscribe()
    }

    fn provider_handoff(&self) -> bool {
        self.inner.opts.provider_handoff
    }

    fn watch_projects(
        &self,
    ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> {
        match &self.inner.projects {
            Ok(projects) => Ok(projects.subscribe()),
            Err(reason) => Err(reason.clone()),
        }
    }

    fn watch_settings(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<goat2_contracts::HostSettings>> {
        Some(self.inner.settings.watch())
    }

    fn watch_computer_use_state(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<goat2_contracts::ComputerUseControlState>> {
        Some(self.inner.computer_use_state.subscribe())
    }

    fn watch_inbox(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<crate::core::inbox_feed::InboxState>> {
        self.inner.inbox_feed.watch()
    }

    fn watch_attention(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        Some(crate::bot::alerts::watch(self))
    }

    fn attention_after(
        &self,
        sequence: u64,
    ) -> Result<crate::api::AttentionPage, crate::bot::alerts::AlertsError> {
        // P2-E's store decides the page and its gap in one step under its lock, from its
        // recorded lost ranges (C5-22, C5-29).
        let page = crate::bot::alerts::page_after(self, sequence)?;
        Ok(crate::api::AttentionPage {
            gap: page
                .gap
                .map(|(from, to)| goat2_contracts::AttentionGap { from, to }),
            events: page.events,
        })
    }

    fn host_status(&self) -> Option<crate::api::HostStatusValue> {
        let (pressure, disk) = self.pressure().to_contract();
        let admission = self.admission();
        Some(crate::api::HostStatusValue {
            pressure,
            disk,
            admission: goat2_contracts::HostAdmission {
                running: u32::try_from(admission.running).unwrap_or(u32::MAX),
                waiting: u32::try_from(admission.waiting).unwrap_or(u32::MAX),
                // The contract lists at most 1000; waiting stays the true count.
                waiting_thread_ids: admission.held_by_pressure.into_iter().take(1000).collect(),
                max_runs: admission
                    .max_runs
                    .map(|m| u32::try_from(m).unwrap_or(u32::MAX)),
            },
            screen_relay_ready: self.inner.screen_relay.serves()
                && self.inner.screen_relay.is_attached(),
        })
    }

    fn watch_host_status(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        Some(self.watch_admission())
    }

    fn watch_storage_cleanup(
        &self,
    ) -> Option<
        tokio::sync::watch::Receiver<
            Option<Arc<goat2_contracts::storage_cleanup::StorageCleanupReport>>,
        >,
    > {
        Some(Host::watch_storage_cleanup(self))
    }

    fn this_machine(&self) -> Option<goat2_contracts::MachineRef> {
        self.inner.machine.get()?.as_ref().ok().cloned()
    }

    async fn handle_peer_rpc(
        &self,
        peer: &crate::ws::peer::Peer,
        request: crate::mcp::remote_dispatch::PeerRpcRequest,
    ) -> crate::mcp::remote_dispatch::PeerRpcResponse {
        crate::mcp::remote_dispatch::handle_peer_rpc(self, peer, request).await
    }

    fn remote_cards(&self) -> Option<Arc<goat2_mesh::remote::RemoteCards>> {
        self.inner.remote_links.get().map(|links| links.hub())
    }

    fn overflow_trigger(&self) -> Option<Arc<crate::ws::OverflowTrigger>> {
        self.inner.overflow_trigger.get().cloned()
    }

    fn phones(&self) -> Option<Arc<crate::phones::Phones>> {
        self.inner.phones.get().cloned()
    }

    fn screen_relay(&self) -> Option<Arc<crate::screen::relay::TabRelay>> {
        Some(self.inner.screen_relay.clone())
    }

    fn fleet(&self) -> Option<Result<goat2_contracts::FleetSnapshot, String>> {
        let machine = match self.inner.machine.get()? {
            Ok(machine) => machine.clone(),
            Err(reason) => return Some(Err(reason.clone())),
        };
        let status = crate::api::WsHost::host_status(self)?;
        let reading = self
            .inner
            .fleet_reading
            .lock()
            .expect("fleet reading")
            .clone();
        let sample = reading.and_then(|reading| {
            goat2_fleet::host_sample(&reading, status.pressure, status.disk, status.admission)
        });
        let mut snapshot = goat2_fleet::this_device(
            machine.clone(),
            &crate::server::version(),
            sample,
            self.fleet_work(),
        );
        // Remote mesh machines bound and tracked over Pen 2 (Bridge #1).
        if let Some(links) = self.inner.pen_links.lock().expect("pen links").clone() {
            for remote in links.fleet_machines() {
                if remote.status.machine.node_id != machine.node_id {
                    snapshot.machines.push(remote);
                }
            }
        }
        // alerts only the host knows: refused mesh hellos (R-D S16), sorted by key
        snapshot.alerts = self.inner.identity_alerts.list();
        Some(Ok(snapshot))
    }

    fn current_providers(&self) -> crate::providers::ProviderList {
        self.inner.providers.current()
    }

    fn stalled_ms_since(&self, since: std::time::Instant) -> u64 {
        self.inner.stall.stalled_ms_since(since)
    }

    fn terminals(&self) -> Option<Arc<crate::terminal::TerminalService>> {
        Some(self.inner.terminals.clone())
    }

    fn checkpoints(&self) -> Option<Arc<crate::checkpoint::CheckpointService>> {
        Some(self.inner.checkpoints.clone())
    }

    fn watch_usage(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<goat2_contracts::UsageLedgerSnapshot>> {
        Some(self.inner.usage_ledger.subscribe())
    }

    async fn query_usage(&self, refresh: bool) -> Option<goat2_contracts::UsageLedgerSnapshot> {
        Some(self.inner.usage_ledger.query(refresh).await)
    }

    async fn diagnostics_snapshot(
        &self,
        opts: crate::diagnostics::HostDiagnosticsOptions,
    ) -> Option<crate::diagnostics::HostDiagnosticsSnapshot> {
        let diag = self.inner.diagnostics.as_ref()?;
        let status = crate::api::WsHost::host_status(self);
        let (pressure, disk, admission) = match status {
            Some(s) => (Some(s.pressure), Some(s.disk), Some(s.admission)),
            None => (None, None, None),
        };
        Some(
            diag.collect_snapshot(opts, pressure, disk, admission, Some(&self.inner.stall))
                .await,
        )
    }

    fn assets(&self) -> Option<Arc<crate::assets::AssetService>> {
        Some(self.inner.assets.clone())
    }

    fn cards_caught_up(&self) {
        // The search backfill of an incomplete index waits for the first cards frame (owner
        // 2026-11-29); started once.
        if let Some(index) = self.search_index() {
            index.start_backfill(
                Arc::downgrade(self.store()),
                Arc::new(crate::search::LoadPressure),
            );
        }
    }
    fn watch_cursor(
        &self,
        thread_id: &ThreadId,
    ) -> (
        Vec<goat2_contracts::AgentCursorSnapshot>,
        tokio::sync::mpsc::UnboundedReceiver<goat2_contracts::AgentCursorSnapshot>,
    ) {
        self.inner.cursor.subscribe(thread_id)
    }
}
impl Host {
    /// Immediately halts all active computer-use sessions and leases on this host (e.g., on
    /// physical Esc or Stop all) and requires explicit human resume before automation continues.
    pub async fn emergency_stop_computer_use(&self, reason: &str) -> Vec<ThreadId> {
        let normalized = if reason.trim().is_empty() {
            crate::cua::leases::EMERGENCY_STOP_ESC_REASON.to_owned()
        } else {
            reason.trim().to_owned()
        };
        let (halted, state) = match self.inner.opts.app_engine.as_ref() {
            Some(engine) => {
                let halted = engine.emergency_stop_all(&normalized).await;
                (halted, engine.control_state())
            }
            None => {
                let stopped_at = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as u64);
                (
                    Vec::new(),
                    goat2_contracts::ComputerUseControlState {
                        emergency_stopped: true,
                        reason: Some(normalized),
                        stopped_at: Some(stopped_at),
                    },
                )
            }
        };
        let _ = self.inner.computer_use_state.send(state);
        halted
    }

    /// Explicitly resumes computer use on this host after an emergency stop.
    pub async fn resume_computer_use_emergency_stop(&self) -> bool {
        let (resumed, state) = match self.inner.opts.app_engine.as_ref() {
            Some(engine) => {
                let resumed = engine.resume_emergency_stop().await;
                (resumed, engine.control_state())
            }
            None => (
                self.inner.computer_use_state.borrow().emergency_stopped,
                goat2_contracts::ComputerUseControlState::default(),
            ),
        };
        let _ = self.inner.computer_use_state.send(state);
        resumed
    }

    /// Structured diagnostic explaining why `screen.app()` is or is not available on this host.
    pub async fn screen_app_diagnostic(
        &self,
        thread: &ThreadId,
    ) -> crate::screen::app_port::AppAvailabilityDiagnostic {
        let settings = self.inner.settings.get();
        if !settings.computer_use_enabled {
            return crate::screen::app_port::AppAvailabilityDiagnostic {
                available: false,
                reason: crate::screen::app_port::AppAvailabilityReason::DisabledInSettings,
                code: "computer_use_disabled".to_owned(),
                message: "Computer use is turned off in Settings > Computer use.".to_owned(),
                next_step: Some(
                    "Turn on Computer Use in Settings > Computer use, then try again.".to_owned(),
                ),
            };
        }
        let Some(engine) = self.inner.opts.app_engine.as_ref() else {
            let state = self.inner.computer_use_state.borrow().clone();
            if state.emergency_stopped {
                return crate::screen::app_port::AppAvailabilityDiagnostic {
                    available: false,
                    reason: crate::screen::app_port::AppAvailabilityReason::EmergencyStopped,
                    code: "computer_use_emergency_stopped".to_owned(),
                    message: state.reason.unwrap_or_else(|| {
                        crate::cua::leases::EMERGENCY_STOP_ESC_REASON.to_owned()
                    }),
                    next_step: Some(
                        "Resume computer use explicitly before making a new request.".to_owned(),
                    ),
                };
            }
            return crate::screen::app_port::AppAvailabilityDiagnostic {
                available: false,
                reason: crate::screen::app_port::AppAvailabilityReason::DriverUnavailable,
                code: "computer_use_driver_missing".to_owned(),
                message: "No desktop app engine is configured on this host.".to_owned(),
                next_step: Some(
                    "Install a GOAT 2 build that includes computer use, then try again.".to_owned(),
                ),
            };
        };
        engine.availability_diagnostic(thread).await
    }
}

#[cfg(test)]
impl Host {
    pub(crate) fn set_machine_for_test(&self, machine: goat2_contracts::MachineRef) {
        let _ = self.inner.machine.set(Ok(machine));
    }
}
