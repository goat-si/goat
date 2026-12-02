//! Live Slack runtime supervisor: owns [`SlackChannelManager`], sidecar process lifecycle,
//! OpenRaft/single-node lease renewal, inbound routing into GOAT threads, and durable outbox
//! reply flushing.
//!
//! When no Slack connection is configured or enabled, [`SlackRuntime`] remains completely idle
//! (zero background tasks, zero timers, zero spawned sidecars).

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use goat2_contracts::{
    BotId, EngineConfig, InputSource, ItemId, ModelSelection, ProviderInstanceId, ReplyAddress,
    RunId, RuntimeMode, SlackConnectionConfig, SlackConnectionStatus, ThreadId, ThreadKind,
};
use tokio::sync::{Notify, mpsc};

use crate::core::actor::{Msg, NewInput};
use crate::core::commands::{DEFAULT_CODEX_MODEL, NewThread, create_thread};
use crate::core::{Host, Inner};
use crate::secrets::store::{SecretStore, StoreError};

/// Lightweight in-memory [`SecretStore`] used only by [`SlackRuntime::in_memory`] and disk-open fallback.
struct MemorySecretStore {
    values: Mutex<HashMap<String, Vec<u8>>>,
    consume: Arc<Mutex<()>>,
}

impl Default for MemorySecretStore {
    fn default() -> Self {
        Self {
            values: Mutex::new(HashMap::new()),
            consume: Arc::new(Mutex::new(())),
        }
    }
}

impl SecretStore for MemorySecretStore {
    fn directory(&self) -> Option<&Path> {
        None
    }

    fn get(&self, name: &str) -> Result<Option<Vec<u8>>, StoreError> {
        Ok(self
            .values
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(name)
            .cloned())
    }

    fn set(&self, name: &str, value: &[u8]) -> Result<(), StoreError> {
        self.values
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(name.to_owned(), value.to_vec());
        Ok(())
    }

    fn create(&self, name: &str, value: &[u8]) -> Result<(), StoreError> {
        let mut map = self.values.lock().unwrap_or_else(|p| p.into_inner());
        if map.contains_key(name) {
            return Err(StoreError::Persist(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "secret already exists",
            )));
        }
        map.insert(name.to_owned(), value.to_vec());
        Ok(())
    }

    fn remove(&self, name: &str) -> Result<(), StoreError> {
        self.values
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(name);
        Ok(())
    }

    fn remove_present(&self, name: &str) -> Result<bool, StoreError> {
        Ok(self
            .values
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(name)
            .is_some())
    }

    fn consume_lock(&self) -> Arc<Mutex<()>> {
        Arc::clone(&self.consume)
    }

    fn names(&self) -> Result<Vec<String>, StoreError> {
        Ok(self
            .values
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .keys()
            .cloned()
            .collect())
    }
}

use super::auth::SlackAuthGuard;
use super::dedup::SlackDedupStore;
use super::lease::{OpenRaftControlLeaseBackend, SlackLeaseCoordinator};
use super::outbox::SlackOutboxLedger;
use super::sidecar::{
    EngineHelperSidecarFactory, SlackSidecarEvent, SlackSidecarFactory, SlackSidecarInbound,
    SlackSidecarInteractive, SlackSidecarSession, SlackSidecarSlashCommand,
    SlackSidecarStartParams,
};
use super::{
    AcceptedSlackInput, SlackChannelManager, SlackConfigureRequest, SlackDeliveryResult,
    SlackInboundEvent, SlackIngestOutcome, SlackLeaseRenewOutcome, SlackManagerError,
    redact_slack_error,
};

const OUTBOX_FLUSH_BATCH_LIMIT: usize = 16;
const OUTBOX_RETRY_POLL_INTERVAL: Duration = Duration::from_secs(2);

/// Returns current Unix timestamp in milliseconds.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Deterministic idempotency key for an outbound Slack reply produced by a GOAT thread turn.
pub fn reply_idempotency_key(
    thread_id: &ThreadId,
    run_id: &RunId,
    item_id: Option<&ItemId>,
) -> String {
    format!(
        "slack-reply:{}:{}:{}",
        thread_id.as_str(),
        run_id.as_str(),
        item_id.map(ItemId::as_str).unwrap_or("final")
    )
}

/// Combined ping result returned by [`SlackRuntime::test_ping`].
#[derive(Debug, Clone)]
pub struct SlackRuntimePingResult {
    pub ok: bool,
    pub connection_id: String,
    pub status: SlackConnectionStatus,
    pub ready: bool,
    pub has_app_token: bool,
    pub has_bot_token: bool,
    pub has_signing_secret: bool,
    pub lease_active: bool,
    pub lease_seq: Option<u64>,
    pub latency_ms: u64,
    pub team_name: Option<String>,
    pub bot_user_id: Option<String>,
    pub message: String,
}

struct ActiveConnection {
    session: Option<Arc<dyn SlackSidecarSession>>,
    supervisor_task: Option<tokio::task::AbortHandle>,
    outbox_notify: Arc<Notify>,
    team_name: Option<String>,
}

/// Host-attached runtime coordinating Slack connections, sidecars, inbound dispatch, and outbox replies.
pub struct SlackRuntime {
    manager: Arc<SlackChannelManager>,
    lease_backend: Arc<OpenRaftControlLeaseBackend>,
    machine_id: String,
    host_inner: Mutex<Option<Weak<Inner>>>,
    sidecar_factory: Mutex<Option<Arc<dyn SlackSidecarFactory>>>,
    active: Mutex<HashMap<String, ActiveConnection>>,
    conversation_threads: Mutex<HashMap<String, ThreadId>>,
}

impl SlackRuntime {
    /// Opens a durable [`SlackRuntime`] under `<data_dir>/slack` backed by `lease_backend`.
    ///
    /// Stays completely idle (spawns no tasks or sidecars) until a connection is started.
    pub fn open(
        data_dir: &Path,
        machine_id: impl Into<String>,
        lease_backend: Arc<OpenRaftControlLeaseBackend>,
    ) -> Arc<Self> {
        let state_dir = data_dir.join("slack");
        let secrets_dir = data_dir.join("secrets");
        let manager = match SlackChannelManager::open_at(
            &state_dir,
            &secrets_dir,
            lease_backend.clone(),
        ) {
            Ok(mgr) => Arc::new(mgr),
            Err(err) => {
                tracing::warn!(
                    error = %redact_slack_error(&err.to_string(), &[]),
                    "failed to open durable Slack state; falling back to in-memory Slack manager"
                );
                let leases = Arc::new(SlackLeaseCoordinator::new(lease_backend.clone()));
                let dedup = Arc::new(
                    SlackDedupStore::open_in_memory().expect("in-memory slack dedup store"),
                );
                let outbox = Arc::new(
                    SlackOutboxLedger::open_in_memory().expect("in-memory slack outbox ledger"),
                );
                let auth =
                    Arc::new(SlackAuthGuard::open_in_memory().expect("in-memory slack auth guard"));
                Arc::new(SlackChannelManager::new(
                    Arc::new(MemorySecretStore::default()),
                    leases,
                    dedup,
                    outbox,
                    auth,
                ))
            }
        };

        let factory = EngineHelperSidecarFactory::from_env()
            .map(|f| Arc::new(f) as Arc<dyn SlackSidecarFactory>);

        Arc::new(Self {
            manager,
            lease_backend,
            machine_id: machine_id.into(),
            host_inner: Mutex::new(None),
            sidecar_factory: Mutex::new(factory),
            active: Mutex::new(HashMap::new()),
            conversation_threads: Mutex::new(HashMap::new()),
        })
    }

    /// Creates an isolated in-memory [`SlackRuntime`] for deterministic tests.
    pub fn in_memory(
        machine_id: impl Into<String>,
        lease_backend: Arc<OpenRaftControlLeaseBackend>,
    ) -> Arc<Self> {
        let leases = Arc::new(SlackLeaseCoordinator::new(lease_backend.clone()));
        let dedup =
            Arc::new(SlackDedupStore::open_in_memory().expect("in-memory slack dedup store"));
        let outbox =
            Arc::new(SlackOutboxLedger::open_in_memory().expect("in-memory slack outbox ledger"));
        let auth = Arc::new(SlackAuthGuard::open_in_memory().expect("in-memory slack auth guard"));
        let manager = Arc::new(SlackChannelManager::new(
            Arc::new(MemorySecretStore::default()),
            leases,
            dedup,
            outbox,
            auth,
        ));
        Arc::new(Self {
            manager,
            lease_backend,
            machine_id: machine_id.into(),
            host_inner: Mutex::new(None),
            sidecar_factory: Mutex::new(None),
            active: Mutex::new(HashMap::new()),
            conversation_threads: Mutex::new(HashMap::new()),
        })
    }

    /// Attaches a weak handle to the owning [`Host`] so accepted inbound Slack events can create
    /// or send inputs into GOAT threads without creating a reference cycle.
    pub(crate) fn attach_host(&self, inner: Weak<Inner>) {
        *self
            .host_inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(inner);
    }

    /// Replaces the sidecar factory (used in tests to inject a deterministic fake sidecar).
    pub fn set_sidecar_factory(&self, factory: Option<Arc<dyn SlackSidecarFactory>>) {
        *self
            .sidecar_factory
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = factory;
    }

    pub fn manager(&self) -> &Arc<SlackChannelManager> {
        &self.manager
    }

    pub fn lease_backend(&self) -> &Arc<OpenRaftControlLeaseBackend> {
        &self.lease_backend
    }

    pub fn machine_id(&self) -> &str {
        &self.machine_id
    }

    /// Returns the number of currently active supervised Slack connections (0 when idle).
    pub fn active_connection_count(&self) -> usize {
        self.active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }

    /// Saves Slack connection settings and starts or stops the connection runtime accordingly.
    pub async fn save_settings(
        self: &Arc<Self>,
        req: SlackConfigureRequest,
    ) -> Result<SlackConnectionConfig, SlackManagerError> {
        let connection_id = req.connection_id.trim().to_owned();
        let manager = Arc::clone(&self.manager);
        let ts = now_ms();
        let cfg = tokio::task::spawn_blocking(move || manager.configure_connection(req, ts))
            .await
            .map_err(|err| {
                SlackManagerError::Lease(super::lease::LeaseError::Backend(err.to_string()))
            })??;

        if cfg.enabled && cfg.has_app_token && cfg.has_bot_token {
            match self.start_or_restart_connection(&connection_id).await {
                Ok(started) => return Ok(started),
                Err(err) => {
                    let msg = redact_slack_error(&err.to_string(), &[]);
                    let mgr = Arc::clone(&self.manager);
                    let cid = connection_id.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        let _ = mgr.record_error(&cid, &msg);
                    })
                    .await;
                }
            }
        } else if !cfg.enabled {
            let _ = self.disconnect(&connection_id).await;
        }

        let manager = Arc::clone(&self.manager);
        let ts = now_ms();
        let latest =
            tokio::task::spawn_blocking(move || manager.get_connection(&connection_id, ts))
                .await
                .map_err(|err| {
                    SlackManagerError::Lease(super::lease::LeaseError::Backend(err.to_string()))
                })??;
        Ok(latest.unwrap_or(cfg))
    }

    /// Reconnects a configured Slack connection (reacquiring lease with a monotonic fence bump
    /// and restarting its sidecar if configured).
    pub async fn reconnect(
        self: &Arc<Self>,
        connection_id: &str,
    ) -> Result<SlackConnectionConfig, SlackManagerError> {
        self.stop_sidecar_only(connection_id, "reconnect").await;
        let manager = Arc::clone(&self.manager);
        let cid = connection_id.to_owned();
        let machine_id = self.machine_id.clone();
        let ts = now_ms();
        let cfg = tokio::task::spawn_blocking(move || {
            manager.reconnect_connection(&cid, &machine_id, ts)
        })
        .await
        .map_err(|err| {
            SlackManagerError::Lease(super::lease::LeaseError::Backend(err.to_string()))
        })??;

        self.launch_supervisor_if_available(connection_id, &cfg)
            .await;

        let manager = Arc::clone(&self.manager);
        let cid = connection_id.to_owned();
        let ts = now_ms();
        let latest = tokio::task::spawn_blocking(move || manager.get_connection(&cid, ts))
            .await
            .map_err(|err| {
                SlackManagerError::Lease(super::lease::LeaseError::Backend(err.to_string()))
            })??;
        Ok(latest.unwrap_or(cfg))
    }

    /// Disconnects a Slack connection, stopping any sidecar and releasing its control lease.
    pub async fn disconnect(
        &self,
        connection_id: &str,
    ) -> Result<SlackConnectionConfig, SlackManagerError> {
        self.stop_sidecar_only(connection_id, "disconnect").await;
        let manager = Arc::clone(&self.manager);
        let cid = connection_id.to_owned();
        let machine_id = self.machine_id.clone();
        let ts = now_ms();
        tokio::task::spawn_blocking(move || manager.stop_connection(&cid, &machine_id, ts))
            .await
            .map_err(|err| {
                SlackManagerError::Lease(super::lease::LeaseError::Backend(err.to_string()))
            })?
    }

    /// Runs a live sidecar ping (when running) or manager readiness check, never exposing tokens.
    pub async fn test_ping(
        &self,
        connection_id: &str,
    ) -> Result<SlackRuntimePingResult, SlackManagerError> {
        let started = Instant::now();
        let active_session = {
            let guard = self
                .active
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.get(connection_id).and_then(|a| a.session.clone())
        };

        let mut live_ping = None;
        if let Some(session) = active_session
            && let Ok(ping) = session.ping(None).await
        {
            if ping.team_id.is_some() || ping.bot_user_id.is_some() {
                let mgr = Arc::clone(&self.manager);
                let cid = connection_id.to_owned();
                let tid = ping.team_id.clone();
                let buid = ping.bot_user_id.clone();
                let _ =
                    tokio::task::spawn_blocking(move || mgr.update_identity(&cid, tid, buid)).await;
            }
            if let Some(ref team_name) = ping.team_name {
                let mut guard = self
                    .active
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if let Some(entry) = guard.get_mut(connection_id) {
                    entry.team_name = Some(team_name.clone());
                }
            }
            live_ping = Some(ping);
        }

        let manager = Arc::clone(&self.manager);
        let cid = connection_id.to_owned();
        let ts = now_ms();
        let (report, cfg) = tokio::task::spawn_blocking(move || {
            let report = manager.test_ping(&cid, ts)?;
            let cfg = manager.get_connection(&cid, ts)?;
            Ok::<_, SlackManagerError>((report, cfg))
        })
        .await
        .map_err(|err| {
            SlackManagerError::Lease(super::lease::LeaseError::Backend(err.to_string()))
        })??;

        let cached_team_name = {
            let guard = self
                .active
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard
                .get(connection_id)
                .and_then(|entry| entry.team_name.clone())
        };

        let elapsed_ms = started.elapsed().as_millis() as u64;
        if let Some(ping) = live_ping {
            return Ok(SlackRuntimePingResult {
                ok: ping.ok && report.ready,
                connection_id: report.connection_id,
                status: report.status,
                ready: ping.ready && report.ready,
                has_app_token: report.has_app_token,
                has_bot_token: report.has_bot_token,
                has_signing_secret: report.has_signing_secret,
                lease_active: report.lease_active,
                lease_seq: report.lease_seq,
                latency_ms: ping.latency_ms.max(elapsed_ms),
                team_name: ping.team_name.or(cached_team_name),
                bot_user_id: ping.bot_user_id.or_else(|| cfg.and_then(|c| c.bot_user_id)),
                message: ping.message,
            });
        }

        Ok(SlackRuntimePingResult {
            ok: report.ready,
            connection_id: report.connection_id,
            status: report.status,
            ready: report.ready,
            has_app_token: report.has_app_token,
            has_bot_token: report.has_bot_token,
            has_signing_secret: report.has_signing_secret,
            lease_active: report.lease_active,
            lease_seq: report.lease_seq,
            latency_ms: elapsed_ms,
            team_name: cached_team_name,
            bot_user_id: cfg.and_then(|c| c.bot_user_id),
            message: report.message,
        })
    }

    /// Reply-loop hook invoked by `core/actor.rs` when a turn triggered by `InputSource::Slack`
    /// completes with a final assistant message.
    ///
    /// Enqueues the reply durably into the outbox with a deterministic idempotency key derived
    /// from `(thread_id, run_id, item_id)` so retries never duplicate, then wakes the outbox
    /// flusher if a sidecar is active.
    pub async fn on_turn_completed(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
        item_id: Option<&ItemId>,
        connection_id: &str,
        reply_address: ReplyAddress,
        reply_text: &str,
    ) {
        let text = reply_text.trim();
        if text.is_empty() {
            return;
        }
        let idempotency_key = reply_idempotency_key(thread_id, run_id, item_id);
        let manager = Arc::clone(&self.manager);
        let cid = connection_id.to_owned();
        let machine_id = self.machine_id.clone();
        let text = text.to_owned();
        let ts = now_ms();

        let enqueued = tokio::task::spawn_blocking(move || {
            let Ok(Some(lease)) = manager.leases().state(&cid, ts) else {
                return Ok(false);
            };
            if !lease.active || lease.holder_machine_id.as_deref() != Some(machine_id.as_str()) {
                return Ok(false);
            }
            manager
                .enqueue_reply(
                    &cid,
                    &machine_id,
                    lease.lease_seq,
                    idempotency_key,
                    reply_address,
                    text,
                    ts,
                )
                .map(|_| true)
        })
        .await;

        match enqueued {
            Ok(Ok(true)) => {
                self.notify_outbox(connection_id);
            }
            Ok(Ok(false)) => {
                tracing::debug!(
                    connection_id = %connection_id,
                    thread_id = %thread_id,
                    "skipping Slack reply enqueue: local machine does not hold an active lease"
                );
            }
            Ok(Err(err)) => {
                tracing::warn!(
                    connection_id = %connection_id,
                    thread_id = %thread_id,
                    error = %redact_slack_error(&err.to_string(), &[]),
                    "failed to enqueue Slack reply into outbox"
                );
            }
            Err(err) => {
                tracing::warn!(
                    connection_id = %connection_id,
                    error = %err,
                    "Slack reply enqueue task panicked"
                );
            }
        }
    }

    /// Gracefully shuts down all active Slack sidecars and releases leases held by this machine.
    pub async fn shutdown(&self) {
        let drained: Vec<(String, ActiveConnection)> = {
            let mut guard = self
                .active
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.drain().collect()
        };

        for (cid, active) in drained {
            if let Some(handle) = active.supervisor_task {
                handle.abort();
            }
            if let Some(session) = active.session {
                let _ = session.stop("host_shutdown").await;
            }
            let manager = Arc::clone(&self.manager);
            let machine_id = self.machine_id.clone();
            let ts = now_ms();
            let _ = tokio::task::spawn_blocking(move || {
                let _ = manager.stop_connection(&cid, &machine_id, ts);
            })
            .await;
        }
    }

    async fn start_or_restart_connection(
        self: &Arc<Self>,
        connection_id: &str,
    ) -> Result<SlackConnectionConfig, SlackManagerError> {
        self.stop_sidecar_only(connection_id, "reconfigure").await;
        let manager = Arc::clone(&self.manager);
        let cid = connection_id.to_owned();
        let machine_id = self.machine_id.clone();
        let ts = now_ms();
        let cfg =
            tokio::task::spawn_blocking(move || manager.start_connection(&cid, &machine_id, ts))
                .await
                .map_err(|err| {
                    SlackManagerError::Lease(super::lease::LeaseError::Backend(err.to_string()))
                })??;

        self.launch_supervisor_if_available(connection_id, &cfg)
            .await;
        Ok(cfg)
    }

    async fn launch_supervisor_if_available(
        self: &Arc<Self>,
        connection_id: &str,
        cfg: &SlackConnectionConfig,
    ) {
        let Some(lease) = cfg.lease.as_ref().filter(|l| l.active) else {
            return;
        };
        let lease_seq = lease.lease_seq;
        let lease_expires_at_ms = lease.expires_at_ms;

        let factory = self
            .sidecar_factory
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let Some(factory) = factory else {
            return;
        };

        let manager = Arc::clone(&self.manager);
        let cid = connection_id.to_owned();
        let tokens = tokio::task::spawn_blocking(move || manager.load_tokens(&cid)).await;
        let (app_token, bot_token) = match tokens {
            Ok(Ok((Some(app), Some(bot)))) => (app, bot),
            _ => return,
        };

        let (events_tx, events_rx) = mpsc::unbounded_channel();
        let session = match factory.spawn(events_tx) {
            Ok(session) => session,
            Err(err) => {
                let mgr = Arc::clone(&self.manager);
                let cid = connection_id.to_owned();
                let _ = tokio::task::spawn_blocking(move || {
                    let _ = mgr.record_error(&cid, &err);
                })
                .await;
                return;
            }
        };

        let start_params = SlackSidecarStartParams {
            connection_id: connection_id.to_owned(),
            app_token,
            bot_token,
            bot_user_id: cfg.bot_user_id.clone(),
            team_id: cfg.team_id.clone(),
            initial_lease_seq: lease_seq,
            initial_lease_expires_at_ms: lease_expires_at_ms,
            channel_scope: cfg.channel_scope,
            allowed_channel_ids: cfg.allowed_channel_ids.clone(),
        };

        let start_res = match session.start(start_params).await {
            Ok(res) => res,
            Err(err) => {
                let _ = session.stop("start_failed").await;
                let mgr = Arc::clone(&self.manager);
                let cid = connection_id.to_owned();
                let _ = tokio::task::spawn_blocking(move || {
                    let _ = mgr.record_error(&cid, &err);
                })
                .await;
                return;
            }
        };

        if start_res.team_id.is_some() || start_res.bot_user_id.is_some() {
            let mgr = Arc::clone(&self.manager);
            let cid = connection_id.to_owned();
            let tid = start_res.team_id.clone();
            let buid = start_res.bot_user_id.clone();
            let _ = tokio::task::spawn_blocking(move || mgr.update_identity(&cid, tid, buid)).await;
        }

        let outbox_notify = Arc::new(Notify::new());
        let runtime = Arc::clone(self);
        let cid = connection_id.to_owned();
        let session_for_task = Arc::clone(&session);
        let notify_for_task = Arc::clone(&outbox_notify);
        let supervisor_task = tokio::spawn(async move {
            runtime
                .run_connection_supervisor(
                    cid,
                    lease_seq,
                    session_for_task,
                    events_rx,
                    notify_for_task,
                )
                .await;
        })
        .abort_handle();

        self.active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                connection_id.to_owned(),
                ActiveConnection {
                    session: Some(session),
                    supervisor_task: Some(supervisor_task),
                    outbox_notify,
                    team_name: start_res.team_name,
                },
            );
        self.notify_outbox(connection_id);
    }

    async fn stop_sidecar_only(&self, connection_id: &str, reason: &str) {
        let removed = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(connection_id);
        if let Some(active) = removed {
            if let Some(handle) = active.supervisor_task {
                handle.abort();
            }
            if let Some(session) = active.session {
                let _ = session.stop(reason).await;
            }
        }
    }

    fn notify_outbox(&self, connection_id: &str) {
        let notify = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(connection_id)
            .map(|a| Arc::clone(&a.outbox_notify));
        if let Some(notify) = notify {
            notify.notify_one();
        }
    }

    async fn run_connection_supervisor(
        self: Arc<Self>,
        connection_id: String,
        mut lease_seq: u64,
        session: Arc<dyn SlackSidecarSession>,
        mut events_rx: mpsc::UnboundedReceiver<SlackSidecarEvent>,
        outbox_notify: Arc<Notify>,
    ) {
        let renew_every =
            Duration::from_millis((self.manager.leases().default_ttl_ms() / 3).max(1_000));
        let mut renew_tick = tokio::time::interval(renew_every);
        renew_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        renew_tick.tick().await; // consume immediate first tick

        let mut outbox_tick = tokio::time::interval(OUTBOX_RETRY_POLL_INTERVAL);
        outbox_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        outbox_tick.tick().await;

        loop {
            tokio::select! {
                maybe_event = events_rx.recv() => {
                    let Some(event) = maybe_event else {
                        break;
                    };
                    if !self.handle_sidecar_event(&connection_id, lease_seq, &session, event).await {
                        break;
                    }
                }
                _ = renew_tick.tick() => {
                    let mgr = Arc::clone(&self.manager);
                    let cid = connection_id.clone();
                    let mid = self.machine_id.clone();
                    let ts = now_ms();
                    let renewed = tokio::task::spawn_blocking(move || {
                        mgr.renew_lease(&cid, &mid, lease_seq, ts)
                    }).await;
                    match renewed {
                        Ok(Ok(SlackLeaseRenewOutcome::Renewed(state))) => {
                            lease_seq = state.lease_seq;
                            let _ = session
                                .renew_lease(&connection_id, state.lease_seq, state.expires_at_ms)
                                .await;
                        }
                        Ok(Ok(SlackLeaseRenewOutcome::Lost { .. })) | Ok(Err(_)) | Err(_) => {
                            let _ = session.stop("lease_lost").await;
                            break;
                        }
                    }
                }
                _ = outbox_notify.notified() => {
                    self.flush_connection_outbox(&connection_id, lease_seq, &session).await;
                }
                _ = outbox_tick.tick() => {
                    self.flush_connection_outbox(&connection_id, lease_seq, &session).await;
                }
            }
        }
    }

    async fn handle_sidecar_event(
        &self,
        connection_id: &str,
        lease_seq: u64,
        session: &Arc<dyn SlackSidecarSession>,
        event: SlackSidecarEvent,
    ) -> bool {
        match event {
            SlackSidecarEvent::Inbound(inbound) => {
                self.process_inbound_message(inbound).await;
                true
            }
            SlackSidecarEvent::Interactive(interactive) => {
                self.process_interactive(interactive).await;
                true
            }
            SlackSidecarEvent::SlashCommand(slash) => {
                self.process_slash_command(slash).await;
                true
            }
            SlackSidecarEvent::Status { state, last_error } => {
                let mapped = match state.as_str() {
                    "connected" => SlackConnectionStatus::Connected,
                    "connecting" => SlackConnectionStatus::Connecting,
                    "reconnecting" => SlackConnectionStatus::Reconnecting,
                    "error" => SlackConnectionStatus::Error,
                    "stopped" | "lease_lost" => SlackConnectionStatus::Disabled,
                    _ => return true,
                };
                let mgr = Arc::clone(&self.manager);
                let cid = connection_id.to_owned();
                let _ = tokio::task::spawn_blocking(move || {
                    let _ = mgr.mark_status(&cid, mapped, last_error.as_deref());
                })
                .await;
                true
            }
            SlackSidecarEvent::LeaseLost { reason, .. } => {
                let mgr = Arc::clone(&self.manager);
                let cid = connection_id.to_owned();
                let _ = tokio::task::spawn_blocking(move || {
                    let _ =
                        mgr.mark_status(&cid, SlackConnectionStatus::Reconnecting, Some(&reason));
                })
                .await;
                let _ = session.stop("lease_lost").await;
                false
            }
            SlackSidecarEvent::Revoked { kind } => {
                let mgr = Arc::clone(&self.manager);
                let cid = connection_id.to_owned();
                let _ = tokio::task::spawn_blocking(move || {
                    let _ = mgr.record_error(&cid, &format!("Slack token revoked ({kind})"));
                })
                .await;
                let _ = session.stop("revoked").await;
                false
            }
            SlackSidecarEvent::Error {
                message, retryable, ..
            } => {
                if !retryable {
                    let mgr = Arc::clone(&self.manager);
                    let cid = connection_id.to_owned();
                    let _ = tokio::task::spawn_blocking(move || {
                        let _ = mgr.record_error(&cid, &message);
                    })
                    .await;
                }
                let _ = lease_seq;
                true
            }
        }
    }

    async fn process_inbound_message(&self, inbound: SlackSidecarInbound) {
        let event = SlackInboundEvent {
            connection_id: inbound.connection_id,
            holder_machine_id: self.machine_id.clone(),
            lease_seq: inbound.lease_seq,
            event_id: inbound.event_id,
            client_msg_id: inbound.client_msg_id,
            team_id: inbound.team_id,
            channel_id: inbound.channel_id,
            is_direct_message: inbound.is_direct_message,
            user_id: inbound.user_id,
            thread_ts: inbound.thread_ts,
            message_ts: inbound.message_ts,
            reply_broadcast: inbound.reply_broadcast,
            text: inbound.text,
            requested_runtime_mode: None,
            from_me: false,
            is_bot_message: false,
        };
        self.ingest_and_dispatch(event).await;
    }

    async fn process_interactive(&self, interactive: SlackSidecarInteractive) {
        let Some(channel_id) = interactive.channel_id else {
            return;
        };
        let action_label = interactive
            .action_id
            .as_deref()
            .or(interactive.callback_id.as_deref())
            .unwrap_or(&interactive.interaction_type);
        let text = match interactive.action_value.as_deref() {
            Some(val) if !val.is_empty() => format!("[slack action {action_label}] {val}"),
            _ => format!("[slack action {action_label}]"),
        };
        let message_ts = interactive
            .message_ts
            .unwrap_or_else(|| interactive.envelope_id.clone());
        let event = SlackInboundEvent {
            connection_id: interactive.connection_id,
            holder_machine_id: self.machine_id.clone(),
            lease_seq: interactive.lease_seq,
            event_id: Some(interactive.envelope_id),
            client_msg_id: None,
            team_id: interactive.team_id,
            channel_id: channel_id.clone(),
            is_direct_message: channel_id.starts_with('D'),
            user_id: interactive.user_id,
            thread_ts: interactive.thread_ts,
            message_ts,
            reply_broadcast: false,
            text,
            requested_runtime_mode: None,
            from_me: false,
            is_bot_message: false,
        };
        self.ingest_and_dispatch(event).await;
    }

    async fn process_slash_command(&self, slash: SlackSidecarSlashCommand) {
        let text = if slash.text.trim().is_empty() {
            slash.command
        } else {
            format!("{} {}", slash.command, slash.text.trim())
        };
        let event = SlackInboundEvent {
            connection_id: slash.connection_id,
            holder_machine_id: self.machine_id.clone(),
            lease_seq: slash.lease_seq,
            event_id: Some(slash.envelope_id.clone()),
            client_msg_id: None,
            team_id: slash.team_id,
            channel_id: slash.channel_id.clone(),
            is_direct_message: slash.channel_id.starts_with('D'),
            user_id: slash.user_id,
            thread_ts: None,
            message_ts: slash.envelope_id,
            reply_broadcast: false,
            text,
            requested_runtime_mode: None,
            from_me: false,
            is_bot_message: false,
        };
        self.ingest_and_dispatch(event).await;
    }

    async fn ingest_and_dispatch(&self, event: SlackInboundEvent) {
        let connection_id = event.connection_id.clone();
        let lease_seq = event.lease_seq;
        let manager = Arc::clone(&self.manager);
        let ts = now_ms();
        let outcome = tokio::task::spawn_blocking(move || manager.ingest_event(event, ts)).await;
        let Ok(Ok(outcome)) = outcome else {
            return;
        };

        match outcome {
            SlackIngestOutcome::Accepted(accepted) => {
                self.dispatch_accepted_to_host(*accepted).await;
            }
            SlackIngestOutcome::AccountLinked {
                goat_account_id,
                reply_address,
                ..
            } => {
                let mgr = Arc::clone(&self.manager);
                let mid = self.machine_id.clone();
                let cid = connection_id.clone();
                let idem = format!("link-ok:{cid}:{goat_account_id}:{ts}");
                let _ = tokio::task::spawn_blocking(move || {
                    let _ = mgr.enqueue_reply(
                        &cid,
                        &mid,
                        lease_seq,
                        idem,
                        reply_address,
                        "Your Slack account is now linked to GOAT.",
                        ts,
                    );
                })
                .await;
                self.notify_outbox(&connection_id);
            }
            SlackIngestOutcome::LinkCodeRejected { reply_address } => {
                let mgr = Arc::clone(&self.manager);
                let mid = self.machine_id.clone();
                let cid = connection_id.clone();
                let idem = format!("link-err:{cid}:{ts}");
                let _ = tokio::task::spawn_blocking(move || {
                    let _ = mgr.enqueue_reply(
                        &cid,
                        &mid,
                        lease_seq,
                        idem,
                        reply_address,
                        "Invalid or expired link code. Generate a new code in GOAT Settings → Slack.",
                        ts,
                    );
                })
                .await;
                self.notify_outbox(&connection_id);
            }
            SlackIngestOutcome::IgnoredSelfLoop { .. }
            | SlackIngestOutcome::Duplicate { .. }
            | SlackIngestOutcome::Denied { .. }
            | SlackIngestOutcome::RejectedStaleLease { .. } => {}
        }
    }

    async fn dispatch_accepted_to_host(&self, accepted: AcceptedSlackInput) {
        let host = {
            let guard = self
                .host_inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.as_ref().and_then(Weak::upgrade).map(Host::from_inner)
        };
        let Some(host) = host else {
            return;
        };

        let conv_key = match &accepted.input_source {
            InputSource::Slack {
                connection_id,
                channel_id,
                thread_ts,
                message_ts,
                ..
            } => {
                let root = thread_ts.as_deref().unwrap_or(message_ts.as_str());
                format!("{connection_id}:{channel_id}:{root}")
            }
            _ => return,
        };

        let thread_id = self.resolve_or_create_thread(
            &host,
            &conv_key,
            accepted.bound_bot_id.as_ref(),
            &accepted.effective_runtime_mode,
        );
        let Some(thread_id) = thread_id else {
            return;
        };

        let client_request_id = format!("slack-in-{}", uuid::Uuid::new_v4());
        let input = NewInput {
            caller_run: None,
            from: accepted.input_source,
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            text: accepted.text,
            attachments: Vec::new(),
            mode: None,
            client_request_id,
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        if host.send(&thread_id, Msg::Input(input, tx)) {
            let _ = rx.await;
        }
    }

    fn resolve_or_create_thread(
        &self,
        host: &Host,
        conv_key: &str,
        bound_bot_id: Option<&BotId>,
        effective_runtime_mode: &RuntimeMode,
    ) -> Option<ThreadId> {
        if let Some(existing) = self
            .conversation_threads
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(conv_key)
            .cloned()
            && host.inner.store.card(&existing).is_some()
        {
            return Some(existing);
        }

        if let Some(bot_id) = bound_bot_id {
            let bot_thread = host
                .inner
                .store
                .cards()
                .into_iter()
                .find(|c| c.bot_id.as_ref() == Some(bot_id))
                .map(|c| c.id);
            if let Some(tid) = bot_thread {
                self.conversation_threads
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .insert(conv_key.to_owned(), tid.clone());
                return Some(tid);
            }
        }

        let selection = ModelSelection {
            instance_id: ProviderInstanceId("codex".to_owned()),
            model: DEFAULT_CODEX_MODEL.to_owned(),
            options: None,
        };
        let card = create_thread(
            host,
            None,
            NewThread {
                kind: ThreadKind::User,
                title: "Slack thread".to_owned(),
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                engine: EngineConfig {
                    provider_instance_id: selection.instance_id.clone(),
                    model_selection: selection,
                    runtime_mode: effective_runtime_mode.clone(),
                    cwd: host.inner.opts.default_cwd.clone(),
                },
                project_id: None,
            },
        )
        .ok()?;

        self.conversation_threads
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(conv_key.to_owned(), card.id.clone());
        Some(card.id)
    }

    async fn flush_connection_outbox(
        &self,
        connection_id: &str,
        lease_seq: u64,
        session: &Arc<dyn SlackSidecarSession>,
    ) {
        let mgr = Arc::clone(&self.manager);
        let cid = connection_id.to_owned();
        let mid = self.machine_id.clone();
        let claim_ts = now_ms();
        let claimed = tokio::task::spawn_blocking(move || {
            mgr.leases().verify_fence(&cid, &mid, lease_seq, claim_ts)?;
            Ok::<_, SlackManagerError>(mgr.outbox().claim_due(
                &cid,
                lease_seq,
                claim_ts,
                OUTBOX_FLUSH_BATCH_LIMIT,
            )?)
        })
        .await;

        let Ok(Ok(entries)) = claimed else {
            return;
        };

        for entry in entries {
            let mgr = Arc::clone(&self.manager);
            let cid = connection_id.to_owned();
            let mid = self.machine_id.clone();
            let check_ts = now_ms();
            let fence_ok = tokio::task::spawn_blocking(move || {
                mgr.leases().verify_fence(&cid, &mid, lease_seq, check_ts)
            })
            .await;
            if !matches!(fence_ok, Ok(Ok(()))) {
                break;
            }

            let delivery = match session
                .send(lease_seq, &entry.reply_address, &entry.text)
                .await
            {
                Ok(res) => res,
                Err(err) => SlackDeliveryResult::RetryableError {
                    message: err,
                    retry_after_ms: None,
                },
            };

            let mgr = Arc::clone(&self.manager);
            let cid = connection_id.to_owned();
            let outcome_ts = now_ms();
            let _ = tokio::task::spawn_blocking(move || match delivery {
                SlackDeliveryResult::Delivered { slack_message_ts } => {
                    let _ = mgr.outbox().mark_delivered(
                        &entry.outbox_id,
                        lease_seq,
                        &slack_message_ts,
                        outcome_ts,
                    );
                    let _ = mgr.record_spent_send(
                        &cid,
                        &entry.reply_address.channel_id,
                        &slack_message_ts,
                        Some(&entry.outbox_id),
                        outcome_ts,
                    );
                }
                SlackDeliveryResult::RetryableError {
                    message,
                    retry_after_ms,
                } => {
                    let _ = mgr.outbox().mark_retryable_failure(
                        &entry.outbox_id,
                        lease_seq,
                        &message,
                        retry_after_ms,
                        &[],
                        outcome_ts,
                    );
                }
                SlackDeliveryResult::PermanentError { message, .. } => {
                    let _ = mgr.outbox().mark_permanent_failure(
                        &entry.outbox_id,
                        lease_seq,
                        &message,
                        &[],
                        outcome_ts,
                    );
                }
                SlackDeliveryResult::Ambiguous {
                    code,
                    message,
                    delivered_timestamps,
                } => {
                    for ts in &delivered_timestamps {
                        let _ = mgr.record_spent_send(
                            &cid,
                            &entry.reply_address.channel_id,
                            ts,
                            Some(&entry.outbox_id),
                            outcome_ts,
                        );
                    }
                    let summary = format!("ambiguous:{code}: {message}");
                    let _ = mgr.outbox().mark_ambiguous_failure(
                        &entry.outbox_id,
                        lease_seq,
                        &summary,
                        &[],
                        outcome_ts,
                    );
                }
            })
            .await;
        }
    }
}
