use super::*;

pub(super) const OUT: &str = "sender";
pub(super) const COPY: &str = "replica";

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

pub(super) async fn probe(host: &Host, v: &View, peer: &str) -> Outcome<()> {
    require(v.online.contains(peer), "Hub target not caught up")?;
    if peer != v.me {
        expect_ok(call(host, v, peer, Request::Probe {}).await?)?
    }
    Ok(())
}

pub(super) async fn reserve(host: &Host, v: &View, target: Option<&str>) -> Outcome<Option<u64>> {
    v.require_leader()?;
    require(v.hub.ready(), "Hub is preparing")?;
    let fence = v.fence.ok_or("Hub needs a live lease")?;
    if let Some(d) = &v.hub.dirty
        && d.fence == fence
    {
        require(
            target.is_none_or(|m| d.replicas.contains(m)),
            "finish earlier Hub copy first",
        )?;
        return v
            .apply_index(HubCommand::Dirty { dirty: d.clone() })
            .await
            .map(Some);
    }
    let mut replicas = BTreeSet::new();
    if let Some(m) = target {
        probe(host, v, m).await?;
        replicas.insert(m.to_owned());
    } else {
        for m in v.online.iter().filter(|m| **m != v.hub.owner) {
            if probe(host, v, m).await.is_ok() {
                replicas.insert(m.clone());
            }
        }
    }
    if let Some(d) = &v.hub.dirty {
        replicas.extend(d.replicas.clone());
    }
    if replicas.is_empty() {
        require(
            v.members.len() == 1 && v.hub.clean.is_none() && v.hub.reservations.len() == 1,
            "no independent Hub replica available",
        )?;
        return live(v, fence).await.map(|()| None);
    }
    let operation = v
        .hub
        .dirty
        .as_ref()
        .map(|d| d.operation.clone())
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    v.apply_index(HubCommand::Dirty {
        dirty: HubDirty {
            generation: v.hub.generation,
            previous_revision: v.hub.revision,
            roster_revision: v.hub.roster_revision,
            operation,
            fence,
            replicas,
        },
    })
    .await
    .map(Some)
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
        _ => Err("unsupported Hub transfer request".into()),
    }
}

async fn snapshot(host: &Host, v: &View) -> Outcome<(Manifest, Vec<u8>)> {
    let key = v.stream()?;
    let lookup = key.clone();
    let previous = spool(host, move |db| {
        db.meta(OUT, &lookup)?
            .map(|_| db.load(OUT, &lookup))
            .transpose()
    })
    .await?;
    if let Some((meta, body)) = previous {
        let m: Manifest = serde_json::from_slice(&meta).map_err(|_| "corrupt Hub metadata")?;
        m.check(v)?;
        require(
            m.body_hash == hash(&body) && m.bytes == body.len(),
            "corrupt Hub export",
        )?;
        return Ok((m, body));
    }
    let body = archive::export(host, &v.hub.roster).await?;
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
    Ok((manifest, bytes))
}

async fn current(host: &Host, v: &View, m: &Manifest) -> Outcome<()> {
    let now = View::read(host).await?;
    m.check(&now)?;
    require(
        now.me == m.owner
            && now.term == v.term
            && now.leader == v.leader
            && now.hub.transfer == v.hub.transfer
            && m.dirty.replicas.is_subset(&now.members)
            && (now.fence == Some(m.dirty.fence) || now.hub.transfer.is_some()),
        "Hub authority changed",
    )
}

pub(super) async fn replicate(host: &Host, v: &View) -> Outcome<()> {
    let dirty = v.hub.dirty.as_ref().ok_or("no pending Hub write")?;
    if v.hub.transfer.is_none() {
        live(v, dirty.fence).await?
    }
    let (manifest, body) = snapshot(host, v).await?;
    let operation = v.stream()?;
    for to in &dirty.replicas {
        current(host, v, &manifest).await?;
        let Reply::Next { index: start } = call(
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
            start <= body.len().div_ceil(CHUNK),
            "invalid Hub resume offset",
        )?;
        for (index, bytes) in body.chunks(CHUNK).enumerate().skip(start) {
            current(host, v, &manifest).await?;
            let digest = hash(bytes);
            let block = |data| Request::Block {
                operation: operation.clone(),
                index,
                digest: digest.clone(),
                data,
            };
            let mut reply = call(host, v, to, block(None)).await?;
            if matches!(reply, Reply::Need {}) {
                current(host, v, &manifest).await?;
                reply = call(host, v, to, block(Some(bytes.to_vec()))).await?;
            }
            require(
                matches!(reply,Reply::Next{index:next} if next==index+1),
                "unexpected Hub block acknowledgment",
            )?;
        }
    }
    current(host, v, &manifest).await?;
    let digest = manifest.digest()?;
    if v.leader == v.me {
        complete(host, v, &digest).await
    } else {
        expect_ok(call(host, v, &v.leader, Request::Complete { digest }).await?)
    }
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
    let roster = archive::stage(host, &format!("copy-{digest}"), &body).await?;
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

pub(super) async fn complete(host: &Host, v: &View, digest: &str) -> Outcome<()> {
    v.require_leader()?;
    let d = v.hub.dirty.as_ref().ok_or("no pending Hub copy")?;
    let mut receipts = Vec::new();
    for peer in &d.replicas {
        let expected = expected(v, peer, digest)?;
        let receipt = if peer == &v.me {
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
        receipts.push(validate_receipt(&expected, peer, receipt)?);
    }
    v.apply(HubCommand::Clean {
        clean: HubClean { receipts },
    })
    .await
}

#[cfg(test)]
#[path = "receipt_tests.rs"]
mod tests;
