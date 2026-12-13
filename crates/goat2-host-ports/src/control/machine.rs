//! Machine argument validators and host-side drain state registry (moved from goat2-host
//! `control/machine.rs`): the CLI, `goat2-host-core`, and `goat2-host-control-runtime` all share them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use goat2_contracts::MachineInterest;
use goat2_fleet::admission::{
    AdmitContext, AdmitDecision, DrainState, DrainTransitionError, PlacementKey, Reservation,
    admit_with_drain_state,
};
use goat2_host_peer::rpc::MachineDrainAction;

/// Validates a machine device id: 1..=256 ASCII chars, starts with an ASCII alphanumeric,
/// and contains only ASCII alphanumeric, `.`, `_`, or `-`.
pub fn validate_device_id(id: &str) -> bool {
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
pub fn validate_pen_node_id(id: &str) -> bool {
    id.len() == 26
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b))
}

/// Parses a machine interest level (`"focus"`, `"visible"`, `"summary"`).
pub fn parse_interest(value: &str) -> Option<MachineInterest> {
    match value {
        "focus" => Some(MachineInterest::Focus),
        "visible" => Some(MachineInterest::Visible),
        "summary" => Some(MachineInterest::Summary),
        _ => None,
    }
}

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

/// Removes a [MachineDrainRegistry] change listener when dropped ([MachineDrainRegistry::listen]).
pub struct DrainListenerGuard {
    registry: Arc<MachineDrainRegistry>,
    listener_id: u64,
}

impl Drop for DrainListenerGuard {
    fn drop(&mut self) {
        self.registry.remove_change_listener(self.listener_id);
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

    /// Registers `listener` like [Self::add_change_listener] and removes it again when the returned
    /// guard drops (the facade holds one for the scheduler wakeup while the host runs).
    pub fn listen(self: &Arc<Self>, listener: Arc<dyn Fn() + Send + Sync>) -> DrainListenerGuard {
        DrainListenerGuard {
            listener_id: self.add_change_listener(listener),
            registry: self.clone(),
        }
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
