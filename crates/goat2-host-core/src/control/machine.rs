//! Control-plane handlers for `machine.status`, `machine.connect`, `machine.trust`,
//! `machine.forget`, host cordon/drain lifecycle management, and placement admission/ranking.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use goat2_contracts::{
    ClientFrame, MachinePath, MachineRef, ServerProviderState, ThreadStatus,
    is_ecmascript_whitespace,
};
use goat2_fleet::admission::{
    AdmitContext, AdmitDecision, DrainState, DrainTransitionError, PlacementKey, Reservation,
    admit_with_drain_state,
};
use goat2_fleet::placement::{
    NoEligibleHost, PlacementCandidate, PlacementProvider, PlacementRanking, PlacementRequirements,
    score_and_rank_candidates,
};
use goat2_fleet::{RelayTrafficCounters, project_fleet_machine_telemetry};
use serde_json::{Value, json};

use crate::api::{
    Caller, ErrorCode, MachineCompleteDrainArgs, MachineConnectArgs, MachineCordonArgs,
    MachineDrainArgs, MachineForgetArgs, MachineHideArgs, MachinePlacementArgs, MachineStatusArgs,
    MachineTrustArgs, MachineUncordonArgs, SurfaceResult, WsHost,
};
use crate::core::Host;
use goat2_host_peer::rpc::MachineDrainAction;

/// Error returned by [MachineDrainRegistry] operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DrainRegistryError {
    InvalidNodeId,
    Transition(DrainTransitionError),
    StoreCorrupt(String),
    PersistFailed(String),
    /// A fenced change (#4438) named a fence the registry has moved past: nothing changed.
    FenceMoved,
}

impl std::fmt::Display for DrainRegistryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidNodeId => write!(
                f,
                "nodeId must start with a letter or digit and use only letters, digits, '.', '_' or '-' (1 to 256 characters)."
            ),
            Self::Transition(err) => err.fmt(f),
            Self::StoreCorrupt(reason) => {
                write!(f, "drain state store is corrupt (fail-closed): {reason}")
            }
            Self::PersistFailed(reason) => {
                write!(f, "failed to persist drain state: {reason}")
            }
            Self::FenceMoved => write!(
                f,
                "this machine's drain state changed since the request was made; nothing was changed"
            ),
        }
    }
}

impl std::error::Error for DrainRegistryError {}

/// Host-side registry tracking per-machine [DrainState] with optional JSON file persistence.
pub struct MachineDrainRegistry {
    states: Mutex<BTreeMap<String, DrainState>>,
    path: Option<PathBuf>,
    corrupt_error: Option<String>,
    next_listener_id: AtomicU64,
    listeners: Mutex<BTreeMap<u64, Arc<dyn Fn() + Send + Sync>>>,
    /// This process's fence epoch and the count of drain changes since it started (#4438): a remote drain change
    /// names the fence it read, and is refused once any change happened since, so a delayed request never undoes
    /// a later one.
    fence_epoch: String,
    changes: AtomicU64,
}

impl std::fmt::Debug for MachineDrainRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MachineDrainRegistry")
            .field("path", &self.path)
            .field("corrupt_error", &self.corrupt_error)
            .finish_non_exhaustive()
    }
}

/// The drain-state port [goat2_host_peer::access::PeerAccess] binds to (PART_HOT Wave 2 W2-boot).
impl goat2_host_peer::access::DrainSource for MachineDrainRegistry {
    fn state(&self, node_id: &str) -> DrainState {
        MachineDrainRegistry::state(self, node_id)
    }

    fn add_change_listener(&self, listener: Arc<dyn Fn() + Send + Sync>) -> u64 {
        MachineDrainRegistry::add_change_listener(self, listener)
    }

    fn remove_change_listener(&self, id: u64) {
        MachineDrainRegistry::remove_change_listener(self, id)
    }
}

impl Default for MachineDrainRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl MachineDrainRegistry {
    /// Create an in-memory registry (used by isolated unit tests).
    pub fn new() -> Self {
        Self {
            states: Mutex::new(BTreeMap::new()),
            path: None,
            corrupt_error: None,
            next_listener_id: AtomicU64::new(1),
            listeners: Mutex::new(BTreeMap::new()),
            fence_epoch: uuid::Uuid::new_v4().simple().to_string(),
            changes: AtomicU64::new(0),
        }
    }

    /// Load or initialize a registry persisted at `<data_dir>/mesh/drain-state.json`.
    pub fn load(data_dir: &Path) -> Self {
        Self::open(data_dir.join("mesh").join("drain-state.json"))
    }

    /// Open a registry backed by a specific `drain-state.json` path.
    ///
    /// A missing file (`NotFound`) initializes a healthy empty registry. Any read or parse
    /// error records `corrupt_error` without overwriting the file on disk, forcing reads and
    /// admission to fail closed to [DrainState::Cordoned] and mutations to return
    /// [DrainRegistryError::StoreCorrupt].
    pub fn open(path: PathBuf) -> Self {
        let mut states = BTreeMap::new();
        let mut corrupt_error = None;
        match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<BTreeMap<String, String>>(&bytes) {
                Ok(raw) => {
                    let mut parsed = BTreeMap::new();
                    let mut invalid_entry: Option<String> = None;
                    for (node_id, state_str) in raw {
                        if !validate_device_id(&node_id) {
                            invalid_entry =
                                Some(format!("invalid nodeId entry in drain store: '{node_id}'"));
                            break;
                        }
                        let Some(state) = DrainState::parse(&state_str) else {
                            invalid_entry = Some(format!(
                                "invalid drain state '{state_str}' for node '{node_id}'"
                            ));
                            break;
                        };
                        if state != DrainState::Active {
                            parsed.insert(node_id, state);
                        }
                    }
                    if let Some(reason) = invalid_entry {
                        tracing::warn!(
                            path = %path.display(),
                            %reason,
                            "drain state store contains invalid entries; failing closed"
                        );
                        corrupt_error = Some(reason);
                    } else {
                        states = parsed;
                    }
                }
                Err(err) => {
                    let reason = format!("failed to parse drain state store: {err}");
                    tracing::warn!(
                        path = %path.display(),
                        %reason,
                        "drain state store is corrupt; failing closed"
                    );
                    corrupt_error = Some(reason);
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                let reason = format!("failed to read drain state store: {err}");
                tracing::warn!(
                    path = %path.display(),
                    %reason,
                    "drain state store could not be read; failing closed"
                );
                corrupt_error = Some(reason);
            }
        }
        Self {
            states: Mutex::new(states),
            path: Some(path),
            corrupt_error,
            next_listener_id: AtomicU64::new(1),
            listeners: Mutex::new(BTreeMap::new()),
            fence_epoch: uuid::Uuid::new_v4().simple().to_string(),
            changes: AtomicU64::new(0),
        }
    }

    /// The current drain fence (#4438): it changes with every drain change on this registry and with every process
    /// start, so a fence read earlier names exactly the state it was read in.
    pub fn fence(&self) -> String {
        let _map = self.states.lock().unwrap_or_else(|p| p.into_inner());
        self.fence_locked()
    }

    /// The fence, read while the caller holds the states lock: every advance happens under it.
    fn fence_locked(&self) -> String {
        format!(
            "{}.{}",
            self.fence_epoch,
            self.changes.load(Ordering::SeqCst)
        )
    }

    /// Apply a requested drain `action` to `node_id` (#4438). With `fence` the action applies only while the
    /// registry's fence still equals it ([DrainRegistryError::FenceMoved] otherwise); the check, the change, its
    /// persistence and the fence advance all happen under the one states lock that every other change takes too.
    /// Every accepted request advances the fence, a no-op included, so an older request can never pass after it.
    /// `active_runs` is the machine's run count for drain and complete drain. A read changes nothing.
    pub fn apply_action(
        &self,
        node_id: &str,
        action: MachineDrainAction,
        active_runs: u32,
        fence: Option<&str>,
    ) -> Result<DrainState, DrainRegistryError> {
        match action {
            MachineDrainAction::Read => Ok(self.state(node_id)),
            MachineDrainAction::Cordon => {
                self.apply_transition(node_id, fence, true, |current| Ok(current.cordon()))
            }
            MachineDrainAction::Uncordon => {
                self.apply_transition(node_id, fence, true, |current| Ok(current.uncordon()))
            }
            MachineDrainAction::Drain => self.apply_transition(node_id, fence, true, |current| {
                Ok(current.begin_drain(active_runs))
            }),
            MachineDrainAction::CompleteDrain => {
                self.apply_transition(node_id, fence, true, |current| {
                    current
                        .complete_drain(active_runs)
                        .map_err(DrainRegistryError::Transition)
                })
            }
        }
    }

    /// True if the backing drain-state file failed to read or parse on open (fail-closed mode).
    pub fn is_corrupt(&self) -> bool {
        self.corrupt_error.is_some()
    }

    /// Human-readable reason why this registry is in fail-closed corrupt mode, if any.
    pub fn corrupt_reason(&self) -> Option<&str> {
        self.corrupt_error.as_deref()
    }

    /// Register a callback invoked immediately after any persisted drain-state change.
    /// Returns a listener token that can be passed to [Self::remove_change_listener].
    pub fn add_change_listener(&self, listener: Arc<dyn Fn() + Send + Sync>) -> u64 {
        let id = self.next_listener_id.fetch_add(1, Ordering::Relaxed);
        self.listeners
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(id, listener);
        id
    }

    /// Remove a previously registered change listener.
    pub fn remove_change_listener(&self, id: u64) {
        self.listeners
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&id);
    }

    fn notify_listeners(&self) {
        let callbacks: Vec<Arc<dyn Fn() + Send + Sync>> = self
            .listeners
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .values()
            .cloned()
            .collect();
        for cb in callbacks {
            cb();
        }
    }

    /// Read the current [DrainState] for `node_id` (fails closed to [DrainState::Cordoned] when
    /// the store is corrupt; otherwise defaults to [DrainState::Active]).
    pub fn state(&self, node_id: &str) -> DrainState {
        if self.corrupt_error.is_some() {
            return DrainState::Cordoned;
        }
        self.states
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(node_id)
            .copied()
            .unwrap_or(DrainState::Active)
    }

    /// Snapshot all non-active drain states.
    pub fn snapshot(&self) -> BTreeMap<String, DrainState> {
        self.states
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    fn apply_transition(
        &self,
        node_id: &str,
        fence: Option<&str>,
        advance_always: bool,
        transition: impl FnOnce(DrainState) -> Result<DrainState, DrainRegistryError>,
    ) -> Result<DrainState, DrainRegistryError> {
        if !validate_device_id(node_id) {
            return Err(DrainRegistryError::InvalidNodeId);
        }
        if let Some(ref reason) = self.corrupt_error {
            return Err(DrainRegistryError::StoreCorrupt(reason.clone()));
        }
        let (next, changed) = {
            let mut map = self.states.lock().unwrap_or_else(|p| p.into_inner());
            if fence.is_some_and(|expected| expected != self.fence_locked()) {
                return Err(DrainRegistryError::FenceMoved);
            }
            let prev = map.get(node_id).copied();
            let current = prev.unwrap_or(DrainState::Active);
            let next = transition(current)?;
            let changed = next != current;
            if changed {
                Self::write_entry(&mut map, node_id, next);
                if let Err(err) = self.persist_locked(&map) {
                    match prev {
                        Some(old) => {
                            map.insert(node_id.to_owned(), old);
                        }
                        None => {
                            map.remove(node_id);
                        }
                    }
                    return Err(err);
                }
            }
            // Advanced under the states lock, so a fence read or check never falls between the change and it.
            if changed || advance_always {
                self.changes.fetch_add(1, Ordering::SeqCst);
            }
            (next, changed)
        };
        if changed {
            self.notify_listeners();
        }
        Ok(next)
    }

    /// Transition `node_id` via [DrainState::cordon].
    pub fn cordon(&self, node_id: &str) -> Result<DrainState, DrainRegistryError> {
        self.apply_transition(node_id, None, true, |current| Ok(current.cordon()))
    }

    /// Transition `node_id` via [DrainState::uncordon] back to [DrainState::Active].
    pub fn uncordon(&self, node_id: &str) -> Result<DrainState, DrainRegistryError> {
        self.apply_transition(node_id, None, true, |current| Ok(current.uncordon()))
    }

    /// Begin draining `node_id` given its current `active_runs` count.
    pub fn begin_drain(
        &self,
        node_id: &str,
        active_runs: u32,
    ) -> Result<DrainState, DrainRegistryError> {
        self.apply_transition(node_id, None, true, |current| {
            Ok(current.begin_drain(active_runs))
        })
    }

    /// Advance a `Draining` node to `Drained` if `active_runs == 0`.
    pub fn observe_active_runs(
        &self,
        node_id: &str,
        active_runs: u32,
    ) -> Result<DrainState, DrainRegistryError> {
        // A background observation, not a request: it advances the fence only when it changes something.
        self.apply_transition(node_id, None, false, |current| {
            Ok(current.observe_active_runs(active_runs))
        })
    }

    /// Complete draining `node_id`; fails closed unless currently `Draining` with zero active runs.
    pub fn complete_drain(
        &self,
        node_id: &str,
        active_runs: u32,
    ) -> Result<DrainState, DrainRegistryError> {
        self.apply_transition(node_id, None, true, |current| {
            current
                .complete_drain(active_runs)
                .map_err(DrainRegistryError::Transition)
        })
    }

    /// Evaluate target placement admission while enforcing `node_id`'s current [DrainState].
    pub fn admit_placement(
        &self,
        node_id: &str,
        existing: Option<&Reservation>,
        key: PlacementKey,
        placer: &str,
        digest: &str,
        ctx: &AdmitContext,
    ) -> AdmitDecision {
        admit_with_drain_state(existing, key, placer, digest, ctx, self.state(node_id))
    }

    fn write_entry(map: &mut BTreeMap<String, DrainState>, node_id: &str, state: DrainState) {
        if state == DrainState::Active {
            map.remove(node_id);
        } else {
            map.insert(node_id.to_owned(), state);
        }
    }

    fn persist_locked(&self, map: &BTreeMap<String, DrainState>) -> Result<(), DrainRegistryError> {
        let Some(ref path) = self.path else {
            return Ok(());
        };
        let encoded: BTreeMap<&str, &str> =
            map.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let bytes = serde_json::to_vec_pretty(&encoded)
            .map_err(|err| DrainRegistryError::PersistFailed(err.to_string()))?;
        let parent = path.parent().ok_or_else(|| {
            DrainRegistryError::PersistFailed("drain state path has no parent directory".into())
        })?;
        std::fs::create_dir_all(parent)
            .map_err(|err| DrainRegistryError::PersistFailed(err.to_string()))?;
        let tmp = parent.join(format!(
            ".drain-state.json.tmp-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let staged = (|| -> std::io::Result<()> {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&tmp, path)?;
            Ok(())
        })();
        if let Err(err) = staged {
            let _ = std::fs::remove_file(&tmp);
            return Err(DrainRegistryError::PersistFailed(err.to_string()));
        }
        Ok(())
    }
}

/// Per-data-dir host drain registries so concurrent test hosts stay isolated and production hosts
/// persist cordon/drain state cleanly.
static HOST_DRAIN_REGISTRIES: OnceLock<Mutex<HashMap<PathBuf, Arc<MachineDrainRegistry>>>> =
    OnceLock::new();

/// Obtain the [MachineDrainRegistry] associated with `host`.
pub fn drain_registry_for_host(host: &Host) -> Arc<MachineDrainRegistry> {
    let registries = HOST_DRAIN_REGISTRIES.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = registries.lock().unwrap_or_else(|p| p.into_inner());
    map.entry(host.inner.opts.data_dir.clone())
        .or_insert_with(|| Arc::new(MachineDrainRegistry::load(&host.inner.opts.data_dir)))
        .clone()
}

/// Effective [DrainState] for `node_id` on `host` (local control registry overrides remote reports).
pub fn machine_drain_state(host: &Host, node_id: &str) -> DrainState {
    let local_state = drain_registry_for_host(host).state(node_id);
    if local_state != DrainState::Active {
        return local_state;
    }
    if let Some(state) = host
        .inner
        .mesh
        .with_pen_links(|links| links.map(|links| links.machine_drain_state(node_id)))
    {
        return state;
    }
    DrainState::Active
}

fn mirror_drain_state_to_links(host: &Host, node_id: &str, state: DrainState) {
    host.inner.mesh.with_pen_links(|links| {
        if let Some(links) = links {
            links.set_machine_drain_state(node_id, state);
        }
    });
    host.inner.sched.touch();
}

pub(crate) fn active_runs_for_machine(host: &Host, node_id: &str) -> Option<u32> {
    if WsHost::this_machine(host).is_some_and(|m| m.node_id == node_id) {
        let cards_running = host
            .inner
            .store
            .cards()
            .into_iter()
            .filter(|c| {
                c.archived_at.is_none()
                    && (c.status == ThreadStatus::Running || c.active_run_id.is_some())
            })
            .count() as u32;
        let admission_running = WsHost::host_status(host)
            .map(|s| s.admission.running)
            .unwrap_or(0);
        return Some(admission_running.max(cards_running));
    }
    if let Some(running) = host.inner.mesh.with_pen_links(|links| {
        let cached = links?.cached_host_status(node_id)?;
        if let Some(admission) = cached.admission.as_ref() {
            return Some(admission.running.max(cached.threads.running));
        }
        if let Some(work) = cached.work.as_ref() {
            return Some(work.running.max(cached.threads.running));
        }
        None
    }) {
        return Some(running);
    }
    None
}

/// Observe the local machine's live active-run count and advance `Draining -> Drained` when zero
/// active runs remain, persisting cleanly.
pub(crate) fn observe_local_active_runs(host: &Host) {
    let Some(local_machine) = WsHost::this_machine(host) else {
        return;
    };
    let Some(active_runs) = active_runs_for_machine(host, &local_machine.node_id) else {
        return;
    };
    let registry = drain_registry_for_host(host);
    match registry.observe_active_runs(&local_machine.node_id, active_runs) {
        Ok(state) => {
            if state == DrainState::Drained {
                mirror_drain_state_to_links(host, &local_machine.node_id, state);
            }
        }
        Err(err) => {
            tracing::warn!(
                node = %local_machine.node_id,
                %err,
                "failed to advance local drain state after observing active runs"
            );
        }
    }
}

fn drain_registry_error_to_surface(err: DrainRegistryError) -> SurfaceResult {
    match err {
        DrainRegistryError::InvalidNodeId => SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_node_id",
            err.to_string(),
            false,
        ),
        DrainRegistryError::Transition(DrainTransitionError::NotDraining) => SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "not_draining",
            "Machine is not currently draining.",
            false,
        ),
        DrainRegistryError::Transition(DrainTransitionError::AlreadyDrained) => SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "already_drained",
            "Machine is already drained.",
            false,
        ),
        DrainRegistryError::Transition(DrainTransitionError::ActiveRunsRemaining {
            active_runs,
        }) => SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "active_runs_remaining",
            format!("Cannot complete drain while {active_runs} active run(s) remain."),
            true,
        ),
        DrainRegistryError::StoreCorrupt(reason) => SurfaceResult::err(
            ErrorCode::Internal,
            "drain_store_corrupt",
            format!("Machine drain state store is corrupt (fail-closed): {reason}"),
            false,
        ),
        DrainRegistryError::FenceMoved => SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "drain_changed",
            "This machine's drain state changed since the request was made; nothing was changed. Read host.status and try again.",
            false,
        ),
        DrainRegistryError::PersistFailed(reason) => SurfaceResult::err(
            ErrorCode::Internal,
            "drain_persist_failed",
            format!("Failed to persist machine drain state: {reason}"),
            true,
        ),
    }
}

fn drain_scope_label(host: &Host, node_id: &str) -> &'static str {
    if WsHost::this_machine(host).is_some_and(|m| m.node_id == node_id) {
        "local"
    } else {
        "outbound_only"
    }
}

/// Apply a drain `action` to `node_id` in this host's own registry (scope `local` for this machine,
/// `outbound_only` for a remote one), optionally only while the registry's fence equals `fence` (#4438).
/// Drain and complete drain count the machine's active runs; when they are unknown (a remote machine without a
/// status) drain fails closed to `draining` and complete drain is refused.
pub fn apply_drain_action(
    host: &Host,
    node_id: &str,
    action: MachineDrainAction,
    fence: Option<&str>,
    active_runs_override: Option<u32>,
) -> SurfaceResult {
    let counts_runs = matches!(
        action,
        MachineDrainAction::Drain | MachineDrainAction::CompleteDrain
    );
    let known_active_runs = counts_runs
        .then(|| active_runs_override.or_else(|| active_runs_for_machine(host, node_id)))
        .flatten();
    let registry = drain_registry_for_host(host);
    match registry.apply_action(node_id, action, known_active_runs.unwrap_or(1), fence) {
        Ok(state) => {
            if action != MachineDrainAction::Read {
                mirror_drain_state_to_links(host, node_id, state);
            }
            let mut out = json!({
                "nodeId": node_id,
                "drainState": state.as_str(),
                "acceptingPlacements": state.is_accepting_placements(),
                "scope": drain_scope_label(host, node_id),
            });
            if counts_runs {
                out["activeRuns"] = json!(known_active_runs);
            }
            SurfaceResult::ok(out)
        }
        Err(err) => drain_registry_error_to_surface(err),
    }
}

/// Cordon `node_id` so it refuses new placements while preserving existing runs.
pub fn cordon_machine(host: &Host, node_id: &str) -> SurfaceResult {
    apply_drain_action(host, node_id, MachineDrainAction::Cordon, None, None)
}

/// Uncordon `node_id` back to [DrainState::Active], resuming placement admission.
pub fn uncordon_machine(host: &Host, node_id: &str) -> SurfaceResult {
    apply_drain_action(host, node_id, MachineDrainAction::Uncordon, None, None)
}

/// Begin draining `node_id`: enters `Draining` when active runs remain or are unknown, or
/// `Drained` only when active runs are known to be zero.
pub fn drain_machine(
    host: &Host,
    node_id: &str,
    active_runs_override: Option<u32>,
) -> SurfaceResult {
    apply_drain_action(
        host,
        node_id,
        MachineDrainAction::Drain,
        None,
        active_runs_override,
    )
}

/// Explicitly complete draining `node_id`; fails closed unless `Draining` with zero known active runs.
pub fn complete_drain_machine(
    host: &Host,
    node_id: &str,
    active_runs_override: Option<u32>,
) -> SurfaceResult {
    apply_drain_action(
        host,
        node_id,
        MachineDrainAction::CompleteDrain,
        None,
        active_runs_override,
    )
}

/// Apply `action` to `node_id` in this host's own drain registry only (scope `local` for this machine,
/// `outbound_only` for a remote one).
pub fn apply_local_drain_action(
    host: &Host,
    node_id: &str,
    action: MachineDrainAction,
) -> SurfaceResult {
    apply_drain_action(host, node_id, action, None, None)
}

/// Target side of `PeerRpcBody::MachineDrain` (#4438): another machine of the fleet asked this machine to
/// apply `action` to itself. The new state is this machine's own (scope `local`), and it rides every
/// later `/mesh/host_status` as `drainState`, so every hub sees it. A change must name the fence the sender
/// read (`read` answers it); it is refused with `drain_changed` once the fence moved on, so a request that
/// arrives late never undoes a later change. Every answer carries the current `fence`.
pub(crate) fn apply_peer_drain_action(
    host: &Host,
    action: MachineDrainAction,
    if_fence: Option<&str>,
) -> SurfaceResult {
    let Some(me) = WsHost::this_machine(host) else {
        return SurfaceResult::err(
            ErrorCode::Unavailable,
            "machine_identity_unknown",
            "This machine does not know its own device id yet; try again in a moment.",
            true,
        );
    };
    let registry = drain_registry_for_host(host);
    let mut res = if action == MachineDrainAction::Read {
        apply_local_drain_action(host, &me.node_id, action)
    } else {
        let Some(expected) = if_fence else {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "missing_fence",
                "A drain change from another machine must name the drain fence it read.",
                false,
            );
        };
        apply_drain_action(host, &me.node_id, action, Some(expected), None)
    };
    if let SurfaceResult::Ok { ref mut value, .. } = res
        && let Some(obj) = value.as_object_mut()
    {
        obj.insert("fence".into(), json!(registry.fence()));
    }
    res
}

fn clamp_message(message: &str) -> String {
    message
        .chars()
        .filter(|c| !c.is_control())
        .take(240)
        .collect()
}

/// Set `node_id`'s cordon/drain state for the whole fleet (#4438).
///
/// This machine, or a machine that is not a bound Pen member of this hub, changes in this host's own
/// registry (scope `local` or `outbound_only`, as before). A bound remote machine is asked to change
/// its own state over Pen 2 (`PeerRpcBody::MachineDrain`, scope `fleet`): it reports the new state to
/// every hub in `PeerHostStatus.drainState`, so every hub stops (or resumes) placing work there. This
/// hub then drops its own outbound entry for the machine (the target is authoritative) and shows the new
/// state at once. A member that runs an older GOAT 2, is not reached, or whose answer is lost gets this
/// hub's outbound-only exclusion instead, marked `fleetWide: false` with the reason.
pub async fn set_machine_drain(
    host: &Host,
    node_id: &str,
    action: MachineDrainAction,
) -> SurfaceResult {
    if !validate_device_id(node_id) {
        return drain_registry_error_to_surface(DrainRegistryError::InvalidNodeId);
    }
    let is_local = WsHost::this_machine(host).is_some_and(|m| m.node_id == node_id);
    let links = host.inner.mesh.pen_links();
    let bound = links.as_ref().is_some_and(|l| l.is_bound_device(node_id));
    if is_local || !bound {
        return apply_local_drain_action(host, node_id, action);
    }
    let (reason, message) =
        match crate::mcp::remote_dispatch::machine_drain_rpc(host, node_id, action).await {
            crate::mcp::remote_dispatch::MachineDrainAnswer::Answered(answer) => {
                return match *answer {
                    SurfaceResult::Ok { value, .. } => {
                        record_fleet_drain(host, links.as_deref(), node_id, &value)
                    }
                    refusal => refusal,
                };
            }
            crate::mcp::remote_dispatch::MachineDrainAnswer::Outdated => (
                "remote_outdated",
                "The machine runs an older GOAT 2 that cannot change its own drain state from another machine; only this machine stops placing work there until it is updated.".to_owned(),
            ),
            crate::mcp::remote_dispatch::MachineDrainAnswer::Unreachable(message) => {
                ("peer_unreachable", message)
            }
            crate::mcp::remote_dispatch::MachineDrainAnswer::Unknown(message) => {
                return unknown_drain_outcome(host, node_id, action, &message);
            }
        };
    tracing::info!(
        node = %node_id,
        action = action.path(),
        reason,
        "fleet-wide drain change did not reach the machine; applying this hub's outbound exclusion"
    );
    let mut res = apply_local_drain_action(host, node_id, action);
    if let SurfaceResult::Ok { ref mut value, .. } = res
        && let Some(obj) = value.as_object_mut()
    {
        obj.insert("fleetWide".into(), json!(false));
        obj.insert("fallbackReason".into(), json!(reason));
        obj.insert("fallbackMessage".into(), json!(clamp_message(&message)));
    }
    res
}

/// The request left for the machine but its answer was lost (#4438): the machine may or may not have changed.
/// Never reported as done, so a keyed call stays unsettled until the caller reads `host.status`. A cordon or
/// drain still gets this hub's outbound exclusion, the safe side; an uncordon changes nothing here.
fn unknown_drain_outcome(
    host: &Host,
    node_id: &str,
    action: MachineDrainAction,
    message: &str,
) -> SurfaceResult {
    let excluded = matches!(
        action,
        MachineDrainAction::Cordon | MachineDrainAction::Drain
    ) && matches!(
        apply_local_drain_action(host, node_id, action),
        SurfaceResult::Ok { .. }
    );
    let local = if excluded {
        " Until then this host does not place work there."
    } else {
        ""
    };
    SurfaceResult::err(
        ErrorCode::UnknownOutcome,
        "unknown_outcome",
        format!(
            "The request reached the machine but no answer came back ({}), so it may or may not have changed its drain state.{local} Read host.status for its drainState before trying again.",
            clamp_message(message)
        ),
        true,
    )
}

/// The target applied a fleet-wide drain change: show it on this hub at once and drop this hub's own
/// outbound entry for the machine, which would otherwise mask the target's state.
fn record_fleet_drain(
    host: &Host,
    links: Option<&crate::pen_links::PenLinks>,
    node_id: &str,
    value: &Value,
) -> SurfaceResult {
    let Some(state) = value
        .get("drainState")
        .and_then(Value::as_str)
        .and_then(DrainState::parse)
    else {
        return SurfaceResult::err(
            ErrorCode::Internal,
            "invalid_remote_response",
            "The machine answered without a drain state; read host.status to see its state.",
            false,
        );
    };
    let registry = drain_registry_for_host(host);
    let kept = if registry.state(node_id) != DrainState::Active {
        registry.uncordon(node_id).err()
    } else {
        None
    };
    if let Some(links) = links {
        links.record_target_drain_state(node_id, state);
    }
    host.inner.sched.touch();
    let kept_note = kept.map(|err| {
        tracing::warn!(node = %node_id, %err, "could not drop this hub's outbound drain entry");
        err
    });
    if let Some(err) = &kept_note {
        // A restrictive target state agrees with the kept exclusion; an active one does not, and this hub
        // would keep refusing the machine while reporting it active.
        if state.is_accepting_placements() {
            return SurfaceResult::err(
                ErrorCode::Internal,
                "local_exclusion_kept",
                format!(
                    "The machine is {} for the fleet now, but this host could not drop its own earlier exclusion ({err}), so this host still does not place work there. Call machine.uncordon again, or repair this host's drain state store.",
                    state.as_str()
                ),
                true,
            );
        }
    }
    let mut out = json!({
        "nodeId": node_id,
        "drainState": state.as_str(),
        "activeRuns": value.get("activeRuns").cloned().unwrap_or(Value::Null),
        "acceptingPlacements": state.is_accepting_placements(),
        "scope": "fleet",
        "fleetWide": true,
    });
    // Agrees with the target now, but it would outlive a later uncordon from another hub: say so.
    if let Some(err) = kept_note {
        out["localExclusionKept"] = json!(true);
        out["localExclusionMessage"] = json!(clamp_message(&format!(
            "This host could not drop its own earlier exclusion ({err}); it keeps refusing the machine after the fleet resumes it until machine.uncordon succeeds here."
        )));
    }
    SurfaceResult::ok(out)
}

/// The device id a drain call acts on: `host` (device id, Pen node id, unique name or `local`) or
/// `nodeId`; both must name the same machine when both are given.
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type, as in remote_settings::resolve_target
pub(crate) fn resolve_drain_node(
    host: &Host,
    node_id: Option<&str>,
    raw_host: Option<&str>,
) -> Result<String, SurfaceResult> {
    let from_host = match raw_host {
        None => None,
        Some(raw) => Some(
            match super::remote_settings::resolve_target(host, Some(raw))? {
                Some(machine) => machine.node_id,
                None => WsHost::this_machine(host)
                    .map(|m| m.node_id)
                    .ok_or_else(|| {
                        SurfaceResult::err(
                            ErrorCode::Unavailable,
                            "machine_identity_unknown",
                            "This machine does not know its own device id yet; try again in a moment.",
                            true,
                        )
                    })?,
            },
        ),
    };
    let resolved = match (node_id, from_host) {
        (Some(id), Some(resolved)) if id != resolved => {
            return Err(SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "nodeId and host name different machines; pass one of them.",
                false,
            ));
        }
        (_, Some(resolved)) => resolved,
        (Some(id), None) => id.to_owned(),
        (None, None) => {
            return Err(SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "Pass nodeId or host to name the machine.",
                false,
            ));
        }
    };
    if !validate_device_id(&resolved) {
        return Err(drain_registry_error_to_surface(
            DrainRegistryError::InvalidNodeId,
        ));
    }
    Ok(resolved)
}

async fn drain_call(
    host: &Host,
    caller: &Caller,
    path: &'static str,
    action: MachineDrainAction,
    node_id: Option<&str>,
    raw_host: Option<&str>,
) -> SurfaceResult {
    let node_id = match resolve_drain_node(host, node_id, raw_host) {
        Ok(id) => id,
        Err(res) => return res,
    };
    let _fenced =
        match crate::control::gate::fence_and_authorize_write(host, caller, path, None).await {
            Ok(guard) => guard,
            Err(res) => return res,
        };
    let mut res = set_machine_drain(host, &node_id, action).await;
    if let SurfaceResult::Ok { ref mut value, .. } = res {
        crate::control::redact_host_value(host, value);
    }
    res
}

/// Admit a placement key for `node_id` on `host`, enforcing its current [DrainState].
pub fn admit_placement_for_host(
    host: &Host,
    node_id: &str,
    existing: Option<&Reservation>,
    key: PlacementKey,
    placer: &str,
    digest: &str,
    ctx: &AdmitContext,
) -> AdmitDecision {
    let drain_state = machine_drain_state(host, node_id);
    admit_with_drain_state(existing, key, placer, digest, ctx, drain_state)
}

/// Rank placement candidates via [score_and_rank_candidates].
pub fn select_placement_target(
    candidates: &[PlacementCandidate],
    reqs: &PlacementRequirements,
) -> PlacementRanking {
    score_and_rank_candidates(candidates, reqs)
}

/// The placement answer both `machine.placement` and `host.status {placement}` give: the
/// recommendation, the eligible machines in rank order with their held heavy slots, the skipped
/// ones with every reason, and `noEligibleHost` (code `no_eligible_host` and reason counts) when
/// nothing is eligible.
pub(crate) fn placement_ranking_json(ranking: &PlacementRanking) -> serde_json::Map<String, Value> {
    let eligible: Vec<Value> = ranking
        .eligible
        .iter()
        .map(|r| {
            json!({
                "rank": r.rank,
                "host": r.host_key,
                "score": r.score,
                "pressure": r.pressure_level,
                "loadPerCore": r.load_per_core,
                "running": r.running,
                "heavySlots": r.heavy_slots,
                "relayed": r.relayed,
            })
        })
        .collect();
    let skipped: Vec<Value> = ranking
        .skipped
        .iter()
        .map(|s| {
            let reasons: Vec<&'static str> = s.reasons.iter().map(|r| r.as_str()).collect();
            json!({
                "host": s.host_key,
                "reasons": reasons,
            })
        })
        .collect();
    let mut out = serde_json::Map::new();
    if let Some(rec) = &ranking.recommended {
        out.insert(
            "recommended".into(),
            rec.as_ref().map_or(Value::Null, |h| json!(h)),
        );
    }
    out.insert("eligible".into(), Value::Array(eligible));
    out.insert("skipped".into(), Value::Array(skipped));
    if let Some(none) = ranking.no_eligible_host() {
        let reasons: serde_json::Map<String, Value> = none
            .reasons
            .iter()
            .map(|(reason, n)| (reason.as_str().to_owned(), json!(n)))
            .collect();
        out.insert(
            "noEligibleHost".into(),
            json!({
                "code": NoEligibleHost::CODE,
                "candidates": none.candidates,
                "reasons": reasons,
            }),
        );
    }
    out
}

/// A bound remote machine as a placement candidate. `online`: its fleet row is Online
/// (PenLinks::fleet_machines, as `host.status` ranks). A machine that went offline, whose host
/// stopped answering or that needs an update is unreachable even while its last status is still
/// cached, so placement moves on to the next eligible machine instead of its stale numbers.
pub(crate) fn remote_placement_candidate(
    device_id: String,
    cached: Option<goat2_host_peer::peer::PeerHostStatus>,
    online: bool,
    connected: bool,
    drain_state: DrainState,
    relayed: bool,
) -> PlacementCandidate {
    let Some(remote) = cached else {
        let reachable = connected && online;
        return PlacementCandidate {
            host_key: Some(device_id),
            reachable,
            compatible: reachable,
            drain_state,
            pressure_level: None,
            load_per_core: None,
            running: 0,
            pending: 0,
            heavy_slots: 0,
            max_threads: None,
            memory_free_ratio: None,
            disk_available_bytes: None,
            platform_os: None,
            providers: Vec::new(),
            relayed,
        };
    };
    let mem_free = remote.sample.as_ref().and_then(|s| {
        if s.memory_total_bytes > 0 {
            let free = s.memory_total_bytes.saturating_sub(s.memory_used_bytes);
            Some((free as f64 / s.memory_total_bytes as f64).clamp(0.0, 1.0))
        } else {
            None
        }
    });
    PlacementCandidate {
        host_key: Some(device_id),
        reachable: online,
        compatible: true,
        drain_state,
        pressure_level: remote
            .pressure
            .as_ref()
            .map(|p| p.level.clone())
            .or_else(|| remote.sample.as_ref().map(|s| s.pressure.level.clone())),
        load_per_core: remote
            .sample
            .as_ref()
            .and_then(|s| s.load_per_core)
            .or_else(|| remote.pressure.as_ref().and_then(|p| p.load_per_core))
            .or_else(|| {
                remote
                    .sample
                    .as_ref()
                    .map(goat2_fleet::placement::cpu_as_load)
            }),
        running: remote
            .admission
            .as_ref()
            .map(|a| a.running)
            .unwrap_or(remote.threads.running),
        pending: remote
            .admission
            .as_ref()
            .map(|a| a.waiting)
            .unwrap_or(remote.threads.queued),
        heavy_slots: remote.sample.as_ref().map_or(0, |s| s.heavy_slots),
        max_threads: remote.admission.as_ref().and_then(|a| a.max_runs),
        memory_free_ratio: mem_free,
        disk_available_bytes: remote
            .sample
            .as_ref()
            .map(|s| s.disk.available_bytes)
            .or_else(|| remote.disk.as_ref().map(|d| d.available_bytes)),
        platform_os: Some(remote.platform),
        providers: remote
            .providers
            .into_iter()
            .map(|p| PlacementProvider {
                instance_id: p.instance_id,
                driver: p.driver,
                active: p.enabled && p.installed && p.status == ServerProviderState::Ready,
            })
            .collect(),
        relayed,
    }
}

/// Serialize [RelayTrafficCounters] into a consistent camelCase JSON object.
pub(crate) fn relay_telemetry_json(counters: &RelayTrafficCounters) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("bytesIn".into(), json!(counters.bytes_in));
    obj.insert("bytesOut".into(), json!(counters.bytes_out));
    obj.insert("totalBytes".into(), json!(counters.total_bytes()));
    obj.insert(
        "relayedConnections".into(),
        json!(counters.relayed_connections),
    );
    obj.insert(
        "directConnections".into(),
        json!(counters.direct_connections),
    );
    if let Some(ref url) = counters.active_relay_url {
        obj.insert("activeRelayUrl".into(), json!(url));
    }
    Value::Object(obj)
}

// `validate_device_id`, `validate_pen_node_id` and `parse_interest` live in goat2-host-ports (PART_HOT Wave 2
// W2-ports): the CLI validates its arguments with them.
pub use goat2_host_ports::control::machine::*;

fn clean_machine_name(value: &str) -> Option<String> {
    let trimmed = value.trim_matches(is_ecmascript_whitespace);
    if trimmed.is_empty()
        || trimmed.encode_utf16().count() > 256
        || trimmed.chars().any(char::is_control)
        || trimmed.contains(['\u{2028}', '\u{2029}'])
    {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

/// `machine.status`: read local and fleet machine status (read-only; no approval prompt).
pub(crate) async fn status(
    host: &Host,
    _caller: &Caller,
    args: MachineStatusArgs,
) -> SurfaceResult {
    if let Some(ref node_id) = args.node_id
        && !validate_device_id(node_id)
    {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_node_id",
            "nodeId must start with a letter or digit and use only letters, digits, '.', '_' or '-' (1 to 256 characters).",
            false,
        );
    }

    observe_local_active_runs(host);

    let this_machine = WsHost::this_machine(host);
    let (mut machines, mut alerts) = match WsHost::fleet(host) {
        Some(Ok(snapshot)) => (snapshot.machines, snapshot.alerts),
        Some(Err(reason)) => {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "fleet_unavailable",
                crate::control::redact_host_text(host, &reason),
                true,
            );
        }
        None => (Vec::new(), host.inner.mesh.identity_alerts().list()),
    };

    if let Some(ref target) = args.node_id {
        machines.retain(|m| m.status.machine.node_id == *target);
        alerts.retain(|a| {
            a.machine.node_id == *target || a.holder.as_ref().is_some_and(|h| h.node_id == *target)
        });
        if machines.is_empty() {
            return SurfaceResult::err(
                ErrorCode::NotFound,
                "machine_not_found",
                format!("Machine '{target}' was not found."),
                false,
            );
        }
    }

    let pen_links = host.inner.mesh.pen_links();
    let local_node_id = this_machine.as_ref().map(|m| m.node_id.clone());

    let projected_machines: Vec<Value> = machines
        .into_iter()
        .map(|machine| {
            let node_id = machine.status.machine.node_id.clone();
            let hidden = machine.status.hidden == Some(true);
            let drain_state = machine_drain_state(host, &node_id);
            let relay = pen_links.as_ref().map(|links| {
                if local_node_id.as_deref() == Some(node_id.as_str()) {
                    links.aggregate_relay_counters()
                } else {
                    links.relay_counters_for_device(&node_id)
                }
            });
            let telemetry = project_fleet_machine_telemetry(&machine, drain_state, relay);
            let mut val = serde_json::to_value(&telemetry.machine).unwrap_or(Value::Null);
            if let Value::Object(ref mut obj) = val {
                obj.insert("drainState".into(), json!(telemetry.drain_state.as_str()));
                if hidden {
                    obj.insert("hidden".into(), json!(true));
                }
                if let Some(ref counters) = telemetry.relay {
                    obj.insert("relayTelemetry".into(), relay_telemetry_json(counters));
                }
            }
            val
        })
        .collect();

    let mut out_map = serde_json::Map::new();
    out_map.insert("thisMachine".into(), json!(this_machine));
    out_map.insert("machines".into(), Value::Array(projected_machines));
    out_map.insert("alerts".into(), json!(alerts));
    if let Some(ref links) = pen_links {
        out_map.insert(
            "relayTelemetry".into(),
            relay_telemetry_json(&links.aggregate_relay_counters()),
        );
    }
    let mut out = Value::Object(out_map);
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

/// `machine.connect`: open a machine connection via `OpenMachine` and optionally apply
/// `SetMachineInterest`.
pub(crate) async fn connect(
    host: &Host,
    caller: &Caller,
    args: MachineConnectArgs,
) -> SurfaceResult {
    const PATH: &str = "machine.connect";

    if !validate_device_id(&args.node_id) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_node_id",
            "nodeId must start with a letter or digit and use only letters, digits, '.', '_' or '-' (1 to 256 characters).",
            false,
        );
    }
    let cleaned_name = match args.name.as_deref() {
        Some(raw) => match clean_machine_name(raw) {
            Some(name) => Some(name),
            None => {
                return SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "invalid_machine_name",
                    "Machine name must be non-empty, at most 256 UTF-16 units, and contain no control characters.",
                    false,
                );
            }
        },
        None => None,
    };
    let parsed_interest = match args.interest.as_deref() {
        Some(raw) => match parse_interest(raw) {
            Some(level) => Some(level),
            None => {
                return SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "invalid_interest",
                    "interest must be one of: focus, visible, summary.",
                    false,
                );
            }
        },
        None => None,
    };

    let _fenced =
        match crate::control::gate::fence_and_authorize_write(host, caller, PATH, None).await {
            Ok(guard) => guard,
            Err(res) => return res,
        };

    let resolved_name = cleaned_name
        .or_else(|| {
            WsHost::this_machine(host)
                .filter(|m| m.node_id == args.node_id)
                .map(|m| m.name)
        })
        .or_else(|| {
            WsHost::fleet(host)
                .and_then(Result::ok)
                .and_then(|snapshot| {
                    snapshot
                        .machines
                        .into_iter()
                        .find(|m| m.status.machine.node_id == args.node_id)
                        .map(|m| m.status.machine.name)
                })
        })
        .unwrap_or_else(|| args.node_id.clone());

    let machine = MachineRef {
        node_id: args.node_id.clone(),
        name: resolved_name,
    };

    let open_frame = ClientFrame::OpenMachine {
        req_id: "mcp".to_owned(),
        client_request_id: crate::control::command_key(
            caller,
            PATH,
            &format!("{}:open", args.client_request_id),
        ),
        machine: machine.clone(),
    };
    if let Err(error) = WsHost::command(host, open_frame).await {
        return crate::control::command_error_to_surface(host, error);
    }

    if let Some(level) = parsed_interest.clone() {
        let interest_frame = ClientFrame::SetMachineInterest {
            req_id: "mcp".to_owned(),
            client_request_id: crate::control::command_key(
                caller,
                PATH,
                &format!("{}:interest", args.client_request_id),
            ),
            machine: machine.clone(),
            level,
        };
        if let Err(error) = WsHost::command(host, interest_frame).await {
            return crate::control::command_error_to_surface(host, error);
        }
    }

    let mut out = json!({
        "connected": true,
        "machine": machine,
        "interest": parsed_interest,
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

/// `machine.trust`: trust a changed machine identity via `TrustMachine`.
pub(crate) async fn trust(host: &Host, caller: &Caller, args: MachineTrustArgs) -> SurfaceResult {
    const PATH: &str = "machine.trust";

    if !validate_pen_node_id(&args.pen_node_id) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_pen_node_id",
            "penNodeId must be 26 lowercase base32 characters (a-z, 2-7).",
            false,
        );
    }
    if !validate_device_id(&args.device_id) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_device_id",
            "deviceId must start with a letter or digit and use only letters, digits, '.', '_' or '-' (1 to 256 characters).",
            false,
        );
    }

    let target = format!("{}:{}", args.pen_node_id, args.device_id);
    let _fenced =
        match crate::control::gate::fence_and_authorize_write(host, caller, PATH, Some(&target))
            .await
        {
            Ok(guard) => guard,
            Err(res) => return res,
        };

    let frame = ClientFrame::TrustMachine {
        req_id: "mcp".to_owned(),
        client_request_id: crate::control::command_key(caller, PATH, &args.client_request_id),
        pen_node_id: args.pen_node_id.clone(),
        device_id: args.device_id.clone(),
    };
    if let Err(error) = WsHost::command(host, frame).await {
        return crate::control::command_error_to_surface(host, error);
    }

    let mut out = json!({
        "trusted": true,
        "penNodeId": args.pen_node_id,
        "deviceId": args.device_id,
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

/// `machine.forget`: forget a bound remote machine via `ForgetMachine`.
pub(crate) async fn forget(host: &Host, caller: &Caller, args: MachineForgetArgs) -> SurfaceResult {
    const PATH: &str = "machine.forget";

    if !validate_device_id(&args.node_id) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_node_id",
            "nodeId must start with a letter or digit and use only letters, digits, '.', '_' or '-' (1 to 256 characters).",
            false,
        );
    }

    let _fenced =
        match crate::control::gate::fence_and_authorize_write(host, caller, PATH, None).await {
            Ok(guard) => guard,
            Err(res) => return res,
        };

    let frame = ClientFrame::ForgetMachine {
        req_id: "mcp".to_owned(),
        client_request_id: crate::control::command_key(caller, PATH, &args.client_request_id),
        node_id: args.node_id.clone(),
    };
    if let Err(error) = WsHost::command(host, frame).await {
        return crate::control::command_error_to_surface(host, error);
    }

    let mut out = json!({
        "forgotten": true,
        "nodeId": args.node_id,
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

/// `machine.cordon`: cordon a machine so it refuses new placements while preserving running work; a bound
/// remote machine cordons itself and every hub sees it (#4438).
pub(crate) async fn cordon(host: &Host, caller: &Caller, args: MachineCordonArgs) -> SurfaceResult {
    drain_call(
        host,
        caller,
        "machine.cordon",
        MachineDrainAction::Cordon,
        args.node_id.as_deref(),
        args.host.as_deref(),
    )
    .await
}

/// `machine.uncordon`: return a cordoned, draining or drained machine to active placement admission
/// (the reverse of cordon and drain, fleet-wide for a bound remote machine).
pub(crate) async fn uncordon(
    host: &Host,
    caller: &Caller,
    args: MachineUncordonArgs,
) -> SurfaceResult {
    drain_call(
        host,
        caller,
        "machine.uncordon",
        MachineDrainAction::Uncordon,
        args.node_id.as_deref(),
        args.host.as_deref(),
    )
    .await
}

/// `machine.drain`: transition a machine into draining (or drained if zero runs are active); a bound
/// remote machine drains itself and every hub sees it (#4438).
pub(crate) async fn drain(host: &Host, caller: &Caller, args: MachineDrainArgs) -> SurfaceResult {
    drain_call(
        host,
        caller,
        "machine.drain",
        MachineDrainAction::Drain,
        args.node_id.as_deref(),
        args.host.as_deref(),
    )
    .await
}

/// `machine.complete_drain`: finalize draining once zero active runs remain.
pub(crate) async fn complete_drain(
    host: &Host,
    caller: &Caller,
    args: MachineCompleteDrainArgs,
) -> SurfaceResult {
    drain_call(
        host,
        caller,
        "machine.complete_drain",
        MachineDrainAction::CompleteDrain,
        args.node_id.as_deref(),
        args.host.as_deref(),
    )
    .await
}

/// Hide (`hidden: true`) or show a bound machine on this hub (#4438). A hidden machine keeps its binding,
/// link and history; it is left out of `thread.list` with `allHosts`, `host.status`, placement and machine
/// pickers, and `machine.status` still lists it with `hidden: true`.
pub fn set_machine_hidden(host: &Host, node_id: &str, hidden: bool) -> SurfaceResult {
    if !validate_device_id(node_id) {
        return drain_registry_error_to_surface(DrainRegistryError::InvalidNodeId);
    }
    let links = host.inner.mesh.pen_links();
    let Some(links) = links else {
        return SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_available",
            "Remote machines are not available on this host now.",
            true,
        );
    };
    match links.set_machine_hidden(node_id, hidden) {
        Ok(()) => {
            host.inner.sched.touch();
            SurfaceResult::ok(json!({ "nodeId": node_id, "hidden": hidden }))
        }
        Err(crate::pen_links::MachineEnableError::NotFound) => SurfaceResult::err(
            ErrorCode::NotFound,
            "machine_not_found",
            "No remote machine is bound to that device id.",
            false,
        ),
        Err(crate::pen_links::MachineEnableError::Persist(err)) => SurfaceResult::err(
            ErrorCode::Internal,
            "persist_failed",
            format!("Could not save the machine's visibility: {err}"),
            true,
        ),
    }
}

async fn hide_call(
    host: &Host,
    caller: &Caller,
    path: &'static str,
    args: MachineHideArgs,
    hidden: bool,
) -> SurfaceResult {
    if !validate_device_id(&args.node_id) {
        return drain_registry_error_to_surface(DrainRegistryError::InvalidNodeId);
    }
    let _fenced =
        match crate::control::gate::fence_and_authorize_write(host, caller, path, None).await {
            Ok(guard) => guard,
            Err(res) => return res,
        };
    let mut res = set_machine_hidden(host, &args.node_id, hidden);
    if let SurfaceResult::Ok { ref mut value, .. } = res {
        crate::control::redact_host_value(host, value);
    }
    res
}

/// `machine.hide`: hide a bound (often retired or powered-off) machine from this hub's fleet views.
pub(crate) async fn hide(host: &Host, caller: &Caller, args: MachineHideArgs) -> SurfaceResult {
    hide_call(host, caller, "machine.hide", args, true).await
}

/// `machine.unhide`: show a hidden machine again (the reverse of `machine.hide`).
pub(crate) async fn unhide(host: &Host, caller: &Caller, args: MachineHideArgs) -> SurfaceResult {
    hide_call(host, caller, "machine.unhide", args, false).await
}
/// `machine.placement`: rank eligible local and remote fleet machines for workload placement.
pub(crate) async fn placement(
    host: &Host,
    _caller: &Caller,
    args: MachinePlacementArgs,
) -> SurfaceResult {
    observe_local_active_runs(host);

    let mut candidates = Vec::new();
    let local_machine = WsHost::this_machine(host);
    let local_node_id = local_machine.as_ref().map(|m| m.node_id.clone());
    let local_status = WsHost::host_status(host);
    let local_active_work = *host.watch_active_runs().borrow();
    let local_fleet_sample = WsHost::fleet(host).and_then(Result::ok).and_then(|snap| {
        local_node_id.as_deref().and_then(|id| {
            snap.machines
                .into_iter()
                .find(|m| m.status.machine.node_id == id)
                .and_then(|m| m.sample)
        })
    });
    let local_drain = local_node_id
        .as_deref()
        .map(|id| machine_drain_state(host, id))
        .unwrap_or(DrainState::Active);
    let local_providers: Vec<PlacementProvider> = host
        .inner
        .providers
        .current()
        .unwrap_or_default()
        .into_iter()
        .map(|p| PlacementProvider {
            instance_id: p.instance_id.as_str().to_owned(),
            driver: p.driver,
            active: p.enabled && p.probe.installed && p.probe.status == ServerProviderState::Ready,
        })
        .collect();
    let local_mem_free = local_fleet_sample.as_ref().and_then(|s| {
        if s.memory_total_bytes > 0 {
            let free = s.memory_total_bytes.saturating_sub(s.memory_used_bytes);
            Some((free as f64 / s.memory_total_bytes as f64).clamp(0.0, 1.0))
        } else {
            None
        }
    });
    candidates.push(PlacementCandidate {
        host_key: None,
        reachable: true,
        compatible: true,
        drain_state: local_drain,
        pressure_level: local_status.as_ref().map(|s| s.pressure.level.clone()),
        load_per_core: local_fleet_sample
            .as_ref()
            .and_then(|s| s.load_per_core)
            .or_else(|| local_status.as_ref().and_then(|s| s.pressure.load_per_core))
            .or_else(|| {
                local_fleet_sample
                    .as_ref()
                    .map(goat2_fleet::placement::cpu_as_load)
            }),
        running: local_status
            .as_ref()
            .map(|s| s.admission.running)
            .unwrap_or(0),
        pending: local_status
            .as_ref()
            .map(|s| s.admission.waiting)
            .unwrap_or(0),
        heavy_slots: local_status.as_ref().map_or_else(
            || u32::try_from(local_active_work).unwrap_or(u32::MAX),
            |s| goat2_fleet::heavy_slots(local_active_work, &s.admission),
        ),
        max_threads: local_status.as_ref().and_then(|s| s.admission.max_runs),
        memory_free_ratio: local_mem_free,
        disk_available_bytes: local_fleet_sample
            .as_ref()
            .map(|s| s.disk.available_bytes)
            .or_else(|| local_status.as_ref().map(|s| s.disk.available_bytes)),
        platform_os: Some(std::env::consts::OS.to_owned()),
        providers: local_providers,
        relayed: false,
    });

    let pen_links = host.inner.mesh.pen_links();
    if let Some(links) = pen_links {
        // Reachable means online in the fleet snapshot (as host.status ranks): a machine that went
        // away keeps its last status cached, but it is no longer offered.
        let online: std::collections::HashSet<String> = links
            .fleet_machines()
            .into_iter()
            .filter(|m| m.status.state == goat2_contracts::MachineState::Online)
            .map(|m| m.status.machine.node_id)
            .collect();
        for (pen_node_id, device_id, _name) in links.bound_members() {
            if local_node_id.as_deref() == Some(device_id.as_str()) {
                continue;
            }
            // A machine this hub hides (#4438) is not offered for placement.
            if links.machine_hidden(&device_id) {
                continue;
            }
            let drain_state = machine_drain_state(host, &device_id);
            let active_path = links.active_path_for_node(&pen_node_id);
            // A connected link is reachable whether or not Pen named its route (an older Pen names none).
            let connected = links.is_member_connected(&pen_node_id);
            let cached = links.cached_host_status(&device_id);
            let relayed = active_path == Some(MachinePath::Relay)
                || cached
                    .as_ref()
                    .and_then(|c| c.relay_telemetry.as_ref())
                    .is_some_and(|r| r.relayed_connections > 0 && r.direct_connections == 0);
            let candidate = remote_placement_candidate(
                device_id.clone(),
                cached,
                online.contains(&device_id),
                connected,
                drain_state,
                relayed,
            );
            candidates.push(candidate);
        }
    }

    let reqs = PlacementRequirements {
        platform: args.platform,
        provider_instance_id: args.provider_instance_id,
        driver: args.driver,
        min_disk_bytes: args.min_disk_bytes,
        prefer_direct: args.prefer_direct.unwrap_or(true),
    };
    let ranking = select_placement_target(&candidates, &reqs);
    let out_map = placement_ranking_json(&ranking);
    let mut out = Value::Object(out_map);
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}
