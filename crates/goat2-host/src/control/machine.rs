//! Control-plane handlers for `machine.status`, `machine.connect`, `machine.trust`,
//! `machine.forget`, host cordon/drain lifecycle management, and placement admission/ranking.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use goat2_contracts::{
    ClientFrame, MachineInterest, MachineRef, ThreadStatus, is_ecmascript_whitespace,
};
use goat2_fleet::admission::{
    AdmitContext, AdmitDecision, DrainState, DrainTransitionError, PlacementKey, Reservation,
    admit_with_drain_state,
};
use goat2_fleet::placement::{
    PlacementCandidate, PlacementRanking, PlacementRequirements, score_and_rank_candidates,
};
use goat2_fleet::{RelayTrafficCounters, project_fleet_machine_telemetry};
use serde_json::{Value, json};

use crate::api::{
    Caller, ErrorCode, MachineConnectArgs, MachineForgetArgs, MachineStatusArgs, MachineTrustArgs,
    SurfaceResult, WsHost,
};
use crate::core::Host;

/// Error returned by [MachineDrainRegistry] operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DrainRegistryError {
    InvalidNodeId,
    Transition(DrainTransitionError),
}

impl std::fmt::Display for DrainRegistryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidNodeId => write!(
                f,
                "nodeId must start with a letter or digit and use only letters, digits, '.', '_' or '-' (1 to 256 characters)."
            ),
            Self::Transition(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for DrainRegistryError {}

/// Host-side registry tracking per-machine [DrainState] with optional JSON file persistence.
pub struct MachineDrainRegistry {
    states: Mutex<BTreeMap<String, DrainState>>,
    path: Option<PathBuf>,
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
        }
    }

    /// Load or initialize a registry persisted at `<data_dir>/mesh/drain-state.json`.
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join("mesh").join("drain-state.json");
        let mut states = BTreeMap::new();
        if let Ok(bytes) = std::fs::read(&path)
            && let Ok(raw) = serde_json::from_slice::<BTreeMap<String, String>>(&bytes)
        {
            for (node_id, state_str) in raw {
                if validate_device_id(&node_id)
                    && let Some(state) = DrainState::parse(&state_str)
                    && state != DrainState::Active
                {
                    states.insert(node_id, state);
                }
            }
        }
        Self {
            states: Mutex::new(states),
            path: Some(path),
        }
    }

    /// Read the current [DrainState] for `node_id` (defaults to [DrainState::Active]).
    pub fn state(&self, node_id: &str) -> DrainState {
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

    /// Transition `node_id` via [DrainState::cordon].
    pub fn cordon(&self, node_id: &str) -> Result<DrainState, DrainRegistryError> {
        if !validate_device_id(node_id) {
            return Err(DrainRegistryError::InvalidNodeId);
        }
        let mut map = self.states.lock().unwrap_or_else(|p| p.into_inner());
        let next = map
            .get(node_id)
            .copied()
            .unwrap_or(DrainState::Active)
            .cordon();
        Self::write_entry(&mut map, node_id, next);
        self.persist_locked(&map);
        Ok(next)
    }

    /// Transition `node_id` via [DrainState::uncordon] back to [DrainState::Active].
    pub fn uncordon(&self, node_id: &str) -> Result<DrainState, DrainRegistryError> {
        if !validate_device_id(node_id) {
            return Err(DrainRegistryError::InvalidNodeId);
        }
        let mut map = self.states.lock().unwrap_or_else(|p| p.into_inner());
        let next = map
            .get(node_id)
            .copied()
            .unwrap_or(DrainState::Active)
            .uncordon();
        Self::write_entry(&mut map, node_id, next);
        self.persist_locked(&map);
        Ok(next)
    }

    /// Begin draining `node_id` given its current `active_runs` count.
    pub fn begin_drain(
        &self,
        node_id: &str,
        active_runs: u32,
    ) -> Result<DrainState, DrainRegistryError> {
        if !validate_device_id(node_id) {
            return Err(DrainRegistryError::InvalidNodeId);
        }
        let mut map = self.states.lock().unwrap_or_else(|p| p.into_inner());
        let next = map
            .get(node_id)
            .copied()
            .unwrap_or(DrainState::Active)
            .begin_drain(active_runs);
        Self::write_entry(&mut map, node_id, next);
        self.persist_locked(&map);
        Ok(next)
    }

    /// Advance a `Draining` node to `Drained` if `active_runs == 0`.
    pub fn observe_active_runs(
        &self,
        node_id: &str,
        active_runs: u32,
    ) -> Result<DrainState, DrainRegistryError> {
        if !validate_device_id(node_id) {
            return Err(DrainRegistryError::InvalidNodeId);
        }
        let mut map = self.states.lock().unwrap_or_else(|p| p.into_inner());
        let current = map.get(node_id).copied().unwrap_or(DrainState::Active);
        let next = current.observe_active_runs(active_runs);
        if next != current {
            Self::write_entry(&mut map, node_id, next);
            self.persist_locked(&map);
        }
        Ok(next)
    }

    /// Complete draining `node_id`; fails closed unless currently `Draining` with zero active runs.
    pub fn complete_drain(
        &self,
        node_id: &str,
        active_runs: u32,
    ) -> Result<DrainState, DrainRegistryError> {
        if !validate_device_id(node_id) {
            return Err(DrainRegistryError::InvalidNodeId);
        }
        let mut map = self.states.lock().unwrap_or_else(|p| p.into_inner());
        let current = map.get(node_id).copied().unwrap_or(DrainState::Active);
        let next = current
            .complete_drain(active_runs)
            .map_err(DrainRegistryError::Transition)?;
        Self::write_entry(&mut map, node_id, next);
        self.persist_locked(&map);
        Ok(next)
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

    fn persist_locked(&self, map: &BTreeMap<String, DrainState>) {
        let Some(ref path) = self.path else {
            return;
        };
        let encoded: BTreeMap<&str, &str> =
            map.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let Ok(bytes) = serde_json::to_vec_pretty(&encoded) else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, bytes).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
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
}

fn active_runs_for_machine(host: &Host, node_id: &str) -> u32 {
    if WsHost::this_machine(host).is_some_and(|m| m.node_id == node_id) {
        if let Some(status) = WsHost::host_status(host) {
            return status.admission.running;
        }
        return host
            .inner
            .store
            .cards()
            .into_iter()
            .filter(|c| c.archived_at.is_none() && c.status == ThreadStatus::Running)
            .count() as u32;
    }
    if let Some(links) = host
        .inner
        .pen_links
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
        && let Some(cached) = links.cached_host_status(node_id)
    {
        return cached
            .admission
            .as_ref()
            .map(|a| a.running)
            .unwrap_or(cached.threads.running);
    }
    0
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
            }))
        }
        Err(err) => drain_registry_error_to_surface(err),
    }
}

/// Begin draining `node_id`: enters `Draining` when active runs remain, or `Drained` at zero runs.
pub fn drain_machine(
    host: &Host,
    node_id: &str,
    active_runs_override: Option<u32>,
) -> SurfaceResult {
    let registry = drain_registry_for_host(host);
    let active_runs =
        active_runs_override.unwrap_or_else(|| active_runs_for_machine(host, node_id));
    match registry.begin_drain(node_id, active_runs) {
        Ok(state) => {
            mirror_drain_state_to_links(host, node_id, state);
            SurfaceResult::ok(json!({
                "nodeId": node_id,
                "drainState": state.as_str(),
                "activeRuns": active_runs,
                "acceptingPlacements": state.is_accepting_placements(),
            }))
        }
        Err(err) => drain_registry_error_to_surface(err),
    }
}

/// Explicitly complete draining `node_id`; fails closed unless `Draining` with zero active runs.
pub fn complete_drain_machine(
    host: &Host,
    node_id: &str,
    active_runs_override: Option<u32>,
) -> SurfaceResult {
    let registry = drain_registry_for_host(host);
    let active_runs =
        active_runs_override.unwrap_or_else(|| active_runs_for_machine(host, node_id));
    match registry.complete_drain(node_id, active_runs) {
        Ok(state) => {
            mirror_drain_state_to_links(host, node_id, state);
            SurfaceResult::ok(json!({
                "nodeId": node_id,
                "drainState": state.as_str(),
                "activeRuns": active_runs,
                "acceptingPlacements": state.is_accepting_placements(),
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
