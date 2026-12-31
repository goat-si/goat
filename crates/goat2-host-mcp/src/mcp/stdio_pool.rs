//! Ref-counted shared stdio MCP server subprocess pool (P1).
//!
//! Multiple concurrent threads/providers invoking the exact same configured external stdio MCP
//! server within the same security boundary share ONE stdio subprocess instead of spawning
//! redundant copies:
//! - **Strict canonical isolation key** ([`StdioPoolKey`]): command, args, canonicalized existing
//!   `cwd`, [`TrustPartition`] (`principal_id`, `workspace_scope`, `sandbox_profile`), minimal-env
//!   policy, and a per-pool keyed HMAC-SHA256 digest of sorted `(env_key, env_value)` pairs.
//!   Plaintext env values NEVER enter keys, `Debug`, logs, errors, or diagnostic snapshots.
//! - **Ref-counted leases & clean idle teardown**: [`PooledStdioLease`] tracks `active_leases`
//!   under one atomic pool mutex and notifies a single per-slot reaper task via `Notify` (zero
//!   `tokio::spawn` in `Drop`). Dropping the last lease arms `idle_ttl`; re-acquiring before
//!   expiry cancels teardown without spawning a new process.
//! - **JSON-RPC request-ID multiplexing & isolation**: each outbound call receives a globally
//!   monotonic wire ID routed through a dedicated bounded stdin writer task and matched by a
//!   bounded `fill_buf`/`consume` stdout reader task; caller logical IDs are restored on reply.
//! - **Automatic crash eviction & unified respawn**: unexpected child exit/EOF evicts the slot
//!   immediately, fails in-flight calls closed with [`StdioPoolError::ProcessCrashed`], and reaps
//!   the child; the next call (new `acquire` or surviving lease) converges onto one fresh pooled
//!   subprocess.
//! - **Bounded teardown**: one task owns each subprocess. However it ends, stdin is closed and its
//!   process group gets SIGTERM twice, with `shutdown_grace` (at most 5 s) to react each time; then
//!   the group (the job on Windows) is killed and the subprocess reaped. Cancelling
//!   [`SharedMcpStdioPool::shutdown`] does not stop this, and overlapping calls all wait for it.

mod notify;
mod secret_env;
mod spec;
mod teardown;
mod transport;

pub use secret_env::StdioSecretSpawnContext;
pub use spec::{
    DEFAULT_IDLE_TTL, DEFAULT_MAX_IN_FLIGHT_PER_SERVER, DEFAULT_MAX_LINE_BYTES,
    DEFAULT_MAX_POOLED_SERVERS, DEFAULT_REQUEST_TIMEOUT, DEFAULT_SHUTDOWN_GRACE,
    MAX_SHUTDOWN_GRACE, PoolStatsSnapshot, PooledServerSnapshot, StdioPoolConfig, StdioPoolError,
    StdioPoolKey, StdioServerSpec, TrustPartition,
};

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rand::RngCore;
use serde_json::{Value, json};
use tokio::sync::{Mutex as AsyncMutex, Notify, Semaphore, mpsc, oneshot, watch};

use crate::mcp::process_supervisor::probe_local_python_executable;
use spec::{canonicalize_existing_dir, compute_env_digest, validate_spec};
use teardown::{StopHandle, StopRequests, stop_channel};
use transport::{spawn_owner_task, spawn_reader_task, spawn_stdio_child, spawn_writer_task};

const WIRE_ID_PREFIX: &str = "goat-pool:";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SlotLifecycle {
    Active,
    Closing,
    Evicted,
}

struct SlotMeta {
    state: SlotLifecycle,
    active_leases: usize,
    in_flight: usize,
    idle_epoch: u64,
}

struct PoolInner {
    closed: bool,
    next_slot_id: u64,
    next_generation: u64,
    slots: HashMap<StdioPoolKey, Arc<PooledServerSlot>>,
    meta: HashMap<u64, SlotMeta>,
    /// Every subprocess that is starting, running or being stopped, by slot id.
    processes: HashMap<u64, StopHandle>,
    total_spawns: u64,
    total_reuses: u64,
    total_evictions: u64,
    total_idle_teardowns: u64,
}

impl PoolInner {
    fn prune_meta_if_done(&mut self, slot_id: u64) {
        if let Some(meta) = self.meta.get(&slot_id)
            && meta.state != SlotLifecycle::Active
            && meta.active_leases == 0
            && meta.in_flight == 0
        {
            self.meta.remove(&slot_id);
        }
    }
}

struct RunningTransport {
    writer_tx: mpsc::Sender<Vec<u8>>,
}

enum SlotRuntime {
    NotStarted,
    Running(RunningTransport),
    Dead(String),
}

pub(super) struct PendingState {
    dead_reason: Option<String>,
    pub(super) requests: HashMap<String, oneshot::Sender<Result<Value, StdioPoolError>>>,
}

impl PendingState {
    fn new() -> Self {
        Self {
            dead_reason: None,
            requests: HashMap::new(),
        }
    }
}

pub(super) struct PooledServerSlot {
    pub(super) slot_id: u64,
    generation: u64,
    pub(super) server_name: String,
    env_key_count: usize,
    key: StdioPoolKey,
    spec: StdioServerSpec,
    pid: AtomicU32,
    next_wire_seq: AtomicU64,
    idle_notify: Notify,
    in_flight_sem: Arc<Semaphore>,
    pub(super) pending: Arc<Mutex<PendingState>>,
    runtime: AsyncMutex<SlotRuntime>,
}

impl PooledServerSlot {
    fn new(
        slot_id: u64,
        generation: u64,
        key: StdioPoolKey,
        spec: StdioServerSpec,
        max_in_flight: usize,
    ) -> Self {
        Self {
            slot_id,
            generation,
            server_name: spec.server_name.clone(),
            env_key_count: spec.env.len() + spec.env_secret_refs.len(),
            key,
            spec,
            pid: AtomicU32::new(0),
            next_wire_seq: AtomicU64::new(1),
            idle_notify: Notify::new(),
            in_flight_sem: Arc::new(Semaphore::new(max_in_flight)),
            pending: Arc::new(Mutex::new(PendingState::new())),
            runtime: AsyncMutex::new(SlotRuntime::NotStarted),
        }
    }

    fn pid(&self) -> Option<u32> {
        let raw = self.pid.load(Ordering::Acquire);
        (raw != 0).then_some(raw)
    }

    fn allocate_wire_id(&self) -> String {
        let seq = self.next_wire_seq.fetch_add(1, Ordering::Relaxed);
        format!("{WIRE_ID_PREFIX}{}:{seq}", self.generation)
    }

    fn fail_all_pending(&self, reason: &str) {
        let drained: Vec<_> = {
            let mut state = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            if state.dead_reason.is_none() {
                state.dead_reason = Some(reason.to_owned());
            }
            state.requests.drain().collect()
        };
        for (_, tx) in drained {
            let _ = tx.send(Err(StdioPoolError::ProcessCrashed {
                server_name: self.server_name.clone(),
                reason: reason.to_owned(),
            }));
        }
    }

    fn register_pending(
        &self,
        wire_id: String,
        tx: oneshot::Sender<Result<Value, StdioPoolError>>,
    ) -> Result<(), StdioPoolError> {
        let mut state = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref reason) = state.dead_reason {
            return Err(StdioPoolError::ProcessCrashed {
                server_name: self.server_name.clone(),
                reason: reason.clone(),
            });
        }
        state.requests.insert(wire_id, tx);
        Ok(())
    }

    async fn writer_sender(&self) -> Result<mpsc::Sender<Vec<u8>>, StdioPoolError> {
        let rt = self.runtime.lock().await;
        match &*rt {
            SlotRuntime::Running(transport) => Ok(transport.writer_tx.clone()),
            SlotRuntime::NotStarted => Err(StdioPoolError::ProcessCrashed {
                server_name: self.server_name.clone(),
                reason: "subprocess has not started".to_owned(),
            }),
            SlotRuntime::Dead(reason) => Err(StdioPoolError::ProcessCrashed {
                server_name: self.server_name.clone(),
                reason: reason.clone(),
            }),
        }
    }

    pub(super) async fn mark_dead(&self, reason: &str) {
        *self.runtime.lock().await = SlotRuntime::Dead(reason.to_owned());
        self.pid.store(0, Ordering::Release);
        self.fail_all_pending(reason);
    }
}

struct SharedPoolState {
    config: StdioPoolConfig,
    hmac_key: [u8; 32],
    secret_resolver: Option<Arc<dyn goat2_host_secrets::mcp_env_ref::McpEnvSecretResolver>>,
    inner: Mutex<PoolInner>,
    change_tx: watch::Sender<u64>,
}

/// Thread-safe, ref-counted shared stdio MCP server subprocess pool.
#[derive(Clone)]
pub struct SharedMcpStdioPool {
    state: Arc<SharedPoolState>,
}

impl Default for SharedMcpStdioPool {
    fn default() -> Self {
        Self::with_default_config()
    }
}

impl SharedMcpStdioPool {
    /// Construct a new pool with validated `config` and a fresh per-pool random HMAC key.
    pub fn new(config: StdioPoolConfig) -> Result<Self, StdioPoolError> {
        Self::new_inner(config, None)
    }

    /// Construct a new pool equipped with a spawn-time `McpEnvSecretResolver` for `env_secret_refs`.
    pub fn with_secret_resolver(
        config: StdioPoolConfig,
        resolver: Arc<dyn goat2_host_secrets::mcp_env_ref::McpEnvSecretResolver>,
    ) -> Result<Self, StdioPoolError> {
        Self::new_inner(config, Some(resolver))
    }

    fn new_inner(
        config: StdioPoolConfig,
        secret_resolver: Option<Arc<dyn goat2_host_secrets::mcp_env_ref::McpEnvSecretResolver>>,
    ) -> Result<Self, StdioPoolError> {
        config.validate()?;
        let mut hmac_key = [0u8; 32];
        rand::rng().fill_bytes(&mut hmac_key);
        let (change_tx, _) = watch::channel(0u64);
        Ok(Self {
            state: Arc::new(SharedPoolState {
                config,
                hmac_key,
                secret_resolver,
                inner: Mutex::new(PoolInner {
                    closed: false,
                    next_slot_id: 1,
                    next_generation: 1,
                    slots: HashMap::new(),
                    meta: HashMap::new(),
                    processes: HashMap::new(),
                    total_spawns: 0,
                    total_reuses: 0,
                    total_evictions: 0,
                    total_idle_teardowns: 0,
                }),
                change_tx,
            }),
        })
    }

    /// Construct a pool with [`StdioPoolConfig::default`].
    pub fn with_default_config() -> Self {
        match Self::new(StdioPoolConfig::default()) {
            Ok(pool) => pool,
            Err(_) => {
                let (change_tx, _) = watch::channel(0u64);
                Self {
                    state: Arc::new(SharedPoolState {
                        config: StdioPoolConfig::default(),
                        hmac_key: [0u8; 32],
                        secret_resolver: None,
                        inner: Mutex::new(PoolInner {
                            closed: true,
                            next_slot_id: 1,
                            next_generation: 1,
                            slots: HashMap::new(),
                            meta: HashMap::new(),
                            processes: HashMap::new(),
                            total_spawns: 0,
                            total_reuses: 0,
                            total_evictions: 0,
                            total_idle_teardowns: 0,
                        }),
                        change_tx,
                    }),
                }
            }
        }
    }

    pub(super) fn shutdown_grace(&self) -> Duration {
        self.state.config.shutdown_grace
    }

    /// Validate `spec` and compute its canonical secret-free [`StdioPoolKey`].
    pub fn canonical_key(&self, spec: &StdioServerSpec) -> Result<StdioPoolKey, StdioPoolError> {
        validate_spec(spec)?;
        let canon_cwd = canonicalize_existing_dir(&spec.cwd)?;
        let env_digest = compute_env_digest(
            &self.state.hmac_key,
            &spec.env,
            &spec.env_secret_refs,
            spec.secret_spawn_context.as_ref(),
        );
        Ok(StdioPoolKey {
            command: spec.command.clone(),
            args: spec.args.clone(),
            cwd: canon_cwd,
            trust_partition: spec.trust_partition.clone(),
            inherit_minimal_env: spec.inherit_minimal_env,
            env_digest,
        })
    }

    /// Acquire a ref-counted [`PooledStdioLease`] for `spec`, sharing an existing live subprocess
    /// whenever the canonical [`StdioPoolKey`] matches identically.
    pub async fn acquire(&self, spec: StdioServerSpec) -> Result<PooledStdioLease, StdioPoolError> {
        let key = self.canonical_key(&spec)?;
        probe_local_python_executable(Path::new(&spec.command))
            .map_err(StdioPoolError::PythonProbeRejected)?;
        let handle = tokio::runtime::Handle::current();
        let (slot, created_new) =
            self.checkout_or_create_slot(key.clone(), spec.clone(), &handle)?;
        // Construct lease guard immediately so cancellation/error during spawn never leaks refcount.
        let lease = PooledStdioLease {
            pool: self.clone(),
            key,
            spec,
            slot: Mutex::new(Arc::clone(&slot)),
        };
        if !created_new && !lease.spec.env_secret_refs.is_empty() {
            let now_ms =
                i64::try_from(std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_millis()))
                    .unwrap_or(i64::MAX);
            if let Err(err) = secret_env::verify_secret_env_active(
                &lease.spec,
                self.state.secret_resolver.as_deref(),
                now_ms,
            ) {
                self.evict_slot(&slot, "secretRef revoked or drifted", false);
                return Err(err);
            }
        }
        if let Err(err) = self.ensure_slot_started(&slot, &handle).await {
            if created_new {
                self.evict_slot(&slot, "initial spawn failed", false);
            }
            return Err(err);
        }
        Ok(lease)
    }

    /// Subscribe to monotonic pool state changes (spawns, reuses, idle teardowns, crash evictions).
    pub fn subscribe_changes(&self) -> watch::Receiver<u64> {
        self.state.change_tx.subscribe()
    }

    /// Secret-free diagnostic snapshot of current pooled servers and counters.
    pub fn stats(&self) -> PoolStatsSnapshot {
        let inner = self.state.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut servers = Vec::with_capacity(inner.slots.len());
        for slot in inner.slots.values() {
            if let Some(meta) = inner.meta.get(&slot.slot_id)
                && meta.state == SlotLifecycle::Active
            {
                servers.push(PooledServerSnapshot {
                    server_name: slot.server_name.clone(),
                    pid: slot.pid(),
                    generation: slot.generation,
                    active_leases: meta.active_leases,
                    in_flight: meta.in_flight,
                    env_key_count: slot.env_key_count,
                });
            }
        }
        servers.sort_by_key(|s| s.generation);
        PoolStatsSnapshot {
            active_servers: servers.len(),
            total_spawns: inner.total_spawns,
            total_reuses: inner.total_reuses,
            total_evictions: inner.total_evictions,
            total_idle_teardowns: inner.total_idle_teardowns,
            servers,
        }
    }

    /// Close the pool and stop every subprocess at the same time. Returns once all of them have ended, also when
    /// another call or an idle teardown was already stopping them. Dropping the future does not stop the teardown.
    pub async fn shutdown(&self) {
        let processes: Vec<StopHandle> = {
            let mut guard = self.state.inner.lock().unwrap_or_else(|e| e.into_inner());
            let inner = &mut *guard;
            inner.closed = true;
            for meta in inner.meta.values_mut() {
                meta.state = SlotLifecycle::Closing;
            }
            for (_, slot) in std::mem::take(&mut inner.slots) {
                slot.idle_notify.notify_one();
                inner.prune_meta_if_done(slot.slot_id);
            }
            for process in inner.processes.values() {
                process.request("pool shutdown");
            }
            inner.processes.values().cloned().collect()
        };
        self.bump_change();
        for process in &processes {
            process.ended().await;
        }
    }

    fn bump_change(&self) {
        self.state.change_tx.send_modify(|n| {
            *n = n.saturating_add(1);
        });
    }

    fn checkout_or_create_slot(
        &self,
        key: StdioPoolKey,
        spec: StdioServerSpec,
        handle: &tokio::runtime::Handle,
    ) -> Result<(Arc<PooledServerSlot>, bool), StdioPoolError> {
        let mut inner = self.state.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.closed {
            return Err(StdioPoolError::PoolClosed);
        }
        if let Some(existing) = inner.slots.get(&key).cloned()
            && let Some(meta) = inner.meta.get_mut(&existing.slot_id)
            && meta.state == SlotLifecycle::Active
        {
            meta.active_leases = meta.active_leases.saturating_add(1);
            meta.idle_epoch = meta.idle_epoch.saturating_add(1);
            inner.total_reuses = inner.total_reuses.saturating_add(1);
            drop(inner);
            existing.idle_notify.notify_one();
            self.bump_change();
            return Ok((existing, false));
        }

        inner.slots.remove(&key);
        if inner.slots.len() >= self.state.config.max_pooled_servers {
            return Err(StdioPoolError::CapacityExceeded {
                max_pooled_servers: self.state.config.max_pooled_servers,
            });
        }

        let slot_id = inner.next_slot_id;
        inner.next_slot_id = inner.next_slot_id.saturating_add(1);
        let generation = inner.next_generation;
        inner.next_generation = inner.next_generation.saturating_add(1);
        let slot = Arc::new(PooledServerSlot::new(
            slot_id,
            generation,
            key.clone(),
            spec,
            self.state.config.max_in_flight_per_server,
        ));
        inner.slots.insert(key, Arc::clone(&slot));
        inner.meta.insert(
            slot_id,
            SlotMeta {
                state: SlotLifecycle::Active,
                active_leases: 1,
                in_flight: 0,
                idle_epoch: 0,
            },
        );
        drop(inner);

        spawn_idle_reaper(self.clone(), Arc::clone(&slot), handle);
        self.bump_change();
        Ok((slot, true))
    }

    async fn ensure_slot_started(
        &self,
        slot: &Arc<PooledServerSlot>,
        handle: &tokio::runtime::Handle,
    ) -> Result<(), StdioPoolError> {
        let mut rt = slot.runtime.lock().await;
        match &*rt {
            SlotRuntime::Running(_) => return Ok(()),
            SlotRuntime::Dead(reason) => {
                return Err(StdioPoolError::ProcessCrashed {
                    server_name: slot.server_name.clone(),
                    reason: reason.clone(),
                });
            }
            SlotRuntime::NotStarted => {}
        }
        let Some((stop, stop_requests)) = self.register_process(slot.slot_id) else {
            *rt = SlotRuntime::Dead("pool closed before spawn".to_owned());
            return Err(StdioPoolError::PoolClosed);
        };

        let now_ms = i64::try_from(std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_millis()))
            .unwrap_or(i64::MAX);
        let (process, stdin, stdout) = match spawn_stdio_child(
            &slot.spec,
            &slot.key.cwd,
            self.state.secret_resolver.as_deref(),
            now_ms,
        ) {
            Ok(parts) => parts,
            Err(err) => {
                *rt = SlotRuntime::Dead(err.to_string());
                drop(rt);
                self.forget_process(slot.slot_id);
                self.evict_slot(slot, "spawn failed", false);
                return Err(err);
            }
        };

        let pid = process.child.id().unwrap_or(0);
        slot.pid.store(pid, Ordering::Release);
        {
            let mut inner = self.state.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.total_spawns = inner.total_spawns.saturating_add(1);
        }

        let cap = self
            .state
            .config
            .max_in_flight_per_server
            .saturating_mul(2)
            .max(4);
        let (writer_tx, writer_rx) = mpsc::channel::<Vec<u8>>(cap);
        *rt = SlotRuntime::Running(RunningTransport { writer_tx });
        drop(rt);

        let writer = spawn_writer_task(stop.clone(), stdin, writer_rx, handle);
        let reader = spawn_reader_task(
            Arc::clone(slot),
            stop,
            stdout,
            self.state.config.max_line_bytes,
            handle,
        );
        spawn_owner_task(
            self.clone(),
            Arc::clone(slot),
            process,
            stop_requests,
            writer,
            reader,
            handle,
        );
        self.bump_change();
        Ok(())
    }

    /// Registers a subprocess before it is spawned, in one step with the check that its slot may still start, so a
    /// shutdown can never miss it.
    fn register_process(&self, slot_id: u64) -> Option<(StopHandle, StopRequests)> {
        let mut inner = self.state.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.meta.get(&slot_id)?.state != SlotLifecycle::Active {
            return None;
        }
        let (stop, requests) = stop_channel();
        inner.processes.insert(slot_id, stop.clone());
        Some((stop, requests))
    }

    pub(super) fn forget_process(&self, slot_id: u64) {
        let mut inner = self.state.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.processes.remove(&slot_id);
        drop(inner);
        self.bump_change();
    }

    fn slot_is_active(&self, slot_id: u64) -> bool {
        let inner = self.state.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .meta
            .get(&slot_id)
            .is_some_and(|m| m.state == SlotLifecycle::Active)
    }

    fn evict_slot(&self, slot: &Arc<PooledServerSlot>, reason: &str, count_eviction: bool) {
        self.retire_slot(slot, count_eviction);
        let process = {
            let inner = self.state.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.processes.get(&slot.slot_id).cloned()
        };
        if let Some(process) = process {
            process.request(reason);
        }
        slot.fail_all_pending(reason);
    }

    /// Takes the slot out of use, so that the next call starts a new subprocess. False: it already was.
    pub(super) fn retire_slot(&self, slot: &Arc<PooledServerSlot>, count_eviction: bool) -> bool {
        let transitioned = {
            let mut inner = self.state.inner.lock().unwrap_or_else(|e| e.into_inner());
            let mut changed = false;
            if let Some(meta) = inner.meta.get_mut(&slot.slot_id)
                && meta.state == SlotLifecycle::Active
            {
                meta.state = SlotLifecycle::Evicted;
                changed = true;
            }
            if inner
                .slots
                .get(&slot.key)
                .is_some_and(|current| Arc::ptr_eq(current, slot))
            {
                inner.slots.remove(&slot.key);
                changed = true;
            }
            if changed && count_eviction {
                inner.total_evictions = inner.total_evictions.saturating_add(1);
            }
            inner.prune_meta_if_done(slot.slot_id);
            changed
        };
        slot.pid.store(0, Ordering::Release);
        slot.idle_notify.notify_one();
        if transitioned {
            self.bump_change();
        }
        transitioned
    }

    fn release_lease_on_slot(&self, slot: &Arc<PooledServerSlot>) {
        let should_notify = {
            let mut inner = self.state.inner.lock().unwrap_or_else(|e| e.into_inner());
            let notify = if let Some(meta) = inner.meta.get_mut(&slot.slot_id) {
                meta.active_leases = meta.active_leases.saturating_sub(1);
                if meta.active_leases == 0 {
                    meta.idle_epoch = meta.idle_epoch.saturating_add(1);
                    true
                } else {
                    false
                }
            } else {
                false
            };
            inner.prune_meta_if_done(slot.slot_id);
            notify
        };
        if should_notify {
            slot.idle_notify.notify_one();
        }
        self.bump_change();
    }

    async fn rebind_lease_slot(
        &self,
        spec: &StdioServerSpec,
        lease_slot: &Mutex<Arc<PooledServerSlot>>,
    ) -> Result<Arc<PooledServerSlot>, StdioPoolError> {
        let current = lease_slot.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if self.slot_is_active(current.slot_id) {
            return Ok(current);
        }
        let key = self.canonical_key(spec)?;
        let handle = tokio::runtime::Handle::current();
        let (replacement, created_new) =
            self.checkout_or_create_slot(key, spec.clone(), &handle)?;
        let swapped_out = {
            let mut guard = lease_slot.lock().unwrap_or_else(|e| e.into_inner());
            if Arc::ptr_eq(&*guard, &current) {
                Some(std::mem::replace(&mut *guard, Arc::clone(&replacement)))
            } else {
                None
            }
        };
        let adopted_new = created_new && swapped_out.is_some();
        let active_slot = match swapped_out {
            Some(old) => {
                self.release_lease_on_slot(&old);
                replacement
            }
            None => {
                self.release_lease_on_slot(&replacement);
                lease_slot.lock().unwrap_or_else(|e| e.into_inner()).clone()
            }
        };
        if let Err(err) = self.ensure_slot_started(&active_slot, &handle).await {
            if adopted_new {
                self.evict_slot(&active_slot, "respawn failed", false);
            }
            return Err(err);
        }
        Ok(active_slot)
    }

    fn begin_in_flight(&self, slot: &Arc<PooledServerSlot>) -> bool {
        let mut inner = self.state.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(meta) = inner.meta.get_mut(&slot.slot_id)
            && meta.state == SlotLifecycle::Active
        {
            meta.in_flight = meta.in_flight.saturating_add(1);
            meta.idle_epoch = meta.idle_epoch.saturating_add(1);
            return true;
        }
        false
    }

    fn end_in_flight(&self, slot: &Arc<PooledServerSlot>) {
        let should_notify = {
            let mut inner = self.state.inner.lock().unwrap_or_else(|e| e.into_inner());
            let notify = if let Some(meta) = inner.meta.get_mut(&slot.slot_id) {
                meta.in_flight = meta.in_flight.saturating_sub(1);
                if meta.active_leases == 0 && meta.in_flight == 0 {
                    meta.idle_epoch = meta.idle_epoch.saturating_add(1);
                    true
                } else {
                    false
                }
            } else {
                false
            };
            inner.prune_meta_if_done(slot.slot_id);
            notify
        };
        if should_notify {
            slot.idle_notify.notify_one();
        }
    }
}

struct InFlightGuard {
    pool: SharedMcpStdioPool,
    slot: Arc<PooledServerSlot>,
    wire_id: String,
    active: bool,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if self.active {
            self.active = false;
            let mut pending = self.slot.pending.lock().unwrap_or_else(|e| e.into_inner());
            pending.requests.remove(&self.wire_id);
            drop(pending);
            self.pool.end_in_flight(&self.slot);
        }
    }
}

/// Ref-counted lease handle for a shared pooled stdio MCP server.
///
/// Dropping the lease decrements the slot's reference count without calling `tokio::spawn` (safe
/// even outside an active Tokio runtime).
pub struct PooledStdioLease {
    pool: SharedMcpStdioPool,
    key: StdioPoolKey,
    spec: StdioServerSpec,
    slot: Mutex<Arc<PooledServerSlot>>,
}

impl PooledStdioLease {
    /// Canonical secret-free pool key of this lease.
    pub fn key(&self) -> &StdioPoolKey {
        &self.key
    }

    /// Current OS process ID of the shared subprocess backing this lease, if running.
    pub fn pid(&self) -> Option<u32> {
        let slot = self.slot.lock().unwrap_or_else(|e| e.into_inner()).clone();
        slot.pid()
    }

    /// Monotonic generation of the current pooled subprocess backing this lease.
    pub fn generation(&self) -> u64 {
        let slot = self.slot.lock().unwrap_or_else(|e| e.into_inner()).clone();
        slot.generation
    }

    /// Send a JSON-RPC 2.0 request (`method`, `params`) and return the response `result` field
    /// (or the full response object if `result` is absent, e.g. JSON-RPC error payload).
    pub async fn request(&self, method: &str, params: Value) -> Result<Value, StdioPoolError> {
        if method.trim().is_empty() {
            return Err(StdioPoolError::InvalidRequest("method must not be blank"));
        }
        let payload = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": method,
            "params": params,
        });
        let response = self.forward_jsonrpc(payload).await?;
        Ok(response.get("result").cloned().unwrap_or(response))
    }

    /// Multiplex a caller JSON-RPC 2.0 request object over the shared subprocess, rewriting its
    /// `id` to a unique server-side wire ID on send and restoring the caller's original `id` on
    /// reply so colliding caller IDs across concurrent leases never cross-talk.
    pub async fn forward_jsonrpc(&self, mut request: Value) -> Result<Value, StdioPoolError> {
        let original_id = {
            let Some(obj) = request.as_object() else {
                return Err(StdioPoolError::InvalidRequest(
                    "JSON-RPC request must be a JSON object",
                ));
            };
            match obj.get("id") {
                Some(id) if !id.is_null() => id.clone(),
                _ => {
                    return Err(StdioPoolError::InvalidRequest(
                        "JSON-RPC request must include a non-null id",
                    ));
                }
            }
        };

        // Rebind cleanly if a prior crash evicted our slot before this call starts.
        let slot = self.pool.rebind_lease_slot(&self.spec, &self.slot).await?;

        let _permit = slot
            .in_flight_sem
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| StdioPoolError::PoolClosed)?;

        let writer_tx = slot.writer_sender().await?;
        let wire_id = slot.allocate_wire_id();
        if let Some(obj) = request.as_object_mut() {
            obj.insert("id".to_owned(), Value::String(wire_id.clone()));
        }
        let mut frame = serde_json::to_vec(&request)
            .map_err(|_| StdioPoolError::InvalidRequest("failed to serialize JSON-RPC request"))?;
        frame.push(b'\n');

        let (resp_tx, resp_rx) = oneshot::channel();
        if !self.pool.begin_in_flight(&slot) {
            return Err(StdioPoolError::ProcessCrashed {
                server_name: slot.server_name.clone(),
                reason: "slot closed before request dispatch".to_owned(),
            });
        }
        let _guard = InFlightGuard {
            pool: self.pool.clone(),
            slot: Arc::clone(&slot),
            wire_id: wire_id.clone(),
            active: true,
        };
        slot.register_pending(wire_id, resp_tx)?;

        if writer_tx.send(frame).await.is_err() {
            return Err(StdioPoolError::ProcessCrashed {
                server_name: slot.server_name.clone(),
                reason: "subprocess stdin writer closed".to_owned(),
            });
        }

        let timeout = self.pool.state.config.request_timeout;
        let received = match tokio::time::timeout(timeout, resp_rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(StdioPoolError::ProcessCrashed {
                server_name: slot.server_name.clone(),
                reason: "subprocess terminated while awaiting response".to_owned(),
            }),
            Err(_) => Err(StdioPoolError::RequestTimedOut {
                server_name: slot.server_name.clone(),
                timeout_ms: u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX),
            }),
        };
        drop(_guard);

        let mut response = received?;
        if let Some(obj) = response.as_object_mut() {
            obj.insert("id".to_owned(), original_id);
        }
        Ok(response)
    }
}

impl Drop for PooledStdioLease {
    fn drop(&mut self) {
        let slot = self.slot.lock().unwrap_or_else(|e| e.into_inner()).clone();
        self.pool.release_lease_on_slot(&slot);
    }
}

fn spawn_idle_reaper(
    pool: SharedMcpStdioPool,
    slot: Arc<PooledServerSlot>,
    handle: &tokio::runtime::Handle,
) {
    let idle_ttl = pool.state.config.idle_ttl;
    handle.spawn(async move {
        loop {
            // Register the Notify waiter BEFORE inspecting pool state under the mutex so a
            // concurrent evict_slot/shutdown/lease-change can never lose a wakeup.
            let notified = slot.idle_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();

            let idle_epoch = {
                let inner = pool.state.inner.lock().unwrap_or_else(|e| e.into_inner());
                let Some(meta) = inner.meta.get(&slot.slot_id) else {
                    break;
                };
                if meta.state != SlotLifecycle::Active {
                    break;
                }
                if meta.active_leases > 0 || meta.in_flight > 0 {
                    None
                } else {
                    Some(meta.idle_epoch)
                }
            };
            match idle_epoch {
                None => {
                    notified.await;
                }
                Some(expected_epoch) => {
                    let triggered = if idle_ttl.is_zero() {
                        true
                    } else {
                        tokio::select! {
                            _ = notified => false,
                            _ = tokio::time::sleep(idle_ttl) => true,
                        }
                    };
                    if !triggered {
                        continue;
                    }
                    let claimed = {
                        let mut guard = pool.state.inner.lock().unwrap_or_else(|e| e.into_inner());
                        let inner = &mut *guard;
                        if let Some(meta) = inner.meta.get_mut(&slot.slot_id)
                            && meta.state == SlotLifecycle::Active
                            && meta.active_leases == 0
                            && meta.in_flight == 0
                            && meta.idle_epoch == expected_epoch
                        {
                            meta.state = SlotLifecycle::Closing;
                            if inner
                                .slots
                                .get(&slot.key)
                                .is_some_and(|cur| Arc::ptr_eq(cur, &slot))
                            {
                                inner.slots.remove(&slot.key);
                            }
                            inner.total_idle_teardowns =
                                inner.total_idle_teardowns.saturating_add(1);
                            inner.prune_meta_if_done(slot.slot_id);
                            if let Some(process) = inner.processes.get(&slot.slot_id) {
                                process.request("idle shutdown");
                            }
                            true
                        } else {
                            false
                        }
                    };
                    if claimed {
                        pool.bump_change();
                        break;
                    }
                }
            }
        }
    });
}

#[cfg(test)]
#[path = "stdio_pool_tests.rs"]
mod tests;

#[cfg(all(test, unix))]
#[path = "stdio_pool/teardown_tests.rs"]
mod teardown_tests;
