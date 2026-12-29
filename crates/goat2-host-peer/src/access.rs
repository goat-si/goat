//! The peer gate: [PeerAccess] decides fail-closed which mesh member may use which
//! [PeerCapability], by membership, per-member [PeerRole], explicit revocation and the local host's
//! [DrainState], and wakes open peer streams when any of that changes. Moved out of goat2-host's
//! `ws/peer.rs` (PART_HOT Wave 2 W2-boot); goat2-host re-exports it at `goat2_host::ws::peer`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use goat2_fleet::admission::DrainState;
use tokio::sync::watch;

use crate::peer::{PeerCapability, PeerRole};

/// The host's authoritative local cordon/drain state, as [PeerAccess] reads it once bound
/// ([PeerAccess::bind_drain_registry]). goat2-host implements it for
/// `control::machine::MachineDrainRegistry`; these are the three calls the gate makes.
pub trait DrainSource: std::fmt::Debug + Send + Sync {
    /// The current [DrainState] of `node_id` (failing closed to [DrainState::Cordoned] when the
    /// backing store is corrupt).
    fn state(&self, node_id: &str) -> DrainState;
    /// Registers a callback run after every drain-state change; returns its listener id.
    fn add_change_listener(&self, listener: Arc<dyn Fn() + Send + Sync>) -> u64;
    /// Removes a listener added by [Self::add_change_listener].
    fn remove_change_listener(&self, id: u64);
}

#[derive(Debug)]
struct BoundDrainRegistry {
    registry: Arc<dyn DrainSource>,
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
    /// Only set while the Pen service has a current snapshot. Other RPCs keep
    /// their existing grace period across a watch reconnect.
    fleet_hub_mesh: Option<String>,
    roles: BTreeMap<String, PeerRole>,
    revoked: BTreeSet<String>,
    #[cfg(any(test, feature = "test-support"))]
    denied_capabilities: Vec<(String, PeerCapability)>,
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
    /// [DrainSource] for `local_device_id`.
    ///
    /// Once bound, [Self::drain_state] and `/mesh/host_status` read local cordon/drain status
    /// directly from `registry` (failing closed to [DrainState::Cordoned] if the registry store is
    /// corrupt), and any state change in `registry` wakes status watchers immediately while keeping
    /// open `/mesh/rpc` streams alive for running work (new placements are gated per-launch).
    pub fn bind_drain_registry(&self, registry: Arc<dyn DrainSource>, local_device_id: String) {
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

    /// This host's own node id (never a peer of itself).
    pub fn self_id(&self) -> &str {
        &self.self_id
    }

    /// A receiver woken on every membership or policy change, for an open peer stream to
    /// re-check [Self::peer_may]. Read-only: only this gate's own methods change membership, and
    /// they always wake subscribers.
    pub fn subscribe_members(&self) -> watch::Receiver<BTreeSet<String>> {
        self.members.subscribe()
    }

    /// The Pen watch owner clears this immediately on a gap, including during reconnect.
    pub fn set_fleet_hub_mesh(&self, mesh: Option<&str>) {
        let mesh = mesh.filter(|s| !s.is_empty() && s.trim() == *s);
        let mut policy = self.policy.lock().unwrap_or_else(|p| p.into_inner());
        if policy.fleet_hub_mesh.as_deref() != mesh {
            policy.fleet_hub_mesh = mesh.map(str::to_owned);
            drop(policy);
            self.members.send_modify(|_| {});
        }
    }

    /// Both directions require the complete desktop policy on the current mesh.
    /// The caller must also check the live device binding and daemon scope.
    pub fn fleet_hub_mesh(&self, node: &str) -> Option<String> {
        if node.is_empty()
            || self.self_id.is_empty()
            || self.member_role(node) != Some(PeerRole::Peer)
            || self.drain_state() != DrainState::Active
            || ![
                PeerCapability::ControlRaft,
                PeerCapability::ManageSettings,
                PeerCapability::ControlThreads,
                PeerCapability::MemorySync,
            ]
            .into_iter()
            .all(|cap| self.peer_may(node, cap))
        {
            return None;
        }
        self.policy.lock().ok()?.fleet_hub_mesh.clone()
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
        self.set_fleet_hub_mesh(None);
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

    /// Test-only hook: deny one specific [PeerCapability] for `node_id` without revoking other
    /// capabilities (e.g. removing `ControlThreads` while keeping `ManageSettings` active on a
    /// shared `/mesh/panel_stream`) and wake all open peer streams immediately.
    #[cfg(any(test, feature = "test-support"))]
    pub fn deny_capability_for_test(&self, node_id: impl Into<String>, capability: PeerCapability) {
        let node_id = node_id.into();
        let changed = {
            let mut policy = self.policy.lock().unwrap_or_else(|p| p.into_inner());
            if policy
                .denied_capabilities
                .iter()
                .any(|(n, c)| n == &node_id && *c == capability)
            {
                false
            } else {
                policy.denied_capabilities.push((node_id, capability));
                true
            }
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
    /// [DrainSource]). Non-active states are advertised on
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
    /// [DrainSource] or explicitly configured via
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
    /// [DrainSource] as the single source of truth (failing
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
            #[cfg(any(test, feature = "test-support"))]
            if policy
                .denied_capabilities
                .iter()
                .any(|(n, c)| n == node_id && *c == capability)
            {
                return false;
            }
            policy.roles.get(node_id).copied().unwrap_or(PeerRole::Peer)
        };
        // Note: cordon/drain state does NOT revoke stream-level `RemoteDispatch` so open `/mesh/rpc`
        // streams keep serving in-flight `SendThread`/`ReadThread`/`StatusThread` and idempotent
        // receipt replays. New placements are gated fail-closed in `handle_remote_launch`.
        match (role, capability) {
            (PeerRole::Phone, _) => false,
            // Remote updates, thread deletion/archive (D-2026-12-03-B), and settings management
            // (since a binary path decides what executables this machine runs) are full-peer only,
            // failing closed for every narrower role.
            (
                PeerRole::Peer,
                PeerCapability::RemoteUpdate
                | PeerCapability::ManageThreads
                | PeerCapability::ManageSettings
                | PeerCapability::ExecuteRemoteMcp,
            ) => true,
            (
                PeerRole::Voter | PeerRole::Worker,
                PeerCapability::RemoteUpdate
                | PeerCapability::ManageThreads
                | PeerCapability::ManageSettings
                | PeerCapability::ExecuteRemoteMcp,
            ) => false,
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

/// Required [PeerCapability] for one `/mesh/rpc` request body.
///
/// Exhaustive match (no wildcard arm) so any new [crate::rpc::PeerRpcBody] variant must be
/// explicitly classified and cannot silently fall through to [PeerCapability::RemoteDispatch].
pub fn required_peer_rpc_capability(body: &crate::rpc::PeerRpcBody) -> PeerCapability {
    use crate::rpc::PeerRpcBody;
    match body {
        // Person-origin UI thread launch, picker discovery, ref listing, control, panels,
        // attachments, and assets: owner-trusted full peers only (never Worker).
        PeerRpcBody::UiNewThreadOptions {}
        | PeerRpcBody::UiListRefs { .. }
        | PeerRpcBody::UiStartThread { .. }
        | PeerRpcBody::UiThreadControl { .. }
        | PeerRpcBody::UiThreadPanel { .. }
        | PeerRpcBody::UiAttachmentOffer { .. }
        | PeerRpcBody::UiAttachmentChunk { .. }
        | PeerRpcBody::UiAssetOpen { .. }
        | PeerRpcBody::UiAssetRead { .. }
        // A person's Add project on this machine (lane RP): the same trust as starting a thread here.
        | PeerRpcBody::UiProjects { .. }
        | PeerRpcBody::UiArtifactRead { .. }
        // Names of saved Vault items and sealed sends: the trust of a person's control from another machine.
        | PeerRpcBody::VaultPeer { .. }
        // A provider install or sign-in on this machine for a person on another one: the same
        // trust as starting a thread here.
        | PeerRpcBody::UiProviderFlow { .. }
        // Bound v2 sealed secret delivery for remote provider credentials or MCP env secrets:
        // full peer with thread-control trust only, plus Pen Lock verified by the handler.
        | PeerRpcBody::OpenProviderSecret { .. }
        | PeerRpcBody::AnswerProviderSecret { .. }
        // An agent driving this machine's desktop apps (`screen.app({ host })`): the trust of a person's
        // live control from another machine, never a worker's; the owner also checks remoteLiveAccess.desktop.
        | PeerRpcBody::RemoteApp { .. } => PeerCapability::ControlThreads,
        // Another desktop of the Pool replaces this machine's replica of the Pool's main bot: the
        // trust of starting a thread here, never a worker's (the handler also checks the Pool fence).
        PeerRpcBody::PoolReplicaPush { .. } => PeerCapability::ControlThreads,
        // The stream and the host handler additionally require the full Hub policy.
        PeerRpcBody::FleetHub { .. } => PeerCapability::ManageSettings,
        // An agent driving this machine's simulator or emulator (`screen.phone({ host })`, S6):
        // owner-trusted full peers only, never a worker, voter or phone; the handler also asks for
        // remote dispatch and this machine's remote live access.
        PeerRpcBody::PhoneCall { .. } => PeerCapability::ControlThreads,
        // It stops and restarts threads here, so it needs what controlling them needs.
        PeerRpcBody::UiPatchProviderAccounts {
            edit: goat2_contracts::ProviderAccountEdit::MoveThreads { .. },
            ..
        } => PeerCapability::ControlThreads,
        // Machine-scoped settings and provider configuration: owner-trusted full peers only.
        PeerRpcBody::UiSettings { .. }
        | PeerRpcBody::UiPatchProviderInstance { .. }
        | PeerRpcBody::UiPatchProviderAccounts { .. } => PeerCapability::ManageSettings,
        // Another machine sets this machine's own cordon/drain state (#4438): owner-trusted full
        // peers only, the same trust as changing this machine's settings.
        PeerRpcBody::MachineDrain { .. } => PeerCapability::ManageSettings,
        // The hub retiring this machine plans or runs its teardown, or asks it to forget a retired machine
        // (#4437): owner-trusted full peers only.
        PeerRpcBody::MachineDecommission { .. } | PeerRpcBody::MachineForget { .. } => {
            PeerCapability::ManageSettings
        }
        // Fleet maintenance from this machine's OpenCodex Home, and another machine's Update dialog reading and
        // applying this machine's updates: owner-trusted full peers only.
        PeerRpcBody::OpencodexChildSync { .. }
        // The Home attaching this machine's OpenCodex Child link: the same full-peer trust; the handler also requires
        // a bound Pen member and binds the forward to that member alone.
        | PeerRpcBody::OpencodexChildLink { .. }
        | PeerRpcBody::FleetUpdateReport { .. }
        | PeerRpcBody::FleetUpdateApply { .. } => PeerCapability::RemoteUpdate,
        // Agent-origin remote dispatch operations.
        PeerRpcBody::LaunchThread { .. }
        | PeerRpcBody::SendThread { .. }
        | PeerRpcBody::AgentAttachmentPrepare { .. }
        | PeerRpcBody::AgentAttachmentOffer { .. }
        | PeerRpcBody::AgentAttachmentChunk { .. }
        | PeerRpcBody::ArtifactOpen { .. }
        | PeerRpcBody::ArtifactRead { .. }
        | PeerRpcBody::ArtifactPutBegin { .. }
        | PeerRpcBody::ArtifactPutChunk { .. }
        | PeerRpcBody::ReadThread { .. }
        | PeerRpcBody::ReadThreadOptions { .. }
        | PeerRpcBody::ListThreads { .. }
        | PeerRpcBody::StatusThread { .. }
        | PeerRpcBody::WaitThread { .. }
        | PeerRpcBody::StopThread { .. }
        | PeerRpcBody::ForceStopThread { .. }
        | PeerRpcBody::CancelThread { .. }
        | PeerRpcBody::InterruptThread { .. }
        | PeerRpcBody::OrganizeThread { .. }
        | PeerRpcBody::ResendThread { .. }
        // A thread's queue and this machine's projects: stream trust of agent dispatch; the handler
        // asks RemoteThreads (full peer) for anything beyond the caller's own launches.
        | PeerRpcBody::QueueRead { .. }
        | PeerRpcBody::QueueWrite { .. }
        | PeerRpcBody::ProjectRead { .. }
        // A thread's diff, files, worktree and pull requests, and this machine's schedules: the
        // handler asks RemoteThreads beyond the caller's own launches (schedules: always).
        | PeerRpcBody::SurfaceRead { .. }
        | PeerRpcBody::SurfaceWrite { .. }
        | PeerRpcBody::DecisionList { .. }
        | PeerRpcBody::DecisionRead { .. }
        | PeerRpcBody::DecisionAnswer { .. }
        // An agent reading this machine's redacted diagnostics: the trust of starting a thread
        // here, which can already run any command on this machine.
        | PeerRpcBody::HostDiagnostics { .. }
        | PeerRpcBody::DeliverOriginReport { .. } => PeerCapability::RemoteDispatch,
        // Board calls of a thread this machine launched on the asker, and wakes of this machine's
        // threads that the asker launched: the trust of agent dispatch. The handler also checks the
        // dispatch ledger or launch binding, and the board checks its own membership.
        PeerRpcBody::BoardCall { .. } | PeerRpcBody::BoardPushWake { .. } => {
            PeerCapability::RemoteDispatch
        }
        // A machine this one dispatched to asks it to confirm its own brain fence (#6312): the
        // trust of agent dispatch, the same as that machine's origin reports back to this one.
        PeerRpcBody::BrainFenceConfirm { .. } => PeerCapability::RemoteDispatch,
        PeerRpcBody::PackHandoff { .. } => PeerCapability::RemoteThreads,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpc::{PeerRpcBody, UiListRefsRequest};
    use goat2_contracts::RuntimeMode;
    use serde_json::json;

    #[test]
    fn ui_start_options_and_list_refs_require_control_threads_and_deny_workers() {
        let access = PeerAccess::new("self-node");
        access.set_members(BTreeSet::from([
            "self-node".to_owned(),
            "peer-node".to_owned(),
            "worker-node".to_owned(),
            "voter-node".to_owned(),
            "phone-node".to_owned(),
        ]));
        access.set_member_role("peer-node", PeerRole::Peer);
        access.set_member_role("worker-node", PeerRole::Worker);
        access.set_member_role("voter-node", PeerRole::Voter);
        access.set_member_role("phone-node", PeerRole::Phone);

        let bodies = [
            PeerRpcBody::UiNewThreadOptions {},
            PeerRpcBody::UiListRefs {
                request: UiListRefsRequest {
                    cwd: "/tmp/repo".into(),
                    query: None,
                    cursor: None,
                    include_matching_remote_refs: false,
                    ref_kind: None,
                    limit: None,
                },
            },
            PeerRpcBody::UiStartThread {
                request: serde_json::from_value(json!({
                    "clientRequestId": "cid-1", "title": "Escalation",
                    "modelSelection": {"instanceId": "codex", "model": "default"},
                    "runtimeMode": "full-access", "cwd": "/tmp", "text": "hi"
                }))
                .unwrap(),
            },
            // Lane RP: a person's Add project on this machine.
            PeerRpcBody::UiProjects {
                frame: Box::new(
                    serde_json::from_value(serde_json::json!({
                        "type": "open_project_folder", "reqId": "r", "clientRequestId": "c",
                        "workspaceRoot": "/tmp/app"
                    }))
                    .unwrap(),
                ),
            },
        ];
        assert!(
            crate::peer::MESH_CAPABILITIES.contains(&crate::peer::MESH_CAP_UI_REMOTE_ADD_PROJECT)
        );

        for body in &bodies {
            let cap = required_peer_rpc_capability(body);
            assert_eq!(cap, PeerCapability::ControlThreads);
            assert!(access.peer_may("peer-node", cap));
            assert!(!access.peer_may("worker-node", cap));
            assert!(!access.peer_may("voter-node", cap));
            assert!(!access.peer_may("phone-node", cap));
            assert!(!access.peer_may("stranger-node", cap));
        }

        // Settings and child sync map to ManageSettings / RemoteUpdate, also denied to workers.
        assert_eq!(
            required_peer_rpc_capability(&PeerRpcBody::OpencodexChildSync {
                link_id: "l1".into(),
            }),
            PeerCapability::RemoteUpdate
        );
        // The OpenCodex Child link: full peers only, never a worker, voter or phone.
        let link = PeerRpcBody::OpencodexChildLink {
            request: serde_json::from_value(json!({"action": "status"})).unwrap(),
        };
        assert_eq!(
            required_peer_rpc_capability(&link),
            PeerCapability::RemoteUpdate
        );
        assert!(access.peer_may("peer-node", PeerCapability::RemoteUpdate));
        for denied in ["worker-node", "voter-node", "phone-node", "stranger-node"] {
            assert!(
                !access.peer_may(denied, PeerCapability::RemoteUpdate),
                "{denied}"
            );
        }
        // #4264: another machine reads this machine's updates only as a full peer.
        assert_eq!(
            required_peer_rpc_capability(&PeerRpcBody::FleetUpdateReport {
                fleet: false,
                force: false,
                include_runtimes: true,
            }),
            PeerCapability::RemoteUpdate
        );
        // #4438: another machine drains or cordons this machine only as a full peer.
        for action in [
            crate::rpc::MachineDrainAction::Read,
            crate::rpc::MachineDrainAction::Cordon,
            crate::rpc::MachineDrainAction::Uncordon,
            crate::rpc::MachineDrainAction::Drain,
            crate::rpc::MachineDrainAction::CompleteDrain,
        ] {
            assert_eq!(
                required_peer_rpc_capability(&PeerRpcBody::MachineDrain {
                    action,
                    if_fence: None
                }),
                PeerCapability::ManageSettings
            );
        }
        // #4437: only a full peer plans or runs this machine's decommission, or makes it forget a machine.
        for step in [
            crate::rpc::MachineDecommissionStep::Plan,
            crate::rpc::MachineDecommissionStep::Finalize,
        ] {
            assert_eq!(
                required_peer_rpc_capability(&PeerRpcBody::MachineDecommission {
                    step,
                    confirm_device_id: "cc-11".into(),
                    request: Default::default(),
                }),
                PeerCapability::ManageSettings
            );
        }
        assert_eq!(
            required_peer_rpc_capability(&PeerRpcBody::MachineForget {
                device_id: "cc-11".into()
            }),
            PeerCapability::ManageSettings
        );
        // Another machine applies this machine's updates only as a full peer.
        assert_eq!(
            required_peer_rpc_capability(&PeerRpcBody::FleetUpdateApply {
                fleet: false,
                server_ids: vec!["local:server".into()],
                runtime_ids: Vec::new(),
                force: false,
            }),
            PeerCapability::RemoteUpdate
        );
        assert!(!access.peer_may("worker-node", PeerCapability::RemoteUpdate));
        assert!(!access.peer_may("worker-node", PeerCapability::ManageSettings));
        assert!(!access.peer_may("worker-node", PeerCapability::ManageThreads));
    }

    /// An agent's read of this machine's diagnostics has the trust of starting a thread here, and
    /// is a read (no brain fence).
    #[test]
    fn remote_diagnostics_needs_remote_dispatch_and_is_not_an_agent_write() {
        let body = PeerRpcBody::HostDiagnostics {
            caller_thread_id: goat2_contracts::ThreadId::new("t".to_owned()),
            include_logs: None,
            log_limit: Some(5),
            min_log_level: Some("warn".into()),
            log_category: None,
        };
        assert_eq!(
            required_peer_rpc_capability(&body),
            PeerCapability::RemoteDispatch
        );
        assert!(!body.is_agent_write());
        let wire = serde_json::to_value(&body).unwrap();
        assert_eq!(wire["op"], "host_diagnostics");
        assert_eq!(wire["minLogLevel"], "warn");
        let back: PeerRpcBody = serde_json::from_value(wire).unwrap();
        assert!(matches!(
            back,
            PeerRpcBody::HostDiagnostics {
                log_limit: Some(5),
                ..
            }
        ));
    }

    /// Owner directive 2026-12-09: the stop, interrupt, queue and project operations of another
    /// machine's agent. Old-shape stop and interrupt frames (an older sender) still decode, the new
    /// fields are not written when unset (an older owner decodes with deny_unknown_fields), the new
    /// operations need RemoteDispatch on the stream (never a voter or phone), and only queue writes
    /// carry the brain fence.
    #[test]
    fn symmetric_remote_ops_keep_old_frames_and_need_remote_dispatch() {
        let old_stop = json!({"op":"stop_thread","callerThreadId":"c","threadId":"t"});
        let old_interrupt = json!({"op":"interrupt_thread","callerThreadId":"c","threadId":"t","runId":"r","ceiling":"auto"});
        for frame in [old_stop.clone(), old_interrupt.clone()] {
            let body: PeerRpcBody = serde_json::from_value(frame.clone()).unwrap();
            assert_eq!(
                serde_json::to_value(&body).unwrap(),
                frame,
                "round trip unchanged"
            );
        }
        let unset = PeerRpcBody::InterruptThread {
            caller_thread_id: goat2_contracts::ThreadId::new("c".to_owned()),
            thread_id: goat2_contracts::ThreadId::new("t".to_owned()),
            run_id: None,
            reason: None,
            ceiling: None,
            caller_runtime_mode: None,
        };
        let wire = serde_json::to_value(&unset).unwrap();
        assert!(
            wire.get("runId").is_none() && wire.get("callerRuntimeMode").is_none(),
            "{wire}"
        );
        let access = PeerAccess::new("self-node");
        access.set_members(BTreeSet::from(
            [
                "self-node",
                "peer-node",
                "worker-node",
                "voter-node",
                "phone-node",
            ]
            .map(str::to_owned),
        ));
        access.set_member_role("worker-node", PeerRole::Worker);
        access.set_member_role("voter-node", PeerRole::Voter);
        access.set_member_role("phone-node", PeerRole::Phone);
        let c = || goat2_contracts::ThreadId::new("c".to_owned());
        let bodies = [
            (
                PeerRpcBody::QueueRead {
                    caller_thread_id: c(),
                    path: "queue.list".into(),
                    args: json!({}),
                },
                false,
            ),
            (
                PeerRpcBody::QueueWrite {
                    caller_thread_id: c(),
                    caller_runtime_mode: RuntimeMode::FullAccess,
                    path: "queue.cancel".into(),
                    args: json!({}),
                },
                true,
            ),
            (
                PeerRpcBody::ProjectRead {
                    caller_thread_id: c(),
                    path: "project.list".into(),
                    args: json!({}),
                },
                false,
            ),
            (
                PeerRpcBody::SurfaceRead {
                    caller_thread_id: c(),
                    path: "thread.diff".into(),
                    args: json!({"threadId": "t"}),
                },
                false,
            ),
            (
                PeerRpcBody::SurfaceWrite {
                    caller_thread_id: c(),
                    caller_runtime_mode: RuntimeMode::AutoAcceptEdits,
                    path: "schedule.delete".into(),
                    args: json!({"scheduledTaskId": "s"}),
                },
                true,
            ),
        ];
        for (body, write) in bodies {
            assert_eq!(body.is_agent_write(), write, "{body:?}");
            let needed = required_peer_rpc_capability(&body);
            assert_eq!(needed, PeerCapability::RemoteDispatch);
            assert!(access.peer_may("peer-node", needed));
            assert!(
                access.peer_may("worker-node", needed),
                "workers dispatch; the handler narrows them"
            );
            assert!(!access.peer_may("voter-node", needed));
            assert!(!access.peer_may("phone-node", needed));
            let back: PeerRpcBody =
                serde_json::from_value(serde_json::to_value(&body).unwrap()).unwrap();
            assert_eq!(back.is_agent_write(), write);
        }
        assert!(access.peer_may("peer-node", PeerCapability::RemoteThreads));
        assert!(!access.peer_may("worker-node", PeerCapability::RemoteThreads));
        assert!(crate::peer::MESH_CAPABILITIES.contains(&crate::peer::MESH_CAP_REMOTE_STOP_ANY));
        assert!(crate::peer::MESH_CAPABILITIES.contains(&crate::peer::MESH_CAP_REMOTE_QUEUE));
        assert!(crate::peer::MESH_CAPABILITIES.contains(&crate::peer::MESH_CAP_REMOTE_PROJECTS));
        for cap in [
            crate::peer::MESH_CAP_REMOTE_DIFF,
            crate::peer::MESH_CAP_REMOTE_WORKSPACES,
            crate::peer::MESH_CAP_REMOTE_PULL_REQUESTS,
            crate::peer::MESH_CAP_REMOTE_SCHEDULES,
            crate::peer::MESH_CAP_REMOTE_REPO_MAP,
        ] {
            assert!(crate::peer::MESH_CAPABILITIES.contains(&cap), "{cap}");
        }
    }
}

#[cfg(test)]
#[path = "fleet_hub_tests.rs"]
mod fleet_hub_tests;
