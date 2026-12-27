//! The verified founder fixes the first cluster once. This file never merges two histories
//! in place. Joining a different record is possible only from a single unassigned voter.
use super::*;
use goat2_host_kit::durable_fs::write_file_atomic_with_mode;
use uuid::Uuid;

#[cfg(test)]
#[path = "freeze_tests.rs"]
mod freeze_tests;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Assignment {
    pub(super) mesh: String,
    pub(super) founder: String,
    pub(super) origin: String,
    pub(super) cluster: String,
    pub(super) operation: String,
}

impl Assignment {
    pub(super) fn accepts(&self, founder: &str, offered: &Self) -> bool {
        self == offered
            && self.founder == founder
            && !self.origin.is_empty()
            && Uuid::parse_str(&self.cluster).is_ok()
            && Uuid::parse_str(&self.operation).is_ok()
    }
    pub(super) fn digest(&self) -> Result<String> {
        let data = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        Ok(format!(
            "{:x}",
            Sha256::new()
                .chain_update(b"goat2/fleet-assignment/v1\0")
                .chain_update(data)
                .finalize()
        ))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Description {
    cluster: String,
    assignment: Option<String>,
    leader: Option<String>,
    node: u64,
    rank: Option<Rank>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Invitation {
    generation: u64,
    node: u64,
    leader_node: u64,
    adopt: bool,
}

use goat2_host_core::bot::runtime::ASSIGNMENT as RECORD;

pub(super) fn load(host: &Host) -> Result<Option<Assignment>> {
    match std::fs::read(host.options().data_dir.join(RECORD)) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| "invalid Fleet assignment".to_owned()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

fn pin(host: &Host, founder: &str, record: Assignment) -> Result<Assignment> {
    let _guard = host
        .bot_services()
        .auto_hub
        .assignment
        .lock()
        .map_err(|_| "assignment lock poisoned")?;
    let previous = load(host)?;
    if !previous
        .as_ref()
        .unwrap_or(&record)
        .accepts(founder, &record)
    {
        return Err("conflicting Fleet assignment".into());
    }
    if previous.is_none() {
        let bytes = serde_json::to_vec(&record).map_err(|e| e.to_string())?;
        write_file_atomic_with_mode(&host.options().data_dir.join(RECORD), &bytes, 0o600)
            .map_err(|e| e.to_string())?;
    }
    Ok(record)
}

pub(super) async fn describe(host: &Host, mesh: &Mesh) -> Result<Description> {
    let n = node(host)?;
    let h = state(host).await?;
    let view = n.metrics_view();
    let rank = if h.ready() && h.owner == mesh.me {
        // Only a computer that has not joined yet competes with its history.
        Some(if h.assignment.is_none() {
            replacement::offered_rank(host, h.roster).await?
        } else {
            rank::activity(host, h.roster).await?
        })
    } else {
        None
    };
    Ok(Description {
        cluster: n.lineage().id.clone(),
        assignment: h.assignment,
        leader: view.leader,
        node: n.id(),
        rank,
    })
}

async fn choose(host: &Host, mesh: &Mesh) -> Result<Assignment> {
    if let Some(record) = load(host)? {
        if mesh
            .founder
            .as_ref()
            .is_some_and(|f| !record.accepts(f, &record))
        {
            return Err("Pen founder changed".into());
        }
        return Ok(record);
    }
    let founder = mesh
        .founder
        .as_deref()
        .ok_or("waiting for the original machine")?;
    if founder != mesh.me {
        let reply: Option<Assignment> = mesh.ask(host, founder, Request::Assignment).await?;
        let confirmed = reply.ok_or("founder has not selected a record")?;
        if confirmed.mesh != mesh.scope {
            return Err("foreign Fleet assignment".into());
        }
        return pin(host, founder, confirmed);
    }
    let local = describe(host, mesh).await?;
    if local.assignment.is_some() {
        return Err("missing founder assignment".into());
    }
    let mut candidates = BTreeMap::from([(mesh.me.clone(), local)]);
    let answers = futures_util::future::join_all(mesh.peers.keys().map(|device| async move {
        (
            device,
            mesh.ask::<Description>(host, device, Request::Describe)
                .await,
        )
    }))
    .await;
    for (id, answer) in answers {
        let Ok(remote) = answer else { continue };
        if remote.assignment.is_some() {
            return Err("conflicting established Fleet".into());
        }
        if remote.rank.is_some() && remote.leader.as_ref() == Some(id) {
            candidates.insert(id.clone(), remote);
        }
    }
    if candidates.len() < 2 {
        return Err("waiting for a compatible desktop".into());
    }
    // A startup probe may overlap a turn. Repeat every observation under its
    // write barrier, including the founder, before persisting any assignment.
    for (device, description) in &candidates {
        let cluster = description.cluster.clone();
        let rank = if device == founder {
            transfer::stable_rank(host, &cluster).await?
        } else {
            mesh.ask(host, device, Request::ConfirmRank { cluster })
                .await?
        };
        if description.rank != Some(rank) {
            return Err("Hub activity changed during selection".into());
        }
    }
    let scores: Vec<_> = candidates
        .iter()
        .filter_map(|(id, desc)| desc.rank.map(|r| (id.as_str(), r)))
        .collect();
    let origin = winner(founder, &scores).ok_or("no eligible desktop")?;
    let cluster = candidates[origin].cluster.clone();
    pin(
        host,
        founder,
        Assignment {
            mesh: mesh.scope.clone(),
            founder: founder.to_owned(),
            origin: origin.to_owned(),
            cluster,
            operation: Uuid::new_v4().to_string(),
        },
    )
}

async fn locate(host: &Host, mesh: &Mesh, assignment: &Assignment) -> Result<String> {
    let digest = assignment.digest()?;
    // A new solo has no local membership yet. Only the pinned record origin or
    // the founder can attest a change of leader, never an arbitrary redirect.
    for anchor in [&assignment.origin, &assignment.founder] {
        if anchor == &mesh.me {
            continue;
        }
        let Ok(info) = mesh
            .ask::<Description>(host, anchor, Request::Describe)
            .await
        else {
            continue;
        };
        if info.cluster != assignment.cluster || info.assignment.as_ref() != Some(&digest) {
            continue;
        }
        let Some(id) = info.leader else { continue };
        if id == *anchor {
            return Ok(id);
        }
        let answer: Description = mesh.ask(host, &id, Request::Describe).await?;
        if answer.cluster == assignment.cluster
            && answer.assignment.as_ref() == Some(&digest)
            && answer.leader.as_ref() == Some(&id)
        {
            return Ok(id);
        }
    }
    Err("waiting for the elected Hub leader".into())
}

async fn current_rank(host: &Host, mesh: &Mesh, h: &HubState) -> Result<Rank> {
    if h.owner == mesh.me {
        rank::activity(host, h.roster.clone()).await
    } else {
        let info: Description = mesh.ask(host, &h.owner, Request::Describe).await?;
        if info.cluster != node(host)?.lineage().id || info.assignment != h.assignment {
            return Err("Hub scope mismatch".into());
        }
        info.rank.ok_or_else(|| "missing incumbent activity".into())
    }
}

fn refused(host: &Host) -> std::sync::MutexGuard<'_, BTreeSet<String>> {
    let refused = &host.bot_services().auto_hub.refused;
    refused
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(super) async fn accept(
    host: &Host,
    mesh: &Mesh,
    peer: &str,
    request: Request,
) -> Result<Value> {
    let n = node(host)?;
    let h = state(host).await?;
    let record = load(host)?.ok_or("missing assignment")?;
    let assignment = match &request {
        Request::Reserve { assignment, .. }
        | Request::Grant { assignment, .. }
        | Request::Join { assignment, .. } => assignment,
        _ => return Err("unsupported enrollment request".into()),
    };
    if assignment != &record
        || n.lineage().id != record.cluster
        || h.assignment != Some(record.digest()?)
    {
        return Err("incorrect Fleet assignment".into());
    }
    match request {
        Request::Reserve { source, rank, .. } => {
            if Uuid::parse_str(&source).is_err() || source == record.cluster {
                return Err("invalid source".into());
            }
            let remote: Description = mesh.ask(host, peer, Request::Describe).await?;
            if remote.cluster != source
                || remote.assignment.is_some()
                || remote.rank != Some(rank)
                || remote.leader.as_deref() != Some(peer)
            {
                return Err("solo identity or history changed".into());
            }
            // A grant this record holds is finished whatever happened since: its answer may have
            // been lost, and the bots here can have been used in the meantime. Staging compares the
            // two histories again and keeps the newer one.
            let granted = h
                .grant
                .as_ref()
                .is_some_and(|g| g.machine == peer && h.reservations.get(peer) == Some(&g.node));
            let adopt = granted || !h.pinned && rank > current_rank(host, mesh, &h).await?;
            if !h.reservations.contains_key(peer) {
                propose(
                    &n,
                    HubCommand::Reserve {
                        generation: h.generation,
                        machine: peer.to_owned(),
                        candidate: ControlPlaneHandle::auto_node_id(&record.cluster, peer),
                    },
                )
                .await?;
            }
            let node = *state(host)
                .await?
                .reservations
                .get(peer)
                .ok_or("reservation was not applied")?;
            let mut refused = refused(host);
            if adopt {
                refused.remove(peer);
            } else {
                refused.insert(peer.to_owned());
            }
            json(Invitation {
                generation: h.generation,
                node,
                leader_node: n.id(),
                adopt,
            })
        }
        Request::Grant { grant, .. } => {
            let remote: Description = mesh.ask(host, peer, Request::Describe).await?;
            let committed = h.grant.as_ref() == Some(&grant.grant);
            if !committed && refused(host).contains(peer) {
                return Err("adoption was refused".into());
            }
            if remote.cluster != grant.source.id
                || h.pinned
                || !committed
                    && remote.rank.ok_or("missing adoption activity")?
                        <= current_rank(host, mesh, &h).await?
                || grant.machine != peer
                || h.reservations.get(peer) != Some(&grant.node)
            {
                return Err("adoption not authorized".into());
            }
            transfer::grant(host, peer, (*grant).clone()).await?;
            json(grant)
        }
        Request::Join { node: id, .. } => {
            if h.reservations.get(peer) != Some(&id) || id == n.id() {
                return Err("unreserved machine".into());
            }
            // A committed reservation alone does not prove the peer retired its previous record.
            let proof: Joined = mesh
                .ask(
                    host,
                    peer,
                    Request::Retired {
                        assignment: record.clone(),
                    },
                )
                .await?;
            if proof.cluster != record.cluster || proof.node != id {
                return Err("learner identity changed".into());
            }
            let cp = host.control_plane();
            let voter = n.status().await.is_some_and(|status| {
                status
                    .members
                    .iter()
                    .any(|entry| entry.voter && entry.node_id == id && entry.machine == peer)
            });
            #[cfg(test)]
            if mesh.fixtures.is_some() {
                cp.peers().upsert_peer(crate::control_plane::PeerEndpoint {
                    node_id: id,
                    machine_id: peer.into(),
                    pen_node_id: mesh.peers[peer].clone(),
                    noise_pub: None,
                });
            }
            // A previous attempt may have stopped after the membership
            // append. Recheck admission and catch-up for existing learners.
            if !voter {
                cp.add_learner(id, peer).await.map_err(|error| {
                    tracing::warn!(%error, "automatic Hub learner join failed");
                    error.to_string()
                })?;
            }
            host.bot_services().auto_hub.wake.notify_one();
            Ok(Value::Null)
        }
        _ => Err("unsupported enrollment request".into()),
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Joined {
    cluster: String,
    node: u64,
}

pub(super) fn retired(host: &Host, record: &Assignment) -> Result<Value> {
    let n = node(host)?;
    if load(host)?.as_ref() != Some(record) || n.lineage().id != record.cluster {
        return Err("retirement incomplete".into());
    }
    json(Joined {
        cluster: n.lineage().id.clone(),
        node: n.id(),
    })
}

// A prior release could stop after persisting the drain, before the seal. A Grant
// always follows the atomic adoption snapshot in transfer/adoption.rs. Check the
// whole slot, not just this invitation's generation or operation. Never create or
// repair a missing table while deciding whether the source can write again.
pub(super) async fn unsealed(host: &Host) -> Result<bool> {
    let root = host.options().data_dir.clone();
    tokio::task::spawn_blocking(move || {
        use rusqlite::{Connection, OpenFlags};
        let root = root.canonicalize().map_err(|e| e.to_string())?;
        let marker = root.join("hub-writes.frozen");
        if !marker.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() == 1)
            || !std::fs::read(marker).is_ok_and(|data| data == b"1")
        {
            return Err("Cannot verify Hub freeze marker".into());
        }
        let absent = |name: &str| {
            matches!(root.join(name).symlink_metadata(),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound)
        };
        if !absent("control-adoption.json") {
            return Ok(false);
        }
        if absent("hub-transfer.sqlite") {
            return Ok(["-journal", "-wal", "-shm"]
                .iter()
                .all(|suffix| absent(&format!("hub-transfer.sqlite{suffix}"))));
        }
        // Verify regular, non-linked status on the spool and all sidecars before opening.
        for suffix in ["", "-journal", "-wal", "-shm"] {
            let path = root.join(format!("hub-transfer.sqlite{suffix}"));
            match path.symlink_metadata() {
                Ok(meta) if meta.is_file() => {
                    #[cfg(unix)]
                    if std::os::unix::fs::MetadataExt::nlink(&meta) != 1 {
                        return Err("Cannot verify Hub adoption history: linked hub spool".into());
                    }
                }
                Ok(_) => {
                    return Err("Cannot verify Hub adoption history: invalid hub spool".into());
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(e) => return Err(format!("Cannot verify Hub adoption history: {e}")),
            }
        }
        // WAL-mode databases without a `-shm` sidecar (e.g. after clean shutdown or crash)
        // cannot be opened with SQLITE_OPEN_READ_ONLY. Open READ_WRITE without CREATE and
        // enforce `PRAGMA query_only=ON` so corrupted files stay untouched while WAL recovery runs.
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        Connection::open_with_flags(root.join("hub-transfer.sqlite"), flags)
            .and_then(|db| {
                db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")?;
                db.query_row(
                    "SELECT NOT EXISTS (SELECT 1 FROM streams WHERE slot IN ('adoption','verified'))
                         AND NOT EXISTS (SELECT 1 FROM blocks WHERE slot IN ('adoption','verified'))",
                    [],
                    |row| row.get::<_, bool>(0),
                )
            })
            .map_err(|e| format!("Cannot verify Hub adoption history: {e}"))
    })
    .await
    .map_err(|_| "Hub adoption check interrupted")?
}

/// Called under the coordinator lock after reconciling the applied Pool journal.
pub(super) async fn recover_admission(
    host: &Host,
    n: &Arc<ControlNode>,
    hub: &HubState,
) -> Result<()> {
    let Some(record) = load(host)? else {
        return Ok(());
    };
    if let Some(assignment) = &hub.assignment {
        // Only the installed destination can lift the retirement fence.
        if record.cluster != n.lineage().id
            || *assignment != record.digest()?
            || hub.grant.as_ref().is_some_and(|g| g.node == n.id())
            || !hub.reservations.values().any(|id| *id == n.id())
        {
            return Ok(());
        }
    } else {
        let view = n.metrics_view();
        if host.bot_services().auto_hub.join_started.get().is_some()
            || hub.generation != 1
            || hub.grant.is_some()
            || hub.reservations.len() != 1
            || hub.reservations.get(&hub.owner) != Some(&n.id())
            || !view.leading
            || !view.quorum_fresh
            || view.voters != [hub.owner.clone()]
            || !view.learners.is_empty()
            || record.cluster == n.lineage().id
            || !record.accepts(&record.founder, &record)
            || !unsealed(host).await?
        {
            return Ok(());
        }
    }
    if !Arc::ptr_eq(n, &node(host)?) || !n.read(|s| s.hub.as_ref() == Some(hub)).await {
        return Err("Hub changed before admission could reopen".into());
    }
    barrier::thaw(host);
    if host.bot_runtime().bot_writes_frozen(host) {
        return Err("Hub admission remains frozen".into());
    }
    host.notify_host_status();
    Ok(())
}

// Until sealing starts, cancellation and every error roll back only *our*
// freeze. A retry may instead be holding a previous Grant's durable fence.
struct Drain<'a>(Option<&'a Host>);

impl Drop for Drain<'_> {
    fn drop(&mut self) {
        if let Some(host) = self.0 {
            barrier::thaw(host);
            host.notify_host_status();
        }
    }
}

async fn join(host: &Host, mesh: &Mesh, record: &Assignment, leader_id: &str) -> Result<()> {
    let cp = host.control_plane();
    let n = node(host)?;
    if n.lineage().id != record.cluster {
        let h = state(host).await?;
        let view = n.metrics_view();
        if h.assignment.is_some()
            || view.voters != [mesh.me.clone()]
            || !view.learners.is_empty()
            || !view.leading
        {
            return Err("refusing to retire an established Fleet".into());
        }
        let rank = replacement::offered_rank(host, h.roster.clone()).await?;
        let (invite, leader): (Invitation, _) = mesh
            .ask_with_features(
                host,
                leader_id,
                Request::Reserve {
                    assignment: record.clone(),
                    source: n.lineage().id.clone(),
                    rank,
                },
            )
            .await?;
        let pen = mesh.peers.get(leader_id).ok_or("leader binding lost")?;
        let fresh = match host.bot_admission().enter(&host.options().data_dir) {
            // The gate and this probe each own one reference. A racing admission
            // is checked again under the gate mutex by freeze.
            Ok(ticket) if Arc::strong_count(&ticket) > 2 => {
                return Err("Hub is waiting for admitted bot work to finish".into());
            }
            Ok(_) => true,
            Err(_) => false,
        };
        let mut drain = Drain(fresh.then_some(host));
        host.bot_services().auto_hub.join_started.get_or_init(|| ());
        barrier::freeze(host).await?;
        if transfer::active_roster(host, &h).is_err()
            || replacement::offered_rank(host, h.roster.clone()).await? != rank
            || state(host).await? != h
        {
            return Err("activity changed during adoption".into());
        }
        if invite.adopt {
            let destination = LineageId {
                n: 1,
                id: record.cluster.clone(),
            };
            let digest = Sha256::digest(format!("{}:{}", record.operation, mesh.me));
            let mut id = [0; 16];
            id.copy_from_slice(&digest[..16]);
            let op = Uuid::from_bytes(id).to_string();
            // Cancellation can detach the blocking SQLite commit. Keep the fence
            // unless the call actually returned and no seal could have survived.
            drain.0 = None;
            let grant = match transfer::seal(host, destination, invite.generation, invite.node, &op)
                .await
            {
                Ok(grant) => grant,
                Err(error) => {
                    if fresh && unsealed(host).await? {
                        drain.0 = Some(host);
                    }
                    return Err(error);
                }
            };
            let confirmed: transfer::Adoption = mesh
                .ask(
                    host,
                    leader_id,
                    Request::Grant {
                        assignment: record.clone(),
                        grant: Box::new(grant.clone()),
                    },
                )
                .await?;
            if confirmed != grant {
                return Err("adoption proof mismatch".into());
            }
            transfer::verify_grant(host, &grant).await?;
        } else if !fresh && !leader.adoption_receipt && !unsealed(host).await? {
            // A changed rank cannot turn a lost Grant reply into a plain retirement. A newer
            // leader would have asked for the adoption again if its record held the grant.
            return Err("Previous Hub adoption is unresolved".into());
        }
        let _exclusive = host.bot_services().pool_join.lock().await;
        drain.0 = None;
        pool_brain::revoke_auto(host);
        let endpoint = ClusterPeerConfig::new(invite.leader_node, leader_id).with_pen_node_id(pen);
        cp.adopt_learner(&record.cluster, invite.node, endpoint)
            .await
            .map_err(|e| e.to_string())?;
    }
    let id = node(host)?.id();
    mesh.ask(
        host,
        leader_id,
        Request::Join {
            assignment: record.clone(),
            node: id,
        },
    )
    .await
}

pub(super) async fn sync(host: &Host, mesh: &Mesh) -> Result<()> {
    let n = node(host)?;
    let record = choose(host, mesh).await?;
    if record.cluster == n.lineage().id
        && let Ok(h) = state(host).await
    {
        let digest = record.digest()?;
        if h.assignment.is_none() && record.origin == mesh.me {
            leader(&n)?;
            propose(
                &n,
                HubCommand::Assign {
                    generation: h.generation,
                    digest,
                },
            )
            .await?;
            return Ok(());
        }
        if h.assignment.as_ref() != Some(&digest) {
            return Err("record pin mismatch".into());
        }
        if h.reservations.get(&mesh.me) == Some(&n.id())
            && member(&n, &mesh.me, &record.cluster).is_ok()
        {
            return Ok(());
        }
    }
    let leader_id = locate(host, mesh, &record).await?;
    join(host, mesh, &record, &leader_id).await
}
