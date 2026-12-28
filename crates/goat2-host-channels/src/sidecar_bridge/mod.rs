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

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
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
    /// Tells the owner about a slot problem. The default logs it; whatever the sink, the slot's
    /// view also carries the alert (`ownerAlert`) until the slot starts again.
    fn on_sidecar_alert(&self, alert: SidecarOwnerAlert) {
        tracing::warn!(slot_id = %alert.slot_id, message = %alert.message, "sidecar slot needs attention");
    }
}

/// The default app event sink: accepts (and drops) every app event, logs alerts (the slot's view
/// shows them to the owner in Settings and the Connectors Hub).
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

/// One lock per data dir, shared by every bridge on it: start, settings ops, generation restarts
/// and shutdown never interleave, also across a manager replacement.
static DIR_LOCKS: LazyLock<Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn dir_lock(data_dir: &Path) -> Arc<tokio::sync::Mutex<()>> {
    DIR_LOCKS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .entry(data_dir.to_path_buf())
        .or_default()
        .clone()
}

/// The stored bearer token, bound to the endpoint it was entered for. A token is used only with
/// that endpoint: a manifest whose base URL differs (a crash between the two writes, a repaired
/// manifest, a failed rollback) finds no token and the slot stays stopped until it is entered.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BoundToken {
    base_url: String,
    token: String,
    /// The manifest's [SidecarSlotManifest::credential_revision] this token was saved with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    revision: Option<String>,
}

pub struct SidecarBridge {
    data_dir: PathBuf,
    manifests: SidecarManifestStore,
    secrets: Arc<dyn SecretStore>,
    db: Arc<SidecarStateDb>,
    registry: SidecarRegistry,
    app_sink: RwLock<Arc<dyn SidecarAppEventSink>>,
    inbound_sink: RwLock<Option<Arc<dyn UnifiedChannelInboundSink>>>,
    /// See [DIR_LOCKS].
    dir_lock: Arc<tokio::sync::Mutex<()>>,
    /// False from [SidecarBridge::start] until the earlier bridge on this data dir is shut down
    /// and the slots started: settings ops wait for it.
    ready: watch::Sender<bool>,
    /// The bridge this one replaced, until its starter shuts it down (or this one's shutdown does).
    predecessor: Mutex<Option<Arc<SidecarBridge>>>,
    /// One outbound flush at a time, so a reply is never sent twice concurrently.
    flush_lock: tokio::sync::Mutex<()>,
    pumps: Mutex<HashMap<String, JoinHandle<()>>>,
    /// The launch task (replay, then registration) of each slot's latest generation.
    launches: Mutex<HashMap<String, JoinHandle<()>>>,
    background: Mutex<Vec<JoinHandle<()>>>,
    /// The current generation of each slot. Every start and stop takes a new number, so a
    /// launch, a pump or a postponed restart of an older generation does nothing.
    generations: Mutex<HashMap<String, u64>>,
    next_generation: AtomicU64,
    /// One replay per slot at a time (generations may overlap while an old one finishes).
    replay_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Sidecar threads whose replies could not be read or persisted: collected again on the
    /// retry tick, independent of new card updates.
    dirty_threads: Mutex<HashSet<String>>,
    /// Slots whose owner was already alerted since they last started, with that alert (the
    /// slot's view carries it, so Settings and the Connectors Hub show it).
    alerted: Mutex<HashMap<String, String>>,
    /// Why a slot's latest launch could not register its stream (shown until the next start).
    launch_errors: Mutex<HashMap<String, String>>,
    shutdown_tx: watch::Sender<bool>,
    slot_tuning: Option<fn(&mut SidecarSlotConfig)>,
    /// A slot was registered: the outbound loop may be resting.
    slot_registered: tokio::sync::Notify,
    /// Retry passes of the outbound loop so far.
    #[cfg(test)]
    retry_passes: std::sync::atomic::AtomicUsize,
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
        let base = data_dir.join("channels").join("sidecars");
        let secrets = FileSecretStore::open(base.join("secrets"))
            .map_err(|e| format!("sidecar secrets: {e}"))?;
        Self::open_with_secrets(data_dir, slot_tuning, Arc::new(secrets))
    }

    /// As [SidecarBridge::open_with], with the bearer token store given.
    pub(crate) fn open_with_secrets(
        data_dir: &Path,
        slot_tuning: Option<fn(&mut SidecarSlotConfig)>,
        secrets: Arc<dyn SecretStore>,
    ) -> Result<Arc<Self>, String> {
        let manifests = SidecarManifestStore::open(data_dir.join("sidecars"))?;
        let base = data_dir.join("channels").join("sidecars");
        let db = SidecarStateDb::open(&base.join("sidecar_state.sqlite"), now_ms())?;
        let (shutdown_tx, _) = watch::channel(false);
        let (ready, _) = watch::channel(true);
        Ok(Arc::new(Self {
            data_dir: data_dir.to_path_buf(),
            manifests,
            secrets,
            db: Arc::new(db),
            registry: SidecarRegistry::new(),
            app_sink: RwLock::new(Arc::new(NoopSidecarAppEventSink)),
            inbound_sink: RwLock::new(None),
            dir_lock: dir_lock(data_dir),
            ready,
            predecessor: Mutex::new(None),
            flush_lock: tokio::sync::Mutex::new(()),
            pumps: Mutex::new(HashMap::new()),
            launches: Mutex::new(HashMap::new()),
            background: Mutex::new(Vec::new()),
            generations: Mutex::new(HashMap::new()),
            next_generation: AtomicU64::new(1),
            replay_locks: Mutex::new(HashMap::new()),
            dirty_threads: Mutex::new(HashSet::new()),
            alerted: Mutex::new(HashMap::new()),
            launch_errors: Mutex::new(HashMap::new()),
            shutdown_tx,
            slot_tuning,
            slot_registered: tokio::sync::Notify::new(),
            #[cfg(test)]
            retry_passes: Default::default(),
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

    fn is_shut_down(&self) -> bool {
        *self.shutdown_tx.borrow()
    }

    fn bump_generation(&self, slot_id: &str) -> u64 {
        let generation = self.next_generation.fetch_add(1, Ordering::SeqCst);
        self.generations
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(slot_id.to_owned(), generation);
        generation
    }

    pub(super) fn is_current(&self, slot_id: &str, generation: u64) -> bool {
        self.generations
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(slot_id)
            == Some(&generation)
    }

    fn replay_lock(&self, slot_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.replay_locks
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(slot_id.to_owned())
            .or_default()
            .clone()
    }

    /// Waits for the handover (see [Self::ready]), then takes the data dir lock.
    async fn lock_for_op(&self) -> Result<tokio::sync::OwnedMutexGuard<()>, UnifiedChannelError> {
        let mut ready = self.ready.subscribe();
        let _ = ready.wait_for(|r| *r).await;
        let guard = Arc::clone(&self.dir_lock).lock_owned().await;
        if self.is_shut_down() {
            return Err(UnifiedChannelError::NotAvailable(
                "Sidecar slots are not available on this host right now".into(),
            ));
        }
        Ok(guard)
    }

    /// Alerts the owner once per slot start (rejected credentials, a halted slot): the slot's
    /// view shows the alert until the next start, and the app event sink gets it too.
    pub(super) fn alert_once(&self, slot_id: &str, message: String) {
        let first = match self
            .alerted
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(slot_id.to_owned())
        {
            std::collections::hash_map::Entry::Occupied(_) => false,
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(message.clone());
                true
            }
        };
        if first {
            self.app_sink().on_sidecar_alert(SidecarOwnerAlert {
                slot_id: slot_id.to_owned(),
                message,
            });
        }
    }

    pub(super) fn mark_thread_dirty(&self, thread_id: &str, dirty: bool) {
        let mut set = self.dirty_threads.lock().unwrap_or_else(|p| p.into_inner());
        if dirty {
            set.insert(thread_id.to_owned());
        } else {
            set.remove(thread_id);
        }
    }

    /// Whether the outbound loop has anything to retry: held replies of a running slot, or unread ones.
    pub(super) fn may_retry_outbound(&self) -> bool {
        !self.registry.is_empty()
            || !self
                .dirty_threads
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .is_empty()
    }

    pub(super) fn dirty_threads(&self) -> Vec<String> {
        self.dirty_threads
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    /// Starts the enabled slots: each slot first replays its `Pending` inbound rows, then opens
    /// its event stream; also starts the outbound reply loop. An earlier bridge started on the same
    /// data dir is shut down first, under the data dir lock; settings ops wait until then.
    pub fn start(self: &Arc<Self>, sink: Arc<dyn UnifiedChannelInboundSink>) {
        *self.inbound_sink.write().unwrap_or_else(|p| p.into_inner()) = Some(sink.clone());
        self.ready.send_replace(false);
        let previous = STARTED_BRIDGES
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(self.data_dir.clone(), Arc::downgrade(self))
            .and_then(|w| w.upgrade())
            .filter(|prev| !Arc::ptr_eq(prev, self));
        *self.predecessor.lock().unwrap_or_else(|p| p.into_inner()) = previous;
        let me = Arc::clone(self);
        let starter = tokio::spawn(async move {
            let _dir = Arc::clone(&me.dir_lock).lock_owned().await;
            let previous = me
                .predecessor
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .take();
            if let Some(prev) = previous {
                prev.shutdown_locked().await;
            }
            for manifest in me.manifests.list().into_iter().filter(|m| m.enabled) {
                if let Err(err) = me.start_slot(&manifest).await {
                    tracing::warn!(slot_id = %manifest.slot_id, %err, "sidecar slot did not start");
                }
            }
            me.ready.send_replace(true);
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
        let _dir = Arc::clone(&self.dir_lock).lock_owned().await;
        self.shutdown_locked().await;
    }

    /// Shuts this bridge down and, when its starter never ran, the bridge it replaced (a chain of
    /// fast replacements never leaves an older bridge streaming). Callers hold the data dir lock.
    fn shutdown_locked(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            let _ = self.shutdown_tx.send(true);
            self.ready.send_replace(true);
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
            for handle in pumps {
                stop_task(handle).await;
            }
            // The data dir lock is held here, so a starter of this bridge is done or still
            // waiting for it, and a launch is replaying or waiting: none is joined, all stop now.
            let background: Vec<JoinHandle<()>> =
                std::mem::take(&mut *self.background.lock().unwrap_or_else(|p| p.into_inner()));
            let launches: Vec<JoinHandle<()>> = self
                .launches
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .drain()
                .map(|(_, h)| h)
                .collect();
            for handle in background.into_iter().chain(launches) {
                handle.abort();
                let _ = handle.await;
            }
            let previous = self
                .predecessor
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .take();
            if let Some(prev) = previous {
                prev.shutdown_locked().await;
            }
        })
    }

    /// The slot's token, only when it was entered for the manifest's current base URL and saved
    /// with the manifest's credential revision.
    fn load_token(&self, m: &SidecarSlotManifest) -> Result<Option<SidecarSecret>, String> {
        let Some(bytes) = self
            .secrets
            .get(&bearer_secret_name(&m.slot_id))
            .map_err(|e| format!("sidecar bearer token: {e}"))?
        else {
            return Ok(None);
        };
        let Ok(bound) = serde_json::from_slice::<BoundToken>(&bytes) else {
            return Ok(None);
        };
        if bound.base_url != m.base_url || bound.revision != m.credential_revision {
            return Ok(None);
        }
        SidecarSecret::new(bound.token)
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
        // A drop ends the stream so the queue holds only events before the gap (see pump).
        cfg.stop_stream_on_drop = true;
        if let Some(tune) = self.slot_tuning {
            tune(&mut cfg);
        }
        cfg
    }

    /// Binds the state to the manifest's endpoint and starts a new generation of the slot: its
    /// launch replays the `Pending` rows outside the data dir lock (downstream admission may
    /// wait), then registers the stream (resuming from the committed cursor). Callers hold the
    /// data dir lock.
    async fn start_slot(self: &Arc<Self>, m: &SidecarSlotManifest) -> Result<(), String> {
        if self.is_shut_down() {
            return Err("sidecar bridge is shut down".into());
        }
        // The credential is checked before anything of an older endpoint is retired.
        let token = self
            .load_token(m)?
            .ok_or_else(|| "sidecar slot has no bearer token for its base URL".to_owned())?;
        self.cancel_launch(&m.slot_id).await;
        self.db.ensure_endpoint(&m.slot_id, &m.base_url, now_ms())?;
        self.launch_errors
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&m.slot_id);
        self.alerted
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&m.slot_id);
        let generation = self.bump_generation(&m.slot_id);
        let launch = tokio::spawn(Arc::clone(self).launch_generation(m.clone(), token, generation));
        self.launches
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(m.slot_id.clone(), launch);
        Ok(())
    }

    /// Replays the slot's `Pending` rows in order (one replay per slot at a time; a row that
    /// cannot be admitted postpones the stream with a backoff), then registers the slot and
    /// starts its pump, both only while this generation is still the current one.
    async fn launch_generation(
        self: Arc<Self>,
        m: SidecarSlotManifest,
        token: SidecarSecret,
        generation: u64,
    ) {
        let replay = self.replay_lock(&m.slot_id);
        let _replaying = replay.lock().await;
        if !self.is_current(&m.slot_id, generation) {
            return;
        }
        if let Err(halt) = self.replay_pending(&m.slot_id, &m.base_url).await {
            self.schedule_restart(&m.slot_id, generation, halt.retry_delay());
            return;
        }
        let _dir = Arc::clone(&self.dir_lock).lock_owned().await;
        if self.is_shut_down() || !self.is_current(&m.slot_id, generation) {
            return;
        }
        let cursor: Arc<dyn SidecarCursorProvider> = self.db.clone();
        let (slot, rx) = match self
            .registry
            .register_with_cursor(self.slot_config(&m, token), Some(cursor))
        {
            Ok(started) => started,
            Err(err) => {
                tracing::warn!(slot_id = %m.slot_id, %err, "sidecar slot did not start");
                self.launch_errors
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .insert(m.slot_id.clone(), err.to_string());
                return;
            }
        };
        self.slot_registered.notify_one();
        let pump = tokio::spawn(pump::run_inbound_pump(
            Arc::clone(&self),
            slot,
            rx,
            self.shutdown_tx.subscribe(),
            generation,
            m.base_url.clone(),
        ));
        let old = self
            .pumps
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(m.slot_id.clone(), pump);
        if let Some(old) = old {
            old.abort();
        }
    }

    /// Stops a running slot. `notify_sidecar` sends `POST /shutdown` first.
    /// Stops a superseded launch (replaying or waiting for the lock) before anything replaces
    /// or clears its state; an aborted replay leaves its row Pending (replayed idempotently).
    async fn cancel_launch(&self, slot_id: &str) {
        let launch = self
            .launches
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(slot_id);
        if let Some(handle) = launch {
            handle.abort();
            let _ = handle.await;
        }
    }

    async fn stop_slot(&self, slot_id: &str, notify_sidecar: bool) {
        self.bump_generation(slot_id);
        self.cancel_launch(slot_id).await;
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

    /// After `delay`, starts a fresh generation of a slot (no `POST /shutdown`): a new stream
    /// from the committed cursor and a new queue. Only when `generation` is still the current
    /// one, so a settings change, a manual reconnect or a newer generation in between is never
    /// undone and superseded timers never stack, and never for a slot that stopped on rejected
    /// credentials.
    pub(super) fn schedule_restart(
        self: &Arc<Self>,
        slot_id: &str,
        generation: u64,
        delay: Duration,
    ) {
        let (me, slot_id) = (Arc::clone(self), slot_id.to_owned());
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            let _dir = Arc::clone(&me.dir_lock).lock_owned().await;
            if me.is_shut_down() || !me.is_current(&slot_id, generation) {
                return;
            }
            if me
                .registry
                .get(&slot_id)
                .is_some_and(|s| s.summary().state == SidecarSlotState::Failed)
            {
                return;
            }
            me.stop_slot(&slot_id, false).await;
            match me.manifests.load(&slot_id) {
                Ok(Some(m)) if m.enabled => {
                    if let Err(err) = me.start_slot(&m).await {
                        tracing::warn!(slot_id = %slot_id, %err, "sidecar slot did not restart");
                    }
                }
                Ok(_) => {}
                Err(err) => tracing::warn!(slot_id = %slot_id, %err, "sidecar manifest unreadable"),
            }
        });
    }

    pub(crate) fn view(&self, m: &SidecarSlotManifest) -> SidecarSlotView {
        let has_token = self.load_token(m).ok().flatten().is_some();
        let launching = self
            .launches
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&m.slot_id)
            .is_some_and(|h| !h.is_finished());
        let launch_error = self
            .launch_errors
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&m.slot_id)
            .cloned();
        let summary = match self.registry.get(&m.slot_id) {
            Some(slot) => Some(slot.summary()),
            None if launching => Some(placeholder_summary(m, SidecarSlotState::Starting, None)),
            None => launch_error.map(|e| placeholder_summary(m, SidecarSlotState::Failed, Some(e))),
        };
        SidecarSlotView {
            settings: m.settings(has_token),
            summary,
            pending_inbound: self.db.pending_inbound_count(&m.slot_id),
            last_receipt: self.db.last_receipt(&m.slot_id),
            owner_alert: self
                .alerted
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(&m.slot_id)
                .cloned(),
        }
    }

    fn manifest(&self, slot_id: &str) -> Result<SidecarSlotManifest, UnifiedChannelError> {
        manifest::validate_slot_id(slot_id).map_err(UnifiedChannelError::InvalidRequest)?;
        self.manifests
            .load(slot_id)
            .map_err(UnifiedChannelError::Internal)?
            .ok_or_else(|| UnifiedChannelError::NotFound(format!("No sidecar slot {slot_id}")))
    }

    pub fn slot_display_name(&self, slot_id: &str) -> Option<String> {
        if let Some(slot) = self.registry.get(slot_id) {
            let name = slot.summary().display_name;
            if !name.trim().is_empty() {
                return Some(name);
            }
        }
        manifest::validate_slot_id(slot_id).ok()?;
        self.manifests
            .load(slot_id)
            .ok()
            .flatten()
            .map(|m| m.display_name)
            .filter(|name| !name.trim().is_empty())
    }

    pub fn list_slots(&self) -> BotChannelResult {
        BotChannelResult::SidecarSlots {
            slots: self.manifests.list().iter().map(|m| self.view(m)).collect(),
        }
    }

    /// Creates or updates a slot. The running generation is stopped first (no `POST /shutdown`),
    /// so nothing it still queued is admitted under the new settings. The token must be entered
    /// again for a new slot, a replaced unreadable manifest and a new base URL; it is stored
    /// bound to that URL. A token store that cannot be read fails the save before anything
    /// changes. A failed token write leaves the previous token in place (the store's contract)
    /// and restarts the previous generation. A manifest that cannot be saved after the token
    /// write puts the previous token back, and the previous generation restarts only when that
    /// succeeded; otherwise the slot stays stopped (a token bound to another URL is never used).
    pub async fn upsert_slot(
        self: &Arc<Self>,
        input: SidecarSlotInput,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        let _dir = self.lock_for_op().await?;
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
        let mut merged = SidecarSlotManifest::merged(&input, existing.as_ref())
            .map_err(UnifiedChannelError::InvalidRequest)?;
        let new_token = match input.bearer_token.as_ref() {
            Some(t) => Some(
                SidecarSecret::new(t.as_str().trim())
                    .map_err(|e| UnifiedChannelError::InvalidRequest(e.to_string()))?,
            ),
            None => None,
        };
        let name = bearer_secret_name(&slot_id);
        let store_error =
            |e: String| UnifiedChannelError::Internal(format!("sidecar bearer token: {e}"));
        // Read before anything changes, so a failed read is never taken for an absent token.
        // With a new token: what to put back if the manifest cannot be saved after it.
        let previous_token = match &new_token {
            Some(_) => Some(
                self.secrets
                    .get(&name)
                    .map_err(|e| store_error(e.to_string()))?,
            ),
            None => {
                // Only a token bound to the unchanged, readable endpoint is kept.
                let kept = match existing.as_ref().filter(|e| e.base_url == merged.base_url) {
                    Some(e) => self.load_token(e).map_err(UnifiedChannelError::Internal)?,
                    None => None,
                };
                if kept.is_none() {
                    return Err(UnifiedChannelError::InvalidRequest(
                        "Enter the bearer token (a new slot, or a new base URL, needs it again)"
                            .into(),
                    ));
                }
                None
            }
        };
        self.stop_slot(&slot_id, false).await;
        if let Some(token) = &new_token {
            // A new token takes a new revision, so the previous settings never accept it.
            merged.credential_revision = Some(manifest::new_credential_revision());
            let written = serde_json::to_vec(&BoundToken {
                base_url: merged.base_url.clone(),
                token: token.expose().to_owned(),
                revision: merged.credential_revision.clone(),
            })
            .map_err(|e| e.to_string())
            .and_then(|bytes| {
                self.secrets
                    .set(&name, &bytes)
                    .map_err(|e| format!("sidecar bearer token: {e}"))
            });
            if let Err(err) = written {
                // Nothing to put back: a failed write leaves the previous token in place.
                self.restart_previous(&slot_id, existing.as_ref()).await;
                return Err(UnifiedChannelError::Internal(err));
            }
        }
        // A save that failed after the rename (only the directory sync failed) has published
        // the new manifest: it is kept as the slot's settings, never rolled back under it.
        let saved = self.manifests.save(&merged).or_else(|err| match self.manifests.load(&slot_id) {
            Ok(Some(on_disk)) if on_disk == merged && existing.as_ref() != Some(&merged) => {
                tracing::warn!(slot_id = %slot_id, %err, "sidecar manifest saved but not synced");
                Ok(())
            }
            _ => Err(err),
        });
        if let Err(err) = saved {
            let restored = match &previous_token {
                None => Ok(()),
                Some(Some(bytes)) => self.secrets.set(&name, bytes),
                Some(None) => self.secrets.remove(&name),
            };
            if let Err(restore) = restored {
                // The new token may still be stored: the slot stays stopped until it is saved again.
                tracing::warn!(slot_id = %slot_id, err = %restore.kind(), "previous sidecar bearer token was not restored");
                return Err(UnifiedChannelError::Internal(format!(
                    "{err}; the previous bearer token could not be restored, so the slot stays stopped until it is saved again"
                )));
            }
            self.restart_previous(&slot_id, existing.as_ref()).await;
            return Err(UnifiedChannelError::Internal(err));
        }
        if merged.enabled {
            self.start_slot(&merged)
                .await
                .map_err(UnifiedChannelError::NotAvailable)?;
        }
        Ok(BotChannelResult::SidecarSlot {
            slot: self.view(&merged),
        })
    }

    /// After a failed save: the previous generation starts again when its settings had it on.
    async fn restart_previous(
        self: &Arc<Self>,
        slot_id: &str,
        previous: Option<&SidecarSlotManifest>,
    ) {
        if let Some(old) = previous.filter(|e| e.enabled)
            && let Err(restart) = self.start_slot(old).await
        {
            tracing::warn!(slot_id = %slot_id, err = %restart, "previous sidecar slot did not restart");
        }
    }

    /// Reopens the event stream from the committed cursor without `POST /shutdown`. A slot that
    /// stopped (for example after rejected credentials) is started again from its manifest.
    pub async fn reconnect_slot(
        self: &Arc<Self>,
        slot_id: &str,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        let _dir = self.lock_for_op().await?;
        let m = self.manifest(slot_id)?;
        if !m.enabled {
            return Err(UnifiedChannelError::InvalidRequest(
                "Turn the sidecar slot on before reconnecting it".into(),
            ));
        }
        let live = self
            .registry
            .get(slot_id)
            .filter(|s| !pump_slot_stopped(s.summary().state));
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
        let _dir = self.lock_for_op().await?;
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

    /// Stops the slot (`POST /shutdown`) and deletes its manifest, token and state. An
    /// unreadable manifest is removed too.
    pub async fn remove_slot(
        &self,
        slot_id: &str,
    ) -> Result<BotChannelResult, UnifiedChannelError> {
        let _dir = self.lock_for_op().await?;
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

/// Status of a slot whose stream is not registered yet (starting) or could not be (failed).
fn placeholder_summary(
    m: &SidecarSlotManifest,
    state: SidecarSlotState,
    last_error: Option<String>,
) -> goat2_contracts::SidecarSlotSummary {
    goat2_contracts::SidecarSlotSummary {
        id: m.slot_id.clone(),
        display_name: m.display_name.clone(),
        base_url: m.base_url.clone(),
        state,
        healthy: false,
        backpressure_policy: m.backpressure_policy,
        consecutive_failures: 0,
        reconnect_count: 0,
        events_received: 0,
        events_dropped: 0,
        last_event_id: None,
        last_heartbeat_ms: None,
        last_error,
    }
}

fn pump_slot_stopped(state: SidecarSlotState) -> bool {
    matches!(
        state,
        SidecarSlotState::Failed | SidecarSlotState::Stopping | SidecarSlotState::Stopped
    )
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
