//! Live Slack runtime supervisor: owns [`SlackChannelManager`], sidecar process lifecycle,
//! OpenRaft/single-node lease renewal, automatic boot resume & crash/lease-loss recovery,
//! inbound routing into GOAT threads with per-user runtime-mode ceilings, and durable outbox
//! reply flushing.
//!
//! When no Slack connection is configured or enabled, [`SlackRuntime`] remains completely idle
//! (zero background tasks, zero timers, zero spawned sidecars).

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use goat2_contracts::{
    BotId, EngineConfig, InputSource, ItemId, ModelSelection, ProviderInstanceId, ReplyAddress,
    RunId, RuntimeMode, ServerProviderState, SlackConnectionConfig, SlackConnectionStatus,
    ThreadId, ThreadKind,
};
use tokio::sync::{Notify, mpsc, watch};

use crate::core::actor::{Msg, NewInput};
use crate::core::commands::{DEFAULT_CODEX_MODEL, NewThread, create_thread};
use crate::core::{Host, Inner};
use crate::secrets::store::{SecretStore, StoreError};

use super::auth::{SlackAuthDenyReason, SlackAuthGuard};
use super::dedup::SlackDedupStore;
use super::lease::{LeaseError, OpenRaftControlLeaseBackend, SlackLeaseCoordinator};
use super::outbox::SlackOutboxLedger;
use super::sidecar::{
    EngineHelperSidecarFactory, SlackSidecarEvent, SlackSidecarFactory, SlackSidecarInbound,
    SlackSidecarInteractive, SlackSidecarSendError, SlackSidecarSession, SlackSidecarSlashCommand,
    SlackSidecarStartParams,
};
use super::{
    AcceptedSlackInput, SlackChannelManager, SlackConfigureRequest, SlackDeliveryResult,
    SlackInboundEvent, SlackIngestOutcome, SlackLeaseRenewOutcome, SlackManagerError,
    redact_slack_error,
};

const OUTBOX_FLUSH_BATCH_LIMIT: usize = 16;
const DEFAULT_OUTBOX_RETRY_POLL_INTERVAL: Duration = Duration::from_secs(2);
const DEFAULT_RECOVERY_BACKOFF_BASE: Duration = Duration::from_secs(1);
const DEFAULT_RECOVERY_BACKOFF_MAX: Duration = Duration::from_secs(30);
const SIDECAR_STOP_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_TRACKED_THREADS_ON_START: usize = 500;

/// Tunable supervisor timing options (used by production defaults and fast deterministic tests).
#[derive(Debug, Clone, Copy)]
pub struct SlackRuntimeOptions {
    pub backoff_base: Duration,
    pub backoff_max: Duration,
    pub outbox_poll_interval: Duration,
}

impl Default for SlackRuntimeOptions {
    fn default() -> Self {
        Self {
            backoff_base: DEFAULT_RECOVERY_BACKOFF_BASE,
            backoff_max: DEFAULT_RECOVERY_BACKOFF_MAX,
            outbox_poll_interval: DEFAULT_OUTBOX_RETRY_POLL_INTERVAL,
        }
    }
}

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

/// Returns current Unix timestamp in milliseconds.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Deterministic idempotency key for an outbound Slack reply produced by a GOAT thread turn.
///
/// Incorporates `(thread_id, run_id, item_id, channel_id, thread_ts)` so a single turn on a shared
/// bound bot thread that batches or steers messages from multiple Slack conversations enqueues one
/// distinct reply per target without colliding.
pub fn reply_idempotency_key(
    thread_id: &ThreadId,
    run_id: &RunId,
    item_id: Option<&ItemId>,
    reply_address: &ReplyAddress,
) -> String {
    format!(
        "slack-reply:{}:{}:{}:{}:{}",
        thread_id.as_str(),
        run_id.as_str(),
        item_id.map(ItemId::as_str).unwrap_or("final"),
        reply_address.channel_id,
        reply_address.thread_ts.as_deref().unwrap_or("top"),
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
    generation: u64,
    holder_machine_id: Option<String>,
    session: Option<Arc<dyn SlackSidecarSession>>,
    supervisor_task: Option<tokio::task::AbortHandle>,
    stop_tx: watch::Sender<bool>,
    outbox_notify: Arc<Notify>,
    team_name: Option<String>,
}

struct InitialLiveSession {
    holder_machine_id: String,
    lease_seq: u64,
    session: Arc<dyn SlackSidecarSession>,
    events_rx: mpsc::UnboundedReceiver<SlackSidecarEvent>,
}

enum SidecarLoopAction {
    Continue,
    Recover(String),
    StopPermanent,
}

enum LaunchAttempt {
    Started {
        live: InitialLiveSession,
        team_name: Option<String>,
    },
    NoFactory,
    Recoverable(String),
    Permanent(String),
}

/// Host-attached runtime coordinating Slack connections, sidecars, inbound dispatch, and outbox replies.
pub struct SlackRuntime {
    manager: Arc<SlackChannelManager>,
    lease_backend: Arc<OpenRaftControlLeaseBackend>,
    fallback_machine_id: String,
    host_inner: Mutex<Option<Weak<Inner>>>,
    sidecar_factory: Mutex<Option<Arc<dyn SlackSidecarFactory>>>,
    options: Mutex<SlackRuntimeOptions>,
    shutting_down: AtomicBool,
    boot_resume_task: Mutex<Option<tokio::task::AbortHandle>>,
    next_generation: AtomicU64,
    connection_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    active: Mutex<HashMap<String, ActiveConnection>>,
    conversation_threads: Mutex<HashMap<String, ThreadId>>,
}

impl SlackRuntime {
    /// Opens a durable [`SlackRuntime`] under `<data_dir>/slack` backed by `lease_backend`.
    ///
    /// Stays completely idle (spawns no tasks or sidecars) until a connection is started or
    /// [`Self::resume_enabled_connections`] finds an enabled persisted connection.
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
            fallback_machine_id: machine_id.into(),
            host_inner: Mutex::new(None),
            sidecar_factory: Mutex::new(factory),
            options: Mutex::new(SlackRuntimeOptions::default()),
            shutting_down: AtomicBool::new(false),
            boot_resume_task: Mutex::new(None),
            next_generation: AtomicU64::new(1),
            connection_locks: Mutex::new(HashMap::new()),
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
            fallback_machine_id: machine_id.into(),
            host_inner: Mutex::new(None),
            sidecar_factory: Mutex::new(None),
            options: Mutex::new(SlackRuntimeOptions::default()),
            shutting_down: AtomicBool::new(false),
            boot_resume_task: Mutex::new(None),
            next_generation: AtomicU64::new(1),
            connection_locks: Mutex::new(HashMap::new()),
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

    /// Overrides recovery backoff and outbox polling intervals (primarily for fast unit tests).
    pub fn set_options(&self, options: SlackRuntimeOptions) {
        *self
            .options
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = options;
    }

    pub fn manager(&self) -> &Arc<SlackChannelManager> {
        &self.manager
    }

    pub fn lease_backend(&self) -> &Arc<OpenRaftControlLeaseBackend> {
        &self.lease_backend
    }

    /// Resolves this node's current machine identity dynamically from the attached [`Host`]
    /// (`MachineRef::node_id`) when available, falling back to the initial `machine_id` passed at
    /// construction so early init never freezes on a placeholder `host-{generation}`.
    pub fn machine_id(&self) -> String {
        if let Some(node_id) = self
            .host_inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .and_then(Weak::upgrade)
            .and_then(|inner| Host::from_inner(inner).resolved_machine_node_id())
        {
            return node_id;
        }
        self.fallback_machine_id.clone()
    }

    /// Returns the number of currently active supervised Slack connections (0 when idle).
    pub fn active_connection_count(&self) -> usize {
        self.active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }

    fn runtime_options(&self) -> SlackRuntimeOptions {
        *self
            .options
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn connection_lock(&self, connection_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self
            .connection_locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Arc::clone(
            locks
                .entry(connection_id.to_owned())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
        )
    }

    /// Spawns a tracked background boot task that auto-resumes enabled Slack connections without
    /// blocking host startup (`axum::serve`). Aborted cleanly in [`Self::shutdown`].
    pub fn spawn_boot_resume(self: &Arc<Self>) {
        if self.shutting_down.load(Ordering::SeqCst) {
            return;
        }
        let runtime = Arc::clone(self);
        let handle = tokio::spawn(async move {
            runtime.resume_enabled_connections().await;
        })
        .abort_handle();
        let prev = self
            .boot_resume_task
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .replace(handle);
        if let Some(prev) = prev {
            prev.abort();
        }
        if self.shutting_down.load(Ordering::SeqCst)
            && let Some(task) = self
                .boot_resume_task
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take()
        {
            task.abort();
        }
    }

    /// Auto-resumes all persisted enabled Slack connections with stored credentials at host boot.
    pub async fn resume_enabled_connections(self: &Arc<Self>) {
        if self.shutting_down.load(Ordering::SeqCst) {
            return;
        }
        let manager = Arc::clone(&self.manager);
        let ts = now_ms();
        let connections =
            match tokio::task::spawn_blocking(move || manager.list_connections(ts)).await {
                Ok(Ok(list)) => list,
                Ok(Err(err)) => {
                    tracing::warn!(
                        error = %redact_slack_error(&err.to_string(), &[]),
                        "failed to list persisted Slack connections on startup"
                    );
                    return;
                }
                Err(_) => return,
            };

        for cfg in connections {
            if self.shutting_down.load(Ordering::SeqCst) {
                return;
            }
            if cfg.enabled && cfg.has_app_token && cfg.has_bot_token {
                let lock = self.connection_lock(&cfg.connection_id);
                let _guard = lock.lock().await;
                if self.shutting_down.load(Ordering::SeqCst) {
                    return;
                }
                let _ = self
                    .start_or_restart_connection_locked(&cfg.connection_id, false)
                    .await;
            }
        }
    }

    /// Saves Slack connection settings and starts or stops the connection runtime accordingly.
    ///
    /// Serialized per `connection_id` so concurrent saves/reconnects never leave orphan helpers.
    pub async fn save_settings(
        self: &Arc<Self>,
        req: SlackConfigureRequest,
    ) -> Result<SlackConnectionConfig, SlackManagerError> {
        let connection_id = req.connection_id.trim().to_owned();
        let lock = self.connection_lock(&connection_id);
        let _guard = lock.lock().await;
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(SlackManagerError::Lease(LeaseError::Backend(
                "Slack runtime is shutting down".to_owned(),
            )));
        }

        let manager = Arc::clone(&self.manager);
        let ts = now_ms();
        let cfg = tokio::task::spawn_blocking(move || manager.configure_connection(req, ts))
            .await
            .map_err(|err| SlackManagerError::Lease(LeaseError::Backend(err.to_string())))??;

        if cfg.enabled && cfg.has_app_token && cfg.has_bot_token {
            if self.shutting_down.load(Ordering::SeqCst) {
                return Err(SlackManagerError::Lease(LeaseError::Backend(
                    "Slack runtime is shutting down".to_owned(),
                )));
            }
            if let Err(err) = self
                .start_or_restart_connection_locked(&connection_id, false)
                .await
            {
                let msg = redact_slack_error(&err.to_string(), &[]);
                let mgr = Arc::clone(&self.manager);
                let cid = connection_id.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    let _ = mgr.record_error(&cid, &msg);
                })
                .await;
            }
        } else if !cfg.enabled {
            let _ = self.disconnect_locked(&connection_id).await;
        }

        self.load_public_config(&connection_id, cfg).await
    }

    /// Reconnects a configured Slack connection (reacquiring lease with a monotonic fence bump
    /// and restarting its sidecar, or entering standby recovery on an OpenRaft follower).
    pub async fn reconnect(
        self: &Arc<Self>,
        connection_id: &str,
    ) -> Result<SlackConnectionConfig, SlackManagerError> {
        let lock = self.connection_lock(connection_id);
        let _guard = lock.lock().await;
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(SlackManagerError::Lease(LeaseError::Backend(
                "Slack runtime is shutting down".to_owned(),
            )));
        }

        let cfg = self
            .start_or_restart_connection_locked(connection_id, true)
            .await?;
        self.load_public_config(connection_id, cfg).await
    }

    /// Disconnects a Slack connection, stopping any sidecar and releasing its control lease.
    pub async fn disconnect(
        &self,
        connection_id: &str,
    ) -> Result<SlackConnectionConfig, SlackManagerError> {
        let lock = self.connection_lock(connection_id);
        let _guard = lock.lock().await;
        self.disconnect_locked(connection_id).await
    }

    async fn disconnect_locked(
        &self,
        connection_id: &str,
    ) -> Result<SlackConnectionConfig, SlackManagerError> {
        let prev_holder = self.stop_active_locked(connection_id, "disconnect").await;
        let manager = Arc::clone(&self.manager);
        let cid = connection_id.to_owned();
        let machine_id = prev_holder.unwrap_or_else(|| self.machine_id());
        let ts = now_ms();
        tokio::task::spawn_blocking(move || manager.stop_connection(&cid, &machine_id, ts))
            .await
            .map_err(|err| SlackManagerError::Lease(LeaseError::Backend(err.to_string())))?
    }

    async fn load_public_config(
        &self,
        connection_id: &str,
        fallback: SlackConnectionConfig,
    ) -> Result<SlackConnectionConfig, SlackManagerError> {
        let manager = Arc::clone(&self.manager);
        let cid = connection_id.to_owned();
        let ts = now_ms();
        let latest = tokio::task::spawn_blocking(move || manager.get_connection(&cid, ts))
            .await
            .map_err(|err| SlackManagerError::Lease(LeaseError::Backend(err.to_string())))??;
        Ok(latest.unwrap_or(fallback))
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
        .map_err(|err| SlackManagerError::Lease(LeaseError::Backend(err.to_string())))??;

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
    /// completes (or fails/interrupts without producing an assistant message).
    ///
    /// Durably enqueues the reply into SQLite even if this node is in a brief lease gap or
    /// failover (never dropping completed replies); actual delivery strictly enforces the active
    /// lease fence in [`Self::flush_connection_outbox`].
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
        let idempotency_key = reply_idempotency_key(thread_id, run_id, item_id, &reply_address);
        let manager = Arc::clone(&self.manager);
        let cid = connection_id.to_owned();
        let text = text.to_owned();
        let ts = now_ms();

        let enqueued = tokio::task::spawn_blocking(move || {
            manager.enqueue_reply_pending(&cid, idempotency_key, reply_address, text, ts)
        })
        .await;

        match enqueued {
            Ok(Ok(_)) => {
                self.notify_outbox(connection_id);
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

    /// Gracefully shuts down all active Slack sidecars, aborts any pending boot-resume task,
    /// prevents late supervisor spawns, and releases leases held by this machine.
    pub async fn shutdown(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        if let Some(handle) = self
            .boot_resume_task
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
        {
            handle.abort();
        }

        // Collect every connection id that either has an active supervisor or an in-flight
        // per-connection lock (`save_settings` / `reconnect` / `resume_enabled_connections`),
        // then acquire each connection lock while stopping so no in-flight start can race past
        // shutdown and leave an orphan sidecar.
        let mut connection_ids = BTreeSet::new();
        {
            let locks = self
                .connection_locks
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            connection_ids.extend(locks.keys().cloned());
        }
        {
            let active = self
                .active
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            connection_ids.extend(active.keys().cloned());
        }

        for cid in connection_ids {
            let lock = self.connection_lock(&cid);
            let _guard = lock.lock().await;
            let removed = self
                .active
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&cid);
            if let Some(active) = removed {
                let _ = active.stop_tx.send(true);
                if let Some(handle) = active.supervisor_task {
                    handle.abort();
                }
                if let Some(session) = active.session {
                    stop_session_bounded(&session, "host_shutdown").await;
                }
                let manager = Arc::clone(&self.manager);
                let cid_for_stop = cid.clone();
                let machine_id = active
                    .holder_machine_id
                    .unwrap_or_else(|| self.machine_id());
                let ts = now_ms();
                let _ = tokio::task::spawn_blocking(move || {
                    let _ = manager.stop_connection(&cid_for_stop, &machine_id, ts);
                })
                .await;
            }
        }

        // Belt-and-suspenders drain in case any entry was added outside known locks.
        let drained: Vec<(String, ActiveConnection)> = {
            let mut guard = self
                .active
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.drain().collect()
        };
        for (cid, active) in drained {
            let _ = active.stop_tx.send(true);
            if let Some(handle) = active.supervisor_task {
                handle.abort();
            }
            if let Some(session) = active.session {
                stop_session_bounded(&session, "host_shutdown").await;
            }
            let manager = Arc::clone(&self.manager);
            let machine_id = active
                .holder_machine_id
                .unwrap_or_else(|| self.machine_id());
            let ts = now_ms();
            let _ = tokio::task::spawn_blocking(move || {
                let _ = manager.stop_connection(&cid, &machine_id, ts);
            })
            .await;
        }
    }

    async fn start_or_restart_connection_locked(
        self: &Arc<Self>,
        connection_id: &str,
        force_reconnect: bool,
    ) -> Result<SlackConnectionConfig, SlackManagerError> {
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(SlackManagerError::Lease(LeaseError::Backend(
                "Slack runtime is shutting down".to_owned(),
            )));
        }
        let stop_reason = if force_reconnect {
            "reconnect"
        } else {
            "reconfigure"
        };
        let prev_holder = self.stop_active_locked(connection_id, stop_reason).await;

        let manager = Arc::clone(&self.manager);
        let cid = connection_id.to_owned();
        let machine_id = self.machine_id();
        let holder_for_acquire = machine_id.clone();
        let ts = now_ms();
        let acquire_res = tokio::task::spawn_blocking(move || {
            if force_reconnect {
                if let Some(old_holder) = prev_holder
                    && old_holder != holder_for_acquire
                    && let Ok(Some(current)) = manager.leases().state(&cid, ts)
                    && current.holder_machine_id.as_deref() == Some(old_holder.as_str())
                {
                    let _ = manager
                        .leases()
                        .release(&cid, &old_holder, current.lease_seq, ts);
                }
                manager.reconnect_connection(&cid, &holder_for_acquire, ts)
            } else {
                manager.start_connection(&cid, &holder_for_acquire, ts)
            }
        })
        .await
        .map_err(|err| SlackManagerError::Lease(LeaseError::Backend(err.to_string())))?;

        match acquire_res {
            Ok(cfg) => {
                match self
                    .try_launch_sidecar(connection_id, &machine_id, &cfg)
                    .await
                {
                    LaunchAttempt::Started { live, team_name } => {
                        self.spawn_supervisor_locked(connection_id, Some(live), team_name, 0)
                            .await;
                    }
                    LaunchAttempt::NoFactory => {
                        // Honest status: lease is held, no helper binary is configured; keep
                        // status `Connecting` (never `Connected`).
                    }
                    LaunchAttempt::Recoverable(reason) => {
                        self.release_held_lease_best_effort(connection_id, &machine_id, &cfg)
                            .await;
                        self.mark_status_async(
                            connection_id,
                            SlackConnectionStatus::Reconnecting,
                            Some(reason),
                        )
                        .await;
                        self.spawn_supervisor_locked(connection_id, None, None, 1)
                            .await;
                    }
                    LaunchAttempt::Permanent(reason) => {
                        self.release_held_lease_best_effort(connection_id, &machine_id, &cfg)
                            .await;
                        let mgr = Arc::clone(&self.manager);
                        let cid = connection_id.to_owned();
                        let _ = tokio::task::spawn_blocking(move || {
                            let _ = mgr.record_error(&cid, &reason);
                        })
                        .await;
                    }
                }
                Ok(cfg)
            }
            Err(SlackManagerError::Lease(
                err @ (LeaseError::NotLeader { .. } | LeaseError::HeldByOther { .. }),
            )) => {
                // Standby follower or peer holds the lease: keep settings saved, report
                // `Reconnecting`, and run the recovery loop watching OpenRaft leadership changes!
                let reason = match err {
                    LeaseError::NotLeader { .. } => {
                        "standby: waiting for OpenRaft cluster leadership".to_owned()
                    }
                    LeaseError::HeldByOther { holder, .. } => {
                        format!("standby: Slack socket lease currently held by {holder}")
                    }
                    other => other.to_string(),
                };
                self.mark_status_async(
                    connection_id,
                    SlackConnectionStatus::Reconnecting,
                    Some(reason),
                )
                .await;
                self.spawn_supervisor_locked(connection_id, None, None, 1)
                    .await;
                let manager = Arc::clone(&self.manager);
                let cid = connection_id.to_owned();
                let ts = now_ms();
                let latest = tokio::task::spawn_blocking(move || manager.get_connection(&cid, ts))
                    .await
                    .map_err(|e| SlackManagerError::Lease(LeaseError::Backend(e.to_string())))??;
                latest
                    .ok_or_else(|| SlackManagerError::ConnectionNotFound(connection_id.to_owned()))
            }
            Err(err) => Err(err),
        }
    }

    async fn try_launch_sidecar(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        cfg: &SlackConnectionConfig,
    ) -> LaunchAttempt {
        let Some(lease) = cfg.lease.as_ref().filter(|l| l.active) else {
            return LaunchAttempt::Recoverable("Slack control lease is not active".to_owned());
        };
        let lease_seq = lease.lease_seq;
        let lease_expires_at_ms = lease.expires_at_ms;

        let factory = self
            .sidecar_factory
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let Some(factory) = factory else {
            return LaunchAttempt::NoFactory;
        };

        let manager = Arc::clone(&self.manager);
        let cid = connection_id.to_owned();
        let prep = tokio::task::spawn_blocking(move || {
            let tokens = manager.load_tokens(&cid)?;
            let tracked = manager
                .list_tracked_thread_keys(&cid, MAX_TRACKED_THREADS_ON_START)
                .unwrap_or_default();
            Ok::<_, SlackManagerError>((tokens, tracked))
        })
        .await;

        let ((app_token, bot_token), tracked_thread_keys) = match prep {
            Ok(Ok(((Some(app), Some(bot)), tracked))) => ((app, bot), tracked),
            Ok(Ok(_)) => {
                return LaunchAttempt::Permanent(
                    "missing required Slack app_token or bot_token".to_owned(),
                );
            }
            Ok(Err(err)) => {
                return LaunchAttempt::Permanent(redact_slack_error(&err.to_string(), &[]));
            }
            Err(err) => return LaunchAttempt::Recoverable(err.to_string()),
        };

        let (events_tx, events_rx) = mpsc::unbounded_channel();
        let session = match factory.spawn(events_tx) {
            Ok(session) => session,
            Err(err) => {
                let safe = redact_slack_error(&err, &[]);
                if is_permanent_sidecar_error(&safe) {
                    return LaunchAttempt::Permanent(safe);
                }
                return LaunchAttempt::Recoverable(safe);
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
            tracked_thread_keys,
        };

        let start_res = match session.start(start_params).await {
            Ok(res) => res,
            Err(err) => {
                stop_session_bounded(&session, "start_failed").await;
                let safe = redact_slack_error(&err, &[]);
                if is_permanent_sidecar_error(&safe) {
                    return LaunchAttempt::Permanent(safe);
                }
                return LaunchAttempt::Recoverable(safe);
            }
        };

        if start_res.team_id.is_some() || start_res.bot_user_id.is_some() {
            let mgr = Arc::clone(&self.manager);
            let cid = connection_id.to_owned();
            let tid = start_res.team_id.clone();
            let buid = start_res.bot_user_id.clone();
            let _ = tokio::task::spawn_blocking(move || mgr.update_identity(&cid, tid, buid)).await;
        }

        if start_res.connected {
            self.mark_status_async(connection_id, SlackConnectionStatus::Connected, None)
                .await;
        }

        LaunchAttempt::Started {
            live: InitialLiveSession {
                holder_machine_id: holder_machine_id.to_owned(),
                lease_seq,
                session,
                events_rx,
            },
            team_name: start_res.team_name,
        }
    }

    async fn spawn_supervisor_locked(
        self: &Arc<Self>,
        connection_id: &str,
        initial: Option<InitialLiveSession>,
        team_name: Option<String>,
        initial_attempt: u32,
    ) {
        if self.shutting_down.load(Ordering::SeqCst) {
            if let Some(live) = initial {
                stop_session_bounded(&live.session, "host_shutdown").await;
                self.release_lease_seq_best_effort(
                    connection_id,
                    &live.holder_machine_id,
                    live.lease_seq,
                )
                .await;
            }
            return;
        }
        let generation = self.next_generation.fetch_add(1, Ordering::SeqCst);
        let (stop_tx, stop_rx) = watch::channel(false);
        let outbox_notify = Arc::new(Notify::new());
        let initial_holder = initial.as_ref().map(|i| i.holder_machine_id.clone());
        let initial_session_ref = initial.as_ref().map(|i| Arc::clone(&i.session));

        let runtime = Arc::clone(self);
        let cid = connection_id.to_owned();
        let notify_for_task = Arc::clone(&outbox_notify);
        let supervisor_task = tokio::spawn(async move {
            runtime
                .run_recovery_supervisor(
                    cid,
                    generation,
                    initial,
                    initial_attempt,
                    stop_rx,
                    notify_for_task,
                )
                .await;
        })
        .abort_handle();

        self.replace_active_locked(
            connection_id,
            ActiveConnection {
                generation,
                holder_machine_id: initial_holder,
                session: initial_session_ref,
                supervisor_task: Some(supervisor_task),
                stop_tx,
                outbox_notify,
                team_name,
            },
        )
        .await;
        self.notify_outbox(connection_id);
    }

    async fn replace_active_locked(&self, connection_id: &str, next: ActiveConnection) {
        let previous = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(connection_id.to_owned(), next);
        if let Some(prev) = previous {
            let _ = prev.stop_tx.send(true);
            if let Some(handle) = prev.supervisor_task {
                handle.abort();
            }
            if let Some(session) = prev.session {
                stop_session_bounded(&session, "replaced").await;
            }
        }
    }

    async fn stop_active_locked(&self, connection_id: &str, reason: &str) -> Option<String> {
        let removed = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(connection_id);
        if let Some(active) = removed {
            let _ = active.stop_tx.send(true);
            if let Some(handle) = active.supervisor_task {
                handle.abort();
            }
            if let Some(session) = active.session {
                stop_session_bounded(&session, reason).await;
            }
            return active.holder_machine_id;
        }
        None
    }

    async fn release_held_lease_best_effort(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        cfg: &SlackConnectionConfig,
    ) {
        if let Some(lease) = cfg.lease.as_ref().filter(|l| l.active) {
            let mgr = Arc::clone(&self.manager);
            let cid = connection_id.to_owned();
            let mid = holder_machine_id.to_owned();
            let seq = lease.lease_seq;
            let ts = now_ms();
            let _ = tokio::task::spawn_blocking(move || {
                let _ = mgr.leases().release(&cid, &mid, seq, ts);
            })
            .await;
        }
    }

    async fn release_lease_seq_best_effort(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        lease_seq: u64,
    ) {
        let mgr = Arc::clone(&self.manager);
        let cid = connection_id.to_owned();
        let mid = holder_machine_id.to_owned();
        let ts = now_ms();
        let _ = tokio::task::spawn_blocking(move || {
            let _ = mgr.leases().release(&cid, &mid, lease_seq, ts);
        })
        .await;
    }

    async fn mark_status_async(
        &self,
        connection_id: &str,
        status: SlackConnectionStatus,
        raw_error: Option<String>,
    ) {
        let mgr = Arc::clone(&self.manager);
        let cid = connection_id.to_owned();
        let _ = tokio::task::spawn_blocking(move || {
            let _ = mgr.mark_status(&cid, status, raw_error.as_deref());
        })
        .await;
    }

    fn set_active_session_if_current(
        &self,
        connection_id: &str,
        generation: u64,
        holder_machine_id: Option<String>,
        session: Option<Arc<dyn SlackSidecarSession>>,
        team_name: Option<String>,
    ) {
        let mut guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(entry) = guard.get_mut(connection_id)
            && entry.generation == generation
        {
            entry.holder_machine_id = holder_machine_id;
            entry.session = session;
            if team_name.is_some() {
                entry.team_name = team_name;
            }
        }
    }

    fn remove_active_if_current(&self, connection_id: &str, generation: u64) {
        let mut guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard
            .get(connection_id)
            .is_some_and(|entry| entry.generation == generation)
        {
            guard.remove(connection_id);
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

    fn compute_backoff(&self, attempt: u32) -> Duration {
        let opts = self.runtime_options();
        let base_ms = opts.backoff_base.as_millis().max(1) as u64;
        let max_ms = opts.backoff_max.as_millis().max(base_ms as u128) as u64;
        let shift = attempt.saturating_sub(1).min(10);
        let delay_ms = base_ms.saturating_mul(1u64 << shift).min(max_ms);
        Duration::from_millis(delay_ms)
    }

    async fn wait_recovery_backoff(
        &self,
        delay: Duration,
        watch_leadership: bool,
        stop_rx: &mut watch::Receiver<bool>,
    ) -> bool {
        if *stop_rx.borrow() {
            return false;
        }
        if watch_leadership && self.lease_backend.is_raft_active() {
            tokio::select! {
                _ = stop_rx.changed() => !*stop_rx.borrow(),
                _ = self.lease_backend.wait_leadership_change(delay) => !*stop_rx.borrow(),
            }
        } else {
            tokio::select! {
                _ = stop_rx.changed() => !*stop_rx.borrow(),
                _ = tokio::time::sleep(delay) => !*stop_rx.borrow(),
            }
        }
    }

    async fn run_recovery_supervisor(
        self: Arc<Self>,
        connection_id: String,
        generation: u64,
        mut pending_initial: Option<InitialLiveSession>,
        mut attempt: u32,
        mut stop_rx: watch::Receiver<bool>,
        outbox_notify: Arc<Notify>,
    ) {
        let mut watch_leadership = false;

        loop {
            if *stop_rx.borrow() {
                break;
            }

            let live = if let Some(initial) = pending_initial.take() {
                attempt = 0;
                watch_leadership = false;
                initial
            } else {
                if attempt > 0 {
                    let delay = self.compute_backoff(attempt);
                    if !self
                        .wait_recovery_backoff(delay, watch_leadership, &mut stop_rx)
                        .await
                    {
                        break;
                    }
                }
                if *stop_rx.borrow() {
                    break;
                }

                // Check connection is still configured & enabled before acquiring a lease.
                let mgr = Arc::clone(&self.manager);
                let cid = connection_id.clone();
                let acquired_holder = self.machine_id();
                let mid = acquired_holder.clone();
                let ts = now_ms();
                let acquire = tokio::task::spawn_blocking(move || {
                    let Some(existing) = mgr.get_connection(&cid, ts)? else {
                        return Err(SlackManagerError::ConnectionNotFound(cid));
                    };
                    if !existing.enabled {
                        return Err(SlackManagerError::ConnectionDisabled(cid));
                    }
                    mgr.start_connection(&cid, &mid, ts)
                })
                .await;

                let cfg = match acquire {
                    Ok(Ok(cfg)) => {
                        watch_leadership = false;
                        cfg
                    }
                    Ok(Err(SlackManagerError::Lease(
                        err @ (LeaseError::NotLeader { .. }
                        | LeaseError::HeldByOther { .. }
                        | LeaseError::Backend(_)),
                    ))) => {
                        watch_leadership = matches!(err, LeaseError::NotLeader { .. });
                        let reason = redact_slack_error(&err.to_string(), &[]);
                        self.mark_status_async(
                            &connection_id,
                            SlackConnectionStatus::Reconnecting,
                            Some(reason),
                        )
                        .await;
                        attempt = attempt.saturating_add(1);
                        continue;
                    }
                    Ok(Err(
                        SlackManagerError::ConnectionDisabled(_)
                        | SlackManagerError::ConnectionNotFound(_)
                        | SlackManagerError::MissingCredentials { .. }
                        | SlackManagerError::InvalidToken(_)
                        | SlackManagerError::WorkspaceMismatch { .. },
                    )) => {
                        break;
                    }
                    Ok(Err(err)) => {
                        let reason = redact_slack_error(&err.to_string(), &[]);
                        self.mark_status_async(
                            &connection_id,
                            SlackConnectionStatus::Reconnecting,
                            Some(reason),
                        )
                        .await;
                        attempt = attempt.saturating_add(1);
                        continue;
                    }
                    Err(_) => {
                        attempt = attempt.saturating_add(1);
                        continue;
                    }
                };

                match self
                    .try_launch_sidecar(&connection_id, &acquired_holder, &cfg)
                    .await
                {
                    LaunchAttempt::Started { live, team_name } => {
                        attempt = 0;
                        self.set_active_session_if_current(
                            &connection_id,
                            generation,
                            Some(live.holder_machine_id.clone()),
                            Some(Arc::clone(&live.session)),
                            team_name,
                        );
                        live
                    }
                    LaunchAttempt::NoFactory => {
                        // Stay honestly `Connecting` with no busy loop.
                        break;
                    }
                    LaunchAttempt::Recoverable(reason) => {
                        self.release_held_lease_best_effort(&connection_id, &acquired_holder, &cfg)
                            .await;
                        self.mark_status_async(
                            &connection_id,
                            SlackConnectionStatus::Reconnecting,
                            Some(reason),
                        )
                        .await;
                        attempt = attempt.saturating_add(1);
                        continue;
                    }
                    LaunchAttempt::Permanent(reason) => {
                        self.release_held_lease_best_effort(&connection_id, &acquired_holder, &cfg)
                            .await;
                        let mgr = Arc::clone(&self.manager);
                        let cid = connection_id.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            let _ = mgr.record_error(&cid, &reason);
                        })
                        .await;
                        break;
                    }
                }
            };

            let InitialLiveSession {
                holder_machine_id,
                mut lease_seq,
                session,
                mut events_rx,
            } = live;

            // Flush any replies that were enqueued while the lease/sidecar was recovering.
            if let Some(reason) = self
                .flush_connection_outbox(&connection_id, &holder_machine_id, lease_seq, &session)
                .await
            {
                self.set_active_session_if_current(&connection_id, generation, None, None, None);
                stop_session_bounded(&session, "lease_lost").await;
                self.release_lease_seq_best_effort(&connection_id, &holder_machine_id, lease_seq)
                    .await;
                self.mark_status_async(
                    &connection_id,
                    SlackConnectionStatus::Reconnecting,
                    Some(reason),
                )
                .await;
                attempt = attempt.saturating_add(1);
                continue;
            }

            let renew_every =
                Duration::from_millis((self.manager.leases().default_ttl_ms() / 3).max(50));
            let mut renew_tick = tokio::time::interval(renew_every);
            renew_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            renew_tick.tick().await;

            let poll_every = self
                .runtime_options()
                .outbox_poll_interval
                .max(Duration::from_millis(10));
            let mut outbox_tick = tokio::time::interval(poll_every);
            outbox_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            outbox_tick.tick().await;

            let exit_action = loop {
                tokio::select! {
                    _ = stop_rx.changed() => {
                        if *stop_rx.borrow() {
                            break SidecarLoopAction::StopPermanent;
                        }
                    }
                    maybe_event = events_rx.recv() => {
                        let Some(event) = maybe_event else {
                            break SidecarLoopAction::Recover(
                                "Slack sidecar exited unexpectedly".to_owned(),
                            );
                        };
                        match self
                            .handle_sidecar_event(
                                &connection_id,
                                &holder_machine_id,
                                lease_seq,
                                &session,
                                event,
                            )
                            .await
                        {
                            SidecarLoopAction::Continue => {}
                            other => break other,
                        }
                    }
                    _ = renew_tick.tick() => {
                        let mgr = Arc::clone(&self.manager);
                        let cid = connection_id.clone();
                        let mid = holder_machine_id.clone();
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
                            Ok(Ok(SlackLeaseRenewOutcome::Lost { reason, .. })) => {
                                break SidecarLoopAction::Recover(reason);
                            }
                            Ok(Err(err)) => {
                                break SidecarLoopAction::Recover(
                                    redact_slack_error(&err.to_string(), &[]),
                                );
                            }
                            Err(err) => {
                                break SidecarLoopAction::Recover(err.to_string());
                            }
                        }
                    }
                    _ = outbox_notify.notified() => {
                        if let Some(reason) = self.flush_connection_outbox(&connection_id, &holder_machine_id, lease_seq, &session).await {
                            break SidecarLoopAction::Recover(reason);
                        }
                    }
                    _ = outbox_tick.tick() => {
                        if let Some(reason) = self.flush_connection_outbox(&connection_id, &holder_machine_id, lease_seq, &session).await {
                            break SidecarLoopAction::Recover(reason);
                        }
                    }
                }
            };

            self.set_active_session_if_current(&connection_id, generation, None, None, None);

            match exit_action {
                SidecarLoopAction::Continue => {}
                SidecarLoopAction::Recover(reason) => {
                    stop_session_bounded(&session, "recovering").await;
                    self.release_lease_seq_best_effort(
                        &connection_id,
                        &holder_machine_id,
                        lease_seq,
                    )
                    .await;
                    self.mark_status_async(
                        &connection_id,
                        SlackConnectionStatus::Reconnecting,
                        Some(reason),
                    )
                    .await;
                    attempt = attempt.saturating_add(1);
                }
                SidecarLoopAction::StopPermanent => {
                    stop_session_bounded(&session, "stopped").await;
                    self.release_lease_seq_best_effort(
                        &connection_id,
                        &holder_machine_id,
                        lease_seq,
                    )
                    .await;
                    break;
                }
            }
        }

        self.remove_active_if_current(&connection_id, generation);
    }

    async fn handle_sidecar_event(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        lease_seq: u64,
        session: &Arc<dyn SlackSidecarSession>,
        event: SlackSidecarEvent,
    ) -> SidecarLoopAction {
        match event {
            SlackSidecarEvent::Inbound(inbound) => {
                self.process_inbound_message(holder_machine_id, inbound, session)
                    .await;
                SidecarLoopAction::Continue
            }
            SlackSidecarEvent::Interactive(interactive) => {
                self.process_interactive(holder_machine_id, interactive, session)
                    .await;
                SidecarLoopAction::Continue
            }
            SlackSidecarEvent::SlashCommand(slash) => {
                self.process_slash_command(holder_machine_id, slash, session)
                    .await;
                SidecarLoopAction::Continue
            }
            SlackSidecarEvent::Status { state, last_error } => {
                let mapped = match state.as_str() {
                    "connected" => SlackConnectionStatus::Connected,
                    "connecting" => SlackConnectionStatus::Connecting,
                    "reconnecting" => SlackConnectionStatus::Reconnecting,
                    "error" => SlackConnectionStatus::Error,
                    "stopped" | "lease_lost" => SlackConnectionStatus::Reconnecting,
                    _ => return SidecarLoopAction::Continue,
                };
                self.mark_status_async(connection_id, mapped, last_error)
                    .await;
                SidecarLoopAction::Continue
            }
            SlackSidecarEvent::LeaseLost { reason, .. } => {
                self.mark_status_async(
                    connection_id,
                    SlackConnectionStatus::Reconnecting,
                    Some(reason.clone()),
                )
                .await;
                SidecarLoopAction::Recover(reason)
            }
            SlackSidecarEvent::Revoked { kind } => {
                let mgr = Arc::clone(&self.manager);
                let cid = connection_id.to_owned();
                let _ = tokio::task::spawn_blocking(move || {
                    let _ = mgr.record_error(&cid, &format!("Slack token revoked ({kind})"));
                })
                .await;
                SidecarLoopAction::StopPermanent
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
                SidecarLoopAction::Continue
            }
        }
    }

    async fn process_inbound_message(
        &self,
        holder_machine_id: &str,
        inbound: SlackSidecarInbound,
        session: &Arc<dyn SlackSidecarSession>,
    ) {
        let was_direct_address = inbound.was_direct_address;
        let event = SlackInboundEvent {
            connection_id: inbound.connection_id,
            holder_machine_id: holder_machine_id.to_owned(),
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
            // Request up to FullAccess so SlackAuthGuard::authorize returns the user's exact
            // authorized ceiling (`linked_ceiling` or `unlinked_runtime_mode_ceiling`, both
            // defaulting fail-closed to `ApprovalRequired`), which `core/actor.rs` then clamps
            // against the thread's own `card.engine.runtime_mode`.
            requested_runtime_mode: Some(RuntimeMode::FullAccess),
            from_me: inbound.from_me,
            is_bot_message: inbound.is_bot_message,
        };
        self.ingest_and_dispatch(event, was_direct_address, Some(session))
            .await;
    }

    async fn process_interactive(
        &self,
        holder_machine_id: &str,
        interactive: SlackSidecarInteractive,
        session: &Arc<dyn SlackSidecarSession>,
    ) {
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
            holder_machine_id: holder_machine_id.to_owned(),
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
            requested_runtime_mode: Some(RuntimeMode::FullAccess),
            from_me: false,
            is_bot_message: false,
        };
        self.ingest_and_dispatch(event, true, Some(session)).await;
    }

    async fn process_slash_command(
        &self,
        holder_machine_id: &str,
        slash: SlackSidecarSlashCommand,
        session: &Arc<dyn SlackSidecarSession>,
    ) {
        let text = if slash.text.trim().is_empty() {
            slash.command
        } else {
            format!("{} {}", slash.command, slash.text.trim())
        };
        let event = SlackInboundEvent {
            connection_id: slash.connection_id,
            holder_machine_id: holder_machine_id.to_owned(),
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
            requested_runtime_mode: Some(RuntimeMode::FullAccess),
            from_me: false,
            is_bot_message: false,
        };
        self.ingest_and_dispatch(event, true, Some(session)).await;
    }

    async fn ingest_and_dispatch(
        &self,
        event: SlackInboundEvent,
        was_direct_address: bool,
        session: Option<&Arc<dyn SlackSidecarSession>>,
    ) {
        let connection_id = event.connection_id.clone();
        let saved_channel_id = event.channel_id.clone();
        let saved_team_id = event.team_id.clone();
        let saved_message_ts = event.message_ts.clone();
        let saved_reply_thread_ts = event
            .thread_ts
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| (!event.is_direct_message).then(|| event.message_ts.clone()));

        let manager = Arc::clone(&self.manager);
        let ts = now_ms();
        let outcome = tokio::task::spawn_blocking(move || manager.ingest_event(event, ts)).await;
        let Ok(Ok(outcome)) = outcome else {
            return;
        };

        match outcome {
            SlackIngestOutcome::Accepted(accepted) => {
                self.dispatch_accepted_to_host(*accepted, session).await;
            }
            SlackIngestOutcome::AccountLinked {
                goat_account_id,
                reply_address,
                ..
            } => {
                let mgr = Arc::clone(&self.manager);
                let cid = connection_id.clone();
                let idem = format!("link-ok:{cid}:{goat_account_id}:{saved_message_ts}");
                let _ = tokio::task::spawn_blocking(move || {
                    let _ = mgr.enqueue_reply_pending(
                        &cid,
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
                let cid = connection_id.clone();
                let idem = format!("link-err:{cid}:{saved_channel_id}:{saved_message_ts}");
                let _ = tokio::task::spawn_blocking(move || {
                    let _ = mgr.enqueue_reply_pending(
                        &cid,
                        idem,
                        reply_address,
                        "Invalid or expired link code. Generate a new code in GOAT Settings → Channels → Slack.",
                        ts,
                    );
                })
                .await;
                self.notify_outbox(&connection_id);
            }
            SlackIngestOutcome::Denied {
                reason: SlackAuthDenyReason::AccountNotLinked,
            } => {
                // Only send the link-instructions reply when the user explicitly addressed the bot
                // (DM, `@mention`, slash command, or interactive action); silently ignore ambient
                // replies by unlinked colleagues in tracked channel threads (R2-P2-D).
                if !was_direct_address {
                    return;
                }
                let mgr = Arc::clone(&self.manager);
                let cid = connection_id.clone();
                let reply_address = ReplyAddress {
                    channel_id: saved_channel_id.clone(),
                    thread_ts: saved_reply_thread_ts,
                    team_id: Some(saved_team_id),
                    reply_broadcast: false,
                };
                let idem = format!("slack-unlinked:{cid}:{saved_channel_id}:{saved_message_ts}");
                let _ = tokio::task::spawn_blocking(move || {
                    let _ = mgr.enqueue_reply_pending(
                        &cid,
                        idem,
                        reply_address,
                        "Your Slack account is not linked to GOAT yet. Generate a link code in GOAT Settings → Channels → Slack and DM me `link <CODE>`.",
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

    async fn dispatch_accepted_to_host(
        &self,
        accepted: AcceptedSlackInput,
        session: Option<&Arc<dyn SlackSidecarSession>>,
    ) {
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

        let (connection_id, channel_id, root_ts, conv_key, message_ts, reply_address) =
            match &accepted.input_source {
                InputSource::Slack {
                    connection_id,
                    channel_id,
                    thread_ts,
                    message_ts,
                    reply_address,
                    ..
                } => {
                    // Consecutive top-level DMs share one continuous conversation thread per DM
                    // channel; threaded DMs and channel threads key on `(channel_id, root_ts)`
                    // (R2-P2-C).
                    let is_top_level_dm = thread_ts.is_none() && reply_address.thread_ts.is_none();
                    let (root, conv_key) = if is_top_level_dm {
                        ("dm".to_owned(), format!("{connection_id}:dm:{channel_id}"))
                    } else {
                        let root = thread_ts
                            .as_deref()
                            .unwrap_or(message_ts.as_str())
                            .to_owned();
                        let conv_key = format!("{connection_id}:{channel_id}:{root}");
                        (root, conv_key)
                    };
                    (
                        connection_id.clone(),
                        channel_id.clone(),
                        root,
                        conv_key,
                        message_ts.clone(),
                        reply_address.clone(),
                    )
                }
                _ => return,
            };

        let thread_id = self
            .resolve_or_create_thread(
                &host,
                &connection_id,
                &channel_id,
                &root_ts,
                &conv_key,
                accepted.bound_bot_id.as_ref(),
                &accepted.effective_runtime_mode,
            )
            .await;

        let Some(thread_id) = thread_id else {
            let mgr = Arc::clone(&self.manager);
            let cid = connection_id.clone();
            let idem = format!("slack-create-err:{connection_id}:{channel_id}:{message_ts}");
            let ts = now_ms();
            let _ = tokio::task::spawn_blocking(move || {
                let _ = mgr.enqueue_reply_pending(
                    &cid,
                    idem,
                    reply_address,
                    "Could not start a GOAT thread for this message. Please check your provider settings.",
                    ts,
                );
            })
            .await;
            self.notify_outbox(&connection_id);
            return;
        };

        // Ensure follow-up replies inside this Slack thread route without requiring `@mention`.
        if !channel_id.starts_with('D')
            && let Some(active_session) = session
        {
            let _ = active_session.track_thread(&channel_id, &root_ts).await;
        }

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
        if host.send(
            &thread_id,
            Msg::InputWithCeiling {
                input,
                runtime_mode_ceiling: accepted.effective_runtime_mode,
                reply: tx,
            },
        ) {
            let _ = rx.await;
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn resolve_or_create_thread(
        &self,
        host: &Host,
        connection_id: &str,
        channel_id: &str,
        root_ts: &str,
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

        // Check persisted SQLite conversation-to-thread map across restarts.
        let mgr = Arc::clone(&self.manager);
        let cid = connection_id.to_owned();
        let ch = channel_id.to_owned();
        let rts = root_ts.to_owned();
        if let Ok(Ok(Some(persisted_id))) =
            tokio::task::spawn_blocking(move || mgr.get_conversation_thread(&cid, &ch, &rts)).await
        {
            let tid = ThreadId::from(persisted_id);
            if host.inner.store.card(&tid).is_some() {
                self.conversation_threads
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .insert(conv_key.to_owned(), tid.clone());
                return Some(tid);
            }
        }

        if let Some(bot_id) = bound_bot_id {
            let bot_thread = host
                .inner
                .store
                .cards()
                .into_iter()
                .find(|c| c.bot_id.as_ref() == Some(bot_id) && c.kind == ThreadKind::Bot)
                .map(|c| c.id);
            if let Some(tid) = bot_thread {
                self.persist_conversation_mapping(
                    connection_id,
                    channel_id,
                    root_ts,
                    conv_key,
                    &tid,
                )
                .await;
                return Some(tid);
            }
        }

        let selection = select_default_model(host);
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

        self.persist_conversation_mapping(connection_id, channel_id, root_ts, conv_key, &card.id)
            .await;
        Some(card.id)
    }

    async fn persist_conversation_mapping(
        &self,
        connection_id: &str,
        channel_id: &str,
        root_ts: &str,
        conv_key: &str,
        thread_id: &ThreadId,
    ) {
        self.conversation_threads
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(conv_key.to_owned(), thread_id.clone());

        let mgr = Arc::clone(&self.manager);
        let cid = connection_id.to_owned();
        let ch = channel_id.to_owned();
        let rts = root_ts.to_owned();
        let tid = thread_id.as_str().to_owned();
        let ts = now_ms();
        let _ = tokio::task::spawn_blocking(move || {
            let _ = mgr.set_conversation_thread(&cid, &ch, &rts, &tid, ts);
        })
        .await;
    }

    /// Claims and delivers due outbox rows **one at a time** so a fence break or supervisor abort
    /// never leaves unclaimed/unsent rows stuck in `in_flight` to become `dead_letter`.
    ///
    /// Returns `Some(reason)` if lease fencing failed so the supervisor can immediately enter
    /// recovery without waiting for the next renewal tick.
    async fn flush_connection_outbox(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        lease_seq: u64,
        session: &Arc<dyn SlackSidecarSession>,
    ) -> Option<String> {
        for _ in 0..OUTBOX_FLUSH_BATCH_LIMIT {
            let mgr = Arc::clone(&self.manager);
            let cid = connection_id.to_owned();
            let mid = holder_machine_id.to_owned();
            let claim_ts = now_ms();
            let claimed = tokio::task::spawn_blocking(move || {
                mgr.leases().verify_fence(&cid, &mid, lease_seq, claim_ts)?;
                Ok::<_, SlackManagerError>(mgr.outbox().claim_due(&cid, lease_seq, claim_ts, 1)?)
            })
            .await;

            let entry = match claimed {
                Ok(Ok(mut entries)) if !entries.is_empty() => entries.remove(0),
                Ok(Ok(_)) => break,
                Ok(Err(SlackManagerError::Lease(err))) => {
                    return Some(redact_slack_error(&err.to_string(), &[]));
                }
                _ => break,
            };

            let delivery = match session
                .send(lease_seq, &entry.reply_address, &entry.text)
                .await
            {
                Ok(res) => res,
                // Pre-dispatch error: request never left the host process pipe, so retrying is
                // guaranteed duplicate-free.
                Err(SlackSidecarSendError::PreDispatch(err)) => {
                    SlackDeliveryResult::RetryableError {
                        message: err,
                        retry_after_ms: None,
                    }
                }
                // Post-dispatch transport/RPC timeout or helper exit: Slack may already have
                // accepted the POST. Never auto-retry to prevent duplicate Slack posts (R1-P1-2).
                Err(SlackSidecarSendError::PostDispatch(err)) => SlackDeliveryResult::Ambiguous {
                    code: "ambiguous_transport".to_owned(),
                    message: err,
                    delivered_timestamps: Vec::new(),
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
        None
    }
}

fn select_default_model(host: &Host) -> ModelSelection {
    let list_rx = host.inner.providers.subscribe();
    if let Some(entries) = list_rx.borrow().as_ref() {
        let pick = entries
            .iter()
            .find(|e| {
                e.enabled
                    && e.probe.status == ServerProviderState::Ready
                    && !e.probe.models.is_empty()
            })
            .or_else(|| {
                entries
                    .iter()
                    .find(|e| e.enabled && !e.probe.models.is_empty())
            });
        if let Some(entry) = pick
            && let Some(model) = entry.probe.models.first()
        {
            return ModelSelection {
                instance_id: entry.instance_id.clone(),
                model: model.slug.clone(),
                options: None,
            };
        }
    }
    ModelSelection {
        instance_id: ProviderInstanceId("codex".to_owned()),
        model: DEFAULT_CODEX_MODEL.to_owned(),
        options: None,
    }
}

fn is_permanent_sidecar_error(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    [
        "invalid_auth",
        "token_revoked",
        "account_inactive",
        "not_allowed_token_type",
        "missing_scope",
        "team_mismatch",
        "bot_user_mismatch",
        "auth_failed",
        "link_disabled",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

async fn stop_session_bounded(session: &Arc<dyn SlackSidecarSession>, reason: &str) {
    let _ = tokio::time::timeout(SIDECAR_STOP_TIMEOUT, session.stop(reason)).await;
}
