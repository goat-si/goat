use super::*;

const INSTALL: &str = "installation";

pub(in crate::bot::auto_hub) async fn cancel(host: &Host, operation: &str) -> Outcome<()> {
    let v = View::read(host).await?;
    v.apply(HubCommand::Abort {
        generation: v.hub.generation,
        operation: operation.to_owned(),
    })
    .await
}

pub(in crate::bot::auto_hub) async fn adopt(host: &Host, target: &str) -> Outcome<()> {
    prepare(host, target, false, true).await
}

pub(in crate::bot::auto_hub) async fn switch(
    host: &Host,
    target: &str,
    takeover: bool,
) -> Outcome<()> {
    prepare(host, target, takeover, false).await
}

fn clean_target<'a>(v: &'a View, target: &str) -> Outcome<&'a HubReceipt> {
    v.hub
        .clean
        .as_ref()
        .and_then(|c| {
            c.receipts.iter().find(|r| {
                r.replica == target
                    && r.generation == v.hub.generation
                    && r.revision == v.hub.revision
                    && r.roster_revision == v.hub.roster_revision
            })
        })
        .ok_or_else(|| "no complete clean Hub copy on target".into())
}

async fn prepare(host: &Host, target: &str, takeover: bool, adoption: bool) -> Outcome<()> {
    let v = View::read(host).await?;
    v.require_leader()?;
    require(
        v.members.contains(target) && target != v.hub.owner && v.hub.grant.is_some() == adoption,
        "ineligible Hub target",
    )?;
    if let Some(t) = &v.hub.transfer {
        require(
            t.target == target && t.pin != adoption,
            "another Hub move is pending",
        )?;
        return v
            .apply(HubCommand::Prepare {
                transfer: t.clone(),
            })
            .await;
    }
    // Do not invalidate the brain while an admitted turn can still emit.
    // Remote admissions also serialize on this leader's admission mutex.
    // After the probe, a delayed reservation must pass the committed phase CAS.
    let gates = gates(host)?;
    let _admission = gates.admission.lock().await;
    let _drained = if !takeover && v.me == v.hub.owner {
        Some((
            gates
                .writes
                .try_write()
                .map_err(|_| "Hub is draining active writes")?,
            gates
                .claim
                .try_lock()
                .map_err(|_| "Hub is sealing a timer claim")?,
        ))
    } else {
        None
    };
    if v.me == v.hub.owner {
        active_roster(host, &v.hub)?;
    }
    let operation = if let Some(g) = &v.hub.grant {
        require(
            g.machine == target && !v.hub.pinned,
            "wrong Hub adoption target",
        )?;
        if v.hub
            .dirty
            .as_ref()
            .is_some_and(|d| !d.replicas.contains(target))
        {
            // Let the regular reconciliation pass finish the earlier revision.
            return Ok(());
        }
        g.operation.clone()
    } else {
        uuid::Uuid::new_v4().to_string()
    };
    require(v.hub.ready(), "Hub installation incomplete")?;
    if takeover {
        require(
            v.hub.dirty.is_none() && v.voters.len() >= 3 && !v.online.contains(&v.hub.owner),
            "offline Hub takeover unavailable",
        )?;
        clean_target(&v, target)?;
        probe(host, &v, target).await?;
        if let Some(fence) = v.fence {
            let proof = v
                .node
                .check_brain_fence(&v.hub.owner, fence, 0)
                .await
                .map_err(|_| "cannot confirm Hub lease expiry")?;
            require(
                !proof.live && proof.lease.is_some_and(|l| !l.live_at(proof.checked_at_ms)),
                "Hub lease is still live",
            )?;
        }
        if v.me == target {
            verify_copy(host, &v).await?;
        } else {
            expect_ok(call(host, &v, target, Request::Verify {}).await?)?;
        }
    } else {
        probe(host, &v, &v.hub.owner).await?;
        reserve(host, &v, Some(target)).await?;
    }
    v.apply(HubCommand::Prepare {
        transfer: HubTransfer {
            generation: v.hub.generation,
            roster_revision: v.hub.roster_revision,
            operation,
            source: v.hub.owner.clone(),
            target: target.into(),
            pin: !adoption,
        },
    })
    .await
}

pub(super) async fn verify_copy(host: &Host, v: &View) -> Outcome<rank::Rank> {
    let receipt = clean_target(v, &v.me)?;
    let (rank, body) = copy(host, receipt).await?;
    let roster =
        archive::verify_candidate(host, &format!("copy-{}", receipt.digest), &body).await?;
    require(
        roster.keys().eq(v.hub.roster.keys()),
        "invalid Hub copy roster",
    )?;
    Ok(rank)
}

fn install_key(operation: &str, digest: &str) -> String {
    format!("publish-{operation}-{digest}")
}

pub(super) async fn stage(host: &Host, v: &View, operation: &str) -> Outcome<Reply> {
    let t = v.hub.transfer.as_ref().ok_or("no prepared Hub switch")?;
    require(
        t.target == v.me && t.operation == operation && v.hub.dirty.is_none(),
        "wrong Hub installation target",
    )?;
    let receipt = clean_target(v, &v.me)?;
    // Only an adoption installs this computer's own verified seal (g.machine == me).
    let (body, main, digest, expected, own) = if let Some(g) = &v.hub.grant {
        let incumbent = verify_copy(host, v).await?;
        let (s, body) = adoption::verified(host, operation, g).await?;
        require(
            g.destination == *v.node.lineage()
                && g.machine == v.me
                && g.node == v.node.id()
                && g.generation == v.hub.generation,
            "unverified adoption seal",
        )?;
        if s.rank <= incumbent {
            return Ok(Reply::Incumbent {});
        }
        (body, s.main, g.digest.clone(), s.roster, true)
    } else {
        (
            copy(host, receipt).await?.1,
            v.hub.main.clone(),
            receipt.digest.clone(),
            v.hub.roster.clone(),
            false,
        )
    };
    let key = install_key(operation, &digest);
    let roster = if own {
        archive::stage_own(host, &key, &body).await?
    } else {
        archive::stage(host, &key, &body).await?
    };
    require(
        roster.keys().eq(expected.keys()) && roster.contains_key(&main),
        "invalid staged Hub roster",
    )?;
    let now = View::read(host).await?;
    require(
        now.hub == v.hub && now.leader == v.leader && now.node.lineage() == v.node.lineage(),
        "Hub changed during staging",
    )?;
    let meta = encode(&(v.node.lineage(), &digest, &main, &roster))?;
    spool(host, move |db| db.save(INSTALL, &key, &meta, &body)).await?;
    Ok(Reply::Staged {
        operation: operation.into(),
        digest,
        roster,
        main,
    })
}

pub(super) async fn activate(host: &Host, v: &View, operation: &str, digest: &str) -> Outcome<()> {
    require(
        v.me == v.hub.owner
            && v.hub
                .publication
                .as_ref()
                .is_some_and(|p| !p.installed && p.operation == operation && p.digest == digest),
        "Hub activation was not committed",
    )?;
    let key = install_key(operation, digest);
    let lookup = key.clone();
    let (meta, body) = spool(host, move |db| db.load(INSTALL, &lookup)).await?;
    require(
        meta == encode(&(v.node.lineage(), digest, &v.hub.main, &v.hub.roster))?
            && archive::stage(host, &key, &body).await? == v.hub.roster,
        "committed Hub archive unavailable",
    )?;
    let now = View::read(host).await?;
    require(
        now.hub == v.hub && now.leader == v.leader && now.node.lineage() == v.node.lineage(),
        "Hub publication changed",
    )?;
    // Before the bot can act here. A machine that was never sent one keeps its own settings.
    let sent = spool(host, move |db| {
        db.meta(PROACTIVE, PROACTIVE)?
            .map(|_| db.load(PROACTIVE, PROACTIVE).map(|(_, state)| state))
            .transpose()
    })
    .await?;
    if let Some(state) = sent {
        let host = host.clone();
        tokio::task::spawn_blocking(move || {
            crate::bot::proactive::hub_copy::install(&host, &state)
        })
        .await
        .map_err(|_| "proactive settings interrupted")??;
    }
    archive::activate(host, &key).await
}

pub(super) async fn advance(host: &Host, v: &View) -> Outcome<()> {
    v.require_leader()?;
    if let Some(t) = &v.hub.transfer {
        // A live permit may still be completing on the prior owner. Wait out the
        // lease before the expensive stage. The commit checks the quorum clock again.
        if v.fence.is_some() {
            return Ok(());
        }
        let receipt = clean_target(v, &t.target)?;
        probe(host, v, &t.target).await?;
        let staged = if t.target == v.me {
            stage(host, v, &t.operation).await?
        } else {
            call(
                host,
                v,
                &t.target,
                Request::Stage {
                    operation: t.operation.clone(),
                },
            )
            .await?
        };
        if matches!(staged, Reply::Incumbent {}) && v.hub.grant.is_some() {
            return super::cancel(host, &t.operation).await;
        }
        let Reply::Staged {
            operation,
            digest,
            main,
            roster,
        } = staged
        else {
            return Err("Hub target not staged".into());
        };
        require(
            operation == t.operation
                && roster.contains_key(&main)
                && digest
                    == v.hub
                        .grant
                        .as_ref()
                        .map_or(&receipt.digest, |g| &g.digest)
                        .as_str(),
            "wrong staged Hub archive",
        )?;
        super::super::replace_voter(host, &t.target).await?;
        let now = View::read(host).await?;
        now.require_leader()?;
        require(
            now.hub == v.hub
                && now.voters.contains(&t.target)
                && now.node.lineage() == v.node.lineage(),
            "Hub promotion incomplete",
        )?;
        probe(host, &now, &t.target).await?;
        // Commit itself checks expiry at the new quorum's timestamp, including
        // the grace of a newly elected leader. Until then preparation persists.
        now.apply(HubCommand::Commit {
            generation: t.generation,
            operation,
            digest,
            roster,
            main,
        })
        .await
    } else {
        let p = v
            .hub
            .publication
            .as_ref()
            .ok_or("missing Hub publication")?;
        let operation = p.operation.clone();
        let digest = p.digest.clone();
        if v.hub.owner == v.me {
            activate(host, v, &operation, &digest).await?
        } else {
            expect_ok(
                call(
                    host,
                    v,
                    &v.hub.owner,
                    Request::Activate {
                        operation: operation.clone(),
                        digest: digest.clone(),
                    },
                )
                .await?,
            )?;
        }
        v.apply(HubCommand::Installed {
            generation: v.hub.generation,
            operation,
            digest,
        })
        .await
    }
}
