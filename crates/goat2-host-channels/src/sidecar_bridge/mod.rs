//! Bidirectional wiring of loopback sidecar slots into the unified bot channels manager.
//!
//! - Settings: `<dataDir>/sidecars/<slot_id>.json` manifests ([manifest]), bearer tokens in a
//!   [`FileSecretStore`] under `<dataDir>/channels/sidecars/secrets`, and restart-durable state in
//!   `<dataDir>/channels/sidecars/sidecar_state.sqlite` ([ledger]).
//! - Inbound: every event passes one gate ([pump]): slot enabled, fail-closed sender policy,
//!   host-owned routing (bot, runtime mode, attachments, never linked), restart-durable dedup with
//!   a committed SSE cursor, then dispatch (`message.inbound` opens a bot turn,
//!   `delivery.confirmed` upgrades a receipt, anything else goes to the [`SidecarAppEventSink`]).
//! - Outbound: bot replies are persisted as `PendingSend` before the HTTP send; HTTP 2xx only
//!   means `SidecarAccepted`.

pub mod gate;
pub mod ledger;
pub mod manifest;
mod pump;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, RwLock, Weak};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    BotChannelResult, BotId, SidecarBackpressurePolicy, SidecarSlotInput, SidecarSlotState,
    SidecarSlotView,
};
use sha2::{Digest, Sha256};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use self::ledger::SidecarStateDb;
use self::manifest::{SidecarManifestStore, SidecarSlotManifest};
use crate::secrets::store::{FileSecretStore, SecretStore};
use crate::sidecar::{
    MAX_SIDECAR_SLOTS, SidecarBackpressure, SidecarCursorProvider, SidecarRegistry, SidecarSecret,
    SidecarSlotConfig,
};
use crate::unified_manager::UnifiedChannelError;
use crate::unified_runtime::UnifiedChannelInboundSink;

const BLOCK_WITH_TIMEOUT: Duration = Duration::from_secs(5);
const PUMP_STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// A sidecar event that is neither a message nor a delivery confirmation, after the gate passed
/// it. `payload` is untrusted sidecar data.
#[derive(Debug, Clone, PartialEq)]
pub struct SidecarAppEvent {
    pub slot_id: String,
    pub event_type: String,
    pub dedup_key: String,
    pub sender_id: Option<String>,
    /// Host-owned: the slot's configured bot, never a value from the event.
    pub target_bot_id: Option<BotId>,
    pub payload: serde_json::Value,
}

/// Something the owner should see about a slot (for example rejected credentials).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidecarOwnerAlert {
    pub slot_id: String,
    pub message: String,
}

/// Receives gated non-message sidecar events. Lives in this layer-2 crate so a higher layer (the
/// scheduler's event triggers) can install itself without this crate depending on it.
#[async_trait]
pub trait SidecarAppEventSink: Send + Sync {
    /// Admits one event. An error leaves the event pending; it is retried.
    async fn on_sidecar_event(&self, event: SidecarAppEvent) -> Result<(), String>;
    /// Tells the owner about a slot problem. The default logs it.
    fn on_sidecar_alert(&self, alert: SidecarOwnerAlert) {
        tracing::warn!(slot_id = %alert.slot_id, message = %alert.message, "sidecar slot needs attention");
    }
}

/// The default app event sink: accepts (and drops) every app event, logs alerts.
pub struct NoopSidecarAppEventSink;

#[async_trait]
impl SidecarAppEventSink for NoopSidecarAppEventSink {
    async fn on_sidecar_event(&self, event: SidecarAppEvent) -> Result<(), String> {
        tracing::debug!(slot_id = %event.slot_id, event_type = %event.event_type, "sidecar app event has no consumer");
        Ok(())
    }
}

impl SidecarCursorProvider for SidecarStateDb {
    fn committed_last_event_id(&self, slot_id: &str) -> Option<String> {
        self.committed_cursor(slot_id).ok().flatten()
    }
}

/// Secret store file name of a slot's bearer token: a hash of `sidecar:<slot_id>:bearer`, so the
/// name is portable (no `:` on Windows file systems).
pub fn bearer_secret_name(slot_id: &str) -> String {
    let digest = Sha256::digest(manifest::secret_ref(slot_id).as_bytes());
    format!("sidecar-bearer-{}", gate::hex(&digest))
}

pub(crate) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// The started bridge of each data dir. A manager opened again for the same dir (the host
/// replacing its channels manager) must not leave the earlier bridge streaming the same slots.
static STARTED_BRIDGES: LazyLock<Mutex<HashMap<PathBuf, Weak<SidecarBridge>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub struct SidecarBridge {
    data_dir: PathBuf,
    manifests: SidecarManifestStore,
    secrets: Arc<dyn SecretStore>,
    db: Arc<SidecarStateDb>,
    registry: SidecarRegistry,
    app_sink: RwLock<Arc<dyn SidecarAppEventSink>>,
    inbound_sink: RwLock<Option<Arc<dyn UnifiedChannelInboundSink>>>,
    /// One settings op (or the start pass) at a time.
    ops_lock: tokio::sync::Mutex<()>,
    /// One outbound flush at a time, so a reply is never sent twice concurrently.
    flush_lock: tokio::sync::Mutex<()>,
    pumps: Mutex<HashMap<String, JoinHandle<()>>>,
    background: Mutex<Vec<JoinHandle<()>>>,
    shutdown_tx: watch::Sender<bool>,
    slot_tuning: Option<fn(&mut SidecarSlotConfig)>,
}

impl SidecarBridge {
    /// Opens the manifest store, the bearer token store and the state database under `data_dir`.
    pub fn open(data_dir: &Path) -> Result<Arc<Self>, String> {
        Self::open_with(data_dir, None)
    }

    pub(crate) fn open_with(
        data_dir: &Path,
        slot_tuning: Option<fn(&mut SidecarSlotConfig)>,
    ) -> Result<Arc<Self>, String> {
        let manifests = SidecarManifestStore::open(data_dir.join("sidecars"))?;
        let base = data_dir.join("channels").join("sidecars");
        let secrets = FileSecretStore::open(base.join("secrets"))
            .map_err(|e| format!("sidecar secrets: {e}"))?;
        let db = SidecarStateDb::open(&base.join("sidecar_state.sqlite"), now_ms())?;
        let (shutdown_tx, _) = watch::channel(false);
        Ok(Arc::new(Self {
            data_dir: data_dir.to_path_buf(),
            manifests,
            secrets: Arc::new(secrets),
            db: Arc::new(db),
            registry: SidecarRegistry::new(),
            app_sink: RwLock::new(Arc::new(NoopSidecarAppEventSink)),
            inbound_sink: RwLock::new(None),
            ops_lock: tokio::sync::Mutex::new(()),
            flush_lock: tokio::sync::Mutex::new(()),
            pumps: Mutex::new(HashMap::new()),
            background: Mutex::new(Vec::new()),
            shutdown_tx,
            slot_tuning,
        }))
    }

    /// Installs the consumer of gated non-message events (default: [`NoopSidecarAppEventSink`]).
    pub fn set_app_event_sink(&self, sink: Arc<dyn SidecarAppEventSink>) {
        *self.app_sink.write().unwrap_or_else(|p| p.into_inner()) = sink;
    }

    fn app_sink(&self) -> Arc<dyn SidecarAppEventSink> {
        self.app_sink
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    fn inbound_sink(&self) -> Option<Arc<dyn UnifiedChannelInboundSink>> {
        self.inbound_sink
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn state_db(&self) -> &Arc<SidecarStateDb> {
        &self.db
    }

    /// Starts the enabled slots: each slot first replays its `Pending` inbound rows, then opens
    /// its event stream; also starts the outbound reply loop.
    pub fn start(self: &Arc<Self>, sink: Arc<dyn UnifiedChannelInboundSink>) {
        *self.inbound_sink.write().unwrap_or_else(|p| p.into_inner()) = Some(sink.clone());
        let previous = STARTED_BRIDGES
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(self.data_dir.clone(), Arc::downgrade(self))
            .and_then(|w| w.upgrade())
            .filter(|prev| !Arc::ptr_eq(prev, self));
        let me = Arc::clone(self);
        let starter = tokio::spawn(async move {
            if let Some(prev) = previous {
                prev.shutdown().await;
            }
            let _ops = me.ops_lock.lock().await;
            for manifest in me.manifests.list().into_iter().filter(|m| m.enabled) {
                if let Err(err) = me.start_slot(&manifest).await {
                    tracing::warn!(slot_id = %manifest.slot_id, %err, "sidecar slot did not start");
                }
            }
        });
        let mut handles = vec![starter];
        let updates = sink.subscribe_thread_updates();
        handles.push(tokio::spawn(pump::run_outbound_loop(
            Arc::clone(self),
            sink,
            updates,
            self.shutdown_tx.subscribe(),
        )));
        self.background
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .extend(handles);
    }

    /// Stops every slot without `POST /shutdown` (the sidecar processes are not the host's).
    pub async fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
        {
            let mut started = STARTED_BRIDGES.lock().unwrap_or_else(|p| p.into_inner());
            if started
                .get(&self.data_dir)
                .is_some_and(|w| std::ptr::eq(w.as_ptr(), self))
            {
                started.remove(&self.data_dir);
            }
        }
        self.registry.halt_all().await;
        let pumps: Vec<JoinHandle<()>> = self
            .pumps
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .drain()
            .map(|(_, h)| h)
            .collect();
        let background: Vec<JoinHandle<()>> =
            std::mem::take(&mut *self.background.lock().unwrap_or_else(|p| p.into_inner()));
        for handle in pumps.into_iter().chain(background) {
            stop_task(handle).await;
        }
    }

    fn load_token(&self, slot_id: &str) -> Result<Option<SidecarSecret>, String> {
        let Some(bytes) = self
            .secrets
            .get(&bearer_secret_name(slot_id))
            .map_err(|e| format!("sidecar bearer token: {e}"))?
        else {
            return Ok(None);
        };
        let token =
            String::from_utf8(bytes).map_err(|_| "sidecar bearer token is not UTF-8".to_owned())?;
        SidecarSecret::new(token)
            .map(Some)
            .map_err(|e| e.to_string())
    }

    fn slot_config(&self, m: &SidecarSlotManifest, token: SidecarSecret) -> SidecarSlotConfig {
        let mut cfg = SidecarSlotConfig::new(&m.slot_id, &m.display_name, &m.base_url, token);
        for (target, value) in [
            (&mut cfg.events_path, &m.events_path),
            (&mut cfg.health_path, &m.health_path),
            (&mut cfg.outbound_path, &m.outbound_path),
            (&mut cfg.shutdown_path, &m.shutdown_path),
        ] {
            if let Some(v) = value {
                v.clone_into(target);
            }
        }
        cfg.backpressure_policy = match m.backpressure_policy {
            SidecarBackpressurePolicy::DropNewest => SidecarBackpressure::DropNewest,
            SidecarBackpressurePolicy::BlockWithTimeout => {
                SidecarBackpressure::BlockWithTimeout(BLOCK_WITH_TIMEOUT)
            }
        };
        if let Some(tune) = self.slot_tuning {
            tune(&mut cfg);
        }
        cfg
    }

    /// Replays the slot's `Pending` rows, then registers it (resuming from the committed cursor)
    /// and starts its inbound pump. Callers hold `ops_lock`.
    async fn start_slot(self: &Arc<Self>, m: &SidecarSlotManifest) -> Result<(), String> {
        if *self.shutdown_tx.borrow() {
            return Err("sidecar bridge is shut down".into());
        }
        let token = self
            .load_token(&m.slot_id)?
            .ok_or_else(|| "sidecar slot has no bearer token".to_owned())?;
        self.replay_pending(&m.slot_id).await;
        let cursor: Arc<dyn SidecarCursorProvider> = self.db.clone();
        let (slot, rx) = self
            .registry
            .register_with_cursor(self.slot_config(m, token), Some(cursor))
            .map_err(|e| e.to_string())?;
        let handle = tokio::spawn(pump::run_inbound_pump(
            Arc::clone(self),
            slot,
            rx,
            self.shutdown_tx.subscribe(),
        ));
        let old = self
            .pumps
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(m.slot_id.clone(), handle);
        if let Some(old) = old {
            old.abort();
        }
        Ok(())
    }

    /// Stops a running slot. `notify_sidecar` sends `POST /shutdown` first.
    async fn stop_slot(&self, slot_id: &str, notify_sidecar: bool) {
        if notify_sidecar {
            if let Err(err) = self.registry.unregister_and_stop(slot_id).await {
                tracing::debug!(slot_id = %slot_id, %err, "sidecar stop did not finish cleanly");
            }
        } else {
            self.registry.unregister_and_halt(slot_id).await;
        }
        let pump = self
            .pumps
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(slot_id);
        if let Some(handle) = pump {
            stop_task(handle).await;
        }
    }

    pub(crate) fn view(&self, m: &SidecarSlotManifest) -> SidecarSlotView {
        let has_token = self
            .secrets
            .get(&bearer_secret_name(&m.slot_id))
            .is_ok_and(|v| v.is_some_and(|b| !b.is_empty()));
        SidecarSlotView {
            settings: m.settings(has_token),
            summary: self.registry.get(&m.slot_id).map(|s| s.summary()),
            pending_inbound: self.db.pending_inbound_count(&m.slot_id),
            last_receipt: self.db.last_receipt(&m.slot_id),
        }
    }

    fn manifest(&self, slot_id: &str) -> Result<SidecarSlotManifest, UnifiedChannelError> {
        manifest::validate_slot_id(slot_id).map_err(UnifiedChannelError::InvalidRequest)?;
        self.manifests
            .load(slot_id)
            .map_err(UnifiedChannelError::Internal)?
            .ok_or_else(|| UnifiedChannelError::NotFound(format!("No sidecar slot {slot_id}")))
    }

    pub fn list_slots(&self) -> BotChannelResult {
        BotChannelResult::SidecarSlots {
            slots: self.manifests.list().iter().map(|m| self.view(m)).collect(),
        }
    }

    /// Creates or updates a slot. The token is stored before the manifest, so a saved manifest
    /// always has its token; a running slot is restarted without `POST /shutdown`.
    pub async fn upsert_slot(
        self: &Arc<Self>,
        input: SidecarSlotInput,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        let _ops = self.ops_lock.lock().await;
        let slot_id = input.slot_id.trim().to_owned();
        manifest::validate_slot_id(&slot_id).map_err(UnifiedChannelError::InvalidRequest)?;
        // An unreadable manifest is replaced (that is how the owner repairs it from Settings).
        let existing = self.manifests.load(&slot_id).unwrap_or_else(|err| {
            tracing::warn!(slot_id = %slot_id, %err, "replacing an unreadable sidecar manifest");
            None
        });
        if existing.is_none() && self.manifests.list().len() >= MAX_SIDECAR_SLOTS {
            return Err(UnifiedChannelError::InvalidRequest(format!(
                "At most {MAX_SIDECAR_SLOTS} sidecar slots"
            )));
        }
        let merged = SidecarSlotManifest::merged(&input, existing.as_ref())
            .map_err(UnifiedChannelError::InvalidRequest)?;
        let name = bearer_secret_name(&slot_id);
        let new_token = match input.bearer_token.as_ref() {
            Some(t) => Some(
                SidecarSecret::new(t.as_str().trim())
                    .map_err(|e| UnifiedChannelError::InvalidRequest(e.to_string()))?,
            ),
            None => None,
        };
        let had_token = self.load_token(&slot_id).ok().flatten().is_some();
        if new_token.is_none() && !had_token {
            return Err(UnifiedChannelError::InvalidRequest(
                "A bearer token is required for a new sidecar slot".into(),
            ));
        }
        if let Some(token) = &new_token {
            self.secrets
                .set(&name, token.expose().as_bytes())
                .map_err(|e| UnifiedChannelError::Internal(format!("sidecar bearer token: {e}")))?;
        }
        if let Err(err) = self.manifests.save(&merged) {
            if existing.is_none() {
                let _ = self.secrets.remove(&name);
            }
            return Err(UnifiedChannelError::Internal(err));
        }
        self.stop_slot(&slot_id, false).await;
        if merged.enabled
            && let Err(err) = self.start_slot(&merged).await
        {
            tracing::warn!(slot_id = %slot_id, %err, "sidecar slot did not start after save");
        }
        Ok(BotChannelResult::SidecarSlot {
            slot: self.view(&merged),
        })
    }

    /// Reopens the event stream from the committed cursor without `POST /shutdown`. A slot that
    /// stopped (for example after rejected credentials) is started again from its manifest.
    pub async fn reconnect_slot(
        self: &Arc<Self>,
        slot_id: &str,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        let _ops = self.ops_lock.lock().await;
        let m = self.manifest(slot_id)?;
        if !m.enabled {
            return Err(UnifiedChannelError::InvalidRequest(
                "Turn the sidecar slot on before reconnecting it".into(),
            ));
        }
        let live = self.registry.get(slot_id).filter(|s| {
            !matches!(
                s.summary().state,
                SidecarSlotState::Failed | SidecarSlotState::Stopping | SidecarSlotState::Stopped
            )
        });
        match live {
            Some(slot) => slot.request_reconnect(),
            None => {
                self.stop_slot(slot_id, false).await;
                self.start_slot(&m)
                    .await
                    .map_err(UnifiedChannelError::NotAvailable)?;
            }
        }
        Ok(BotChannelResult::SidecarSlot {
            slot: self.view(&m),
        })
    }

    /// Sends `POST /shutdown` to the sidecar, then starts the slot again when it is on.
    pub async fn stop_and_restart_slot(
        self: &Arc<Self>,
        slot_id: &str,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        let _ops = self.ops_lock.lock().await;
        let m = self.manifest(slot_id)?;
        self.stop_slot(slot_id, true).await;
        if m.enabled {
            self.start_slot(&m)
                .await
                .map_err(UnifiedChannelError::NotAvailable)?;
        }
        Ok(BotChannelResult::SidecarSlot {
            slot: self.view(&m),
        })
    }

    /// Stops the slot (`POST /shutdown`) and deletes its manifest, token and unfinished state.
    /// An unreadable manifest is removed too.
    pub async fn remove_slot(
        &self,
        slot_id: &str,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        let _ops = self.ops_lock.lock().await;
        manifest::validate_slot_id(slot_id).map_err(UnifiedChannelError::InvalidRequest)?;
        if matches!(self.manifests.load(slot_id), Ok(None)) {
            return Err(UnifiedChannelError::NotFound(format!(
                "No sidecar slot {slot_id}"
            )));
        }
        self.stop_slot(slot_id, true).await;
        self.manifests
            .remove(slot_id)
            .map_err(UnifiedChannelError::Internal)?;
        self.secrets
            .remove(&bearer_secret_name(slot_id))
            .map_err(|e| UnifiedChannelError::Internal(format!("sidecar bearer token: {e}")))?;
        self.db
            .forget_slot(slot_id, now_ms())
            .map_err(UnifiedChannelError::Internal)?;
        Ok(BotChannelResult::Removed {
            connection_id: slot_id.to_owned(),
            remote_revoke_warning: None,
        })
    }
}

async fn stop_task(mut handle: JoinHandle<()>) {
    if tokio::time::timeout(PUMP_STOP_TIMEOUT, &mut handle)
        .await
        .is_err()
    {
        handle.abort();
        let _ = handle.await;
    }
}
