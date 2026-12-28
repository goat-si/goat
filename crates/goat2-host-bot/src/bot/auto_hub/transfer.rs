//! Generation-bound clean copies and prepared Hub moves. Only the Raft leader can
//! change authority. A durable spool can resume transport, never confer a lease.
use super::{archive, rank};
use crate::bot::HostBots as _;
use crate::core::Host;
use goat2_control::status::MemberRole;
use goat2_control::{
    ControlNode, Response,
    state::{
        HUB_NO_COPY_DIGEST, HubClean, HubCommand, HubDirty, HubGrant, HubReceipt, HubState,
        HubTransfer, LineageId,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::{OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock};

mod adoption;
mod migration;
mod proactive;
mod replication;
mod retry;
mod standby;
#[cfg(not(test))]
mod store;
#[cfg(test)]
pub(super) mod store;
#[cfg(test)]
pub(super) mod tests;
mod wire;

#[cfg(test)]
pub(super) use adoption::incumbent_rank;
pub(super) use adoption::{Adoption, grant, seal, verify_grant};
use migration::*;
pub(super) use migration::{adopt, cancel, installed_operation, switch};
use replication::*;
pub(super) use standby::Standby;
#[cfg(test)]
pub(super) use standby::failing_since;
use standby::{ranked, standby_count, standbys};
use store::{CHUNK, Store, hash};
pub(super) use wire::receive;
use wire::*;

type Outcome<T> = Result<T, String>;
type Roster = BTreeMap<String, String>;

fn require(ok: bool, reason: &str) -> Outcome<()> {
    if ok { Ok(()) } else { Err(reason.into()) }
}

/// A learner counts as online only once it has every entry the leader logged, so right after a
/// write it looks offline for a moment (#6215: a timer claim right after a bot write saw its
/// healthy learner as offline and was refused). On the leader, the Hub members this view counts
/// offline get up to two heartbeats to take the entries they just missed; members heard long ago
/// or far behind are not waited for ([ControlNode::settle_followers]). Callers settle once per
/// write or claim, before any Hub admission lock, and only where `online` decides the outcome.
/// Returns whether it waited, so the caller reads the record again.
async fn settle(v: &View) -> bool {
    if v.me != v.leader {
        return false;
    }
    let offline: BTreeSet<u64> = v
        .members
        .iter()
        .filter(|m| **m != v.me && !v.online.contains(*m))
        .filter_map(|m| v.hub.reservations.get(m).copied())
        .collect();
    if offline.is_empty() {
        return false;
    }
    let heartbeat = v.node.raft().config().heartbeat_interval;
    v.node
        .settle_followers(&offline, std::time::Duration::from_millis(2 * heartbeat))
        .await;
    true
}

struct View {
    node: Arc<ControlNode>,
    me: String,
    leader: String,
    term: u64,
    hub: HubState,
    member_count: usize,
    members: BTreeSet<String>,
    voters: BTreeSet<String>,
    online: BTreeSet<String>,
    /// Heard within an election, even while it still takes the last entries. Only a leader hears.
    heard: BTreeSet<String>,
    fence: Option<u64>,
}

impl View {
    async fn read(host: &Host) -> Outcome<Self> {
        let cp = host.control_plane();
        require(
            !host.is_shutting_down() && cp.is_active() && cp.is_auto() && !cp.is_superseded(),
            "inactive Hub",
        )?;
        let node = cp.node().ok_or("missing Hub node")?;
        let status = node.status().await.ok_or("Hub unavailable")?;
        let metrics = node.metrics_view();
        require(
            !metrics.leading || metrics.quorum_fresh,
            "Hub leader lost quorum",
        )?;
        require(
            status.lineage.is_auto()
                && status.superseded_by.is_none()
                && status.role != MemberRole::Witness,
            "ineligible Hub node",
        )?;
        let leader = status.leader.ok_or("no Hub leader")?;
        let (hub, members, fence) = node
            .read(|s| {
                let hub = s.hub.clone().ok_or("Hub not initialized")?;
                let members = status
                    .members
                    .iter()
                    .filter(|m| {
                        hub.reservations.get(&m.machine) == Some(&m.node_id)
                            && s.entry_format_of(m.node_id) >= 4
                            && !s.pool_is_worker(&m.machine)
                    })
                    .map(|m| m.machine.clone())
                    .collect::<BTreeSet<_>>();
                let fence = s
                    .pool
                    .brain_lease
                    .as_ref()
                    .filter(|l| {
                        l.holder_machine == hub.owner && l.live_at(s.clock_ms.max(node.now_ms()))
                    })
                    .map(|l| l.fence);
                Ok::<_, String>((hub, members, fence))
            })
            .await?;
        let me = status
            .members
            .iter()
            .find(|m| m.node_id == node.id())
            .ok_or("unbound Hub node")?
            .machine
            .clone();
        require(
            members.contains(&me) && members.contains(&leader) && hub.v == 1,
            "missing Hub membership or format",
        )?;
        let voters = status
            .members
            .iter()
            .filter(|m| m.voter)
            .map(|m| m.machine.clone())
            .collect();
        let live = || {
            status.members.iter().filter(|m| {
                m.last_heard_ms
                    .is_some_and(|ms| ms <= status.timings.election_max_ms)
                    && members.contains(&m.machine)
            })
        };
        let online = live()
            .filter(|m| m.caught_up == Some(true))
            .map(|m| m.machine.clone())
            .collect();
        let heard = live().map(|m| m.machine.clone()).collect();
        Ok(Self {
            node,
            me,
            leader,
            term: metrics.term,
            hub,
            member_count: status.members.len(),
            members,
            voters,
            online,
            heard,
            fence,
        })
    }

    fn require_leader(&self) -> Outcome<()> {
        let metrics = self.node.metrics_view();
        require(
            self.me == self.leader
                && metrics.leading
                && metrics.quorum_fresh
                && metrics.term == self.term,
            "Hub leader quorum required",
        )
    }

    async fn apply(&self, command: HubCommand) -> Outcome<()> {
        self.apply_index(command).await.map(drop)
    }

    async fn apply_index(&self, command: HubCommand) -> Outcome<u64> {
        self.require_leader()?;
        let (index, reply) = self
            .node
            .propose(command.into())
            .await
            .map_err(|e| e.to_string())?;
        match reply {
            Response::HubApplied { .. } => Ok(index),
            Response::HubRefused { reason } => Err(reason),
            _ => Err("Hub command was not applied".into()),
        }
    }

    fn scope(&self, from: &str, to: &str) -> Scope {
        Scope {
            v: 1,
            cluster: self.node.lineage().id.clone(),
            term: self.term,
            generation: self.hub.generation,
            roster_revision: self.hub.roster_revision,
            revision: self.hub.revision,
            from: from.into(),
            to: to.into(),
        }
    }

    fn stream(&self) -> Outcome<String> {
        let d = self.hub.dirty.as_ref().ok_or("no pending Hub revision")?;
        Ok(format!(
            "{}:{}:{}:{}",
            self.node.lineage().id,
            self.hub.generation,
            self.hub.revision,
            d.operation
        ))
    }
}

// A guard is shared by overlapping producers. Never queue a writer behind an
// actor that may itself need admission to complete. Only sealing is exclusive.
struct Gates {
    writes: Arc<RwLock<()>>,
    admission: tokio::sync::Mutex<()>,
    incoming: tokio::sync::Mutex<()>,
    /// Lazily opened, reused transfer spool connection for this data folder (dropped with Host).
    store: Mutex<Option<Store>>,
    #[cfg(test)]
    offered: tokio::sync::Notify,
    copying: tokio::sync::Mutex<()>,
    /// Held from a timer claim until it is sealed or released. A move that starts in between
    /// would install the claim's saved copy and skip the occurrences released after it.
    claim: tokio::sync::Mutex<()>,
    /// The revision the roster edit under way reserved for itself, until it seals it.
    edit: Mutex<Option<String>>,
    /// Replaces [replication::STALL] (tests).
    #[cfg(test)]
    stall: Mutex<Option<std::time::Duration>>,
    /// A failed export of the roster waits before reading every conversation again.
    export: retry::Backoff<Roster>,
    /// The same for a late solo's own export (adoption.rs).
    solo: retry::Backoff<Roster>,
    background: retry::Backoff<Attempt>,
    /// Starts true so a restarted host checks for and clears any leftover `OUT` sender slot once.
    sender_maybe_dirty: std::sync::atomic::AtomicBool,
}

impl Default for Gates {
    fn default() -> Self {
        Self {
            writes: Arc::default(),
            admission: tokio::sync::Mutex::default(),
            incoming: tokio::sync::Mutex::default(),
            store: Mutex::default(),
            #[cfg(test)]
            offered: tokio::sync::Notify::default(),
            copying: tokio::sync::Mutex::default(),
            claim: tokio::sync::Mutex::default(),
            edit: Mutex::default(),
            #[cfg(test)]
            stall: Mutex::default(),
            export: retry::Backoff::default(),
            solo: retry::Backoff::default(),
            background: retry::Backoff::default(),
            sender_maybe_dirty: std::sync::atomic::AtomicBool::new(true),
        }
    }
}

/// A failed background replication waits while all of this stays as it was. The revision is left
/// out: replacing a failed standby advances it, and that must not restart the export at once.
#[derive(PartialEq)]
struct Attempt {
    generation: u64,
    roster_revision: u64,
    pending: Option<String>,
    transfer: Option<HubTransfer>,
    leader: String,
    term: u64,
    online: BTreeSet<String>,
}
fn gates(host: &Host) -> Outcome<Arc<Gates>> {
    static HOMES: Mutex<BTreeMap<PathBuf, Weak<Gates>>> = Mutex::new(BTreeMap::new());
    let g = {
        let mut map = HOMES.lock().map_err(|_| "Hub admission interrupted")?;
        map.retain(|_, g| g.strong_count() > 0);
        let entry = map.entry(host.options().data_dir.clone()).or_default();
        if let Some(g) = entry.upgrade() {
            g
        } else {
            let g = Arc::new(Gates::default());
            *entry = Arc::downgrade(&g);
            g
        }
    };
    // Pin on Coordinator so both owners and receivers keep the cached Store and retry delays
    // alive for the lifetime of this Host, and release them cleanly when Host drops.
    if crate::bot::runtime::installed(host) {
        let _ = host.bot_services().auto_hub.gates.get_or_init(|| g.clone());
    }
    Ok(g)
}

pub(super) struct WriteGuard {
    _gates: Arc<Gates>,
    _active: OwnedRwLockReadGuard<()>,
}

pub(super) async fn begin(host: &Host) -> Outcome<WriteGuard> {
    // Settle whenever `reserve_write` reads `online` (non-local owners, or a sole voting owner
    // whose learners transiently lag behind a recent Raft commit and would otherwise trigger
    // `unprotected_alone`).
    if let Ok(v) = View::read(host).await
        && !standby::paused(host, &v)
        && (!local_owner(&v) || unprotected_alone(&v))
    {
        settle(&v).await;
    }
    begin_settled(host).await
}

/// [begin] for a caller that already settled ([claim_timers]).
async fn begin_settled(host: &Host) -> Outcome<WriteGuard> {
    let g = gates(host)?;
    let producer = host.roster_writer()?;
    let writes = g.writes.clone();
    let _active = if producer.is_none() {
        // Reject overlap before changing a profile. The editor keeps new
        // producers out across both seals and the intervening roster CAS.
        writes
            .try_write_owned()
            .map_err(|_| "Hub writes still active")?
            .downgrade()
    } else {
        // Exclusive users only try_write, so admission can wait for an
        // actual seal without queueing behind another active producer.
        // Read authority only after the exclusive guard is released.
        writes.read_owned().await
    };
    reserve_write(host, &g, producer.is_some()).await?;
    if producer.is_none() {
        let own = View::read(host).await?.hub.dirty.map(|d| d.operation);
        *g.edit.lock().map_err(|_| "Hub admission interrupted")? = own;
    }
    Ok(WriteGuard { _gates: g, _active })
}

async fn reserve_write(host: &Host, g: &Gates, ordinary: bool) -> Outcome<()> {
    let _admission = g.admission.lock().await;
    let mut v = View::read(host).await?;
    // A first local command can arrive between Initialize and the coordinator's
    // first keeper pass. Only bootstrap a never-leased solo via the usual keeper.
    if v.fence.is_none()
        && solo(&v)
        && v.hub.generation == 1
        && v.node.read(|s| s.pool.brain_lease.is_none()).await
    {
        crate::bot::pool_brain::keep_auto(host, v.node.clone()).await;
        v = View::read(host).await?;
    }
    require(v.me == v.hub.owner && v.hub.ready(), "Hub is not writable")?;
    adoption::mark_granted(host, &v.hub).await?;
    let paused = standby::paused(host, &v);
    if ordinary && paused {
        v = standby::release(host, v).await?;
    }
    if paused && v.hub.dirty.is_none() {
        if ordinary
            && v.hub.clean.is_some()
            && v.me == v.leader
            && active_roster(host, &v.hub).is_ok()
        {
            standby::withdraw(&v).await?;
            v = View::read(host).await?;
        }
        // A roster edit clears the old receipts itself when it publishes.
        if v.hub.dirty.is_none() && (v.hub.copies().is_empty() || !ordinary) {
            return standby::lease(host, &v).await;
        }
    }
    let sealed = if v.hub.dirty.is_some() {
        let key = v.stream()?;
        spool(host, move |db| db.meta(OUT, &key)).await?.is_some()
    } else {
        false
    };
    let unprotected = ordinary && (unprotected_alone(&v) || paused && sole_owner(&v));
    let local = ordinary && !unprotected && (local_owner(&v) || (sealed && sole_owner(&v)));
    require(
        !sealed || local || unprotected,
        "Hub copy awaiting acknowledgment",
    )?;
    if v.me == v.leader && (unprotected || local) {
        v.require_leader()?;
        let dirty = if unprotected {
            unprotected_reservation(&v, v.fence.ok_or("Hub needs a live lease")?)
        } else {
            local_reservation(host, &v, sealed)?
        };
        v.apply(HubCommand::Dirty { dirty }).await?;
    } else if v.me == v.leader {
        reserve(host, &v, None).await?;
    } else {
        let reply = if local {
            reserve_follower(host, &v, sealed, paused).await?
        } else {
            // Callers can hold the exclusive guard here, so a slow leader gets a short budget.
            leader_rpc(host, &v, Request::Reserve {}, RESERVE_ROUNDS).await?
        };
        let Reply::Reserved { dirty, index } = reply else {
            return Err("Hub did not reserve a write".into());
        };
        // Never acknowledge a follower-side write against its old clean revision.
        // The successful leader proposal may precede local application.
        v.node
            .raft()
            .wait(Some(std::time::Duration::from_secs(5)))
            .metrics(
                |m| m.last_applied.is_some_and(|l| l.index() >= index),
                "Hub write reservation",
            )
            .await
            .map_err(|_| "Hub reservation not yet applied")?;
        let applied = v
            .node
            .read(|s| {
                s.hub.as_ref().is_some_and(|h| {
                    h.ready() && h.owner == v.me && h.dirty.as_ref() == Some(&dirty)
                })
            })
            .await;
        require(applied, "waiting for committed Hub write reservation")?;
    }
    if !ordinary {
        verify_roster_write(&v, false).await?;
    }
    Ok(())
}

// An unprotected dirty revision can accept ordinary writes, but cannot
// satisfy the roster CAS or acknowledge publication of a new mapping.
async fn verify_roster_write(v: &View, sealed: bool) -> Outcome<()> {
    let valid = v
        .node
        .read(|s| {
            s.hub.as_ref().is_some_and(|h| {
                h.ready()
                    && h.owner == v.me
                    && h.generation == v.hub.generation
                    && h.roster_revision == v.hub.roster_revision
                    && if sealed {
                        h.dirty.is_none() && !h.copies().is_empty()
                    } else {
                        h.dirty.as_ref().is_none_or(|d| !d.replicas.is_empty())
                    }
            })
        })
        .await;
    require(valid, "Hub roster requires a sealable revision")
}

impl Gates {
    fn drain(&self) -> Outcome<OwnedRwLockWriteGuard<()>> {
        self.writes
            .clone()
            .try_write_owned()
            .map_err(|_| "Hub writes still active".into())
    }
}

// A timer advances its durable watermark in claim(). Exclusive admission lasts
// from before claim() until the immutable copy holding it is saved, never across
// the network: bot writes continue while receivers answer, and one that commits
// a new revision makes this seal fail. A solo Hub needs only the shared lease check.
// When the seal fails nothing has fired yet: release() puts the claimed
// occurrences back (#6215). copying is held until then, so no copy is taken
// between the claim and its release. Firing stays at most once, because only an
// owner whose later claim seals can dispatch it.
// The sender already holds an immutable copy of the claim. Like any write
// after a sealed copy, the release then needs a revision of its own, so no
// move or takeover installs that stale copy over the released occurrence.
// Where that reservation is refused (logged), the stale copy can still be
// certified; an ownership change before the next claim then skips it.
pub(super) async fn claim_timers(
    host: &Host,
    claim: &mut (dyn FnMut() + Send),
    release: &mut (dyn FnMut(&str) + Send),
) -> Outcome<()> {
    let _producer = host.roster_writer()?;
    let g = gates(host)?;
    let _copy = g.copying.try_lock().map_err(|_| "Hub copy in progress")?;
    let mut before = View::read(host).await?;
    if !standby::paused(host, &before) && settle(&before).await {
        before = View::read(host).await?;
    }
    if standby::paused(host, &before) || solo(&before) || unprotected_alone(&before) {
        let _writer = begin_settled(host).await?;
        let after = View::read(host).await?;
        require(
            after.hub.copies().is_empty()
                && (standby::paused(host, &after)
                    || (solo(&after) || unprotected_alone(&after))
                        && after
                            .hub
                            .dirty
                            .as_ref()
                            .is_none_or(|dirty| dirty.replicas.is_empty())),
            "Hub membership changed",
        )?;
        claim();
        return Ok(());
    }
    let _claim = g.claim.try_lock().map_err(|_| "Hub move in progress")?;
    let guard = g.drain()?;
    reserve_write(host, &g, false).await?;
    let v = View::read(host).await?;
    require(v.hub.dirty.is_some(), "Hub timer has no reserved revision")?;
    claim();
    let sealed = tokio::select! {
        sealed = seal_pending(host, &v, guard) => sealed,
        // The next claim needs no copy.
        () = standby::turned_off(host, &v) => Err("Hub copies were turned off".into()),
    };
    if let Err(error) = &sealed {
        // Shared admission keeps exclusive users out until the release has its revision.
        let _active = g.writes.clone().read_owned().await;
        release(error);
        if let Err(reason) = reserve_write(host, &g, true).await {
            tracing::warn!(%reason, "released Hub timer claim awaits a new revision");
        }
    }
    sealed
}

// A confirmed pending revision suffices for background work only. Neither
// a timer nor a channel delivery may claim success on that evidence.
async fn seal_pending(host: &Host, v: &View, writes: OwnedRwLockWriteGuard<()>) -> Outcome<()> {
    // Copying releases admission once the copy is saved. With nothing to copy, keep it.
    let _idle = if !solo(v) && v.hub.dirty.is_some() {
        replicate(host, v, writes).await?;
        None
    } else {
        Some(writes)
    };
    if v.me == v.leader {
        live(v, v.fence.ok_or("Hub needs a live lease")?).await?;
    } else {
        // The leader can commit both Clean and the check before this
        // follower applies either. Read only after the ordered check.
        confirmed_owner(host, v).await?;
    }
    if !solo(v) {
        verify_roster_write(v, true).await?;
    }
    Ok(())
}

pub(super) async fn flush(host: &Host) -> Outcome<()> {
    flush_pending(host, false).await
}

async fn flush_pending(host: &Host, background: bool) -> Outcome<()> {
    let _producer = host.roster_writer()?;
    let gates = gates(host)?;
    if _producer.is_none() {
        // Before the copy lock: a copy still being sent then fails its own checks. A revision this
        // edit reserved itself keeps its copy, as releasing it would move the roster revision.
        let own = gates.edit.lock().map(|mut own| own.take());
        let own = own.map_err(|_| "Hub admission interrupted")?;
        let _admission = gates.admission.lock().await;
        let v = View::read(host).await?;
        if v.hub.dirty.as_ref().map(|d| &d.operation) != own.as_ref() {
            standby::release(host, v).await?;
        }
    }
    let _copy = gates
        .copying
        .try_lock()
        .map_err(|_| "Hub copy in progress")?;
    let guard = gates.drain()?;
    let v = View::read(host).await?;
    require(v.me == v.hub.owner, "Hub owner changed")?;
    // Without standby copies only a roster edit still needs a pending revision certified.
    let uncopied = _producer.is_some() || v.hub.dirty.is_none();
    if standby::paused(host, &v) && uncopied {
        return standby::lease(host, &v).await;
    }
    let copy = async {
        if background && v.hub.dirty.is_some() {
            replicate(host, &v, guard).await
        } else {
            seal_pending(host, &v, guard).await
        }
    };
    tokio::select! {
        copied = copy => copied,
        () = standby::turned_off(host, &v), if uncopied => standby::lease(host, &v).await,
    }
}

/// Fewer online computers hold the Hub copy than the quorum needs. Others without one are fine:
/// they join, return or keep failing without starting a copy, and the next write selects again.
fn uncovered(host: &Host, v: &View) -> bool {
    let owner = v.me == v.hub.owner;
    let holds = |m: &String| v.online.contains(m) && (!owner || standby::receives(host, v, m));
    let held = v.hub.copies().iter().filter(|r| holds(&r.replica)).count();
    // The owner picks its standbys, and only it knows the machines the person chose. Another
    // leader steps in once no holder is left online.
    let enough = if owner { standby_count(v) } else { 1 };
    held < standbys(host, v, &v.online).len().min(enough)
}

/// Best-effort cleanup of a completed, aborted, or superseded `OUT` ("sender") spool slot.
/// Holds both `copying` and `admission` while re-reading `View` so it can never delete a live
/// sealed sender slot or race with `reserve_write`'s immutability fence. Never creates
/// `hub-transfer.sqlite` when absent.
async fn clear_stale_sender_if_idle(host: &Host) {
    let Ok(g) = gates(host) else { return };
    if !g
        .sender_maybe_dirty
        .load(std::sync::atomic::Ordering::Acquire)
    {
        return;
    }
    let Ok(_copy) = g.copying.try_lock() else {
        return;
    };
    let Ok(_admission) = g.admission.try_lock() else {
        return;
    };
    if !Store::exists(&host.options().data_dir) {
        g.sender_maybe_dirty
            .store(false, std::sync::atomic::Ordering::Release);
        return;
    }
    let Ok(v) = View::read(host).await else {
        return;
    };
    let keep_op = (v.me == v.hub.owner && v.hub.dirty.is_some())
        .then(|| v.stream().ok())
        .flatten();
    match spool(host, move |db| db.clear_if_not_op(OUT, keep_op.as_deref())).await {
        Ok(store::ClearOutcome::Cleared | store::ClearOutcome::Absent) => {
            g.sender_maybe_dirty
                .store(false, std::sync::atomic::Ordering::Release);
        }
        Ok(store::ClearOutcome::Kept) => {}
        Err(error) => {
            tracing::debug!(%error, "stale Hub sender spool cleanup deferred");
        }
    }
}

pub(super) async fn tick(host: &Host) -> Outcome<()> {
    clear_stale_sender_if_idle(host).await;
    let mut v = View::read(host).await?;
    standby::look(host, &v).await;
    if standby::paused(host, &v) {
        return standby::idle(host, &v).await;
    }
    standby::request(host, &v).await?;
    // A holder that only lags behind the last write must not lose its place to another computer.
    if v.hub.ready() && v.hub.dirty.is_none() && uncovered(host, &v) && settle(&v).await {
        v = View::read(host).await?;
    }
    if v.me == v.leader && v.hub.ready() {
        let copies = v.hub.copies();
        let missing = uncovered(host, &v);
        let recover = v
            .hub
            .dirty
            .as_ref()
            .is_some_and(|d| Some(d.fence) != v.fence);
        if (missing && v.hub.dirty.is_none()) || recover {
            // Keep a verified copy if only incompatible peers are missing. A remote
            // leader cannot inspect journals, so assume boards are required.
            let unknown_boards = (v.me != v.hub.owner).then_some(true);
            if !recover
                && !copies.is_empty()
                && standbys(host, &v, &reachable(host, &v, unknown_boards).await?)
                    .iter()
                    .all(|peer| copies.iter().any(|r| &r.replica == peer))
            {
                return Ok(());
            }
            // On the owning leader, an idle Dirty must not advance the revision
            // between reserve_write's read and proposal. Defer to the active writer.
            if v.me == v.hub.owner {
                let g = gates(host)?;
                let Ok(_admission) = g.admission.try_lock() else {
                    return Ok(());
                };
                reserve(host, &v, None).await?;
            } else {
                reserve(host, &v, None).await?;
            }
            v = View::read(host).await?;
        }
    }
    if v.me != v.hub.owner
        && v.hub.dirty.is_some()
        && let Some(t) = &v.hub.transfer
    {
        let reachable = v.online.contains(&t.target) && v.online.contains(&v.hub.owner);
        standby::give_up(host, &v, !reachable).await?;
    }
    if !solo(&v) && v.me == v.hub.owner && v.hub.dirty.is_some() {
        let g = gates(host)?;
        // Without an owner the delays below would be gone by the next pass.
        let keep = &host.bot_services().auto_hub.gates;
        keep.get_or_init(|| g.clone());
        // The delay is kept per online set, so do not mistake a lagging member for an absent one.
        if settle(&v).await {
            v = View::read(host).await?;
        }
        let key = Attempt {
            generation: v.hub.generation,
            roster_revision: v.hub.roster_revision,
            pending: v.hub.dirty.as_ref().map(|d| d.operation.clone()),
            transfer: v.hub.transfer.clone(),
            leader: v.leader.clone(),
            term: v.term,
            online: v.online.clone(),
        };
        if let Some(error) = g.background.wait(&key) {
            // A move that keeps failing is called off on time, also between two attempts.
            standby::give_up(host, &v, true).await?;
            return Err(error);
        }
        let flushed = flush_pending(host, true).await;
        if !matches!(&flushed, Err(error) if retry::busy(error)) {
            g.background.record(key, &flushed);
        }
        standby::give_up(host, &v, flushed.is_err()).await?;
        flushed?;
        v = View::read(host).await?;
    }
    if v.me == v.leader && !v.hub.ready() && v.hub.dirty.is_none() {
        match advance(host, &v).await {
            Ok(()) => standby::went_on(host),
            Err(error) => {
                standby::give_up(host, &v, true).await?;
                return Err(error);
            }
        }
    }
    Ok(())
}

pub(super) fn active_roster(host: &Host, hub: &HubState) -> Outcome<()> {
    require(
        hub.roster.values().all(|id| {
            host.bot(&goat2_contracts::BotId::new(id))
                .is_some_and(|bot| bot.archived_at.is_none())
        }),
        "Hub roster edit still pending",
    )
}

/// A transient, cancellation-safe sampling barrier. It never persists retirement
/// or leaves a candidate frozen if the founding computer disconnects.
pub(super) async fn stable_rank(host: &Host, cluster: &str) -> Outcome<rank::Rank> {
    let gate = gates(host)?;
    let _frozen = gate
        .writes
        .try_write()
        .map_err(|_| "Hub activity still changing")?;
    let view = View::read(host).await?;
    require(
        view.hub.ready()
            && view.hub.assignment.is_none()
            && view.node.lineage().id == cluster
            && view.members.len() == 1
            && view.leader == view.me
            && view.hub.owner == view.me
            && !host.bot_runtime().bot_writes_frozen(host),
        "Hub candidate changed",
    )?;
    active_roster(host, &view.hub)?;
    let sampled = super::replacement::offered_rank(host, view.hub.roster.clone()).await?;
    let current = View::read(host).await?;
    require(
        view.node.lineage() == current.node.lineage()
            && view.hub == current.hub
            && current.leader == view.me,
        "Hub candidate changed while sampling",
    )?;
    Ok(sampled)
}

#[cfg(test)]
pub(super) async fn replica_bytes(host: &Host, receipt: &HubReceipt) -> Vec<u8> {
    copy(host, receipt).await.unwrap().1
}

/// Tests: this machine never opened a store of Hub copies.
#[cfg(test)]
pub(super) fn no_copies(host: &Host) -> bool {
    !host.options().data_dir.join("hub-transfer.sqlite").exists()
}

#[cfg(test)]
pub(super) async fn interrupt_seal(host: &Host) {
    let v = View::read(host).await.unwrap();
    let key = v.stream().unwrap();
    assert!(
        spool(host, move |db| db.meta(OUT, &key))
            .await
            .unwrap()
            .is_none()
    );
    snapshot(host, &v).await.unwrap();
}

#[cfg(test)]
pub(in crate::bot) fn hold_seal(host: &Host) -> impl Send + use<> {
    let g = gates(host).unwrap();
    let seal = g.writes.clone().try_write_owned().unwrap();
    (g, seal)
}

#[cfg(test)]
pub(super) fn seed_slot(root: &std::path::Path, slot: &str, op: &str, bytes: &[u8]) {
    let mut db = Store::open(root).unwrap();
    db.save(slot, op, b"meta", bytes).unwrap();
}

/// The members this host's view counts as online (tests).
#[cfg(test)]
pub(crate) async fn online(host: &Host) -> BTreeSet<String> {
    View::read(host).await.map(|v| v.online).unwrap_or_default()
}
