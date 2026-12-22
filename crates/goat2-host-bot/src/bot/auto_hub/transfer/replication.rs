use super::*;

pub(super) const OUT: &str = "sender";
pub(super) const COPY: &str = "replica";
/// The latest proactive settings and history received beside a copy.
pub(super) const PROACTIVE: &str = "proactive";

pub(super) async fn spool<T: Send + 'static>(
    host: &Host,
    f: impl FnOnce(&mut Store) -> Outcome<T> + Send + 'static,
) -> Outcome<T> {
    let root = host.options().data_dir.clone();
    tokio::task::spawn_blocking(move || f(&mut Store::open(&root)?))
        .await
        .map_err(|_| "Hub spool interrupted")?
}

pub(super) fn encode(data: &impl Serialize) -> Outcome<Vec<u8>> {
    serde_json::to_vec(data).map_err(|_| "invalid Hub metadata".into())
}

pub(super) fn capacity(host: &Host, len: usize) -> Outcome<()> {
    require(
        (1..=archive::MAX_BYTES).contains(&len),
        "invalid Hub archive size",
    )?;
    let (free, _) = goat2_fleet::probe::read_disk(&host.options().data_dir)
        .ok_or("unknown Hub disk capacity")?;
    require(
        free >= len as u64 * 5 + 16 * 1024 * 1024,
        "insufficient Hub storage",
    )
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Manifest {
    cluster: String,
    owner: String,
    rank: rank::Rank,
    revision: u64,
    dirty: HubDirty,
    bytes: usize,
    body_hash: String,
}

impl Manifest {
    fn check(&self, v: &View) -> Outcome<()> {
        require(
            self.cluster == v.node.lineage().id
                && self.owner == v.hub.owner
                && self.revision == v.hub.revision
                && v.hub.dirty.as_ref() == Some(&self.dirty)
                && self.dirty.generation == v.hub.generation
                && self.dirty.roster_revision == v.hub.roster_revision
                && self.body_hash.len() == 64
                && (1..=archive::MAX_BYTES).contains(&self.bytes),
            "mismatched Hub manifest",
        )
    }

    fn digest(&self) -> Outcome<String> {
        Ok(hash(&encode(&("goat2-hub-copy-v1", self))?))
    }

    fn receipt(&self, replica: &str) -> Outcome<HubReceipt> {
        require(
            self.dirty.replicas.contains(replica),
            "unexpected Hub replica",
        )?;
        Ok(HubReceipt {
            generation: self.dirty.generation,
            revision: self.revision,
            roster_revision: self.dirty.roster_revision,
            operation: self.dirty.operation.clone(),
            fence: self.dirty.fence,
            digest: self.digest()?,
            replica: replica.into(),
        })
    }
}

pub(super) async fn probe(
    host: &Host,
    v: &View,
    peer: &str,
) -> Outcome<super::super::FleetHubFeatures> {
    require(v.online.contains(peer), "Hub target not caught up")?;
    if peer == v.me {
        return Ok(super::super::FleetHubFeatures {
            boards: true,
            proactive: true,
        });
    }
    let (reply, features) = call_with_features(host, v, peer, Request::Probe {}).await?;
    expect_ok(reply)?;
    Ok(features)
}

pub(super) fn solo(v: &View) -> bool {
    // A Raft learner cannot receive Hub writes until admitted and
    // format-compatible. An unprotected revision has no copy to seal.
    v.members.len() == 1
        && v.members.contains(&v.me)
        && v.voters.len() == 1
        && v.voters.contains(&v.me)
        && v.me == v.hub.owner
        && v.hub.ready()
        && v.hub.grant.is_none()
        && v.hub.clean.is_none()
        && v.hub.dirty.as_ref().is_none_or(|d| d.replicas.is_empty())
}

pub(super) fn unprotected_alone(v: &View) -> bool {
    !solo(v)
        && sole_owner(v)
        && v.me == v.leader
        && v.hub.ready()
        && v.hub.grant.is_none()
        && v.online.iter().all(|machine| machine == &v.me)
}

pub(super) fn sole_owner(v: &View) -> bool {
    v.me == v.hub.owner && v.voters.len() == 1 && v.voters.contains(&v.me) && v.member_count >= 2
}

pub(super) async fn reachable(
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

pub(super) fn local_owner(v: &View) -> bool {
    v.me == v.hub.owner
        && v.voters.contains(&v.me)
        && v.hub.ready()
        && v.member_count >= 3
        && v.members.len() >= 2
}

/// These are receipt requirements, not evidence that the peers are online.
/// The quorum invalidates Clean before the first effect. Probe at seal time
/// so a slow or older application peer cannot hold up every input and permit.
pub(super) fn local_reservation(v: &View, sealed: bool) -> Outcome<HubDirty> {
    let fence = v.fence.ok_or("Hub needs a live lease")?;
    if !sealed
        && let Some(d) = &v.hub.dirty
        && d.fence == fence
        && !d.replicas.is_empty()
        && d.replicas.is_subset(&v.members)
    {
        return Ok(d.clone());
    }
    let mut replicas = v.members.clone();
    replicas.remove(&v.hub.owner);
    if sealed && v.hub.dirty.as_ref().is_some_and(|d| d.replicas == replicas) {
        // OUT is immutable. A different nonempty set forces a new revision
        // under the existing CAS, fencing even a delayed complete receipt.
        // The sole voter of a two-machine fleet can also commit an
        // unprotected revision. It cannot use that revision for a move.
        require(
            replicas.len() > 1 || sole_owner(v),
            "Hub copy awaiting acknowledgment",
        )?;
        replicas.pop_last();
    }
    Ok(reservation(v, fence, replicas))
}

// A Raft leader can still serve the lease while its application endpoint
// is unavailable. Prefer the existing RPC for interoperability with older
// leaders. A sealed stream always needs a different committed revision.
pub(super) async fn reserve_follower(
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
        if !paused && let Ok(reply) = leader_rpc(host, v, Request::Reserve {}).await {
            return Ok(reply);
        }
        // Reserve can commit before its reply is lost. Do not invent a
        // different operation from a stale clean follower snapshot.
        refreshed = confirmed_owner(host, v).await?.0;
        &refreshed
    };
    let dirty = local_reservation(v, sealed)?;
    let (index, response) = v
        .node
        .propose_or_forward(
            HubCommand::Dirty {
                dirty: dirty.clone(),
            }
            .into(),
        )
        .await
        .map_err(|e| e.to_string())?;
    require(
        matches!(response, Response::HubApplied { .. }),
        "Hub reservation refused",
    )?;
    Ok(Reply::Reserved { dirty, index })
}

async fn leader_rpc(host: &Host, v: &View, request: Request) -> Outcome<Reply> {
    let budget = std::time::Duration::from_millis(v.node.raft().config().election_timeout_max);
    tokio::time::timeout(budget, call(host, v, &v.leader, request))
        .await
        .map_err(|_| "Hub leader RPC timed out")?
}

pub(super) async fn reserve(host: &Host, v: &View, target: Option<&str>) -> Outcome<Option<u64>> {
    v.require_leader()?;
    require(v.hub.ready(), "Hub is preparing")?;
    let fence = v.fence.ok_or("Hub needs a live lease")?;
    // A prepared move seals only to its target. Never strand it behind an
    // unrelated receiver that was online when the previous write began.
    let replicas = if let Some(m) = target {
        let features = probe(host, v, m).await?;
        if !features.boards && v.me == v.hub.owner {
            require(
                !archive::boards::required(host, &v.hub.roster).await?,
                "Hub target cannot receive boards",
            )?;
        }
        BTreeSet::from([m.to_owned()])
    } else {
        reachable(host, v, None).await?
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
pub(super) fn unprotected_reservation(v: &View, fence: u64) -> HubDirty {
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

pub(super) async fn live(v: &View, fence: u64) -> Outcome<()> {
    let proof = v
        .node
        .check_brain_fence(&v.hub.owner, fence, 0)
        .await
        .map_err(|_| "unconfirmed Hub fence")?;
    require(proof.live, "expired Hub fence")
}

pub(super) async fn incoming(
    host: &Host,
    peer: &str,
    scope: &Scope,
    request: Request,
) -> Outcome<Reply> {
    let g = gates(host)?;
    #[cfg(test)]
    g.offered.notify_one();
    let _lock = g.incoming.lock().await;
    let v = View::read(host).await?;
    require(
        peer == v.hub.owner
            && *scope == v.scope(peer, &v.me)
            && v.members.contains(peer)
            && v.hub.dirty.as_ref().is_some_and(|d| {
                d.replicas.contains(&v.me) && (v.fence == Some(d.fence) || v.hub.transfer.is_some())
            }),
        "stale Hub copy",
    )?;
    let key = v.stream()?;
    match request {
        Request::Offer { manifest } => {
            manifest.check(&v)?;
            capacity(host, manifest.bytes)?;
            let index = spool(host, move |db| {
                db.start(
                    COPY,
                    &key,
                    &encode(&manifest)?,
                    &manifest.body_hash,
                    manifest.bytes,
                )
            })
            .await?;
            Ok(Reply::Next { index })
        }
        Request::Block {
            operation,
            index,
            digest,
            data,
        } => {
            require(
                key == operation
                    && digest.len() == 64
                    && index < archive::MAX_BYTES.div_ceil(CHUNK),
                "wrong Hub stream",
            )?;
            spool(host, move |db| {
                if let Some(bytes) = data {
                    let index = db.append(COPY, &key, index, &bytes, &digest)?;
                    Ok(Reply::Next { index })
                } else if db.reuse(COPY, &key, index, &digest)? {
                    Ok(Reply::Next { index: index + 1 })
                } else {
                    Ok(Reply::Need {})
                }
            })
            .await
        }
        Request::Proactive { operation, state } => {
            require(key == operation, "wrong Hub stream")?;
            crate::bot::proactive::hub_copy::check(state.as_bytes())?;
            spool(host, move |db| {
                db.replace(PROACTIVE, PROACTIVE, b"1", state.as_bytes())
            })
            .await?;
            Ok(Reply::Ok {})
        }
        _ => Err("unsupported Hub transfer request".into()),
    }
}

pub(super) async fn snapshot(host: &Host, v: &View) -> Outcome<(Manifest, Vec<u8>, bool)> {
    let key = v.stream()?;
    let lookup = key.clone();
    let previous = spool(host, move |db| {
        db.meta(OUT, &lookup)?
            .map(|_| {
                let (meta, body) = db.load(OUT, &lookup)?;
                let boards = archive::carries_boards(&body)?;
                Ok::<_, String>((meta, body, boards))
            })
            .transpose()
    })
    .await?;
    if let Some((meta, body, boards)) = previous {
        let m: Manifest = serde_json::from_slice(&meta).map_err(|_| "corrupt Hub metadata")?;
        m.check(v)?;
        require(
            m.body_hash == hash(&body) && m.bytes == body.len(),
            "corrupt Hub export",
        )?;
        return Ok((m, body, boards));
    }
    // A conversation mid-turn is a cheap, in-memory refusal and does not extend the backoff.
    archive::ready(host, &v.hub.roster)?;
    let gates = gates(host)?;
    if let Some(error) = gates.export.wait(&v.hub.roster) {
        return Err(error);
    }
    let exported = archive::export_with_boards(host, &v.hub.roster).await;
    gates.export.record(v.hub.roster.clone(), &exported);
    let (body, boards) = exported?;
    capacity(host, body.len())?;
    let manifest = Manifest {
        cluster: v.node.lineage().id.clone(),
        owner: v.me.clone(),
        rank: rank::activity(host, v.hub.roster.clone()).await?,
        revision: v.hub.revision,
        dirty: v.hub.dirty.clone().ok_or("missing Hub revision")?,
        bytes: body.len(),
        body_hash: hash(&body),
    };
    let meta = encode(&manifest)?;
    let bytes = spool(host, move |db| {
        db.save(OUT, &key, &meta, &body)?;
        Ok(body)
    })
    .await?;
    Ok((manifest, bytes, boards))
}

async fn current(host: &Host, v: &View, m: &Manifest, to: Option<&str>) -> Outcome<()> {
    let now = View::read(host).await?;
    m.check(&now)?;
    require(
        now.me == m.owner
            && Arc::ptr_eq(&now.node, &v.node)
            && to.is_none_or(|peer| now.members.contains(peer))
            && now.term == v.term
            && now.leader == v.leader
            && now.hub.transfer == v.hub.transfer
            && (now.fence == Some(m.dirty.fence) || now.hub.transfer.is_some()),
        "Hub authority changed",
    )
}

async fn proactive_state(host: &Host) -> Outcome<String> {
    let host = host.clone();
    tokio::task::spawn_blocking(move || {
        crate::bot::proactive::hub_copy::capture(&host, |copy| archive::clean(&host, copy))
    })
    .await
    .map_err(|_| "proactive Hub copy interrupted")?
}

async fn send_copy(
    host: &Host,
    v: &View,
    to: &str,
    manifest: &Manifest,
    body: &[u8],
    boards: bool,
) -> Outcome<()> {
    current(host, v, manifest, Some(to)).await?;
    let operation = v.stream()?;
    let (Reply::Next { index: start }, features) = call_with_features(
        host,
        v,
        to,
        Request::Offer {
            manifest: manifest.clone(),
        },
    )
    .await?
    else {
        return Err("Hub offer refused".into());
    };
    require(
        !boards || features.boards,
        "Hub target cannot receive boards",
    )?;
    require(
        start <= body.len().div_ceil(CHUNK),
        "invalid Hub resume offset",
    )?;
    // Before the blocks, so no replica holds a whole copy without the person's last word on it.
    if features.proactive {
        let state = proactive_state(host).await?;
        let request = Request::Proactive {
            operation: operation.clone(),
            state,
        };
        expect_ok(call(host, v, to, request).await?)?;
    }
    for (index, bytes) in body.chunks(CHUNK).enumerate().skip(start) {
        current(host, v, manifest, Some(to)).await?;
        let digest = hash(bytes);
        let block = |data| Request::Block {
            operation: operation.clone(),
            index,
            digest: digest.clone(),
            data,
        };
        let mut reply = call(host, v, to, block(None)).await?;
        if matches!(reply, Reply::Need {}) {
            current(host, v, manifest, Some(to)).await?;
            reply = call(host, v, to, block(Some(bytes.to_vec()))).await?;
        }
        require(
            matches!(reply,Reply::Next{index:next} if next==index+1),
            "unexpected Hub block acknowledgment",
        )?;
    }

    Ok(())
}

async fn seal_once(
    host: &Host,
    v: &View,
    background: Option<OwnedRwLockWriteGuard<()>>,
) -> Outcome<Reply> {
    let dirty = v.hub.dirty.as_ref().ok_or("no pending Hub write")?;
    if v.hub.transfer.is_none() {
        live(v, dirty.fence).await?
    }
    if dirty.replicas.is_empty() {
        // Never cache a sealed sender snapshot for an unprotected revision.
        // Subsequent writes can share it until the learner returns.
        if v.me != v.leader {
            return call(host, v, &v.leader, Request::Reserve {}).await;
        }
        v.require_leader()?;
        let replicas = reachable(host, v, None).await?;
        if replicas.is_empty() {
            require(sole_owner(v), "no independent Hub replica available")?;
            return Ok(Reply::Ok {});
        }
        return replace_receivers(v, dirty, replicas).await;
    }
    let (manifest, body, boards) = snapshot(host, v).await?;
    // OUT is immutable. New writes must commit a different revision, and
    // current() and the Clean CAS both reject receipts for this one then.
    drop(background);
    for to in dirty
        .replicas
        .iter()
        .filter(|to| standby::receives(host, v, to))
    {
        // A lost final reply may still have left a complete durable copy.
        // The leader independently checks every receipt before deciding.
        if let Err(error) = send_copy(host, v, to, &manifest, &body, boards).await {
            if v.hub.transfer.is_some() {
                return Err(error);
            }
            tracing::debug!(%error, replica = %to, revision = v.hub.revision, "Hub copy did not finish");
        }
    }
    current(host, v, &manifest, None).await?;
    let digest = manifest.digest()?;
    let result = if v.leader == v.me {
        complete(host, v, &digest, Some(boards)).await
    } else {
        call(
            host,
            v,
            &v.leader,
            Request::Complete {
                digest: digest.clone(),
            },
        )
        .await
    };
    match result {
        Err(error) if local_owner(v) => {
            let (now, index) = confirmed_owner(host, v).await?;
            if let Some(clean) = &now.hub.clean {
                // Only the exact verified receipt set can recover a lost
                // Complete response. A later clean revision is unrelated.
                require(
                    now.hub.revision == v.hub.revision
                        && clean.receipts.len() == dirty.replicas.len()
                        && dirty.replicas.iter().all(|peer| {
                            expected(v, peer, &digest)
                                .is_ok_and(|receipt| clean.receipts.contains(&receipt))
                        }),
                    "unrelated Hub completion",
                )?;
                return Ok(Reply::Ok {});
            }
            let pending = now.hub.dirty.ok_or("Hub revision changed")?;
            if &pending != dirty {
                // The leader committed a new receiver set before its reply
                // was lost. Recover only that exact successor, never its
                // predecessor's receipts. The normal retry checks it again.
                require(
                    pending == replacement(dirty, v.hub.revision, pending.replicas.clone())?
                        && !pending.replicas.is_empty()
                        && Some(pending.fence) == now.fence,
                    "unrelated Hub replacement",
                )?;
                return Ok(Reply::Reserved {
                    dirty: pending,
                    index,
                });
            }
            tracing::warn!(%error, revision = v.hub.revision, "Hub copy awaits verified receipts");
            Ok(Reply::Ok {})
        }
        result => result,
    }
}

// An indexed quorum check orders this read after any committed RPC whose
// response was lost. A follower must apply through that index before reading.
pub(super) async fn confirmed_owner(host: &Host, v: &View) -> Outcome<(View, u64)> {
    let fence = v.fence.ok_or("Hub needs a live lease")?;
    let budget = std::time::Duration::from_millis(v.node.raft().config().election_timeout_max);
    let check = goat2_control::Command::PoolBrainCheck {
        machine: v.me.clone(),
        fence,
        margin_ms: 0,
        wall_ms: v.node.now_ms(),
    };
    let (index, reply) = tokio::time::timeout(budget, v.node.propose_or_forward(check))
        .await
        .map_err(|_| "unconfirmed Hub fence")?
        .map_err(|e| e.to_string())?;
    require(
        matches!(reply, Response::PoolBrainFence { live: true, .. }),
        "expired Hub fence",
    )?;
    v.node
        .raft()
        .wait(Some(budget))
        .metrics(
            |m| m.last_applied.is_some_and(|l| l.index() >= index),
            "Hub fence applied",
        )
        .await
        .map_err(|_| "Hub fence not yet applied")?;
    let now = View::read(host).await?;
    require(
        Arc::ptr_eq(&now.node, &v.node)
            && now.term == v.term
            && now.leader == v.leader
            && local_owner(&now)
            && now.me == v.me
            && now.hub.generation == v.hub.generation
            && now.hub.roster_revision == v.hub.roster_revision
            && now.fence == Some(fence),
        "Hub authority changed while awaiting replication",
    )?;
    Ok((now, index))
}

async fn confirm_pending(host: &Host, v: &View) -> Outcome<()> {
    let (now, _) = confirmed_owner(host, v).await?;
    require(
        now.hub.dirty == v.hub.dirty
            && now
                .hub
                .dirty
                .as_ref()
                .is_some_and(|d| Some(d.fence) == now.fence),
        "Hub revision changed while awaiting replication",
    )
}

async fn replicate_once(
    host: &Host,
    v: &View,
    background: Option<OwnedRwLockWriteGuard<()>>,
) -> Outcome<Reply> {
    if local_owner(v) && v.me != v.leader {
        // Only a leader has caught-up metrics. Check its scoped RPC instead.
        if leader_rpc(host, v, Request::Probe {})
            .await
            .and_then(expect_ok)
            .is_err()
        {
            return confirm_pending(host, v).await.map(|()| Reply::Ok {});
        }
        seal_once(host, v, background).await
    } else if local_owner(v) {
        let dirty = v.hub.dirty.as_ref().ok_or("no pending Hub write")?;
        let replicas = reachable(host, v, None).await?;
        v.require_leader()?;
        if replicas.is_empty() {
            // Leave the committed revision dirty and the sender unsealed.
            // A later tick must capture all local turns before certifying it.
            confirm_pending(host, v).await?;
            tracing::debug!(
                revision = v.hub.revision,
                "Hub replica unavailable, retaining dirty revision"
            );
            return Ok(Reply::Ok {});
        }
        if replicas != dirty.replicas {
            replace_receivers(v, dirty, replicas).await
        } else {
            seal_once(host, v, background).await
        }
    } else {
        seal_once(host, v, background).await
    }
}

pub(super) async fn replicate(
    host: &Host,
    v: &View,
    background: Option<OwnedRwLockWriteGuard<()>>,
) -> Outcome<()> {
    // Explicit seal callers retain the drain through receipt verification.
    let release = background.is_some();
    let reply = replicate_once(host, v, background).await?;
    let Reply::Reserved { dirty, index } = reply else {
        return expect_ok(reply);
    };
    // One bounded retry under the exclusive writer gate. Further churn
    // stays pending for tick and cannot confer a clean receipt.
    let guard = release.then(|| gates(host)?.drain()).transpose()?;
    let now = applied_replacement(host, v, dirty, index).await?;
    match seal_once(host, &now, guard).await? {
        Reply::Reserved { dirty, index } if local_owner(&now) => {
            let pending = applied_replacement(host, &now, dirty, index).await?;
            confirm_pending(host, &pending).await
        }
        reply => expect_ok(reply),
    }
}

async fn applied_replacement(host: &Host, v: &View, dirty: HubDirty, index: u64) -> Outcome<View> {
    // The leader may have committed a replacement before the owner applied it.
    v.node
        .raft()
        .wait(Some(std::time::Duration::from_secs(5)))
        .metrics(
            |m| m.last_applied.is_some_and(|l| l.index() >= index),
            "Hub replica replacement",
        )
        .await
        .map_err(|_| "Hub replacement not yet applied")?;
    let now = View::read(host).await?;
    require(
        Arc::ptr_eq(&now.node, &v.node)
            && now.term == v.term
            && now.leader == v.leader
            && now.hub.ready()
            && now.hub.owner == now.me
            && now.hub.dirty.as_ref() == Some(&dirty)
            && dirty.previous_revision == v.hub.revision
            && v.hub
                .dirty
                .as_ref()
                .is_some_and(|old| old.operation == dirty.operation && old.fence == dirty.fence),
        "stale Hub replica replacement",
    )?;
    Ok(now)
}

pub(super) async fn copy(host: &Host, receipt: &HubReceipt) -> Outcome<(rank::Rank, Vec<u8>)> {
    let cluster = host
        .control_plane()
        .node()
        .ok_or("no Hub node")?
        .lineage()
        .id
        .clone();
    let key = format!(
        "{}:{}:{}:{}",
        cluster, receipt.generation, receipt.revision, receipt.operation
    );
    let (meta, body) = spool(host, move |db| db.load(COPY, &key)).await?;
    let manifest: Manifest = serde_json::from_slice(&meta).map_err(|_| "invalid Hub copy")?;
    require(
        manifest.cluster == cluster
            && &manifest.receipt(&receipt.replica)? == receipt
            && manifest.bytes == body.len()
            && manifest.body_hash == hash(&body),
        "Hub copy does not match receipt",
    )?;
    Ok((manifest.rank, body))
}

fn expected(v: &View, replica: &str, digest: &str) -> Outcome<HubReceipt> {
    let d = v.hub.dirty.as_ref().ok_or("no Hub revision")?;
    require(
        d.replicas.contains(replica) && v.members.contains(replica),
        "invalid Hub replica",
    )?;
    Ok(HubReceipt {
        generation: v.hub.generation,
        revision: v.hub.revision,
        roster_revision: v.hub.roster_revision,
        operation: d.operation.clone(),
        fence: d.fence,
        digest: digest.into(),
        replica: replica.into(),
    })
}

pub(super) async fn acknowledge(host: &Host, v: &View, digest: &str) -> Outcome<HubReceipt> {
    let receipt = expected(v, &v.me, digest)?;
    let (_, body) = copy(host, &receipt).await?;
    let roster = archive::verify_replica(host, &format!("copy-{digest}"), &body).await?;
    require(
        roster.keys().eq(v.hub.roster.keys()),
        "replica roster mismatch",
    )?;
    let now = View::read(host).await?;
    require(
        now.node.lineage() == v.node.lineage()
            && now.hub.dirty == v.hub.dirty
            && now.term == v.term
            && now.leader == v.leader,
        "stale Hub receipt",
    )?;
    Ok(receipt)
}

pub(super) fn validate_receipt(
    expected: &HubReceipt,
    peer: &str,
    reply: HubReceipt,
) -> Outcome<HubReceipt> {
    require(
        peer == expected.replica && &reply == expected,
        "invalid Hub receipt",
    )?;
    Ok(reply)
}

async fn verified_receipt(host: &Host, v: &View, digest: &str, peer: &str) -> Outcome<HubReceipt> {
    let expected = expected(v, peer, digest)?;
    let receipt = if peer == v.me {
        acknowledge(host, v, digest).await?
    } else {
        let Reply::Receipt { receipt } = call(
            host,
            v,
            peer,
            Request::Acknowledge {
                digest: digest.into(),
            },
        )
        .await?
        else {
            return Err("missing durable Hub receipt".into());
        };
        receipt
    };
    validate_receipt(&expected, peer, receipt)
}

fn replacement(d: &HubDirty, revision: u64, replicas: BTreeSet<String>) -> Outcome<HubDirty> {
    require(
        d.previous_revision.checked_add(1) == Some(revision) && replicas != d.replicas,
        "stale Hub replica replacement",
    )?;
    Ok(HubDirty {
        previous_revision: revision,
        replicas,
        ..d.clone()
    })
}

async fn replace_receivers(v: &View, d: &HubDirty, replicas: BTreeSet<String>) -> Outcome<Reply> {
    let dirty = replacement(d, v.hub.revision, replicas)?;
    let index = v
        .apply_index(HubCommand::Dirty {
            dirty: dirty.clone(),
        })
        .await?;
    Ok(Reply::Reserved { dirty, index })
}

pub(super) async fn complete(
    host: &Host,
    v: &View,
    digest: &str,
    sealed_boards: Option<bool>,
) -> Outcome<Reply> {
    v.require_leader()?;
    let d = v.hub.dirty.as_ref().ok_or("no pending Hub copy")?;
    require(!d.replicas.is_empty(), "unprotected Hub revision")?;
    let mut receipts = Vec::new();
    let mut failure = None;
    for peer in &d.replicas {
        match verified_receipt(host, v, digest, peer).await {
            Ok(receipt) => receipts.push(receipt),
            Err(error) => failure = Some(error),
        }
    }
    if let Some(error) = failure {
        if !v.hub.ready() || v.fence != Some(d.fence) {
            return Err(error);
        }
        // Re-select only under a quorum commit. The old receipts select
        // candidates but cannot certify the new manifest.
        let replicas = if receipts.is_empty() {
            reachable(host, v, sealed_boards).await?
        } else {
            receipts.into_iter().map(|r| r.replica).collect()
        };
        if replicas == d.replicas || (replicas.is_empty() && !sole_owner(v)) {
            return Err(error);
        }
        return replace_receivers(v, d, replicas).await;
    }
    v.apply(HubCommand::Clean {
        clean: HubClean { receipts },
    })
    .await?;
    Ok(Reply::Ok {})
}

#[cfg(test)]
#[path = "receipt_tests.rs"]
mod tests;
