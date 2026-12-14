//! The verified founder fixes the first cluster once. This file never merges two histories
//! in place. Joining a different record is possible only from a single unassigned voter.
use super::*;
use goat2_host_kit::durable_fs::write_file_atomic_with_mode;
use uuid::Uuid;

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
        Some(rank::activity(host, h.roster).await?)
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
            let adopt = !h.pinned && rank > current_rank(host, mesh, &h).await?;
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
            json(Invitation {
                generation: h.generation,
                node,
                leader_node: n.id(),
                adopt,
            })
        }
        Request::Grant { grant, .. } => {
            let remote: Description = mesh.ask(host, peer, Request::Describe).await?;
            if remote.cluster != grant.source.id
                || h.pinned
                || remote.rank.ok_or("missing adoption activity")?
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
            let already = n.status().await.is_some_and(|status| {
                status
                    .members
                    .iter()
                    .any(|entry| entry.node_id == id && entry.machine == peer)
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
            if !already {
                cp.add_learner(id, peer).await.map_err(|e| e.to_string())?;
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
        let rank = rank::activity(host, h.roster.clone()).await?;
        let invite: Invitation = mesh
            .ask(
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
        barrier::freeze(host).await?;
        if transfer::active_roster(host, &h).is_err()
            || rank::activity(host, h.roster).await? != rank
        {
            barrier::thaw(host);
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
            let grant =
                transfer::seal(host, destination, invite.generation, invite.node, &op).await?;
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
        }
        pool_brain::revoke_auto(host);
        let _exclusive = host.bot_services().pool_join.lock().await;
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
