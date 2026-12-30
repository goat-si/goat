use std::time::Duration;

use super::super::*;
use super::confirmed_owner;

/// A leader probes its peers for one election timeout before it answers a reservation.
pub(in crate::bot::auto_hub::transfer) const RESERVE_ROUNDS: u32 = 3;

pub(in crate::bot::auto_hub::transfer) async fn probe(
    host: &Host,
    v: &View,
    peer: &str,
) -> Outcome<super::super::super::FleetHubFeatures> {
    require(v.online.contains(peer), "Hub target not caught up")?;
    if peer == v.me {
        return Ok(goat2_host_peer::peer::hub_features(|_| true));
    }
    let (reply, features) = call_with_features(host, v, peer, Request::Probe {}).await?;
    expect_ok(reply)?;
    Ok(features)
}

pub(in crate::bot::auto_hub::transfer) fn solo(v: &View) -> bool {
    // A Raft learner cannot receive Hub writes until admitted and
    // format-compatible. An unprotected revision has no copy to seal.
    // A grant changes nothing before its computer is a member: it may never
    // join, and once it does its move starts with a new revision.
    v.members.len() == 1
        && v.members.contains(&v.me)
        && v.voters.len() == 1
        && v.voters.contains(&v.me)
        && v.me == v.hub.owner
        && v.hub.ready()
        && v.hub.clean.is_none()
        && v.hub.dirty.as_ref().is_none_or(|d| d.replicas.is_empty())
}

pub(in crate::bot::auto_hub::transfer) fn unprotected_alone(v: &View) -> bool {
    !solo(v)
        && sole_owner(v)
        && v.me == v.leader
        && v.hub.ready()
        && v.hub.grant.is_none()
        && v.online.iter().all(|machine| machine == &v.me)
}

pub(in crate::bot::auto_hub::transfer) fn sole_owner(v: &View) -> bool {
    v.me == v.hub.owner && v.voters.len() == 1 && v.voters.contains(&v.me) && v.member_count >= 2
}

/// Every online computer that answers and can read the copy. [standbys] picks from them.
pub(in crate::bot::auto_hub::transfer) async fn reachable(
    host: &Host,
    v: &View,
    sealed_boards: Option<bool>,
) -> Outcome<BTreeSet<String>> {
    // Only the owner has the live roster journals. A remote leader can
    // select provisional candidates; the owner also checks the actual offer.
    let budget = std::time::Duration::from_millis(v.node.raft().config().election_timeout_max);
    let allowed =
        |m: &&String| **m != v.hub.owner && (v.me != v.hub.owner || standby::receives(host, v, m));
    let peers =
        futures_util::future::join_all(v.online.iter().filter(allowed).map(|m| async move {
            let features = tokio::time::timeout(budget, probe(host, v, m))
                .await
                .ok()?
                .ok()?;
            Some((m, features))
        }))
        .await;
    let boards = match sealed_boards {
        Some(required) => required,
        // Only the owner reads the roster journals. Elsewhere a peer without board/1 stays a
        // provisional receiver for a write or a retry: the owner's offer check refuses it when the
        // sealed export carries boards, so a board-free fleet keeps every replica.
        None if v.me == v.hub.owner && peers.iter().flatten().any(|(_, f)| !f.boards) => {
            archive::boards::required(host, &v.hub.roster).await?
        }
        None => false,
    };
    Ok(peers
        .into_iter()
        .flatten()
        .filter(|(_, f)| !boards || f.boards)
        .map(|(peer, _)| peer.clone())
        .collect())
}

pub(in crate::bot::auto_hub::transfer) fn local_owner(v: &View) -> bool {
    v.me == v.hub.owner
        && v.voters.contains(&v.me)
        && v.hub.ready()
        && v.member_count >= 3
        && v.members.len() >= 2
}

/// These are receipt requirements, not evidence that the peers are online.
/// The quorum invalidates Clean before the first effect. Probe at seal time
/// so a slow or older application peer cannot hold up every input and permit.
pub(in crate::bot::auto_hub::transfer) fn local_reservation(
    host: &Host,
    v: &View,
    sealed: bool,
) -> Outcome<HubDirty> {
    let fence = v.fence.ok_or("Hub needs a live lease")?;
    if !sealed
        && let Some(d) = &v.hub.dirty
        && d.fence == fence
        && !d.replicas.is_empty()
        && d.replicas.is_subset(&v.members)
    {
        return Ok(d.clone());
    }
    let mut replicas = standbys(host, v, &v.members);
    if replicas.is_empty() {
        // Nobody the person chose is a member. The write still needs receivers to name.
        let named = ranked(v, &v.members).into_iter().take(standby_count(v));
        replicas = named.cloned().collect();
    }
    if sealed && v.hub.dirty.as_ref().is_some_and(|d| d.replicas == replicas) {
        // OUT is immutable. A different nonempty set forces a new revision
        // under the existing CAS, fencing even a delayed complete receipt.
        // Name the least likely candidate too: the next copy selects the
        // standbys again before it sends, and so keeps the current ones.
        let ranked = ranked(v, &v.members);
        if let Some(spare) = ranked.into_iter().rfind(|m| !replicas.contains(*m)) {
            replicas.insert(spare.clone());
        } else {
            // The sole voter of a two-machine fleet can also commit an
            // unprotected revision. It cannot use that revision for a move.
            require(
                replicas.len() > 1 || sole_owner(v),
                "Hub copy awaiting acknowledgment",
            )?;
            replicas.pop_last();
        }
    }
    Ok(reservation(v, fence, replicas))
}

// A Raft leader can still serve the lease while its application endpoint
// is unavailable. Prefer the existing RPC for interoperability with older
// leaders. A sealed stream always needs a different committed revision.
pub(in crate::bot::auto_hub::transfer) async fn reserve_follower(
    host: &Host,
    v: &View,
    sealed: bool,
    paused: bool,
) -> Outcome<Reply> {
    let refreshed;
    let v = if sealed {
        v
    } else {
        // The leader probes standby machines first. Without copies no write waits for them.
        if !paused && let Ok(reply) = leader_rpc(host, v, Request::Reserve {}, 1).await {
            return Ok(reply);
        }
        // Reserve can commit before its reply is lost. Do not invent a
        // different operation from a stale clean follower snapshot.
        refreshed = confirmed_owner(host, v).await?.0;
        &refreshed
    };
    let dirty = local_reservation(host, v, sealed)?;
    let index = forward_dirty(v, &dirty).await?;
    Ok(Reply::Reserved { dirty, index })
}

pub(super) async fn forward_dirty(v: &View, dirty: &HubDirty) -> Outcome<u64> {
    let dirty = dirty.clone();
    let (index, response) = v
        .node
        .propose_or_forward(HubCommand::Dirty { dirty }.into())
        .await
        .map_err(|e| e.to_string())?;
    require(
        matches!(response, Response::HubApplied { .. }),
        "Hub reservation refused",
    )?;
    Ok(index)
}

/// Ask the leader, waiting at most this many election timeouts.
pub(in crate::bot::auto_hub::transfer) async fn leader_rpc(
    host: &Host,
    v: &View,
    request: Request,
    rounds: u32,
) -> Outcome<Reply> {
    let budget = Duration::from_millis(v.node.raft().config().election_timeout_max);
    tokio::time::timeout(budget * rounds, call(host, v, &v.leader, request))
        .await
        .map_err(|_| "Hub leader RPC timed out")?
}

pub(in crate::bot::auto_hub::transfer) async fn reserve(
    host: &Host,
    v: &View,
    target: Option<&str>,
) -> Outcome<Option<u64>> {
    v.require_leader()?;
    require(v.hub.ready(), "Hub is preparing")?;
    let fence = v.fence.ok_or("Hub needs a live lease")?;
    // A prepared move seals only to its target. Never strand it behind an
    // unrelated receiver that was online when the previous write began.
    let replicas = if let Some(m) = target {
        let features = probe(host, v, m).await?;
        if !features.boards {
            // Only the owner reads the board journals. Another leader accepts this target only
            // if it already holds the copy: a prepared move that cannot be sent never ends.
            let refused = if v.me == v.hub.owner {
                archive::boards::required(host, &v.hub.roster).await?
            } else {
                !v.hub.copies().iter().any(|r| r.replica == m)
            };
            require(!refused, "Hub target cannot receive boards")?;
        }
        BTreeSet::from([m.to_owned()])
    } else {
        standbys(host, v, &reachable(host, v, None).await?)
    };
    if replicas.is_empty() {
        if solo(v) {
            return live(v, fence).await.map(|()| None);
        }
        require(sole_owner(v), "no independent Hub replica available")?;
    }
    v.apply_index(HubCommand::Dirty {
        dirty: reservation(v, fence, replicas),
    })
    .await
    .map(Some)
}

/// Builds an unprotected empty-replica dirty reservation for a sole voting owner whose standby
/// learners are all offline. When a prior `OUT` archive was sealed to non-empty `dirty.replicas`,
/// committing empty `replicas` advances `hub.revision` and fences the stale `OUT` copy (#6394).
pub(in crate::bot::auto_hub::transfer) fn unprotected_reservation(
    v: &View,
    fence: u64,
) -> HubDirty {
    reservation(v, fence, BTreeSet::new())
}

fn reservation(v: &View, fence: u64, replicas: BTreeSet<String>) -> HubDirty {
    if let Some(d) = &v.hub.dirty
        && d.fence == fence
        && d.replicas == replicas
    {
        return d.clone();
    }
    let operation = v
        .hub
        .dirty
        .as_ref()
        .map(|d| d.operation.clone())
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    HubDirty {
        generation: v.hub.generation,
        previous_revision: v.hub.revision,
        roster_revision: v.hub.roster_revision,
        operation,
        fence,
        replicas,
    }
}

pub(in crate::bot::auto_hub::transfer) async fn live(v: &View, fence: u64) -> Outcome<()> {
    let proof = v
        .node
        .check_brain_fence(&v.hub.owner, fence, 0)
        .await
        .map_err(|_| "unconfirmed Hub fence")?;
    require(proof.live, "expired Hub fence")
}
