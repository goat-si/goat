use super::super::*;
use super::{COPY, reachable, sole_owner, spool};

pub(in crate::bot::auto_hub::transfer) async fn copy(
    host: &Host,
    receipt: &HubReceipt,
) -> Outcome<(rank::Rank, Vec<u8>)> {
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

pub(in crate::bot::auto_hub::transfer) fn expected(
    v: &View,
    replica: &str,
    digest: &str,
) -> Outcome<HubReceipt> {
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

pub(in crate::bot::auto_hub::transfer) async fn acknowledge(
    host: &Host,
    v: &View,
    digest: &str,
) -> Outcome<HubReceipt> {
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

pub(in crate::bot::auto_hub::transfer) fn validate_receipt(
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

pub(super) fn replacement(
    d: &HubDirty,
    revision: u64,
    replicas: BTreeSet<String>,
) -> Outcome<HubDirty> {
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

pub(super) async fn replace_receivers(
    v: &View,
    d: &HubDirty,
    replicas: BTreeSet<String>,
) -> Outcome<Reply> {
    let dirty = replacement(d, v.hub.revision, replicas)?;
    let index = v
        .apply_index(HubCommand::Dirty {
            dirty: dirty.clone(),
        })
        .await?;
    Ok(Reply::Reserved { dirty, index })
}

pub(in crate::bot::auto_hub::transfer) async fn complete(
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
    let checks = d.replicas.iter();
    let checks = checks.map(|peer| verified_receipt(host, v, digest, peer));
    for result in futures_util::future::join_all(checks).await {
        match result {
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
        // Keep who confirmed and fill up with computers that did not just fail.
        let mut candidates: BTreeSet<_> = receipts.into_iter().map(|r| r.replica).collect();
        // Another leader cannot tell whom the person allows, so it settles for any receipt.
        let enough = if v.me == v.hub.owner {
            standby_count(v)
        } else {
            1
        };
        if candidates.len() < enough {
            let online = reachable(host, v, sealed_boards).await?;
            candidates.extend(online.difference(&d.replicas).cloned());
            if candidates.is_empty() {
                candidates = online;
            }
        }
        let replicas = standbys(host, v, &candidates);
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
