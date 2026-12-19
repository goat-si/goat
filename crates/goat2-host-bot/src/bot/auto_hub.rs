//! Form one record from independent local desktops, using Pen's verified founder to serialize
//! the one-time choice of record. After enrollment, only committed membership confers authority.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use crate::api::WsHost as _;
use goat2_control::ControlNode;
use goat2_control::state::{HubCommand, HubState, LineageId, Response};
use goat2_host_core::mcp::remote_dispatch::fleet_hub_rpc;
use goat2_host_core::pen_links::PenHubState;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{HostBots as _, pool, pool_brain};
use crate::control_plane::{ClusterPeerConfig, ControlPlaneHandle};
use crate::core::Host;

pub mod archive;
pub(crate) mod barrier;
pub(crate) mod board_wake;
mod connectors;
mod formation;
mod rank;
#[cfg(test)]
pub(crate) mod tests;
mod transfer;
pub mod webhook_transfer;

use formation::Assignment;
use rank::{Rank, winner};

type Result<T> = std::result::Result<T, String>;

#[derive(Debug, Default)]
pub(crate) struct Coordinator {
    transitions: tokio::sync::Mutex<()>,
    assignment: std::sync::Mutex<()>,
    // A cancelled seal or learner replacement may still be writing on another task.
    // Only startup can recover a marker left by an older process.
    join_started: std::sync::OnceLock<()>,
    pub(crate) wake: tokio::sync::Notify,
    #[cfg(test)]
    test_mesh: std::sync::OnceLock<tests::TestMesh>,
    #[cfg(test)]
    before_describe: std::sync::OnceLock<fn(&Host)>,
    #[cfg(test)]
    lose_reply: std::sync::Mutex<Option<&'static str>>,
    #[cfg(test)]
    legacy_archive: std::sync::atomic::AtomicBool,
    /// Tests: this machine refuses every Hub copy it receives (a failing replica store).
    #[cfg(test)]
    refuse_copies: std::sync::atomic::AtomicBool,
}

pub(crate) fn enabled(host: &Host) -> bool {
    let Some(cp) = host.control_plane_slot().get() else {
        return false;
    };
    cp.is_active()
        && cp.is_auto()
        && pool::switch(host)
        && !host.is_shutting_down()
        && !matches!(
            host.bot_services().pool_role.get(),
            Some(Some(pool::PoolRole::Worker))
        )
        && pool::read_journal(&host.options().data_dir)
            .is_ok_and(|j| j.role == pool::PoolRole::Desktop)
}

#[derive(Clone)]
struct Mesh {
    me: String,
    scope: String,
    founder: Option<String>,
    // Only the identity mapping is cached for this operation. RPC always checks the current gate.
    peers: BTreeMap<String, String>,
    #[cfg(test)]
    fixtures: Option<Arc<BTreeMap<String, Host>>>,
}

impl Mesh {
    fn current(host: &Host) -> Result<Self> {
        #[cfg(test)]
        if let Some(test) = host.bot_services().auto_hub.test_mesh.get() {
            return test.mesh();
        }
        let links = host
            .pen_links_slot()
            .lock()
            .map_err(|_| "mesh unavailable")?
            .clone()
            .ok_or("Pen not attached")?;
        let me = host
            .this_machine()
            .ok_or("device identity not ready")?
            .node_id;
        let founder = match links.pen_hub_state() {
            PenHubState::LocalHub => Some(me.clone()),
            PenHubState::RemoteHubBound { device_id, .. } => Some(device_id),
            _ => None,
        };
        let access = host
            .memory()
            .peer_access()
            .ok_or("Pen service unavailable")?;
        let peers: BTreeMap<_, _> = links
            .bound_members()
            .into_iter()
            .filter(|(pen, device, _)| {
                *device != me
                    && access.fleet_hub_mesh(pen).is_some()
                    && links.is_authorized_bound_peer(pen)
                    && links.machine_enabled(device) == Some(true)
            })
            .map(|(pen, device, _)| (device, pen))
            .collect();
        let scope = peers
            .values()
            .find_map(|pen| access.fleet_hub_mesh(pen))
            .ok_or("no authorized desktop")?;
        if formation::load(host)?.is_some_and(|record| record.mesh != scope) {
            return Err("The saved Hub belongs to a different mesh".into());
        }
        Ok(Self {
            me,
            scope,
            founder,
            peers,
            #[cfg(test)]
            fixtures: None,
        })
    }

    async fn ask<T: serde::de::DeserializeOwned>(
        &self,
        host: &Host,
        device: &str,
        msg: Request,
    ) -> Result<T> {
        self.ask_with_features(host, device, msg)
            .await
            .map(|(reply, _)| reply)
    }

    async fn ask_with_features<T: serde::de::DeserializeOwned>(
        &self,
        host: &Host,
        device: &str,
        msg: Request,
    ) -> Result<(T, FleetHubFeatures)> {
        if !self.peers.contains_key(device) {
            return Err("unbound Hub target".into());
        }
        let req = serde_json::to_value(msg).map_err(|e| e.to_string())?;
        #[cfg(test)]
        if let Some(peers) = &self.fixtures {
            if req.get("kind").and_then(Value::as_str) == Some("describe")
                && let Some(check) = host.bot_services().auto_hub.before_describe.get()
            {
                check(host);
            }
            let destination = peers.get(device).ok_or("test peer unavailable")?;
            let other = Self {
                me: device.to_owned(),
                scope: self.scope.clone(),
                founder: self.founder.clone(),
                peers: peers
                    .keys()
                    .filter(|p| *p != device)
                    .map(|p| (p.clone(), p.clone()))
                    .collect(),
                fixtures: self.fixtures.clone(),
            };
            let kind = req
                .pointer("/data/request/type")
                .or_else(|| req.get("kind"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let response = tokio::spawn(tests::serve(
                destination.clone(),
                other,
                self.me.clone(),
                req,
            ))
            .await
            .expect("in-process Hub peer stopped")?;
            let mut loss = host.bot_services().auto_hub.lose_reply.lock().unwrap();
            if loss.is_some() && *loss == kind.as_deref() {
                *loss = None;
                return Err("lost Hub reply".into());
            }
            let features = FleetHubFeatures {
                boards: !destination
                    .bot_services()
                    .auto_hub
                    .legacy_archive
                    .load(std::sync::atomic::Ordering::Relaxed),
            };
            return Ok((
                serde_json::from_value(response).map_err(|e| e.to_string())?,
                features,
            ));
        }
        // Boxed because the Pen RPC future is about 25 KB. Inline, every Hub path above it (write
        // admission, the background copy in tick, timer claims) carries it in each of its await
        // slots, and in debug builds that overflowed 2 MiB test and tokio worker stacks.
        let (response, boards) = Box::pin(fleet_hub_rpc(host, device, req)).await?;
        Ok((
            serde_json::from_value(response).map_err(|e| e.to_string())?,
            FleetHubFeatures { boards },
        ))
    }
}

/// What a peer's authenticated Fleet Hub hello carried on that exact RPC.
#[derive(Clone, Copy)]
pub(crate) struct FleetHubFeatures {
    /// board/1: it reads an archive with thread boards.
    pub(crate) boards: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Describe,
    ConfirmRank {
        cluster: String,
    },
    Assignment,
    Reserve {
        assignment: Assignment,
        source: String,
        rank: Rank,
    },
    Grant {
        assignment: Assignment,
        grant: Box<transfer::Adoption>,
    },
    Retired {
        assignment: Assignment,
    },
    Join {
        assignment: Assignment,
        node: u64,
    },
    Joint {
        cluster: String,
        challenge: String,
    },
    Switch {
        cluster: String,
        generation: u64,
        target: String,
        takeover: bool,
    },
    Connector {
        cluster: String,
        data: Value,
    },
    Transfer {
        cluster: String,
        data: Value,
    },
}

fn node(host: &Host) -> Result<Arc<ControlNode>> {
    host.control_plane()
        .node()
        .ok_or_else(|| "control record unavailable".to_owned())
}

async fn state(host: &Host) -> Result<HubState> {
    node(host)?
        .read(|s| s.hub.clone())
        .await
        .ok_or_else(|| "Hub state not ready".to_owned())
}

async fn propose(node: &ControlNode, command: HubCommand) -> Result<()> {
    match node
        .propose(command.into())
        .await
        .map_err(|e| e.to_string())?
        .1
    {
        Response::HubApplied { .. } => Ok(()),
        Response::HubRefused { reason } => Err(reason),
        _ => Err("Hub update refused".into()),
    }
}

fn leader(node: &ControlNode) -> Result<()> {
    let view = node.metrics_view();
    if view.leading && view.quorum_fresh {
        Ok(())
    } else {
        Err("Hub quorum unavailable".into())
    }
}

fn member(node: &ControlNode, device: &str, cluster: &str) -> Result<()> {
    let view = node.metrics_view();
    if cluster != node.lineage().id
        || !view
            .voters
            .iter()
            .chain(&view.learners)
            .any(|m| m == device)
    {
        return Err("caller is outside this Hub".into());
    }
    Ok(())
}

pub(crate) async fn receive(host: &Host, peer: &str, request: Value) -> Result<Value> {
    dispatch(host, &Mesh::current(host)?, peer, request).await
}

async fn dispatch(host: &Host, mesh: &Mesh, peer: &str, request: Value) -> Result<Value> {
    if !enabled(host) || !mesh.peers.contains_key(peer) {
        return Err("Hub request not permitted".into());
    }
    let request: Request = serde_json::from_value(request).map_err(|_| "invalid Hub request")?;
    let n = node(host)?;
    match request {
        Request::Describe => json(formation::describe(host, mesh).await?),
        Request::ConfirmRank { cluster } => {
            if mesh.founder.as_deref() != Some(peer) {
                return Err("rank confirmation needs the founder".into());
            }
            json(transfer::stable_rank(host, &cluster).await?)
        }
        Request::Assignment if mesh.founder.as_deref() == Some(&mesh.me) => {
            json(formation::load(host)?)
        }
        Request::Assignment => Err("only the founder can confirm the initial assignment".into()),
        Request::Retired { assignment } => formation::retired(host, &assignment),
        Request::Connector { cluster, data } => {
            member(&n, peer, &cluster)?;
            connectors::receive(host, peer, data).await
        }
        Request::Transfer { cluster, data } => {
            member(&n, peer, &cluster)?;
            transfer::receive(host, peer, data).await
        }
        Request::Joint { cluster, challenge } => {
            member(&n, peer, &cluster)?;
            json(
                n.auto_ack_voters(peer, &challenge)
                    .await
                    .map_err(|e| e.to_string())?,
            )
        }
        Request::Switch {
            cluster,
            generation,
            target,
            takeover,
        } => {
            member(&n, peer, &cluster)?;
            leader(&n)?;
            if state(host).await?.generation != generation {
                return Err("stale Hub selection".into());
            }
            switch_local(host, &target, takeover).await?;
            Ok(Value::Null)
        }
        other => {
            leader(&n)?;
            let _lock = host
                .bot_services()
                .auto_hub
                .transitions
                .try_lock()
                .map_err(|_| "Hub transition in progress")?;
            formation::accept(host, mesh, peer, other).await
        }
    }
}

fn json<T: Serialize>(item: T) -> Result<Value> {
    serde_json::to_value(item).map_err(|e| e.to_string())
}

async fn connector_rpc(host: &Host, device_id: &str, request: Value) -> Result<Value> {
    let n = node(host)?;
    let cluster = n.lineage().id.clone();
    member(&n, device_id, &cluster)?;
    Mesh::current(host)?
        .ask(
            host,
            device_id,
            Request::Connector {
                cluster,
                data: request,
            },
        )
        .await
}

async fn transfer_rpc(
    host: &Host,
    device_id: &str,
    request: Value,
) -> Result<(Value, FleetHubFeatures)> {
    let n = node(host)?;
    let cluster = n.lineage().id.clone();
    member(&n, device_id, &cluster)?;
    Mesh::current(host)?
        .ask_with_features(
            host,
            device_id,
            Request::Transfer {
                cluster,
                data: request,
            },
        )
        .await
}

async fn finish_voters(
    host: &Host,
    n: &ControlNode,
    requests: BTreeMap<String, String>,
) -> Result<()> {
    let mesh = Mesh::current(host)?;
    let mut receipts = BTreeMap::new();
    for (device, challenge) in requests {
        let reply = if device == mesh.me {
            n.auto_ack_voters(&mesh.me, &challenge)
                .await
                .map_err(|e| e.to_string())?
        } else {
            mesh.ask(
                host,
                &device,
                Request::Joint {
                    cluster: n.lineage().id.clone(),
                    challenge,
                },
            )
            .await?
        };
        receipts.insert(device, reply);
    }
    let current = Mesh::current(host)?;
    if receipts
        .keys()
        .any(|id| id != &mesh.me && current.peers.get(id) != mesh.peers.get(id))
    {
        return Err("Hub voter binding changed".into());
    }
    n.auto_finish_voters(receipts)
        .await
        .map_err(|e| e.to_string())
}

async fn replace_voter(host: &Host, target: &str) -> Result<()> {
    let n = node(host)?;
    leader(&n)?;
    let hub = state(host).await?;
    if hub.transfer.as_ref().is_none_or(|t| t.target != target) {
        return Err("no pending promotion".into());
    }
    let mut voters = host.control_plane().voter_node_ids();
    let id = *hub.reservations.get(target).ok_or("unknown target voter")?;
    if voters.contains(&id) {
        return Ok(());
    }
    let old = hub
        .reservations
        .get(&hub.owner)
        .filter(|id| voters.contains(id))
        .copied()
        .or_else(|| voters.last().copied())
        .ok_or("no existing voter")?;
    voters.remove(&old);
    voters.insert(id);
    if let Some(requests) = n
        .auto_begin_voters(voters)
        .await
        .map_err(|e| e.to_string())?
    {
        finish_voters(host, &n, requests).await?;
    }
    Ok(())
}

async fn promote(host: &Host, n: &ControlNode, hub: &HubState) -> Result<()> {
    let Some(status) = n.status().await else {
        return Ok(());
    };
    let mut voters: BTreeSet<_> = status
        .members
        .iter()
        .filter(|m| m.voter)
        .map(|m| m.node_id)
        .collect();
    if !matches!(voters.len(), 1 | 3) {
        return Ok(());
    }
    let eligible: Vec<_> = status
        .members
        .iter()
        .filter(|m| {
            !m.voter
                && m.caught_up == Some(true)
                && hub.reservations.get(&m.machine) == Some(&m.node_id)
                && n.try_read(|s| {
                    s.entry_format_of(m.node_id) >= 4 && !s.pool_is_worker(&m.machine)
                }) == Some(true)
        })
        .map(|m| m.node_id)
        .take(2)
        .collect();
    if eligible.len() != 2 {
        return Ok(());
    }
    voters.extend(eligible);
    if let Some(requests) = n
        .auto_begin_voters(voters)
        .await
        .map_err(|e| e.to_string())?
    {
        finish_voters(host, n, requests).await?;
    }
    Ok(())
}

async fn init(host: &Host) -> Result<()> {
    let n = node(host)?;
    leader(&n)?;
    let metrics = n.metrics_view();
    if metrics.voters.len() != 1 || !metrics.learners.is_empty() {
        return Err("waiting for initialized record".into());
    }
    let owner = metrics.voters[0].clone();
    pool::reconcile_auto(host).await?;
    if !n
        .read(|s| {
            s.home.as_ref() == Some(&owner)
                && s.pool.main.as_ref().is_some_and(|m| m.machine == owner)
        })
        .await
    {
        return Err("waiting for initial Hub claim".into());
    }
    let roster = rank::roster(host, &owner);
    propose(
        &n,
        HubCommand::Initialize {
            owner,
            node: n.id(),
            roster,
        },
    )
    .await?;
    host.notify_host_status();
    Ok(())
}

type OwnerKey = (String, u64, u64, bool, bool);

async fn refresh_owner(
    host: &Host,
    n: &Arc<ControlNode>,
    hub: &HubState,
    leader_ok: bool,
    previous: &mut Option<OwnerKey>,
) -> Result<()> {
    let key = (
        n.lineage().id.clone(),
        hub.generation,
        hub.roster_revision,
        hub.ready(),
        leader_ok,
    );
    let missing_view = hub.ready()
        && leader_ok
        && hub.reservations.get(&hub.owner) == Some(&n.id())
        && crate::bot::pool_view::brain_for_clients(host).is_none()
        && pool_brain::auto_enabled(host);
    if previous.as_ref() != Some(&key) || missing_view {
        host.notify_host_status();
        if hub.ready() && leader_ok {
            pool::reconcile_auto(host).await?;
            // Withdraw local authority only when ownership itself may have moved: another
            // record, another generation, or a Hub that was not installed and led. A roster
            // edit on the same pinned owner already invalidates stale permits through their
            // roster stamp, so it must not drop a live Hub to Preparing (#6135).
            let reowned = previous
                .as_ref()
                .is_some_and(|(cluster, generation, _, ready, led)| {
                    *cluster != key.0 || *generation != key.1 || !*ready || !*led
                });
            if reowned {
                pool_brain::revoke_auto(host);
            }
            if host.bot_runtime().bot_writes_frozen(host) {
                formation::recover_admission(host, n, hub).await?;
            }
            pool_brain::resume_auto(host);
            // Publish an answering owner as soon as the journal is installed.
            // The keeper still enforces the takeover wait for a prior owner.
            pool_brain::keep_auto(host, n.clone()).await;
        }
        *previous = Some(key);
    }
    Ok(())
}

const LEARNER_GRACE: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum PruneReason {
    Unbound,
    Stranded,
}

// A new leadership, admission or reason starts its own full grace period.
// OpenRaft's matched log ID is monotone during a leadership.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Evidence {
    cluster: String,
    term: u64,
    membership: u64,
    machine: String,
    reason: PruneReason,
}

type PruneHistory = BTreeMap<Evidence, tokio::time::Instant>;

fn candidates(
    cp: &ControlPlaneHandle,
    bound: &impl Fn(&str) -> Option<bool>,
) -> BTreeSet<Evidence> {
    let mut evidence = BTreeSet::new();
    let Some(node) = cp.node() else {
        return evidence;
    };
    let view = node.metrics_view();
    if !view.leading || !view.quorum_fresh {
        return evidence;
    }
    for machine in view.learners {
        let Some((id, membership)) = node.unmatched_learner(view.term, &machine) else {
            continue;
        };
        let Some(bound) = bound(&machine) else {
            continue;
        };
        let Some(admitted) = node.read_applied(|s| {
            Some(
                s.hub.as_ref()?.reservations.get(&machine) == Some(&id)
                    && s.entry_format_of(id) >= goat2_control::state::HUB_ENTRY_VERSION,
            )
        }) else {
            continue;
        };
        for (reason, eligible) in [
            (PruneReason::Unbound, !bound),
            (PruneReason::Stranded, !admitted),
        ] {
            if eligible {
                evidence.insert(Evidence {
                    cluster: node.lineage().id.clone(),
                    term: view.term,
                    membership,
                    machine: machine.clone(),
                    reason,
                });
            }
        }
    }
    evidence
}

async fn prune_learners(
    cp: &ControlPlaneHandle,
    history: &mut PruneHistory,
    bound: impl Fn(&str) -> Option<bool> + Sync,
) {
    let now = tokio::time::Instant::now();
    let current = candidates(cp, &bound);
    history.retain(|key, _| current.contains(key));
    for key in current {
        history.entry(key).or_insert(now);
    }
    for (key, since) in history.iter() {
        if now.duration_since(*since) >= LEARNER_GRACE && candidates(cp, &bound).contains(key) {
            if let Err(error) = cp
                .remove_learner_if(&key.machine, || candidates(cp, &bound).contains(key))
                .await
            {
                tracing::warn!(%error, "could not prune unmatched Hub learner");
                continue;
            }
            // Any removal changes the membership used to check every candidate.
            break;
        }
    }
}

async fn tick(host: &Host, previous: &mut Option<OwnerKey>) -> Result<()> {
    let cp = host.control_plane();
    let n = node(host)?;
    if n.read(|s| s.hub.is_none()).await && n.metrics_view().leading {
        init(host).await?;
    }
    // Only an installed owner can replay a lifecycle effect. A dirty
    // intermediate copy must finish replication before another roster CAS.
    if let Ok(hub) = state(host).await
        && hub.ready()
        && hub.reservations.get(&hub.owner) == Some(&n.id())
        && transfer::active_roster(host, &hub).is_err()
        && !host.bot_runtime().bot_writes_frozen(host)
    {
        if hub.dirty.is_some() {
            return transfer::tick(host).await;
        }
        host.reconcile_roster().await?;
    }
    // Remember pre-upgrade archives while generation one still proves
    // their origin, even for people who never visit Settings.
    if previous.is_none()
        && let Ok(hub) = state(host).await
        && hub.generation == 1
        && hub.reservations.get(&hub.owner) == Some(&n.id())
    {
        host.remember_hub_archives(&n, &hub)?;
    }
    // Discovery can wait on an offline peer or fail before there is an assignment.
    // The applied owner can serve immediately. A blank learner still needs sync first.
    if let Ok(hub) = state(host).await
        && hub.ready()
        && hub.reservations.get(&hub.owner) == Some(&n.id())
    {
        let view = n.metrics_view();
        let leader_ok = view.leader.is_some() && (!view.leading || view.quorum_fresh);
        refresh_owner(host, &n, &hub, leader_ok, previous).await?;
    }
    let mesh = Mesh::current(host);
    let formation = match &mesh {
        Ok(mesh) if !mesh.peers.is_empty() => formation::sync(host, mesh).await,
        _ => Ok(()),
    };
    // Even a failed handshake can have replaced the local node or changed the roster.
    let n = node(host)?;
    let hub = state(host).await?;
    let view = n.metrics_view();
    let leader_ok = view.leader.is_some() && (!view.leading || view.quorum_fresh);
    refresh_owner(host, &n, &hub, leader_ok, previous).await?;
    if hub.assignment.is_none() {
        return formation;
    }
    if !leader_ok {
        return Ok(());
    }
    if view.leading {
        if let Some(requests) = n.auto_resume_voters().await.map_err(|e| e.to_string())? {
            return finish_voters(host, &n, requests).await;
        }
        if hub.ready()
            && let Some(grant) = &hub.grant
        {
            if member(&n, &grant.machine, &grant.destination.id).is_ok() {
                transfer::adopt(host, &grant.machine).await?;
            }
        } else if hub.ready() && hub.dirty.is_none() {
            promote(host, &n, &hub).await?;
        }
    }
    if cp.is_active() {
        transfer::tick(host).await?;
    }
    Ok(())
}

pub(crate) fn start(host: &Host) {
    // Remote board wakes run on every desktop; the Hub only decides which bot boards may wake.
    board_wake::start(host);
    if !pool::switch(host) {
        return;
    }
    connectors::start(host);
    let h = host.clone();
    let task = tokio::spawn(async move {
        let mut previous = None;
        let mut history = PruneHistory::new();
        let mut failures = 0_u32;
        loop {
            if h.is_shutting_down() {
                return;
            }
            let Some(cp) = h.control_plane_slot().get() else {
                tokio::time::sleep(Duration::from_millis(250)).await;
                continue;
            };
            if !cp.is_auto() {
                return;
            }
            let mut membership = cp.watch_membership();
            let mut bindings = h
                .pen_links_slot()
                .lock()
                .ok()
                .and_then(|l| l.as_ref().map(|l| l.watch_bindings()));
            let coordinator = &h.bot_services().auto_hub;
            let mut delay = Duration::from_secs(2);
            if enabled(&h)
                && let Ok(_lock) = coordinator.transitions.try_lock()
            {
                // Persisted bindings survive transient outages and snapshot gaps.
                // Detached Pen says nothing about the membership of this record.
                prune_learners(cp, &mut history, |machine| {
                    let slot = h.pen_links_slot().lock().ok()?;
                    let links = slot.as_ref()?;
                    links
                        .bindings_readable()
                        .then(|| links.is_bound_device(machine))
                })
                .await;
                match tick(&h, &mut previous).await {
                    Ok(()) => {
                        failures = 0;
                    }
                    Err(reason) => {
                        failures = failures.saturating_add(1);
                        if failures.is_power_of_two() {
                            tracing::debug!(%reason, failures, "automatic Hub reconciliation pending");
                        }
                        delay = Duration::from_millis(
                            250 * (1 << failures.min(3)) + u64::from(rand::random::<u8>()),
                        );
                    }
                }
            }
            tokio::select! {
                _=tokio::time::sleep(delay)=>{},
                _=coordinator.wake.notified()=>{},
                _=membership.changed()=>{},
                _=async {
                    if let Some(rx)=&mut bindings {let _=rx.changed().await;}
                    else {std::future::pending::<()>().await;}
                }=>{previous=None; history.clear();}
            }
        }
    });
    host.track(&task);
}

async fn switch_local(host: &Host, target: &str, takeover: bool) -> Result<()> {
    let _lock = host
        .bot_services()
        .auto_hub
        .transitions
        .try_lock()
        .map_err(|_| "Hub reconciliation in progress")?;
    let snapshot = host.fleet().ok_or("Fleet unavailable")??;
    crate::control_plane::hub_ops::check_machine_eligibility(&snapshot, target)
        .map_err(|e| e.message)?;
    let hub = state(host).await?;
    if crate::control_plane::hub_ops::is_machine_online(&snapshot, &hub.owner) == takeover {
        return Err("Hub availability changed. Refresh before switching.".into());
    }
    if !snapshot
        .control_plane
        .as_ref()
        .and_then(|cp| cp.switchable_node_ids.as_ref())
        .is_some_and(|ids| ids.iter().any(|id| id == target))
    {
        return Err("Target has no verified Hub copy".into());
    }
    transfer::switch(host, target, takeover).await?;
    host.notify_host_status();
    host.bot_services().auto_hub.wake.notify_one();
    Ok(())
}

pub(crate) async fn switch_hub(
    host: &Host,
    req: crate::control_plane::SetHubRequest,
) -> Result<crate::control_plane::HubMutationOutcome> {
    if !enabled(host) || req.confirm_switch == req.confirm_takeover {
        return Err("Confirm the type of Hub move".into());
    }
    let n = node(host)?;
    let h = state(host).await?;
    let target = req.node_id;
    let view = n.metrics_view();
    let coordinator = view.leader.ok_or("No Hub leader")?;
    member(&n, &target, &n.lineage().id)?;
    if view.leading {
        switch_local(host, &target, req.confirm_takeover).await?;
    } else {
        Mesh::current(host)?
            .ask::<()>(
                host,
                &coordinator,
                Request::Switch {
                    cluster: n.lineage().id.clone(),
                    generation: h.generation,
                    target: target.clone(),
                    takeover: req.confirm_takeover,
                },
            )
            .await?;
    }
    Ok(crate::control_plane::HubMutationOutcome {
        home_node_id: target,
        previous_home_node_id: Some(h.owner),
        already_home: false,
        leader_transfer_requested: false,
        handover_pending: true,
    })
}
