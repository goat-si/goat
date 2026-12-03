//! The peer router: what another machine of this mesh reaches over the Pen 2 service stream
//! `goat2`. A separate axum Router on the same host state, never mounted on the UI listener and fed
//! only Pen-delivered streams ([serve_peers]); the caller is the Pen node the delivery proved,
//! never a bearer token. Card streams force `includeRemote` off so cards never travel two hops,
//! and every stream shares the host's queue cap, frame cap, and listener caps. Authorization is
//! enforced fail-closed in [PeerAccess::peer_may] by member role ([PeerRole]) and explicit member
//! revocation; any member leaving the mesh, losing its role capability, or being revoked has its
//! affected open streams closed immediately. Local cordon/drain state
//! ([goat2_fleet::admission::DrainState]) is reported authoritatively on `/mesh/host_status` and
//! enforced fail-closed on new placements (`handle_remote_launch`), while keeping open `/mesh/rpc`
//! streams alive so in-flight runs and receipt replays complete cleanly.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use axum::Router;
use axum::extract::ws::{Message, WebSocket};
use axum::extract::{ConnectInfo, State, WebSocketUpgrade};
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{ClientFrame, HostFrame};
use goat2_fleet::RelayTrafficCounters;
use goat2_fleet::admission::DrainState;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, watch};

use super::{AFTER_CARDS_SENT, Tx, WsHost, WsOptions, cards, error, send};

/// The mesh protocol this host speaks on a peer stream, newest first (mesh_hello's protocolVersion,
/// minProtocolVersion).
pub const MESH_PROTOCOL: u32 = 1;
pub const MESH_MIN_PROTOCOL: u32 = 1;

/// What this host can serve a peer (an open set; a peer reads a missing flag as not supported).
pub const MESH_CAP_REMOTE_DISPATCH: &str = "remote_dispatch/1";
/// Peer accepts `callerThreadTitle` and `launchedBy` on `PeerRpcBody::LaunchThread`.
pub const MESH_CAP_REMOTE_DISPATCH_LINEAGE: &str = "remote_dispatch.lineage/1";
/// Peer accepts the sender runtime mode on remote thread sends.
pub const MESH_CAP_REMOTE_SEND_MODE: &str = "remote_dispatch.send_mode/1";
pub const MESH_CAP_UI_START_THREAD: &str = "ui_start_thread/1";
pub const MESH_CAP_UI_NEW_THREAD_OPTIONS: &str = "ui_new_thread_options/1";
pub const MESH_CAP_UI_LIST_REFS: &str = "ui_list_refs/1";
pub const MESH_CAP_UI_THREAD_CONTROL: &str = "ui_thread_control/1";
/// Peer accepts `mark_read` through [MESH_CAP_UI_THREAD_CONTROL] (a remote thread's read state lives on its machine).
pub const MESH_CAP_UI_MARK_READ: &str = "ui_thread_control.mark_read/1";
pub const MESH_CAP_MEMORY_SYNC: &str = goat2_mesh::memory_sync::MESH_CAP_MEMORY_SYNC;
/// Capability advertised only when a live remote-update transport executor is configured.
pub const MESH_CAP_REMOTE_UPDATE: &str = "remote_update/1";
pub const MESH_CAP_MUX: &str = "mux/1";
/// Peer serves local-only thread search queries on [PEER_SEARCH_PATH].
pub const MESH_CAP_SEARCH_THREADS: &str = "search_threads/1";
/// Peer serves this host's thread views without forwarding to another machine.
pub const MESH_CAP_UI_THREAD_VIEW: &str = "ui_thread_view/1";
/// Peer populates host-owned `ThreadCard.effectiveCwd` and refuses missing worktrees fail-closed.
pub const MESH_CAP_EFFECTIVE_CWD: &str = "effective_cwd/1";
/// Peer serves thread-scoped remote Files, terminal and Git/Version Control operations.
pub const MESH_CAP_UI_REMOTE_PANELS: &str = "ui_remote_panels/1";
pub const MESH_CAPABILITIES: [&str; 17] = [
    "cards",
    "host_status",
    "usage",
    MESH_CAP_REMOTE_DISPATCH,
    MESH_CAP_REMOTE_DISPATCH_LINEAGE,
    MESH_CAP_REMOTE_SEND_MODE,
    MESH_CAP_UI_START_THREAD,
    MESH_CAP_UI_NEW_THREAD_OPTIONS,
    MESH_CAP_UI_LIST_REFS,
    MESH_CAP_UI_THREAD_CONTROL,
    MESH_CAP_UI_MARK_READ,
    MESH_CAP_MEMORY_SYNC,
    MESH_CAP_MUX,
    MESH_CAP_SEARCH_THREADS,
    MESH_CAP_UI_THREAD_VIEW,
    MESH_CAP_EFFECTIVE_CWD,
    MESH_CAP_UI_REMOTE_PANELS,
];

/// This host's default `mesh_hello` (does not advertise `remote_update/1` unless a live
/// transport executor is configured via [hello_for_host]).
pub fn this_hello() -> goat2_contracts::MeshHello {
    goat2_contracts::MeshHello {
        protocol_version: MESH_PROTOCOL,
        min_protocol_version: MESH_MIN_PROTOCOL,
        capabilities: MESH_CAPABILITIES.iter().map(|c| (*c).to_owned()).collect(),
        host_version: crate::server::version(),
    }
}

/// Builds `mesh_hello` for `host`, advertising [MESH_CAP_REMOTE_UPDATE] only when both the
/// coordinator and a live remote-update transport executor are configured.
pub fn hello_for_host(host: &dyn WsHost) -> goat2_contracts::MeshHello {
    let mut hello = this_hello();
    if host.remote_update().is_some() && host.remote_update_executor().is_configured() {
        hello.capabilities.push(MESH_CAP_REMOTE_UPDATE.to_owned());
    }
    hello
}

/// Card subscriptions one peer stream may hold (a linking host needs one; lane E P2 on 190566ffbf).
pub const MAX_PEER_SUBSCRIPTIONS: usize = 4;

/// Maximum concurrent in-flight peer RPC calls on one `/mesh/rpc` stream.
pub const MAX_PEER_RPC_IN_FLIGHT: usize = 32;

/// Maximum concurrent in-flight multiplexed requests on one `/mesh/mux` stream.
pub const MAX_PEER_MUX_IN_FLIGHT: usize = 32;

/// The peer router's card stream path; the UI listener has no such route (and the peer router has no `/ws`).
pub const PEER_CARDS_PATH: &str = "/mesh/cards";
/// The peer router's local-only thread stream path.
pub const PEER_THREAD_PATH: &str = "/mesh/thread";
/// The peer router's thread-scoped panel streaming path (terminals, workspace watches, PR leases).
pub const PEER_PANEL_STREAM_PATH: &str = "/mesh/panel_stream";

/// The peer router's live host status RPC path (Pen 2 authenticated members only; never on UI listener).
pub const PEER_HOST_STATUS_PATH: &str = "/mesh/host_status";

/// The peer router's usage ledger RPC path (Pen 2 authenticated members only; never on UI listener).
pub const PEER_USAGE_PATH: &str = "/mesh/usage";

/// Maximum time an explicit `/mesh/usage?refresh=true` request waits for a synchronous rescan
/// before falling back to the cached snapshot (strictly under the 6 s peer dial timeout).
pub const PEER_USAGE_REFRESH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(4);

/// Build the `/mesh/usage` RPC path with optional explicit `refresh=true`.
pub fn peer_usage_path(refresh: bool) -> &'static str {
    if refresh {
        "/mesh/usage?refresh=true"
    } else {
        PEER_USAGE_PATH
    }
}

/// Usage ledger payload returned by a peer on [PEER_USAGE_PATH] right after `mesh_hello`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerHostUsage {
    pub machine: goat2_contracts::MachineRef,
    pub collected_at: String,
    pub snapshot: goat2_contracts::UsageLedgerSnapshot,
}

/// The peer router's persistent multiplexed request/response path (Pen 2 authenticated members only; never on UI listener).
pub const PEER_MUX_PATH: &str = "/mesh/mux";

/// One multiplexed request sent over a persistent [PEER_MUX_PATH] stream.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerMuxRequest {
    pub req_id: String,
    pub op: PeerMuxOp,
}

/// Operation requested over a persistent [PEER_MUX_PATH] stream.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerMuxOp {
    HostStatus,
    Ping,
}

/// Multiplexed response returned over a persistent [PEER_MUX_PATH] stream.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerMuxResponse {
    pub req_id: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<PeerHostStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Active thread counts reported by a host over Pen 2 peer status RPC.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerThreadCounts {
    pub running: u32,
    pub waiting: u32,
    pub queued: u32,
    pub subagents_running: u32,
}

/// Configured provider summary reported over Pen 2 peer status RPC.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerProviderSummary {
    pub instance_id: String,
    pub driver: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    pub enabled: bool,
    pub status: goat2_contracts::ServerProviderState,
    pub installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<goat2_contracts::ProviderWireUsage>,
}

/// Serde adapter for `Option<DrainState>` (snake_case string on the wire).
pub(crate) mod option_drain_state_serde {
    use goat2_fleet::admission::DrainState;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S>(value: &Option<DrainState>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match value {
            Some(state) => serializer.serialize_str(state.as_str()),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Option<DrainState>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = Option::<String>::deserialize(deserializer)?;
        match raw {
            None => Ok(None),
            Some(s) => DrainState::parse(&s)
                .map(Some)
                .ok_or_else(|| serde::de::Error::custom(format!("unknown drain state: {s}"))),
        }
    }
}

/// Serde adapter for `Option<Box<RelayTrafficCounters>>` (camelCase JSON object on the wire).
pub(crate) mod option_relay_telemetry_serde {
    use goat2_fleet::RelayTrafficCounters;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct WireRelayTrafficCounters {
        bytes_in: u64,
        bytes_out: u64,
        relayed_connections: u32,
        direct_connections: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        active_relay_url: Option<String>,
    }

    pub fn serialize<S>(
        value: &Option<Box<RelayTrafficCounters>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match value {
            Some(counters) => WireRelayTrafficCounters {
                bytes_in: counters.bytes_in,
                bytes_out: counters.bytes_out,
                relayed_connections: counters.relayed_connections,
                direct_connections: counters.direct_connections,
                active_relay_url: counters.active_relay_url.clone(),
            }
            .serialize(serializer),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D>(
        deserializer: D,
    ) -> Result<Option<Box<RelayTrafficCounters>>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let wire = Option::<WireRelayTrafficCounters>::deserialize(deserializer)?;
        Ok(wire.map(|counters| {
            Box::new(RelayTrafficCounters {
                bytes_in: counters.bytes_in,
                bytes_out: counters.bytes_out,
                relayed_connections: counters.relayed_connections,
                direct_connections: counters.direct_connections,
                active_relay_url: counters.active_relay_url,
            })
        }))
    }
}

/// Live host status payload returned by a peer on [PEER_HOST_STATUS_PATH] right after `mesh_hello`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerHostStatus {
    pub machine: goat2_contracts::MachineRef,
    pub server_version: String,
    pub platform: String,
    pub arch: String,
    pub collected_at: String,
    pub protocol_version: u32,
    pub min_protocol_version: u32,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pressure: Option<goat2_contracts::HostPressure>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk: Option<goat2_contracts::HostDiskPressure>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admission: Option<goat2_contracts::HostAdmission>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample: Option<goat2_contracts::HostSample>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<goat2_contracts::FleetMachineWork>,
    #[serde(default)]
    pub threads: PeerThreadCounts,
    #[serde(default)]
    pub providers: Vec<PeerProviderSummary>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "option_relay_telemetry_serde"
    )]
    pub relay_telemetry: Option<Box<RelayTrafficCounters>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "option_drain_state_serde"
    )]
    pub drain_state: Option<DrainState>,
}

/// Build this host's live [PeerHostStatus] snapshot from [WsHost] state without an explicit
/// drain registry or peer access gate (`drain_state` is left `None` rather than fabricated as
/// `Active`; peer and MCP handlers pass the authoritative state from [PeerAccess::drain_state] or
/// [crate::control::machine::MachineDrainRegistry]).
pub fn build_peer_host_status(
    host: &dyn WsHost,
    machine: goat2_contracts::MachineRef,
) -> PeerHostStatus {
    build_peer_host_status_with_telemetry(host, machine, None, None)
}

/// Build this host's live [PeerHostStatus] snapshot with explicit cordon/drain state and relay
/// telemetry counters.
pub fn build_peer_host_status_with_telemetry(
    host: &dyn WsHost,
    machine: goat2_contracts::MachineRef,
    drain_state: Option<DrainState>,
    relay_telemetry: Option<RelayTrafficCounters>,
) -> PeerHostStatus {
    let status = host.host_status();
    let local_fleet = host.fleet().and_then(|res| res.ok()).and_then(|snap| {
        snap.machines
            .into_iter()
            .find(|m| m.status.machine.node_id == machine.node_id)
    });
    let mut threads = PeerThreadCounts::default();
    for card in host.store().cards() {
        if card.archived_at.is_some() {
            continue;
        }
        let is_subagent = card.kind == goat2_contracts::ThreadKind::Worker || card.parent.is_some();
        if is_subagent {
            if card.status == goat2_contracts::ThreadStatus::Running || card.active_run_id.is_some()
            {
                threads.subagents_running = threads.subagents_running.saturating_add(1);
            }
            continue;
        }
        match card.status {
            goat2_contracts::ThreadStatus::NeedsYou => {
                threads.waiting = threads.waiting.saturating_add(1);
            }
            goat2_contracts::ThreadStatus::Running => {
                threads.running = threads.running.saturating_add(1);
            }
            goat2_contracts::ThreadStatus::Queued => {
                threads.queued = threads.queued.saturating_add(1);
            }
            _ => {}
        }
    }
    let providers = host
        .current_providers()
        .unwrap_or_default()
        .into_iter()
        .map(|entry| PeerProviderSummary {
            instance_id: entry.instance_id.as_str().to_owned(),
            driver: entry.driver,
            display_name: entry.display_name,
            enabled: entry.enabled,
            status: entry.probe.status,
            installed: entry.probe.installed,
            usage: entry.usage,
        })
        .collect();
    PeerHostStatus {
        machine,
        server_version: crate::server::version(),
        platform: std::env::consts::OS.to_owned(),
        arch: std::env::consts::ARCH.to_owned(),
        collected_at: crate::util::now_rfc3339(),
        protocol_version: MESH_PROTOCOL,
        min_protocol_version: MESH_MIN_PROTOCOL,
        capabilities: MESH_CAPABILITIES.iter().map(|c| (*c).to_owned()).collect(),
        pressure: status.as_ref().map(|s| s.pressure.clone()),
        disk: status.as_ref().map(|s| s.disk.clone()),
        admission: status.as_ref().map(|s| s.admission.clone()),
        sample: local_fleet.as_ref().and_then(|f| f.sample.clone()),
        work: local_fleet.and_then(|f| f.work),
        threads,
        providers,
        relay_telemetry: relay_telemetry.map(Box::new),
        drain_state,
    }
}

/// The peer router's authenticated remote-dispatch RPC path (Pen 2 streams only).
pub const PEER_RPC_PATH: &str = "/mesh/rpc";

/// The peer router's authenticated Pen 2 multi-device memory sync path (never on UI listener).
pub const PEER_MEMORY_PATH: &str = "/mesh/memory";

/// The peer router's authenticated Pen 2 remote-update dispatch path (never on UI listener).
pub const PEER_REMOTE_UPDATE_PATH: &str = "/mesh/remote_update";

/// The peer router's authenticated Pen 2 local-only thread search path (never on UI listener).
pub const PEER_SEARCH_PATH: &str = "/mesh/search";

/// A caller Pen proved: its node id and name (the host maps the node id to its device id, never replacing it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    pub node_id: String,
    pub name: String,
}

/// What a peer may ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerCapability {
    ReadCards,
    ReadHostStatus,
    ReadUsage,
    RemoteDispatch,
    RemoteThreads,
    MemorySync,
    SearchThreads,
    ControlRaft,
    RemoteUpdate,
    /// Full thread transcripts for another machine's UI (/mesh/thread).
    ReadThreads,
    /// Person-origin thread control (send/steer, stop, answer) relayed from another machine's UI.
    ControlThreads,
}

/// Role assigned to a mesh peer for fail-closed capability checks in [PeerAccess::peer_may].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PeerRole {
    /// Full mesh peer: cards, host status, usage, remote dispatch (when active), memory sync and control Raft.
    #[default]
    Peer,
    /// Observer / consensus voter: cards, host status and the control Raft transport.
    Voter,
    /// Compute worker: cards, host status, and remote dispatch (when active); no memory sync.
    Worker,
    /// Phone client: fail-closed on the peer router for every capability.
    Phone,
}

#[derive(Debug)]
struct BoundDrainRegistry {
    registry: Arc<crate::control::machine::MachineDrainRegistry>,
    local_device_id: String,
    listener_id: u64,
}

impl Drop for BoundDrainRegistry {
    fn drop(&mut self) {
        self.registry.remove_change_listener(self.listener_id);
    }
}

#[derive(Debug, Default)]
struct PeerPolicy {
    roles: BTreeMap<String, PeerRole>,
    revoked: BTreeSet<String>,
    drain_state: DrainState,
    drain_state_explicit: bool,
    bound_drain: Option<BoundDrainRegistry>,
}

/// Central peer capability gate enforcing membership, per-member [PeerRole], explicit revocation,
/// and local host [DrainState]. Notifies all subscribed peer streams immediately when policy or
/// membership changes.
pub struct PeerAccess {
    self_id: String,
    members: Arc<watch::Sender<BTreeSet<String>>>,
    policy: Mutex<PeerPolicy>,
}

impl PeerAccess {
    pub fn new(self_id: impl Into<String>) -> Arc<Self> {
        Arc::new(PeerAccess {
            self_id: self_id.into(),
            members: Arc::new(watch::channel(BTreeSet::new()).0),
            policy: Mutex::new(PeerPolicy::default()),
        })
    }

    /// Bind this peer gate to the host's authoritative
    /// [crate::control::machine::MachineDrainRegistry] for `local_device_id`.
    ///
    /// Once bound, [Self::drain_state] and `/mesh/host_status` read local cordon/drain status
    /// directly from `registry` (failing closed to [DrainState::Cordoned] if the registry store is
    /// corrupt), and any state change in `registry` wakes status watchers immediately while keeping
    /// open `/mesh/rpc` streams alive for running work (new placements are gated per-launch).
    pub fn bind_drain_registry(
        &self,
        registry: Arc<crate::control::machine::MachineDrainRegistry>,
        local_device_id: String,
    ) {
        let weak_members = Arc::downgrade(&self.members);
        let listener_id = registry.add_change_listener(Arc::new(move || {
            if let Some(members) = weak_members.upgrade() {
                members.send_modify(|_| {});
            }
        }));
        let previous = {
            let mut policy = self.policy.lock().unwrap_or_else(|p| p.into_inner());
            policy.bound_drain.replace(BoundDrainRegistry {
                registry,
                local_device_id,
                listener_id,
            })
        };
        drop(previous);
        self.members.send_modify(|_| {});
    }

    /// The mesh's members now (from the Pen snapshot); open streams of a node that left close at once.
    pub fn set_members(&self, members: BTreeSet<String>) {
        self.members.send_if_modified(|m| {
            let changed = *m != members;
            *m = members;
            changed
        });
    }

    /// Nobody may read any more: every open stream closes (the service run that admitted them ended: this host left
    /// its mesh or joined another, or the host stops).
    pub fn close_all(&self) {
        self.set_members(BTreeSet::new());
    }

    /// Assign an explicit [PeerRole] to `node_id` and wake all open peer streams immediately.
    pub fn set_member_role(&self, node_id: impl Into<String>, role: PeerRole) {
        let changed = {
            let mut policy = self.policy.lock().unwrap_or_else(|p| p.into_inner());
            policy.roles.insert(node_id.into(), role) != Some(role)
        };
        if changed {
            self.members.send_modify(|_| {});
        }
    }

    /// Replace the explicit role table and wake all open peer streams if anything changed.
    pub fn set_member_roles(&self, roles: BTreeMap<String, PeerRole>) {
        let changed = {
            let mut policy = self.policy.lock().unwrap_or_else(|p| p.into_inner());
            let diff = policy.roles != roles;
            policy.roles = roles;
            diff
        };
        if changed {
            self.members.send_modify(|_| {});
        }
    }

    /// Effective [PeerRole] of a current non-self mesh member (`None` for self or non-members).
    pub fn member_role(&self, node_id: &str) -> Option<PeerRole> {
        if node_id == self.self_id || !self.members.borrow().contains(node_id) {
            return None;
        }
        let policy = self.policy.lock().unwrap_or_else(|p| p.into_inner());
        Some(policy.roles.get(node_id).copied().unwrap_or(PeerRole::Peer))
    }

    /// Explicitly revoke `node_id`, failing closed for all capabilities and closing open streams.
    pub fn revoke_member(&self, node_id: impl Into<String>) {
        let changed = {
            let mut policy = self.policy.lock().unwrap_or_else(|p| p.into_inner());
            policy.revoked.insert(node_id.into())
        };
        if changed {
            self.members.send_modify(|_| {});
        }
    }

    /// Clear an explicit revocation for `node_id` and wake subscribers.
    pub fn clear_revocation(&self, node_id: &str) {
        let changed = {
            let mut policy = self.policy.lock().unwrap_or_else(|p| p.into_inner());
            policy.revoked.remove(node_id)
        };
        if changed {
            self.members.send_modify(|_| {});
        }
    }

    /// True if `node_id` is currently explicitly revoked.
    pub fn is_revoked(&self, node_id: &str) -> bool {
        self.policy
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .revoked
            .contains(node_id)
    }

    /// Update the local host's fallback [DrainState] (used when unbound from a
    /// [crate::control::machine::MachineDrainRegistry]). Non-active states are advertised on
    /// `/mesh/host_status` and block new placements in `handle_remote_launch` while keeping open
    /// `/mesh/rpc` streams alive for running work and idempotent receipt replays.
    pub fn set_drain_state(&self, state: DrainState) {
        let changed = {
            let mut policy = self.policy.lock().unwrap_or_else(|p| p.into_inner());
            let diff = policy.drain_state != state || !policy.drain_state_explicit;
            policy.drain_state = state;
            policy.drain_state_explicit = true;
            diff
        };
        if changed {
            self.members.send_modify(|_| {});
        }
    }

    /// Authoritative local [DrainState] for peer status reporting: `Some(...)` when bound to a
    /// [crate::control::machine::MachineDrainRegistry] or explicitly configured via
    /// [Self::set_drain_state], and `None` when unbound and unset so an unbound gate never
    /// fabricates `active` while a persisted `drain-state.json` may be cordoned or corrupt.
    pub fn reported_drain_state(&self) -> Option<DrainState> {
        let (bound, explicit, fallback) = {
            let policy = self.policy.lock().unwrap_or_else(|p| p.into_inner());
            let bound = policy
                .bound_drain
                .as_ref()
                .map(|b| (b.registry.clone(), b.local_device_id.clone()));
            (bound, policy.drain_state_explicit, policy.drain_state)
        };
        match bound {
            Some((registry, device_id)) => Some(registry.state(&device_id)),
            None if explicit => Some(fallback),
            None => None,
        }
    }

    /// Current local host [DrainState], reading from the bound
    /// [crate::control::machine::MachineDrainRegistry] as the single source of truth (failing
    /// closed to [DrainState::Cordoned] when corrupt) and falling back to local policy state only
    /// when unbound.
    pub fn drain_state(&self) -> DrainState {
        let (bound, fallback) = {
            let policy = self.policy.lock().unwrap_or_else(|p| p.into_inner());
            let bound = policy
                .bound_drain
                .as_ref()
                .map(|b| (b.registry.clone(), b.local_device_id.clone()));
            (bound, policy.drain_state)
        };
        match bound {
            Some((registry, device_id)) => registry.state(&device_id),
            None => fallback,
        }
    }

    /// True if `node_id` is authorized for at least one [PeerCapability].
    pub fn peer_has_any_capability(&self, node_id: &str) -> bool {
        [
            PeerCapability::ReadCards,
            PeerCapability::ReadHostStatus,
            PeerCapability::RemoteDispatch,
            PeerCapability::MemorySync,
        ]
        .into_iter()
        .any(|cap| self.peer_may(node_id, cap))
    }

    pub fn peer_may(&self, node_id: &str, capability: PeerCapability) -> bool {
        if node_id == self.self_id || !self.members.borrow().contains(node_id) {
            return false;
        }
        let role = {
            let policy = self.policy.lock().unwrap_or_else(|p| p.into_inner());
            if policy.revoked.contains(node_id) {
                return false;
            }
            policy.roles.get(node_id).copied().unwrap_or(PeerRole::Peer)
        };
        // Note: cordon/drain state does NOT revoke stream-level `RemoteDispatch` so open `/mesh/rpc`
        // streams keep serving in-flight `SendThread`/`ReadThread`/`StatusThread` and idempotent
        // receipt replays. New placements are gated fail-closed in `handle_remote_launch`.
        match (role, capability) {
            (PeerRole::Phone, _) => false,
            // Remote updates are the default full-peer role's only (fail closed for every narrower role).
            (PeerRole::Peer, PeerCapability::RemoteUpdate) => true,
            (PeerRole::Voter | PeerRole::Worker, PeerCapability::RemoteUpdate) => false,
            // Witness-only consensus voters speak the control Raft transport; they read cards and host status only.
            (
                PeerRole::Voter,
                PeerCapability::ReadCards
                | PeerCapability::ReadHostStatus
                | PeerCapability::ControlRaft,
            ) => true,
            (
                PeerRole::Voter,
                PeerCapability::ReadUsage
                | PeerCapability::RemoteDispatch
                | PeerCapability::RemoteThreads
                | PeerCapability::MemorySync
                | PeerCapability::SearchThreads
                | PeerCapability::ReadThreads
                | PeerCapability::ControlThreads,
            ) => false,
            (
                PeerRole::Worker,
                PeerCapability::ReadCards
                | PeerCapability::ReadHostStatus
                | PeerCapability::RemoteDispatch,
            ) => true,
            (
                PeerRole::Worker,
                PeerCapability::ReadUsage
                | PeerCapability::MemorySync
                | PeerCapability::RemoteThreads
                | PeerCapability::SearchThreads
                | PeerCapability::ControlRaft
                | PeerCapability::ReadThreads
                | PeerCapability::ControlThreads,
            ) => false,
            (
                PeerRole::Peer,
                PeerCapability::ReadCards
                | PeerCapability::ReadHostStatus
                | PeerCapability::ReadUsage
                | PeerCapability::MemorySync
                | PeerCapability::SearchThreads
                | PeerCapability::ControlRaft
                | PeerCapability::RemoteDispatch
                | PeerCapability::RemoteThreads
                | PeerCapability::ReadThreads
                | PeerCapability::ControlThreads,
            ) => true,
        }
    }

    /// Resolves when `node_id` loses `capability` (leaves the mesh or the session ends).
    pub async fn wait_revoked(&self, node_id: &str, capability: PeerCapability) {
        let mut members = self.members.subscribe();
        loop {
            if !self.peer_may(node_id, capability) {
                return;
            }
            if members.changed().await.is_err() {
                return;
            }
        }
    }
}

/// A delivered stream with the bytes the proof read past line 3 put back in front.
pub type PeerIo = Pin<Box<dyn PeerStream>>;

pub trait PeerStream: AsyncRead + AsyncWrite + Send {}
impl<T: AsyncRead + AsyncWrite + Send> PeerStream for T {}

struct Prefixed<S> {
    rest: Vec<u8>,
    at: usize,
    inner: S,
}

impl<S: AsyncRead + Unpin> AsyncRead for Prefixed<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if self.at < self.rest.len() {
            let n = (self.rest.len() - self.at).min(buf.remaining());
            let at = self.at;
            buf.put_slice(&self.rest[at..at + n]);
            self.at += n;
            return std::task::Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Prefixed<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        data: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, data)
    }
    fn poll_flush(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// A peer stream with the caller's first bytes (read with the proof) in front of it.
pub fn peer_io<S: AsyncRead + AsyncWrite + Send + Unpin + 'static>(
    rest: Vec<u8>,
    stream: S,
) -> PeerIo {
    Box::pin(Prefixed {
        rest,
        at: 0,
        inner: stream,
    })
}

/// A proved Pen delivery as a peer stream, or None (dropped: the connection closes) when this
/// caller has no peer capability (phone, revoked, self, or non-member). The listener already
/// proved it and holds its place.
pub fn accept_delivery(
    access: &PeerAccess,
    delivery: goat2_mesh::pen::Delivery,
) -> Option<(PeerIo, Peer)> {
    // a phone's or a pairing's delivery never reaches the peer router (it serves members only)
    let Some(caller) = delivery.identity.caller() else {
        tracing::info!("peer stream refused: not a member delivery");
        return None;
    };
    if !access.peer_has_any_capability(&caller.node_id) {
        tracing::info!(
            node = %caller.node_id,
            "peer stream refused: caller has no peer capability"
        );
        return None;
    }
    let peer = Peer {
        node_id: caller.node_id.clone(),
        name: caller.name.clone(),
    };
    tracing::info!(node = %peer.node_id, "peer stream accepted");
    Some((peer_io(delivery.rest, delivery.stream), peer))
}

/// Peer streams as an axum listener: each accepted stream comes with the peer Pen proved.
struct PeerListener {
    rx: mpsc::Receiver<(PeerIo, Peer)>,
}

#[derive(Debug, Clone)]
struct PeerAddr(Arc<Peer>);

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, PeerListener>>
    for PeerAddr
{
    fn connect_info(stream: axum::serve::IncomingStream<'_, PeerListener>) -> Self {
        stream.remote_addr().clone()
    }
}

impl axum::serve::Listener for PeerListener {
    type Io = PeerIo;
    type Addr = PeerAddr;

    async fn accept(&mut self) -> (PeerIo, PeerAddr) {
        match self.rx.recv().await {
            Some((io, peer)) => (io, PeerAddr(Arc::new(peer))),
            // no more streams: this listener stops accepting (its server runs until dropped)
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> std::io::Result<PeerAddr> {
        Ok(PeerAddr(Arc::new(Peer {
            node_id: String::new(),
            name: String::new(),
        })))
    }
}

#[derive(Clone)]
struct PeerApp {
    host: Arc<dyn WsHost>,
    access: Arc<PeerAccess>,
    options: WsOptions,
    search_gate: crate::search::ws::Gate,
}

/// The peer router (only ever served by [serve_peers]).
pub fn peer_router(host: Arc<dyn WsHost>, access: Arc<PeerAccess>, options: WsOptions) -> Router {
    Router::new()
        .route(PEER_CARDS_PATH, axum::routing::get(upgrade))
        .route(PEER_THREAD_PATH, axum::routing::get(upgrade_thread))
        .route(
            PEER_PANEL_STREAM_PATH,
            axum::routing::get(upgrade_panel_stream),
        )
        .route(
            PEER_HOST_STATUS_PATH,
            axum::routing::get(upgrade_host_status),
        )
        .route(PEER_USAGE_PATH, axum::routing::get(upgrade_usage))
        .route(PEER_MUX_PATH, axum::routing::get(upgrade_mux))
        .route(PEER_RPC_PATH, axum::routing::get(upgrade_rpc))
        .route(PEER_MEMORY_PATH, axum::routing::get(upgrade_memory))
        .route(PEER_SEARCH_PATH, axum::routing::get(upgrade_search))
        .route(
            PEER_REMOTE_UPDATE_PATH,
            axum::routing::get(upgrade_remote_update),
        )
        .with_state(PeerApp {
            host,
            access,
            options,
            search_gate: crate::search::ws::Gate::default(),
        })
}

async fn upgrade_memory(
    State(app): State<PeerApp>,
    ConnectInfo(PeerAddr(peer)): ConnectInfo<PeerAddr>,
    ws: WebSocketUpgrade,
) -> Response {
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::MemorySync)
    {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    let Some(memory) = app.host.memory() else {
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    if !memory.is_sync_enabled() {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    let Some(machine) = app.host.this_machine() else {
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let members = app.access.members.subscribe();
    let access = app.access.clone();
    let expected_device_id = app.host.peer_device_id(&peer.node_id);
    ws.max_message_size(goat2_contracts::limits::HOST_FRAME_MAX_BYTES)
        .max_frame_size(goat2_contracts::limits::HOST_FRAME_MAX_BYTES)
        .on_upgrade(move |socket| {
            crate::memory::peer::serve_peer_memory_connection(
                socket,
                memory,
                access,
                members,
                peer,
                machine,
                expected_device_id,
            )
        })
}

/// Serves peer streams (Pen deliveries that passed [accept_delivery]) with [peer_router] until dropped.
pub async fn serve_peers(streams: mpsc::Receiver<(PeerIo, Peer)>, router: Router) {
    let listener = PeerListener { rx: streams };
    let _ = axum::serve(
        listener,
        router.into_make_service_with_connect_info::<PeerAddr>(),
    )
    .await;
}

async fn upgrade_host_status(
    State(app): State<PeerApp>,
    ConnectInfo(PeerAddr(peer)): ConnectInfo<PeerAddr>,
    ws: WebSocketUpgrade,
) -> Response {
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::ReadHostStatus)
    {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    let Some(machine) = app.host.this_machine() else {
        tracing::warn!(
            node = %peer.node_id,
            "peer host_status refused: this host's machine id is not known yet"
        );
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| host_status_connection(socket, app, peer, machine))
}

/// Resolves only when `node_id` loses [PeerCapability::ReadHostStatus] (or the member watch closes);
/// unrelated mesh membership updates never resolve this future.
async fn wait_host_status_revoked(
    access: &PeerAccess,
    node_id: &str,
    members: &mut watch::Receiver<BTreeSet<String>>,
) {
    loop {
        if !access.peer_may(node_id, PeerCapability::ReadHostStatus) {
            return;
        }
        if members.changed().await.is_err() {
            return;
        }
    }
}

async fn host_status_connection(
    mut socket: WebSocket,
    app: PeerApp,
    peer: Arc<Peer>,
    machine: goat2_contracts::MachineRef,
) {
    let mut members = app.access.members.subscribe();
    let deadline = tokio::time::Instant::now()
        + std::time::Duration::from_secs(goat2_contracts::limits::MESH_HELLO_WAIT_SECS);
    let hello = HostFrame::MeshHello {
        hello: this_hello(),
        machine: machine.clone(),
    };
    let Ok(hello_text) = serde_json::to_string(&hello) else {
        let _ = socket.close().await;
        return;
    };
    let payload = build_peer_host_status_with_telemetry(
        app.host.as_ref(),
        machine,
        app.access.reported_drain_state(),
        None,
    );
    let Ok(payload_text) = serde_json::to_string(&payload) else {
        let _ = socket.close().await;
        return;
    };
    if payload_text.len() > goat2_contracts::limits::HOST_FRAME_MAX_BYTES {
        tracing::warn!(
            node = %peer.node_id,
            bytes = payload_text.len(),
            "peer host_status payload exceeded host frame cap"
        );
        let _ = socket.close().await;
        return;
    }
    let send_both = async {
        socket.send(Message::Text(hello_text.into())).await?;
        socket.send(Message::Text(payload_text.into())).await?;
        let _ = socket.close().await;
        Ok::<(), axum::Error>(())
    };
    tokio::select! {
        _ = tokio::time::timeout_at(deadline, send_both) => {}
        () = wait_host_status_revoked(&app.access, &peer.node_id, &mut members) => {
            tracing::info!(node = %peer.node_id, "peer lost host_status access mid-send: closing stream");
            let _ = tokio::time::timeout(std::time::Duration::from_secs(1), socket.close()).await;
        }
    }
}

#[derive(Debug, Default, serde::Deserialize)]
struct UsageQuery {
    #[serde(default)]
    refresh: Option<bool>,
}

async fn upgrade_usage(
    State(app): State<PeerApp>,
    ConnectInfo(PeerAddr(peer)): ConnectInfo<PeerAddr>,
    axum::extract::Query(query): axum::extract::Query<UsageQuery>,
    ws: WebSocketUpgrade,
) -> Response {
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::ReadUsage)
    {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    let Some(machine) = app.host.this_machine() else {
        tracing::warn!(
            node = %peer.node_id,
            "peer usage refused: this host's machine id is not known yet"
        );
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let refresh = query.refresh.unwrap_or(false);
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| usage_connection(socket, app, peer, machine, refresh))
}

async fn wait_usage_revoked(
    access: &PeerAccess,
    node_id: &str,
    members: &mut watch::Receiver<BTreeSet<String>>,
) {
    loop {
        if !access.peer_may(node_id, PeerCapability::ReadUsage) {
            return;
        }
        if members.changed().await.is_err() {
            return;
        }
    }
}

async fn resolve_peer_usage_snapshot(
    host: &Arc<dyn WsHost>,
    refresh: bool,
) -> Option<goat2_contracts::UsageLedgerSnapshot> {
    if refresh {
        match tokio::time::timeout(PEER_USAGE_REFRESH_TIMEOUT, host.query_usage(true)).await {
            Ok(snapshot) => snapshot,
            Err(_) => {
                // Bounded refresh exceeded budget: fall back to cached snapshot only if the cache
                // has already completed at least one real scan; never report an unscanned empty
                // snapshot as zero usage.
                if host.usage_has_scanned() == Some(false) {
                    None
                } else {
                    host.watch_usage().map(|rx| rx.borrow().clone())
                }
            }
        }
    } else if host.usage_has_scanned() == Some(false) {
        // Truly cold cache (never scanned yet): wait up to PEER_USAGE_REFRESH_TIMEOUT for the
        // first scan to populate real totals. If it still has not finished in time, close the
        // socket without sending zeros so the fleet rollup reports the peer as unreachable rather
        // than quietly counting zero usage (while keeping the background scan running).
        let _ = host.watch_usage();
        tokio::time::timeout(PEER_USAGE_REFRESH_TIMEOUT, host.query_usage(false))
            .await
            .unwrap_or_default()
    } else if let Some(rx) = host.watch_usage() {
        // Warm cache fast path: return cached snapshot immediately without blocking on a full
        // rescan; `watch_usage()` automatically kicks off a non-blocking background refresh
        // whenever the cache is stale.
        Some(rx.borrow().clone())
    } else {
        // Fallback for hosts/mocks that only implement `query_usage`.
        host.query_usage(false).await
    }
}

async fn usage_connection(
    mut socket: WebSocket,
    app: PeerApp,
    peer: Arc<Peer>,
    machine: goat2_contracts::MachineRef,
    refresh: bool,
) {
    let mut members = app.access.members.subscribe();
    let deadline = tokio::time::Instant::now()
        + std::time::Duration::from_secs(goat2_contracts::limits::MESH_HELLO_WAIT_SECS);
    let hello = HostFrame::MeshHello {
        hello: this_hello(),
        machine: machine.clone(),
    };
    let Ok(hello_text) = serde_json::to_string(&hello) else {
        let _ = socket.close().await;
        return;
    };
    let send_both = async {
        socket.send(Message::Text(hello_text.into())).await?;
        let Some(snapshot) = resolve_peer_usage_snapshot(&app.host, refresh).await else {
            let _ = socket.close().await;
            return Ok::<(), axum::Error>(());
        };
        let payload = PeerHostUsage {
            machine,
            collected_at: crate::util::now_rfc3339(),
            snapshot,
        };
        let Ok(payload_text) = serde_json::to_string(&payload) else {
            let _ = socket.close().await;
            return Ok(());
        };
        if payload_text.len() > goat2_contracts::limits::HOST_FRAME_MAX_BYTES {
            tracing::warn!(
                node = %peer.node_id,
                bytes = payload_text.len(),
                "peer usage payload exceeded host frame cap"
            );
            let _ = socket.close().await;
            return Ok(());
        }
        socket.send(Message::Text(payload_text.into())).await?;
        let _ = socket.close().await;
        Ok::<(), axum::Error>(())
    };
    tokio::select! {
        _ = tokio::time::timeout_at(deadline, send_both) => {}
        () = wait_usage_revoked(&app.access, &peer.node_id, &mut members) => {
            tracing::info!(node = %peer.node_id, "peer lost usage access mid-send: closing stream");
            let _ = tokio::time::timeout(std::time::Duration::from_secs(1), socket.close()).await;
        }
    }
}

async fn upgrade(
    State(app): State<PeerApp>,
    ConnectInfo(PeerAddr(peer)): ConnectInfo<PeerAddr>,
    ws: WebSocketUpgrade,
) -> Response {
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::ReadCards)
    {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| peer_connection(socket, app, peer))
}

fn thread_peer_allowed(app: &PeerApp, peer: &Peer, device_id: &str) -> bool {
    !device_id.trim().is_empty()
        && app
            .access
            .peer_may(&peer.node_id, PeerCapability::ReadThreads)
        && app.host.peer_device_id(&peer.node_id).as_deref() == Some(device_id)
}

fn panel_peer_allowed(app: &PeerApp, peer: &Peer, device_id: &str) -> bool {
    !device_id.trim().is_empty()
        && app
            .access
            .peer_may(&peer.node_id, PeerCapability::ControlThreads)
        && app.host.peer_device_id(&peer.node_id).as_deref() == Some(device_id)
}

async fn upgrade_panel_stream(
    State(app): State<PeerApp>,
    ConnectInfo(PeerAddr(peer)): ConnectInfo<PeerAddr>,
    ws: WebSocketUpgrade,
) -> Response {
    let Some(device_id) = app.host.peer_device_id(&peer.node_id) else {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    };
    if !panel_peer_allowed(&app, &peer, &device_id) {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| panel_stream_connection(socket, app, peer, device_id))
}

struct PanelPeer<'a> {
    app: &'a PeerApp,
    peer: &'a Arc<Peer>,
    device_id: &'a str,
}

enum PeerTerminalInput {
    Write {
        terminal_id: String,
        data: Vec<u8>,
    },
    Resize {
        terminal_id: String,
        cols: u16,
        rows: u16,
    },
}

struct AbortGuard(tokio::task::JoinHandle<()>);
impl Drop for AbortGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Mirrors local `terminal::ws::Conn`'s stop-on-overflow state machine for `/mesh/panel_stream`:
/// once the bounded peer input queue fills for a terminal, further writes/resizes for that terminal
/// are dropped quietly (never delivering a partial command/paste) until a new `SubscribeTerminal`
/// arrives AND the queue drains.
struct PeerTerminalInputGate {
    tx: mpsc::Sender<PeerTerminalInput>,
    stopped: std::collections::HashSet<String>,
    resume: std::collections::HashSet<String>,
}

#[derive(Debug, PartialEq, Eq)]
enum PeerEnqueueOutcome {
    Enqueued,
    Suppressed,
    Overflowed,
}

impl PeerTerminalInputGate {
    fn new(tx: mpsc::Sender<PeerTerminalInput>) -> Self {
        Self {
            tx,
            stopped: std::collections::HashSet::new(),
            resume: std::collections::HashSet::new(),
        }
    }

    fn drained(&self) -> bool {
        self.tx.capacity() == self.tx.max_capacity()
    }

    fn resume_input(&mut self, terminal_id: &str) {
        if !self.stopped.contains(terminal_id) {
            return;
        }
        if self.drained() {
            self.stopped.remove(terminal_id);
            self.resume.remove(terminal_id);
        } else {
            self.resume.insert(terminal_id.to_owned());
        }
    }

    fn enqueue(&mut self, item: PeerTerminalInput) -> PeerEnqueueOutcome {
        let id = match &item {
            PeerTerminalInput::Write { terminal_id, .. }
            | PeerTerminalInput::Resize { terminal_id, .. } => terminal_id.clone(),
        };
        if self.stopped.contains(&id) {
            if !(self.resume.contains(&id) && self.drained()) {
                return PeerEnqueueOutcome::Suppressed;
            }
            self.stopped.remove(&id);
            self.resume.remove(&id);
        }
        match self.tx.try_send(item) {
            Ok(()) => PeerEnqueueOutcome::Enqueued,
            Err(mpsc::error::TrySendError::Full(_)) => {
                self.stopped.insert(id);
                PeerEnqueueOutcome::Overflowed
            }
            Err(mpsc::error::TrySendError::Closed(_)) => PeerEnqueueOutcome::Suppressed,
        }
    }
}

async fn peer_terminal_input_worker(
    mut rx: mpsc::Receiver<PeerTerminalInput>,
    app: PeerApp,
    peer: Arc<Peer>,
    device_id: String,
    mut members: tokio::sync::watch::Receiver<BTreeSet<String>>,
    ctrl_tx: mpsc::UnboundedSender<super::Tagged>,
) {
    let allow: crate::terminal::client::FrameGuard = {
        let app = app.clone();
        let peer = peer.clone();
        let device_id = device_id.clone();
        Arc::new(move || panel_peer_allowed(&app, &peer, &device_id))
    };
    loop {
        if !allow() {
            break;
        }
        let item = tokio::select! {
            biased;
            changed = members.changed() => {
                if changed.is_err() || !allow() {
                    break;
                }
                continue;
            }
            next = rx.recv() => match next {
                Some(item) => item,
                None => break,
            },
        };
        if !allow() {
            break;
        }
        let Some(service) = app.host.terminals() else {
            let tid = match &item {
                PeerTerminalInput::Write { terminal_id, .. }
                | PeerTerminalInput::Resize { terminal_id, .. } => terminal_id,
            };
            let _ = ctrl_tx.send((
                serde_json::json!({
                    "type": "error",
                    "code": "terminal_error",
                    "message": format!("{tid}: terminals are not available in this host"),
                }),
                None,
            ));
            continue;
        };
        match item {
            PeerTerminalInput::Write { terminal_id, data } => {
                let write = service.write_guarded(&terminal_id, &data, allow.clone());
                tokio::pin!(write);
                let res = loop {
                    tokio::select! {
                        biased;
                        changed = members.changed() => {
                            if changed.is_err() || !allow() {
                                return;
                            }
                        }
                        res = &mut write => break res,
                    }
                };
                if let Err(err) = res
                    && !matches!(err, crate::terminal::TerminalError::Ended(_))
                {
                    let ce = crate::terminal::ws::command_err(err);
                    let _ = ctrl_tx.send((
                        serde_json::json!({
                            "type": "error",
                            "code": "terminal_error",
                            "message": format!("{terminal_id}: {}", ce.message),
                        }),
                        None,
                    ));
                }
            }
            PeerTerminalInput::Resize {
                terminal_id,
                cols,
                rows,
            } => {
                let resize = service.resize_guarded(&terminal_id, cols, rows, allow.clone());
                tokio::pin!(resize);
                let res = loop {
                    tokio::select! {
                        biased;
                        changed = members.changed() => {
                            if changed.is_err() || !allow() {
                                return;
                            }
                        }
                        res = &mut resize => break res,
                    }
                };
                if let Err(err) = res
                    && !matches!(err, crate::terminal::TerminalError::Ended(_))
                {
                    let ce = crate::terminal::ws::command_err(err);
                    let _ = ctrl_tx.send((
                        serde_json::json!({
                            "type": "error",
                            "code": "terminal_error",
                            "message": format!("{terminal_id}: {}", ce.message),
                        }),
                        None,
                    ));
                }
            }
        }
    }
}

async fn write_panel_frame(
    sink: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    text: String,
    target: &PanelPeer<'_>,
    members: &mut tokio::sync::watch::Receiver<BTreeSet<String>>,
    timer: &mut tokio::time::Interval,
    last_seen: Instant,
) -> bool {
    let write = sink.send(Message::Text(text.into()));
    let deadline = tokio::time::sleep(PEER_RPC_WRITE_TIMEOUT);
    tokio::pin!(write);
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            biased;
            changed = members.changed() => {
                if changed.is_err() || !panel_peer_allowed(target.app, target.peer, target.device_id) {
                    return false;
                }
            }
            _ = &mut deadline => return false,
            _ = timer.tick() => {
                if !panel_peer_allowed(target.app, target.peer, target.device_id)
                    || last_seen.elapsed() >= target.app.options.ping_interval.saturating_mul(3)
                {
                    return false;
                }
            }
            result = &mut write => return result.is_ok(),
        }
    }
}

async fn panel_stream_connection(
    socket: WebSocket,
    app: PeerApp,
    peer: Arc<Peer>,
    device_id: String,
) {
    let mut members = app.access.members.subscribe();
    let (mut sink, mut stream) = socket.split();
    if !panel_peer_allowed(&app, &peer, &device_id) {
        let _ = sink.close().await;
        return;
    }
    let Some(machine) = app.host.this_machine() else {
        let _ = sink.close().await;
        return;
    };
    let (raw_tx, mut rx) = mpsc::unbounded_channel::<super::Outgoing>();
    let tx = Tx::new(raw_tx, app.options.queue_cap_bytes);
    send(
        &tx,
        HostFrame::MeshHello {
            hello: hello_for_host(app.host.as_ref()),
            machine,
        },
    );
    let mut subs: HashMap<String, super::Sub> = HashMap::new();
    let (terminal_tx, mut terminal_rx) =
        mpsc::channel::<super::Tagged>(crate::terminal::ws::TERMINAL_FRAMES);
    let mut terminal_conn = crate::terminal::ws::Conn::new(terminal_tx);
    let mut files_conn = crate::files::ws::Conn::default();
    let (terminal_ctrl_tx, mut terminal_ctrl_rx) = mpsc::unbounded_channel::<super::Tagged>();
    let (peer_input_tx, peer_input_rx) =
        mpsc::channel::<PeerTerminalInput>(crate::terminal::ws::INPUT_QUEUE);
    let mut peer_input_gate = PeerTerminalInputGate::new(peer_input_tx);
    let _peer_input_guard = AbortGuard(tokio::spawn(peer_terminal_input_worker(
        peer_input_rx,
        app.clone(),
        peer.clone(),
        device_id.clone(),
        app.access.members.subscribe(),
        terminal_ctrl_tx.clone(),
    )));
    let mut verified_terminals: HashMap<String, goat2_contracts::ThreadId> = HashMap::new();
    let mut last_seen = Instant::now();
    let mut timer = tokio::time::interval_at(
        tokio::time::Instant::now() + app.options.ping_interval,
        app.options.ping_interval,
    );
    let panel_peer = PanelPeer {
        app: &app,
        peer: &peer,
        device_id: &device_id,
    };
    loop {
        if !panel_peer_allowed(&app, &peer, &device_id) {
            break;
        }
        tokio::select! {
            biased;
            changed = members.changed() => {
                if changed.is_err() || !panel_peer_allowed(&app, &peer, &device_id) { break; }
            }
            incoming = stream.next() => {
                let Some(Ok(msg)) = incoming else { break };
                last_seen = Instant::now();
                match msg {
                    Message::Text(text) => match serde_json::from_str::<ClientFrame>(&text) {
                        Ok(ClientFrame::SubscribeTerminal { sub_id, terminal_id, after, cols, rows, thread_id: Some(tid), machine: None }) => {
                            if !subs.contains_key(&sub_id) && subs.len() >= MAX_PEER_SUBSCRIPTIONS {
                                error(&tx, Some(sub_id), None, "bad_frame", "too many panel subscriptions on this stream");
                                continue;
                            }
                            if let Err(err) = super::remote_panel::validate_peer_terminal_owner(&*app.host, &tid, &terminal_id).await {
                                error(&tx, Some(sub_id), None, &err.reason, &err.message);
                                continue;
                            }
                            verified_terminals.insert(terminal_id.clone(), tid);
                            peer_input_gate.resume_input(&terminal_id);
                            subs.remove(&sub_id);
                            let mut spawn_sub = |id: String, handle: tokio::task::JoinHandle<()>, live: Option<Arc<std::sync::atomic::AtomicBool>>| {
                                subs.insert(id, super::Sub::new(handle, None, live));
                            };
                            let _ = crate::terminal::ws::handle(
                                ClientFrame::SubscribeTerminal { sub_id, terminal_id, after, cols, rows, thread_id: None, machine: None },
                                &app.host,
                                &terminal_ctrl_tx,
                                &mut terminal_conn,
                                &mut spawn_sub,
                            );
                        }
                        Ok(ClientFrame::TerminalInput { terminal_id, data, thread_id: Some(tid), machine: None }) => {
                            if let Some(problem) = crate::terminal::ws::input_problem(&data) {
                                error(&tx, None, None, "terminal_error", format!("{terminal_id}: {problem}"));
                                continue;
                            }
                            if verified_terminals.get(&terminal_id) != Some(&tid) {
                                if let Err(err) = super::remote_panel::validate_peer_terminal_owner(&*app.host, &tid, &terminal_id).await {
                                    error(&tx, None, None, "terminal_error", format!("{terminal_id}: {}", err.message));
                                    continue;
                                }
                                verified_terminals.insert(terminal_id.clone(), tid);
                            }
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                break;
                            }
                            if matches!(
                                peer_input_gate.enqueue(PeerTerminalInput::Write {
                                    terminal_id: terminal_id.clone(),
                                    data: data.into_bytes(),
                                }),
                                PeerEnqueueOutcome::Overflowed
                            ) {
                                error(
                                    &tx,
                                    None,
                                    None,
                                    "terminal_error",
                                    format!("{terminal_id}{}", crate::terminal::ws::INPUT_OVERFLOW),
                                );
                            }
                        }
                        Ok(ClientFrame::TerminalResize { terminal_id, cols, rows, thread_id: Some(tid), machine: None }) => {
                            if let Some(problem) = crate::terminal::ws::grid_problem(cols, rows) {
                                error(&tx, None, None, "terminal_error", format!("{terminal_id}: {problem}"));
                                continue;
                            }
                            if verified_terminals.get(&terminal_id) != Some(&tid) {
                                if let Err(err) = super::remote_panel::validate_peer_terminal_owner(&*app.host, &tid, &terminal_id).await {
                                    error(&tx, None, None, "terminal_error", format!("{terminal_id}: {}", err.message));
                                    continue;
                                }
                                verified_terminals.insert(terminal_id.clone(), tid);
                            }
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                break;
                            }
                            if matches!(
                                peer_input_gate.enqueue(PeerTerminalInput::Resize {
                                    terminal_id: terminal_id.clone(),
                                    cols,
                                    rows,
                                }),
                                PeerEnqueueOutcome::Overflowed
                            ) {
                                error(
                                    &tx,
                                    None,
                                    None,
                                    "terminal_error",
                                    format!("{terminal_id}{}", crate::terminal::ws::INPUT_OVERFLOW),
                                );
                            }
                        }
                        Ok(ClientFrame::SubscribeWorkspace { sub_id, cwd, directories, thread_id: Some(tid), machine: None }) => {
                            if !subs.contains_key(&sub_id) && subs.len() >= MAX_PEER_SUBSCRIPTIONS {
                                error(&tx, Some(sub_id), None, "bad_frame", "too many panel subscriptions on this stream");
                                continue;
                            }
                            let ws = match super::remote_panel::validate_peer_thread_cwd(
                                &*app.host,
                                &tid,
                                Some(&cwd),
                                super::remote_panel::WorkspaceAccess::Read,
                            )
                            .await
                            {
                                Ok(Some(ws)) => ws,
                                Ok(None) => {
                                    error(&tx, Some(sub_id), None, "not_available", "Thread has no workspace folder.");
                                    continue;
                                }
                                Err(err) => {
                                    error(&tx, Some(sub_id), None, &err.reason, &err.message);
                                    continue;
                                }
                            };
                            let mut spawn_sub = |id: String, handle: tokio::task::JoinHandle<()>, live: Option<Arc<std::sync::atomic::AtomicBool>>| {
                                subs.insert(id, super::Sub::new(handle, None, live));
                            };
                            let _ = crate::files::ws::handle(
                                ClientFrame::SubscribeWorkspace { sub_id, cwd: ws.canonical_cwd, directories, thread_id: None, machine: None },
                                &app.host,
                                &terminal_ctrl_tx,
                                &mut files_conn,
                                &mut spawn_sub,
                            );
                        }
                        Ok(ClientFrame::SubscribePullRequest { sub_id, cwd, pull_request, thread_id: Some(tid), machine: None }) => {
                            if !subs.contains_key(&sub_id) && subs.len() >= MAX_PEER_SUBSCRIPTIONS {
                                error(&tx, Some(sub_id), None, "bad_frame", "too many panel subscriptions on this stream");
                                continue;
                            }
                            let ws = match super::remote_panel::validate_peer_thread_cwd(
                                &*app.host,
                                &tid,
                                Some(cwd.as_str()),
                                super::remote_panel::WorkspaceAccess::Read,
                            )
                            .await
                            {
                                Ok(Some(ws)) => ws,
                                Ok(None) => {
                                    error(&tx, Some(sub_id), None, "not_available", "Thread has no workspace folder.");
                                    continue;
                                }
                                Err(err) => {
                                    error(&tx, Some(sub_id), None, &err.reason, &err.message);
                                    continue;
                                }
                            };
                            if let Err(err) = super::remote_panel::validate_peer_git_repo_boundary(&ws).await {
                                error(&tx, Some(sub_id), None, &err.reason, &err.message);
                                continue;
                            }
                            subs.remove(&sub_id);
                            match app.host.forge() {
                                Some(forge) => {
                                    let host = app.host.clone();
                                    let sub_tx = tx.tagged();
                                    let live = sub_tx.live.clone();
                                    let id = sub_id.clone();
                                    let cwd_path = std::path::PathBuf::from(ws.canonical_cwd);
                                    let handle = tokio::spawn(async move {
                                        crate::forge::ws::serve_pull_request_subscription(
                                            host,
                                            forge,
                                            id,
                                            cwd_path,
                                            pull_request,
                                            Some(tid),
                                            move |frame| send(&sub_tx, frame),
                                        )
                                        .await
                                    });
                                    subs.insert(sub_id, super::Sub::new(handle, None, live));
                                }
                                None => error(&tx, Some(sub_id), None, "not_available", "forge is not available on this host"),
                            }
                        }
                        Ok(ClientFrame::Unsubscribe { sub_id }) => {
                            let mut spawn_sub = |_: String, _: tokio::task::JoinHandle<()>, _: Option<Arc<std::sync::atomic::AtomicBool>>| {};
                            let _ = crate::files::ws::handle(
                                ClientFrame::Unsubscribe { sub_id: sub_id.clone() },
                                &app.host,
                                &terminal_ctrl_tx,
                                &mut files_conn,
                                &mut spawn_sub,
                            );
                            subs.remove(&sub_id);
                        }
                        Ok(ClientFrame::Pong { .. }) => {}
                        Ok(_) | Err(_) => error(&tx, None, None, "bad_frame", "not available to a peer"),
                    },
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            out = rx.recv() => {
                let Some(out) = out else { break };
                let len = out.len();
                if out.retired() {
                    tx.queued.fetch_sub(len, std::sync::atomic::Ordering::SeqCst);
                    tx.sent.fetch_add(len as u64, std::sync::atomic::Ordering::SeqCst);
                    continue;
                }
                let ok = write_panel_frame(
                    &mut sink,
                    out.into_text(),
                    &panel_peer,
                    &mut members,
                    &mut timer,
                    last_seen,
                )
                .await;
                tx.queued.fetch_sub(len, std::sync::atomic::Ordering::SeqCst);
                tx.sent.fetch_add(len as u64, std::sync::atomic::Ordering::SeqCst);
                if !ok { break; }
                last_seen = Instant::now();
            }
            Some((value, live)) = terminal_rx.recv() => {
                if !super::retired(&live) {
                    let ok = write_panel_frame(
                        &mut sink,
                        super::within_frame_cap(value.to_string()),
                        &panel_peer,
                        &mut members,
                        &mut timer,
                        last_seen,
                    )
                    .await;
                    if !ok { break; }
                    last_seen = Instant::now();
                }
            }
            Some((value, live)) = terminal_ctrl_rx.recv() => {
                if !super::retired(&live) {
                    let ok = write_panel_frame(
                        &mut sink,
                        super::within_frame_cap(value.to_string()),
                        &panel_peer,
                        &mut members,
                        &mut timer,
                        last_seen,
                    )
                    .await;
                    if !ok { break; }
                    last_seen = Instant::now();
                }
            }
            _ = timer.tick() => {
                if last_seen.elapsed() >= app.options.ping_interval.saturating_mul(3) { break; }
                let Ok(ping) = serde_json::to_string(&HostFrame::Ping { at: crate::util::now_rfc3339() }) else {
                    break;
                };
                if !write_panel_frame(
                    &mut sink,
                    ping,
                    &panel_peer,
                    &mut members,
                    &mut timer,
                    last_seen,
                )
                .await {
                    break;
                }
            }
        }
    }
    drop(subs);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(1), sink.close()).await;
}

async fn upgrade_thread(
    State(app): State<PeerApp>,
    ConnectInfo(PeerAddr(peer)): ConnectInfo<PeerAddr>,
    ws: WebSocketUpgrade,
) -> Response {
    let Some(device_id) = app.host.peer_device_id(&peer.node_id) else {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    };
    if !thread_peer_allowed(&app, &peer, &device_id) {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| thread_peer_connection(socket, app, peer, device_id))
}

async fn thread_peer_connection(
    socket: WebSocket,
    app: PeerApp,
    peer: Arc<Peer>,
    device_id: String,
) {
    // Subscribe before the check, so a revocation between upgrade and connection is observed.
    let mut members = app.access.members.subscribe();
    let (mut sink, mut stream) = socket.split();
    if !thread_peer_allowed(&app, &peer, &device_id) {
        let _ = sink.close().await;
        return;
    }
    let Some(machine) = app.host.this_machine() else {
        let _ = sink.close().await;
        return;
    };
    let (raw_tx, mut rx) = mpsc::unbounded_channel::<super::Outgoing>();
    let tx = Tx::new(raw_tx, app.options.queue_cap_bytes);
    send(
        &tx,
        HostFrame::MeshHello {
            hello: hello_for_host(app.host.as_ref()),
            machine,
        },
    );
    let mut subs: HashMap<String, super::Sub> = HashMap::new();
    let mut pages = tokio::task::JoinSet::new();
    let mut last_seen = Instant::now();
    let mut timer = tokio::time::interval_at(
        tokio::time::Instant::now() + app.options.ping_interval,
        app.options.ping_interval,
    );
    loop {
        if !thread_peer_allowed(&app, &peer, &device_id) {
            break;
        }
        tokio::select! {
            biased;
            changed = members.changed() => {
                if changed.is_err() || !thread_peer_allowed(&app, &peer, &device_id) { break; }
            }
            incoming = stream.next() => {
                let Some(Ok(msg)) = incoming else { break };
                last_seen = Instant::now();
                match msg {
                    Message::Text(text) => match serde_json::from_str::<ClientFrame>(&text) {
                        Ok(ClientFrame::SubscribeThread { sub_id, thread_id, machine: None, after, compact_window, max_turns, max_bytes, accept_batches, include_inherited }) => {
                            if !subs.contains_key(&sub_id) && subs.len() >= MAX_PEER_SUBSCRIPTIONS {
                                error(&tx, Some(sub_id), None, "bad_frame", "too many thread subscriptions on this stream");
                                continue;
                            }
                            subs.remove(&sub_id);
                            let host = app.host.clone();
                            let sub_tx = tx.for_subscription();
                            let live = sub_tx.live.clone();
                            let id = sub_id.clone();
                            let (resync_tx, resync_rx) = mpsc::unbounded_channel();
                            let budget = super::TailBudget::from_subscribe(compact_window, max_turns, max_bytes);
                            let coalesce = super::Coalesce { every: app.options.coalesce, bytes: app.options.coalesce_bytes };
                            let handle = tokio::spawn(async move {
                                super::thread(host, sub_tx, id, thread_id, after, budget, accept_batches == Some(true), include_inherited == Some(true), resync_rx, coalesce).await
                            });
                            subs.insert(sub_id, super::Sub::new(handle, Some(resync_tx), live));
                        }
                        Ok(ClientFrame::Unsubscribe { sub_id }) => { subs.remove(&sub_id); }
                        Ok(ClientFrame::ResyncItem { sub_id, item_id }) => {
                            if let Some(sender) = subs.get(&sub_id).and_then(|s| s.resync.as_ref()) { let _ = sender.send(item_id); }
                        }
                        Ok(ClientFrame::ReadPage { req_id, thread_id, machine: None, before, limit, include_inherited, inherited_cursor }) => {
                            if limit == 0 || limit > 500 {
                                error(&tx, None, Some(req_id), "bad_frame", "limit must be between 1 and 500");
                                continue;
                            }
                            if inherited_cursor.is_some() && include_inherited != Some(true) {
                                error(&tx, None, Some(req_id), "bad_frame", "inherited cursor requires opt-in");
                                continue;
                            }
                            while pages.try_join_next().is_some() {}
                            if pages.len() >= MAX_PEER_SUBSCRIPTIONS {
                                error(&tx, None, Some(req_id), "busy", "too many page reads on this stream");
                                continue;
                            }
                            let store = app.host.store();
                            let page_tx = tx.clone();
                            pages.spawn(async move {
                                let id = thread_id.clone();
                                let result = tokio::task::spawn_blocking(move || super::local_page(store.as_ref(), &id, before, limit, include_inherited, inherited_cursor)).await;
                                match result {
                                    Ok(Ok((lines, has_more, inherited_history))) => {
                                        let room = page_tx.has_burst_room();
                                        send(&page_tx, HostFrame::Page { machine: None, req_id, thread_id, lines, has_more, inherited_history });
                                        if room { page_tx.burst_done(); }
                                    }
                                    Ok(Err(e)) => error(&page_tx, None, Some(req_id), "store_error", e),
                                    Err(e) => error(&page_tx, None, Some(req_id), "store_error", e),
                                }
                            });
                        }
                        Ok(ClientFrame::Pong { .. }) => {}
                        Ok(_) | Err(_) => error(&tx, None, None, "bad_frame", "not available to a peer"),
                    },
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            out = rx.recv() => {
                let Some(out) = out else { break };
                let len = out.len();
                if out.retired() {
                    tx.queued.fetch_sub(len, std::sync::atomic::Ordering::SeqCst);
                    tx.sent.fetch_add(len as u64, std::sync::atomic::Ordering::SeqCst);
                    continue;
                }
                let write = sink.send(Message::Text(out.into_text().into()));
                tokio::pin!(write);
                let sent = loop {
                    tokio::select! {
                        biased;
                        changed = members.changed() => {
                            if changed.is_err() || !thread_peer_allowed(&app, &peer, &device_id) { break None; }
                        }
                        _ = timer.tick() => {
                            if !thread_peer_allowed(&app, &peer, &device_id)
                                || last_seen.elapsed() >= app.options.ping_interval.saturating_mul(3) { break None; }
                        }
                        result = &mut write => break Some(result),
                    }
                };
                tx.queued.fetch_sub(len, std::sync::atomic::Ordering::SeqCst);
                tx.sent.fetch_add(len as u64, std::sync::atomic::Ordering::SeqCst);
                if !matches!(sent, Some(Ok(()))) { break; }
                // A finished write proves the peer is still reading: under a steady stream the biased select
                // can starve the ping timer, so a busy, healthy view must not time out for lack of pongs.
                last_seen = Instant::now();
            }
            _ = pages.join_next(), if !pages.is_empty() => {}
            _ = timer.tick() => {
                if last_seen.elapsed() >= app.options.ping_interval.saturating_mul(3) { break; }
                send(&tx, HostFrame::Ping { at: crate::util::now_rfc3339() });
            }
        }
    }
    drop(subs);
    drop(pages);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(1), sink.close()).await;
}

async fn peer_connection(socket: WebSocket, app: PeerApp, peer: Arc<Peer>) {
    let (mut sink, mut stream) = socket.split();
    let (raw_tx, mut rx) = mpsc::unbounded_channel::<super::Outgoing>();
    let tx = Tx::new(raw_tx, app.options.queue_cap_bytes);
    // the first frame, exactly once: this host's mesh_hello (contract HostFrame::MeshHello); a host that does not
    // know its own machine yet serves no peer
    let Some(machine) = app.host.this_machine() else {
        tracing::warn!(node = %peer.node_id, "peer stream closed: this host's machine id is not known yet");
        let _ = sink.close().await;
        return;
    };
    send(
        &tx,
        HostFrame::MeshHello {
            hello: this_hello(),
            machine,
        },
    );
    let mut subs: HashMap<String, super::Sub> = HashMap::new();
    let mut members = app.access.members.subscribe();
    let mut last_seen = Instant::now();
    let mut timer = tokio::time::interval_at(
        tokio::time::Instant::now() + app.options.ping_interval,
        app.options.ping_interval,
    );
    loop {
        tokio::select! {
            incoming = stream.next() => {
                let Some(Ok(msg)) = incoming else { break };
                last_seen = Instant::now();
                match msg {
                    Message::Text(text) => match serde_json::from_str::<ClientFrame>(&text) {
                        Ok(ClientFrame::SubscribeCards { sub_id, .. })
                            if !subs.contains_key(&sub_id) && subs.len() >= MAX_PEER_SUBSCRIPTIONS =>
                        {
                            error(&tx, Some(sub_id), None, "bad_frame", "too many card subscriptions on this stream");
                        }
                        Ok(ClientFrame::SubscribeCards { sub_id, after, .. }) => {
                            tracing::info!(node = %peer.node_id, sub = %sub_id, "peer subscribed to cards");
                            // The old subscription's task stops and its queued frames are skipped.
                            subs.remove(&sub_id);
                            let (host, sub_tx, id) = (app.host.clone(), tx.for_subscription(), sub_id.clone());
                            let live = sub_tx.live.clone();
                            // includeRemote is forced off: a peer gets this host's own cards only
                            let handle = tokio::spawn(async move { cards(host, sub_tx, id, after, None).await });
                            subs.insert(sub_id, super::Sub::new(handle, None, live));
                        }
                        Ok(ClientFrame::Unsubscribe { sub_id }) => {
                            if subs.remove(&sub_id).is_some() {
                                tracing::info!(node = %peer.node_id, sub = %sub_id, "peer unsubscribed");
                            }
                        }
                        Ok(ClientFrame::Pong { .. }) => {}
                        Ok(_) | Err(_) => error(&tx, None, None, "bad_frame", "not available to a peer"),
                    },
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            out = rx.recv() => {
                let Some(out) = out else { break };
                // the UI's backfill signal; a peer's cards do not start host work
                if out.is(AFTER_CARDS_SENT) {
                    continue;
                }
                let len = out.len();
                // An ended subscription's frame is not written.
                if out.retired() {
                    tx.queued.fetch_sub(len, std::sync::atomic::Ordering::SeqCst);
                    tx.sent.fetch_add(len as u64, std::sync::atomic::Ordering::SeqCst);
                    continue;
                }
                let sent = sink.send(Message::Text(out.into_text().into())).await;
                tx.queued.fetch_sub(len, std::sync::atomic::Ordering::SeqCst);
                tx.sent.fetch_add(len as u64, std::sync::atomic::Ordering::SeqCst);
                if sent.is_err() {
                    break;
                }
            }
            changed = members.changed() => {
                if changed.is_err() || !app.access.peer_may(&peer.node_id, PeerCapability::ReadCards) {
                    tracing::info!(node = %peer.node_id, "peer left the mesh: its stream is closed");
                    break;
                }
            }
            _ = timer.tick() => {
                if last_seen.elapsed() >= app.options.ping_interval.saturating_mul(3) {
                    break;
                }
                send(&tx, HostFrame::Ping { at: crate::util::now_rfc3339() });
            }
        }
    }
    // Every subscription's task stops with the stream.
    drop(subs);
    let _ = sink.close().await;
}

async fn upgrade_rpc(
    State(app): State<PeerApp>,
    ConnectInfo(PeerAddr(peer)): ConnectInfo<PeerAddr>,
    ws: WebSocketUpgrade,
) -> Response {
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::RemoteDispatch)
        && !app
            .access
            .peer_may(&peer.node_id, PeerCapability::ControlThreads)
    {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| rpc_connection(socket, app, peer))
}

/// Maximum time a `/mesh/rpc` socket write may block before closing the stalled peer stream.
const PEER_RPC_WRITE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

async fn rpc_connection(socket: WebSocket, app: PeerApp, peer: Arc<Peer>) {
    use crate::mcp::remote_dispatch::{PeerRpcRequest, PeerRpcResponse};
    let (mut sink, mut stream) = socket.split();
    // Subscribe BEFORE checking membership so a revocation between upgrade and hello cannot be missed.
    let mut members = app.access.members.subscribe();
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::RemoteDispatch)
        && !app
            .access
            .peer_may(&peer.node_id, PeerCapability::ControlThreads)
    {
        let _ = tokio::time::timeout(PEER_RPC_WRITE_TIMEOUT, sink.close()).await;
        return;
    }
    let Some(machine) = app.host.this_machine() else {
        tracing::warn!(node = %peer.node_id, "peer rpc stream closed: this host's machine id is not known yet");
        let _ = tokio::time::timeout(PEER_RPC_WRITE_TIMEOUT, sink.close()).await;
        return;
    };
    let hello = HostFrame::MeshHello {
        hello: this_hello(),
        machine,
    };
    let Ok(hello_text) = serde_json::to_string(&hello) else {
        let _ = tokio::time::timeout(PEER_RPC_WRITE_TIMEOUT, sink.close()).await;
        return;
    };

    // Dedicated writer task with bounded per-frame write timeout so a slow/stalled peer can never
    // block membership revocation, ping checks, or host shutdown.
    let (out_tx, mut out_rx) = mpsc::channel::<String>(MAX_PEER_RPC_IN_FLIGHT * 2 + 2);
    if out_tx.try_send(hello_text).is_err() {
        return;
    }
    let (writer_done_tx, mut writer_done_rx) = tokio::sync::oneshot::channel::<()>();
    let writer = tokio::spawn(async move {
        while let Some(text) = out_rx.recv().await {
            match tokio::time::timeout(
                PEER_RPC_WRITE_TIMEOUT,
                sink.send(Message::Text(text.into())),
            )
            .await
            {
                Ok(Ok(())) => {}
                Ok(Err(_)) | Err(_) => break,
            }
        }
        let _ = tokio::time::timeout(std::time::Duration::from_secs(1), sink.close()).await;
        let _ = writer_done_tx.send(());
    });

    let sem = Arc::new(tokio::sync::Semaphore::new(MAX_PEER_RPC_IN_FLIGHT));
    let mut last_seen = Instant::now();
    let mut timer = tokio::time::interval_at(
        tokio::time::Instant::now() + app.options.ping_interval,
        app.options.ping_interval,
    );
    let mut in_flight = Vec::<(tokio::task::AbortHandle, PeerCapability)>::new();

    loop {
        tokio::select! {
            _ = &mut writer_done_rx => break,
            incoming = stream.next() => {
                let Some(Ok(msg)) = incoming else { break };
                last_seen = Instant::now();
                match msg {
                    Message::Text(text) => {
                        if matches!(serde_json::from_str::<ClientFrame>(&text), Ok(ClientFrame::Pong { .. })) {
                            continue;
                        }
                        let req = match serde_json::from_str::<PeerRpcRequest>(&text) {
                            Ok(req) if !req.req_id.trim().is_empty() && req.req_id.len() <= 256 => req,
                            _ => {
                                let resp = PeerRpcResponse::err(
                                    String::new(),
                                    crate::api::ErrorCode::InvalidRequest,
                                    "bad_frame",
                                    "Invalid peer RPC request",
                                    false,
                                );
                                if let Ok(encoded) = serde_json::to_string(&resp)
                                    && out_tx.try_send(encoded).is_err()
                                {
                                    break;
                                }
                                continue;
                            }
                        };
                        // Person-origin thread control and panel operations need ControlThreads (full peers only);
                        // agent-origin operations keep the remote-dispatch gate.
                        let is_ui_control = matches!(
                            &req.body,
                            crate::mcp::remote_dispatch::PeerRpcBody::UiThreadControl { .. }
                                | crate::mcp::remote_dispatch::PeerRpcBody::UiThreadPanel { .. }
                        );
                        let is_mutating_ui_control = match &req.body {
                            crate::mcp::remote_dispatch::PeerRpcBody::UiThreadControl { .. } => true,
                            crate::mcp::remote_dispatch::PeerRpcBody::UiThreadPanel { frame } => {
                                super::remote_panel::is_mutating_panel_frame(frame)
                            }
                            _ => false,
                        };
                        let capability = if is_ui_control {
                            PeerCapability::ControlThreads
                        } else {
                            PeerCapability::RemoteDispatch
                        };
                        if !app
                            .access
                            .peer_may(&peer.node_id, capability)
                        {
                            tracing::info!(
                                node = %peer.node_id,
                                "peer lost remote_dispatch access before frame dispatch: closing rpc stream"
                            );
                            break;
                        }
                        let Ok(permit) = sem.clone().try_acquire_owned() else {
                            let resp = PeerRpcResponse::err(
                                req.req_id,
                                crate::api::ErrorCode::ResourceExhausted,
                                "too_many_requests",
                                "Too many in-flight peer RPC requests on this stream",
                                true,
                            );
                            if let Ok(encoded) = serde_json::to_string(&resp)
                                && out_tx.try_send(encoded).is_err()
                            {
                                break;
                            }
                            continue;
                        };
                        let host = app.host.clone();
                        let peer = peer.clone();
                        let access = app.access.clone();
                        let tx = out_tx.clone();
                        let handle = tokio::spawn(async move {
                            let _permit = permit;
                            let resp =
                                Box::pin(host.handle_peer_rpc_with_access(&peer, req, &access))
                                    .await;
                            let encoded = match serde_json::to_string(&resp) {
                                Ok(s) if s.len() <= goat2_contracts::limits::HOST_FRAME_MAX_BYTES => s,
                                Ok(_) => serde_json::to_string(&PeerRpcResponse::err(
                                    resp.req_id,
                                    crate::api::ErrorCode::Internal,
                                    "payload_too_large",
                                    "Peer RPC response exceeded maximum frame size",
                                    false,
                                ))
                                .unwrap_or_default(),
                                Err(_) => return,
                            };
                            let _ = tokio::time::timeout(PEER_RPC_WRITE_TIMEOUT, tx.send(encoded)).await;
                        }).abort_handle();
                        in_flight.retain(|(h, _)| !h.is_finished());
                        // A person command already admitted must finish its local dedupe record even
                        // if this stream closes before the reply. Otherwise a same-key retry of a
                        // stop or answer could execute twice after an uncertain outcome.
                        if !is_mutating_ui_control {
                            in_flight.push((handle, capability));
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            changed = members.changed() => {
                if changed.is_err()
                    || (!app.access.peer_may(&peer.node_id, PeerCapability::RemoteDispatch)
                        && !app.access.peer_may(&peer.node_id, PeerCapability::ControlThreads))
                {
                    tracing::info!(node = %peer.node_id, "peer left the mesh: its rpc stream is closed");
                    break;
                }
                in_flight.retain(|(handle, cap)| {
                    if app.access.peer_may(&peer.node_id, *cap) {
                        true
                    } else {
                        handle.abort();
                        false
                    }
                });
            }
            _ = timer.tick() => {
                if last_seen.elapsed() >= app.options.ping_interval.saturating_mul(3) {
                    break;
                }
                if let Ok(ping) = serde_json::to_string(&HostFrame::Ping { at: crate::util::now_rfc3339() })
                    && out_tx.try_send(ping).is_err()
                {
                    break;
                }
            }
        }
    }
    for (h, _) in in_flight {
        h.abort();
    }
    writer.abort();
}

async fn upgrade_remote_update(
    State(app): State<PeerApp>,
    ConnectInfo(PeerAddr(peer)): ConnectInfo<PeerAddr>,
    ws: WebSocketUpgrade,
) -> Response {
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::RemoteUpdate)
    {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    let Some(coordinator) = app.host.remote_update() else {
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Some(machine) = app.host.this_machine() else {
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| remote_update_connection(socket, app, peer, machine, coordinator))
}

async fn remote_update_connection(
    socket: WebSocket,
    app: PeerApp,
    peer: Arc<Peer>,
    machine: goat2_contracts::MachineRef,
    coordinator: Arc<crate::remote_update::RemoteUpdateCoordinator>,
) {
    use crate::remote_update::RemoteUpdateCaller;
    use crate::remote_update_dispatch::{
        RemoteUpdateRequest, RemoteUpdateResponse, execute_remote_update_request,
    };

    let (mut sink, mut stream) = socket.split();
    // Subscribe before re-checking membership so revocation racing with upgrade cannot be missed.
    let mut members = app.access.members.subscribe();
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::RemoteUpdate)
    {
        let _ = tokio::time::timeout(PEER_RPC_WRITE_TIMEOUT, sink.close()).await;
        return;
    }
    let hello = HostFrame::MeshHello {
        hello: hello_for_host(app.host.as_ref()),
        machine,
    };
    let Ok(hello_text) = serde_json::to_string(&hello) else {
        let _ = tokio::time::timeout(PEER_RPC_WRITE_TIMEOUT, sink.close()).await;
        return;
    };
    if tokio::time::timeout(
        PEER_RPC_WRITE_TIMEOUT,
        sink.send(Message::Text(hello_text.into())),
    )
    .await
    .is_err()
    {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(1), sink.close()).await;
        return;
    }

    let executor = app.host.remote_update_executor();
    let mut last_seen = Instant::now();
    let mut timer = tokio::time::interval_at(
        tokio::time::Instant::now() + app.options.ping_interval,
        app.options.ping_interval,
    );

    loop {
        tokio::select! {
            incoming = stream.next() => {
                let Some(Ok(msg)) = incoming else { break };
                last_seen = Instant::now();
                match msg {
                    Message::Text(text) => {
                        if matches!(serde_json::from_str::<ClientFrame>(&text), Ok(ClientFrame::Pong { .. })) {
                            continue;
                        }
                        let has_cap = app.access.peer_may(&peer.node_id, PeerCapability::RemoteUpdate);
                        let is_self = peer.node_id == app.access.self_id;
                        let revoked = !has_cap && !is_self;
                        let caller = RemoteUpdateCaller::mesh_peer(
                            peer.node_id.clone(),
                            has_cap,
                            is_self,
                            false,
                            revoked,
                        );
                        let resp = match serde_json::from_str::<RemoteUpdateRequest>(&text) {
                            Ok(req) => {
                                execute_remote_update_request(
                                    &coordinator,
                                    Arc::clone(&executor),
                                    &caller,
                                    req,
                                )
                                .await
                            }
                            Err(err) => RemoteUpdateResponse::err(
                                None,
                                crate::api::ErrorCode::InvalidRequest,
                                "invalid_request",
                                format!("invalid peer remote update request: {err}"),
                            ),
                        };
                        let Ok(encoded) = serde_json::to_string(&resp) else {
                            break;
                        };
                        if tokio::time::timeout(
                            PEER_RPC_WRITE_TIMEOUT,
                            sink.send(Message::Text(encoded.into())),
                        )
                        .await
                        .is_err()
                        {
                            break;
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            changed = members.changed() => {
                if changed.is_err() || !app.access.peer_may(&peer.node_id, PeerCapability::RemoteUpdate) {
                    tracing::info!(node = %peer.node_id, "peer lost remote_update access: closing stream");
                    break;
                }
            }
            _ = timer.tick() => {
                if last_seen.elapsed() >= app.options.ping_interval.saturating_mul(3) {
                    break;
                }
                if let Ok(ping) = serde_json::to_string(&HostFrame::Ping { at: crate::util::now_rfc3339() })
                    && tokio::time::timeout(
                        PEER_RPC_WRITE_TIMEOUT,
                        sink.send(Message::Text(ping.into())),
                    )
                    .await
                    .is_err()
                {
                    break;
                }
            }
        }
    }
    let _ = tokio::time::timeout(std::time::Duration::from_secs(1), sink.close()).await;
}

async fn upgrade_mux(
    State(app): State<PeerApp>,
    ConnectInfo(PeerAddr(peer)): ConnectInfo<PeerAddr>,
    ws: WebSocketUpgrade,
) -> Response {
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::ReadHostStatus)
    {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    let Some(machine) = app.host.this_machine() else {
        tracing::warn!(
            node = %peer.node_id,
            "peer mux refused: this host's machine id is not known yet"
        );
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| mux_connection(socket, app, peer, machine))
}

/// Maximum time a `/mesh/mux` socket write may block before closing the stalled peer stream.
const PEER_MUX_WRITE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

async fn mux_connection(
    socket: WebSocket,
    app: PeerApp,
    peer: Arc<Peer>,
    machine: goat2_contracts::MachineRef,
) {
    let (mut sink, mut stream) = socket.split();
    // Subscribe BEFORE checking membership so a revocation between upgrade and hello cannot be missed.
    let mut members = app.access.members.subscribe();
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::ReadHostStatus)
    {
        let _ = tokio::time::timeout(PEER_MUX_WRITE_TIMEOUT, sink.close()).await;
        return;
    }
    let hello = HostFrame::MeshHello {
        hello: this_hello(),
        machine: machine.clone(),
    };
    let Ok(hello_text) = serde_json::to_string(&hello) else {
        let _ = tokio::time::timeout(PEER_MUX_WRITE_TIMEOUT, sink.close()).await;
        return;
    };

    let (out_tx, mut out_rx) = mpsc::channel::<String>(MAX_PEER_MUX_IN_FLIGHT * 2 + 2);
    if out_tx.try_send(hello_text).is_err() {
        return;
    }
    let (writer_done_tx, mut writer_done_rx) = tokio::sync::oneshot::channel::<()>();
    let writer = tokio::spawn(async move {
        while let Some(text) = out_rx.recv().await {
            match tokio::time::timeout(
                PEER_MUX_WRITE_TIMEOUT,
                sink.send(Message::Text(text.into())),
            )
            .await
            {
                Ok(Ok(())) => {}
                Ok(Err(_)) | Err(_) => break,
            }
        }
        let _ = tokio::time::timeout(std::time::Duration::from_secs(1), sink.close()).await;
        let _ = writer_done_tx.send(());
    });

    let sem = Arc::new(tokio::sync::Semaphore::new(MAX_PEER_MUX_IN_FLIGHT));
    let mut last_seen = Instant::now();
    let mut timer = tokio::time::interval_at(
        tokio::time::Instant::now() + app.options.ping_interval,
        app.options.ping_interval,
    );
    let mut in_flight = Vec::<tokio::task::AbortHandle>::new();

    loop {
        tokio::select! {
            _ = &mut writer_done_rx => break,
            incoming = stream.next() => {
                let Some(Ok(msg)) = incoming else { break };
                last_seen = Instant::now();
                match msg {
                    Message::Text(text) => {
                        if matches!(serde_json::from_str::<ClientFrame>(&text), Ok(ClientFrame::Pong { .. })) {
                            continue;
                        }
                        let req = match serde_json::from_str::<PeerMuxRequest>(&text) {
                            Ok(req) if !req.req_id.trim().is_empty() && req.req_id.len() <= 256 => req,
                            _ => {
                                let resp = PeerMuxResponse {
                                    req_id: String::new(),
                                    ok: false,
                                    status: None,
                                    error: Some("Invalid peer mux request".to_owned()),
                                };
                                if let Ok(encoded) = serde_json::to_string(&resp)
                                    && out_tx.try_send(encoded).is_err()
                                {
                                    break;
                                }
                                continue;
                            }
                        };
                        // Re-check ReadHostStatus per frame so a request read in the same select!
                        // poll as a revocation or role demotion is never dispatched.
                        if !app
                            .access
                            .peer_may(&peer.node_id, PeerCapability::ReadHostStatus)
                        {
                            tracing::info!(
                                node = %peer.node_id,
                                "peer lost host_status access before mux frame dispatch: closing mux stream"
                            );
                            break;
                        }
                        let Ok(permit) = sem.clone().try_acquire_owned() else {
                            let resp = PeerMuxResponse {
                                req_id: req.req_id,
                                ok: false,
                                status: None,
                                error: Some("Too many in-flight peer mux requests on this stream".to_owned()),
                            };
                            if let Ok(encoded) = serde_json::to_string(&resp)
                                && out_tx.try_send(encoded).is_err()
                            {
                                break;
                            }
                            continue;
                        };
                        let host = app.host.clone();
                        let access = app.access.clone();
                        let machine = machine.clone();
                        let tx = out_tx.clone();
                        let handle = tokio::spawn(async move {
                            let _permit = permit;
                            let resp = match req.op {
                                PeerMuxOp::HostStatus => PeerMuxResponse {
                                    req_id: req.req_id,
                                    ok: true,
                                    status: Some(build_peer_host_status_with_telemetry(
                                        host.as_ref(),
                                        machine,
                                        access.reported_drain_state(),
                                        None,
                                    )),
                                    error: None,
                                },
                                PeerMuxOp::Ping => PeerMuxResponse {
                                    req_id: req.req_id,
                                    ok: true,
                                    status: None,
                                    error: None,
                                },
                            };
                            let encoded = match serde_json::to_string(&resp) {
                                Ok(s) if s.len() <= goat2_contracts::limits::HOST_FRAME_MAX_BYTES => s,
                                Ok(_) => serde_json::to_string(&PeerMuxResponse {
                                    req_id: resp.req_id,
                                    ok: false,
                                    status: None,
                                    error: Some("Peer mux response exceeded maximum frame size".to_owned()),
                                })
                                .unwrap_or_default(),
                                Err(_) => return,
                            };
                            let _ = tokio::time::timeout(PEER_MUX_WRITE_TIMEOUT, tx.send(encoded)).await;
                        })
                        .abort_handle();
                        in_flight.retain(|h| !h.is_finished());
                        in_flight.push(handle);
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            changed = members.changed() => {
                if changed.is_err() || !app.access.peer_may(&peer.node_id, PeerCapability::ReadHostStatus) {
                    tracing::info!(node = %peer.node_id, "peer left the mesh: its mux stream is closed");
                    break;
                }
            }
            _ = timer.tick() => {
                if last_seen.elapsed() >= app.options.ping_interval.saturating_mul(3) {
                    break;
                }
                if let Ok(ping) = serde_json::to_string(&HostFrame::Ping { at: crate::util::now_rfc3339() })
                    && out_tx.try_send(ping).is_err()
                {
                    break;
                }
            }
        }
    }
    for h in in_flight {
        h.abort();
    }
    writer.abort();
}

/// Maximum time a `/mesh/search` peer stream may remain open waiting for one request/reply cycle.
const PEER_SEARCH_SERVER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

async fn upgrade_search(
    State(app): State<PeerApp>,
    ConnectInfo(PeerAddr(peer)): ConnectInfo<PeerAddr>,
    ws: WebSocketUpgrade,
) -> Response {
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::SearchThreads)
    {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    let Some(machine) = app.host.this_machine() else {
        tracing::warn!(
            node = %peer.node_id,
            "peer search refused: this host's machine id is not known yet"
        );
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Some(index) = app.host.search_index() else {
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| search_connection(socket, app, peer, machine, index))
}

async fn wait_search_revoked(
    access: &PeerAccess,
    node_id: &str,
    members: &mut watch::Receiver<BTreeSet<String>>,
) {
    loop {
        if !access.peer_may(node_id, PeerCapability::SearchThreads) {
            return;
        }
        if members.changed().await.is_err() {
            return;
        }
    }
}

async fn search_connection(
    mut socket: WebSocket,
    app: PeerApp,
    peer: Arc<Peer>,
    machine: goat2_contracts::MachineRef,
    index: Arc<crate::search::SearchIndex>,
) {
    use crate::search::federated::{PeerSearchRequest, PeerSearchResponse};

    let mut members = app.access.members.subscribe();
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::SearchThreads)
    {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(1), socket.close()).await;
        return;
    }

    let deadline = tokio::time::Instant::now() + PEER_SEARCH_SERVER_TIMEOUT;
    let hello = HostFrame::MeshHello {
        hello: this_hello(),
        machine: machine.clone(),
    };
    let Ok(hello_text) = serde_json::to_string(&hello) else {
        let _ = socket.close().await;
        return;
    };

    let exchange = async {
        socket.send(Message::Text(hello_text.into())).await?;

        let req_text = loop {
            match socket.recv().await {
                Some(Ok(Message::Text(text))) => break text,
                Some(Ok(Message::Ping(payload))) => {
                    let _ = socket.send(Message::Pong(payload)).await;
                }
                Some(Ok(Message::Pong(_))) => continue,
                Some(Ok(Message::Close(_))) | None => return Ok::<(), axum::Error>(()),
                Some(Ok(_)) => continue,
                Some(Err(err)) => return Err(err),
            }
        };

        let response = match serde_json::from_str::<PeerSearchRequest>(&req_text) {
            Ok(wire_req) => match wire_req.into_local_request() {
                Ok(local_req) => {
                    // Anti-loop invariant: peer search ALWAYS queries the local index only,
                    // never fanning out to other peers, and is bounded by the shared search
                    // concurrency gate (`SEARCHES_IN_FLIGHT`) so peers cannot flood blocking threads.
                    match app.search_gate.admit() {
                        Some(admitted) => match admitted.slot().await {
                            Some(_permit) => {
                                match crate::search::run_search(index, local_req).await {
                                    Ok(results) => PeerSearchResponse::ok(machine.clone(), results),
                                    Err(err) => {
                                        tracing::warn!(
                                            node = %peer.node_id,
                                            %err,
                                            "peer local search failed"
                                        );
                                        PeerSearchResponse::err(
                                            Some(machine.clone()),
                                            "local thread search failed",
                                        )
                                    }
                                }
                            }
                            None => PeerSearchResponse::err(
                                Some(machine.clone()),
                                "peer search unavailable",
                            ),
                        },
                        None => PeerSearchResponse::err(
                            Some(machine.clone()),
                            "too many peer searches in flight; try again",
                        ),
                    }
                }
                Err(reason) => PeerSearchResponse::err(Some(machine.clone()), reason),
            },
            Err(_) => PeerSearchResponse::err(Some(machine.clone()), "invalid search request"),
        };

        let payload_text = match serde_json::to_string(&response) {
            Ok(text) if text.len() <= goat2_contracts::limits::HOST_FRAME_MAX_BYTES => text,
            Ok(_) => {
                tracing::warn!(
                    node = %peer.node_id,
                    "peer search payload exceeded host frame cap"
                );
                serde_json::to_string(&PeerSearchResponse::err(
                    Some(machine),
                    "search response exceeded maximum frame size",
                ))
                .unwrap_or_default()
            }
            Err(_) => return Ok(()),
        };

        socket.send(Message::Text(payload_text.into())).await?;
        let _ = socket.close().await;
        Ok(())
    };

    tokio::select! {
        _ = tokio::time::timeout_at(deadline, exchange) => {}
        () = wait_search_revoked(&app.access, &peer.node_id, &mut members) => {
            tracing::info!(node = %peer.node_id, "peer lost search_threads access mid-query: closing stream");
            let _ = tokio::time::timeout(std::time::Duration::from_secs(1), socket.close()).await;
        }
    }
}

#[cfg(test)]
mod peer_terminal_gate_tests {
    use super::*;

    #[test]
    fn peer_terminal_input_gate_stops_on_overflow_and_resumes_only_after_drain() {
        let (tx, mut rx) = mpsc::channel::<PeerTerminalInput>(2);
        let mut gate = PeerTerminalInputGate::new(tx);

        assert_eq!(
            gate.enqueue(PeerTerminalInput::Write {
                terminal_id: "t1".into(),
                data: b"part1".to_vec(),
            }),
            PeerEnqueueOutcome::Enqueued
        );
        assert_eq!(
            gate.enqueue(PeerTerminalInput::Write {
                terminal_id: "t1".into(),
                data: b"part2".to_vec(),
            }),
            PeerEnqueueOutcome::Enqueued
        );
        // 3rd frame overflows: latches stopped state and triggers one INPUT_OVERFLOW notice.
        assert_eq!(
            gate.enqueue(PeerTerminalInput::Write {
                terminal_id: "t1".into(),
                data: b"part3".to_vec(),
            }),
            PeerEnqueueOutcome::Overflowed
        );

        // Even if one slot frees up, trailing newline MUST remain suppressed (never partial paste!).
        let _ = rx.try_recv().unwrap();
        assert_eq!(
            gate.enqueue(PeerTerminalInput::Write {
                terminal_id: "t1".into(),
                data: b"\n".to_vec(),
            }),
            PeerEnqueueOutcome::Suppressed
        );

        // Resubscribe before full drain marks resume pending; still suppressed until fully drained.
        gate.resume_input("t1");
        assert_eq!(
            gate.enqueue(PeerTerminalInput::Write {
                terminal_id: "t1".into(),
                data: b"still-blocked".to_vec(),
            }),
            PeerEnqueueOutcome::Suppressed
        );

        // Once completely drained, the next input after resume_input succeeds.
        let _ = rx.try_recv().unwrap();
        assert!(gate.drained());
        assert_eq!(
            gate.enqueue(PeerTerminalInput::Write {
                terminal_id: "t1".into(),
                data: b"fresh-cmd\n".to_vec(),
            }),
            PeerEnqueueOutcome::Enqueued
        );
    }
}
