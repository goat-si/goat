//! Control-plane handlers for `machine.status`, `machine.connect`, `machine.trust`,
//! `machine.forget`, host cordon/drain lifecycle management, and placement admission/ranking.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use goat2_contracts::{
    ClientFrame, MachineInterest, MachinePath, MachineRef, ServerProviderState, ThreadStatus,
    is_ecmascript_whitespace,
};
use goat2_fleet::admission::{
    AdmitContext, AdmitDecision, DrainState, DrainTransitionError, PlacementKey, Reservation,
    admit_with_drain_state,
};
use goat2_fleet::placement::{
    PlacementCandidate, PlacementProvider, PlacementRanking, PlacementRequirements,
    score_and_rank_candidates,
};
use goat2_fleet::{RelayTrafficCounters, project_fleet_machine_telemetry};
use serde_json::{Value, json};

use crate::api::{
    Caller, ErrorCode, MachineCompleteDrainArgs, MachineConnectArgs, MachineCordonArgs,
    MachineDrainArgs, MachineForgetArgs, MachinePlacementArgs, MachineStatusArgs, MachineTrustArgs,
    MachineUncordonArgs, SurfaceResult, WsHost,
};
use crate::core::Host;

/// Error returned by [MachineDrainRegistry] operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DrainRegistryError {
    InvalidNodeId,
    Transition(DrainTransitionError),
    StoreCorrupt(String),
    PersistFailed(String),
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
            (next, changed)
        };
        if changed {
            self.notify_listeners();
        }
        Ok(next)
    }

    /// Transition `node_id` via [DrainState::cordon].
    pub fn cordon(&self, node_id: &str) -> Result<DrainState, DrainRegistryError> {
        self.apply_transition(node_id, |current| Ok(current.cordon()))
    }

    /// Transition `node_id` via [DrainState::uncordon] back to [DrainState::Active].
    pub fn uncordon(&self, node_id: &str) -> Result<DrainState, DrainRegistryError> {
        self.apply_transition(node_id, |current| Ok(current.uncordon()))
    }

    /// Begin draining `node_id` given its current `active_runs` count.
    pub fn begin_drain(
        &self,
        node_id: &str,
        active_runs: u32,
    ) -> Result<DrainState, DrainRegistryError> {
        self.apply_transition(node_id, |current| Ok(current.begin_drain(active_runs)))
    }

    /// Advance a `Draining` node to `Drained` if `active_runs == 0`.
    pub fn observe_active_runs(
        &self,
        node_id: &str,
        active_runs: u32,
    ) -> Result<DrainState, DrainRegistryError> {
        self.apply_transition(node_id, |current| {
            Ok(current.observe_active_runs(active_runs))
        })
    }

    /// Complete draining `node_id`; fails closed unless currently `Draining` with zero active runs.
    pub fn complete_drain(
        &self,
        node_id: &str,
        active_runs: u32,
    ) -> Result<DrainState, DrainRegistryError> {
        self.apply_transition(node_id, |current| {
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
pub(crate) fn drain_registry_for_host(host: &Host) -> Arc<MachineDrainRegistry> {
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
    if let Some(links) = host
        .inner
        .pen_links
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
    {
        return links.machine_drain_state(node_id);
    }
    DrainState::Active
}

fn mirror_drain_state_to_links(host: &Host, node_id: &str, state: DrainState) {
    if let Some(links) = host
        .inner
        .pen_links
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
    {
        links.set_machine_drain_state(node_id, state);
    }
    host.inner.sched.touch();
}

fn active_runs_for_machine(host: &Host, node_id: &str) -> Option<u32> {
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
    if let Some(links) = host
        .inner
        .pen_links
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
        && let Some(cached) = links.cached_host_status(node_id)
    {
        if let Some(admission) = cached.admission.as_ref() {
            return Some(admission.running.max(cached.threads.running));
        }
        if let Some(work) = cached.work.as_ref() {
            return Some(work.running.max(cached.threads.running));
        }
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

/// Cordon `node_id` so it refuses new placements while preserving existing runs.
pub fn cordon_machine(host: &Host, node_id: &str) -> SurfaceResult {
    let registry = drain_registry_for_host(host);
    match registry.cordon(node_id) {
        Ok(state) => {
            mirror_drain_state_to_links(host, node_id, state);
            SurfaceResult::ok(json!({
                "nodeId": node_id,
                "drainState": state.as_str(),
                "acceptingPlacements": state.is_accepting_placements(),
                "scope": drain_scope_label(host, node_id),
            }))
        }
        Err(err) => drain_registry_error_to_surface(err),
    }
}

/// Uncordon `node_id` back to [DrainState::Active], resuming placement admission.
pub fn uncordon_machine(host: &Host, node_id: &str) -> SurfaceResult {
    let registry = drain_registry_for_host(host);
    match registry.uncordon(node_id) {
        Ok(state) => {
            mirror_drain_state_to_links(host, node_id, state);
            SurfaceResult::ok(json!({
                "nodeId": node_id,
                "drainState": state.as_str(),
                "acceptingPlacements": state.is_accepting_placements(),
                "scope": drain_scope_label(host, node_id),
            }))
        }
        Err(err) => drain_registry_error_to_surface(err),
    }
}

/// Begin draining `node_id`: enters `Draining` when active runs remain or are unknown, or
/// `Drained` only when active runs are known to be zero.
pub fn drain_machine(
    host: &Host,
    node_id: &str,
    active_runs_override: Option<u32>,
) -> SurfaceResult {
    let registry = drain_registry_for_host(host);
    let known_active_runs = active_runs_override.or_else(|| active_runs_for_machine(host, node_id));
    // Fail closed when remote active runs are unknown: keep in Draining rather than Drained.
    let effective_active_runs = known_active_runs.unwrap_or(1);
    match registry.begin_drain(node_id, effective_active_runs) {
        Ok(state) => {
            mirror_drain_state_to_links(host, node_id, state);
            SurfaceResult::ok(json!({
                "nodeId": node_id,
                "drainState": state.as_str(),
                "activeRuns": known_active_runs,
                "acceptingPlacements": state.is_accepting_placements(),
                "scope": drain_scope_label(host, node_id),
            }))
        }
        Err(err) => drain_registry_error_to_surface(err),
    }
}

/// Explicitly complete draining `node_id`; fails closed unless `Draining` with zero known active runs.
pub fn complete_drain_machine(
    host: &Host,
    node_id: &str,
    active_runs_override: Option<u32>,
) -> SurfaceResult {
    let registry = drain_registry_for_host(host);
    let known_active_runs = active_runs_override.or_else(|| active_runs_for_machine(host, node_id));
    let effective_active_runs = known_active_runs.unwrap_or(1);
    match registry.complete_drain(node_id, effective_active_runs) {
        Ok(state) => {
            mirror_drain_state_to_links(host, node_id, state);
            SurfaceResult::ok(json!({
                "nodeId": node_id,
                "drainState": state.as_str(),
                "activeRuns": known_active_runs,
                "acceptingPlacements": state.is_accepting_placements(),
                "scope": drain_scope_label(host, node_id),
            }))
        }
        Err(err) => drain_registry_error_to_surface(err),
    }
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

/// Validates a machine device id: 1..=256 ASCII chars, starts with an ASCII alphanumeric,
/// and contains only ASCII alphanumeric, `.`, `_`, or `-`.
pub(crate) fn validate_device_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    if bytes.is_empty() || bytes.len() > 256 {
        return false;
    }
    bytes[0].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Validates a Pen 2 node id: exactly 26 lowercase base32 characters (`a..=z` or `2..=7`).
pub(crate) fn validate_pen_node_id(id: &str) -> bool {
    id.len() == 26
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b))
}

/// Parses a machine interest level (`"focus"`, `"visible"`, `"summary"`).
pub(crate) fn parse_interest(value: &str) -> Option<MachineInterest> {
    match value {
        "focus" => Some(MachineInterest::Focus),
        "visible" => Some(MachineInterest::Visible),
        "summary" => Some(MachineInterest::Summary),
        _ => None,
    }
}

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
        None => (Vec::new(), host.inner.identity_alerts.list()),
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

    let pen_links = host
        .inner
        .pen_links
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    let local_node_id = this_machine.as_ref().map(|m| m.node_id.clone());

    let projected_machines: Vec<Value> = machines
        .into_iter()
        .map(|machine| {
            let node_id = machine.status.machine.node_id.clone();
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

/// `machine.cordon`: cordon a machine so it refuses new placements while preserving running work.
pub(crate) async fn cordon(host: &Host, caller: &Caller, args: MachineCordonArgs) -> SurfaceResult {
    const PATH: &str = "machine.cordon";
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
    let mut res = cordon_machine(host, &args.node_id);
    if let SurfaceResult::Ok { ref mut value, .. } = res {
        crate::control::redact_host_value(host, value);
    }
    res
}

/// `machine.uncordon`: uncordon a machine back to active placement admission.
pub(crate) async fn uncordon(
    host: &Host,
    caller: &Caller,
    args: MachineUncordonArgs,
) -> SurfaceResult {
    const PATH: &str = "machine.uncordon";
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
    let mut res = uncordon_machine(host, &args.node_id);
    if let SurfaceResult::Ok { ref mut value, .. } = res {
        crate::control::redact_host_value(host, value);
    }
    res
}

/// `machine.drain`: transition a machine into draining (or drained if zero runs are active).
pub(crate) async fn drain(host: &Host, caller: &Caller, args: MachineDrainArgs) -> SurfaceResult {
    const PATH: &str = "machine.drain";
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
    let mut res = drain_machine(host, &args.node_id, None);
    if let SurfaceResult::Ok { ref mut value, .. } = res {
        crate::control::redact_host_value(host, value);
    }
    res
}

/// `machine.complete_drain`: finalize draining once zero active runs remain.
pub(crate) async fn complete_drain(
    host: &Host,
    caller: &Caller,
    args: MachineCompleteDrainArgs,
) -> SurfaceResult {
    const PATH: &str = "machine.complete_drain";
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
    let mut res = complete_drain_machine(host, &args.node_id, None);
    if let SurfaceResult::Ok { ref mut value, .. } = res {
        crate::control::redact_host_value(host, value);
    }
    res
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
            .or_else(|| local_status.as_ref().and_then(|s| s.pressure.load_per_core)),
        running: local_status
            .as_ref()
            .map(|s| s.admission.running)
            .unwrap_or(0),
        pending: local_status
            .as_ref()
            .map(|s| s.admission.waiting)
            .unwrap_or(0),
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

    let pen_links = host
        .inner
        .pen_links
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    if let Some(links) = pen_links {
        for (pen_node_id, device_id, _name) in links.bound_members() {
            if local_node_id.as_deref() == Some(device_id.as_str()) {
                continue;
            }
            let drain_state = machine_drain_state(host, &device_id);
            let active_path = links.active_path_for_node(&pen_node_id);
            let cached = links.cached_host_status(&device_id);
            let relayed = active_path == Some(MachinePath::Relay)
                || cached
                    .as_ref()
                    .and_then(|c| c.relay_telemetry.as_ref())
                    .is_some_and(|r| r.relayed_connections > 0 && r.direct_connections == 0);
            let candidate = match cached {
                Some(remote) => {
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
                        reachable: true,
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
                            .or_else(|| remote.pressure.as_ref().and_then(|p| p.load_per_core)),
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
                                active: p.enabled
                                    && p.installed
                                    && p.status == ServerProviderState::Ready,
                            })
                            .collect(),
                        relayed,
                    }
                }
                None => PlacementCandidate {
                    host_key: Some(device_id),
                    reachable: active_path.is_some(),
                    compatible: active_path.is_some(),
                    drain_state,
                    pressure_level: None,
                    load_per_core: None,
                    running: 0,
                    pending: 0,
                    max_threads: None,
                    memory_free_ratio: None,
                    disk_available_bytes: None,
                    platform_os: None,
                    providers: Vec::new(),
                    relayed,
                },
            };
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

    let mut out_map = serde_json::Map::new();
    if let Some(rec) = ranking.recommended {
        out_map.insert("recommended".into(), rec.map_or(Value::Null, |h| json!(h)));
    }
    out_map.insert("eligible".into(), Value::Array(eligible));
    out_map.insert("skipped".into(), Value::Array(skipped));
    let mut out = Value::Object(out_map);
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}
