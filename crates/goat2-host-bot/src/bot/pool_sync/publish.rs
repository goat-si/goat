//! Publishing the replica: the snapshot to send, the desktops it goes to, and one sync pass.

use super::*;

/// The desktops a replica goes to, and the way there.
pub(crate) trait ReplicaLink: Send + Sync {
    /// The other desktops of the Pool record (no worker, not this machine).
    fn targets(&self, me: &str) -> impl Future<Output = Vec<String>> + Send;
    fn push(
        &self,
        machine: &str,
        replica: &PoolReplica,
    ) -> impl Future<Output = Result<PoolReplicaAck, PushError>> + Send;
}

/// The host's mesh: the record's members, `pool_replica_push` over Pen 2.
pub(crate) struct MeshLink(pub Host);

impl ReplicaLink for MeshLink {
    async fn targets(&self, me: &str) -> Vec<String> {
        let cp = self.0.control_plane();
        let Some(node) = cp.is_active().then(|| cp.node()).flatten() else {
            return Vec::new();
        };
        let machines: Vec<String> = cp
            .health_snapshot()
            .await
            .members
            .into_iter()
            .map(|m| m.machine.to_string())
            .filter(|m| m != me && !m.is_empty())
            .collect();
        node.read(move |s| {
            machines
                .into_iter()
                .filter(|m| !s.pool_is_worker(m))
                .collect()
        })
        .await
    }

    async fn push(
        &self,
        machine: &str,
        replica: &PoolReplica,
    ) -> Result<PoolReplicaAck, PushError> {
        goat2_host_core::bot::pool_sync::push_replica(&self.0, machine, replica, PUSH_WAIT).await
    }
}

/// What this machine last built and which desktops have it.
#[derive(Debug, Default)]
pub(crate) struct PublishMemo {
    /// What the last snapshot was built from: source bot, thread length, notes, profile, base.
    key: Option<String>,
    built: Option<PoolReplica>,
    last_seq: u64,
    /// Per desktop, the snapshot it took or refused for good.
    pub(super) settled: HashMap<String, Mark>,
}

/// What a sync did, for logs and tests.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SyncReport {
    /// The stand-in answers on this machine after this sync.
    pub standing_in: bool,
    /// The snapshot sent, if any.
    pub published: Option<Mark>,
    /// Desktops that took it (or already had it).
    pub delivered: Vec<String>,
    /// Desktops that refused it or could not be reached, with why.
    pub failed: Vec<(String, PushError)>,
}

/// The snapshot to send now: rebuilt only when what it is built from changed.
pub(super) fn snapshot(
    host: &Host,
    source: &BotProfile,
    base: Option<&PoolReplica>,
    memory_base: Option<String>,
    main: &MainRef,
    held: &HeldBrain,
) -> PoolReplica {
    let memory_rev = std::fs::read(notes::canonical_notes_path(
        &host.options().data_dir,
        source.bot_id.as_str(),
    ))
    .map(|b| notes::revision_of(&String::from_utf8_lossy(&b)))
    .unwrap_or_default();
    let claims_rev = std::fs::read(super::super::proactive::checkpoint::claim_file_path(
        &host.options().data_dir,
        &main.bot_id,
    ))
    .map(|b| notes::revision_of(&String::from_utf8_lossy(&b)))
    .unwrap_or_default();
    let key = format!(
        "{}|{}|{:?}|{}|{}|{}|{:?}|{:?}|{}",
        source.bot_id,
        source.session_thread_id,
        host.store().last_seq(&source.session_thread_id),
        memory_rev,
        claims_rev,
        serde_json::to_string(&profile_of(host, source)).unwrap_or_default(),
        base.map(mark_of),
        memory_base,
        held.fence,
    );
    let mut memo = host
        .bot_services()
        .pool_publish
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if memo.key.as_deref() == Some(key.as_str())
        && let Some(built) = &memo.built
    {
        return built.clone();
    }
    let seq = now_ms().max(memo.last_seq + 1);
    let built = build_replica(
        host,
        source,
        base,
        memory_base,
        &main.bot_id,
        &held.machine,
        held.fence,
        seq,
    );
    memo.last_seq = seq;
    memo.key = Some(key);
    memo.built = Some(built.clone());
    built
}

/// One replication step (the brain keeper runs it after each tick, [`kick`]): the stand-in
/// starts or stops as this machine took or lost the brain, then the brain holder sends its
/// snapshot to every desktop that does not have it yet.
pub(crate) async fn sync_once(host: &Host, link: &impl ReplicaLink) -> SyncReport {
    let mut report = SyncReport::default();
    if super::super::pool::automatic(host) || !host.bot_services().pool_on.load(Ordering::Relaxed) {
        return report;
    }
    let data_dir = host.options().data_dir.clone();
    let journal = match read_journal(&data_dir) {
        Ok(j) => j,
        Err(err) => {
            tracing::warn!(target: "goat2_host_core::bot::pool_sync", %err, "pool replica: pool/join.json unreadable");
            return report;
        }
    };
    let (Some(main), Some(me)) = (journal.main.clone(), journal.machine.clone()) else {
        return report;
    };
    let held = pool_brain::held(host).filter(|h| h.machine == me);
    match standin_step(host, &journal, &main, held.as_ref()).await {
        Ok(on) => report.standing_in = on,
        Err(err) => {
            tracing::warn!(target: "goat2_host_core::bot::pool_sync", %err, "pool replica: the stand-in did not change")
        }
    }
    let Some(held) = held else {
        return report;
    };
    if main.machine == me
        && let Err(err) = absorb(host, &main, &me).await
    {
        // Not sent until it is taken in: a replica without it would replace the stand-in's.
        tracing::warn!(target: "goat2_host_core::bot::pool_sync", %err, "pool replica: the stand-in's replica was not taken in");
        return report;
    }
    let Some((source, base, memory_base)) = answering_bot(host, &journal, &main, &me) else {
        return report;
    };
    let replica = {
        let host = host.clone();
        let main = main.clone();
        let held = held.clone();
        match tokio::task::spawn_blocking(move || {
            snapshot(&host, &source, base.as_ref(), memory_base, &main, &held)
        })
        .await
        {
            Ok(r) => r,
            Err(err) => {
                tracing::warn!(target: "goat2_host_core::bot::pool_sync", %err, "pool replica: snapshot failed");
                return report;
            }
        }
    };
    let mark = mark_of(&replica);
    report.published = Some(mark);
    let bp = &host.bot_services().pool_backpressure;
    let now = now_ms();
    let pending: Vec<String> = link
        .targets(&me)
        .await
        .into_iter()
        .filter(|target| {
            let settled = host
                .bot_services()
                .pool_publish
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .settled
                .get(target)
                .copied();
            settled != Some(mark) && !bp.should_skip_peer(target, mark.fence, now)
        })
        .collect();
    let outcomes =
        super::super::pool_backpressure::run_bounded(bp.push_semaphore(), pending, |target| {
            let replica = &replica;
            async move { link.push(&target, replica).await }
        })
        .await;
    for (target, outcome) in outcomes {
        let settle = match &outcome {
            Ok(_) | Err(PushError::TooOld) => true,
            Err(PushError::Refused { retryable, .. }) => !retryable,
            Err(PushError::Unreachable(_)) => false,
        };
        if settle {
            bp.record_peer_success(&target);
            host.bot_services()
                .pool_publish
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .settled
                .insert(target.clone(), mark);
        } else if matches!(&outcome, Err(PushError::Refused { .. })) {
            // Back off only from a desktop that answered busy. An unreachable desktop (asleep) is
            // tried on every step as before, so a waking main gets its stand-in's replica at once.
            bp.record_peer_failure(&target, mark.fence, now_ms());
        }
        match outcome {
            Ok(_) => report.delivered.push(target),
            Err(err) => {
                tracing::debug!(target: "goat2_host_core::bot::pool_sync", %target, ?err, "pool replica not delivered");
                report.failed.push((target, err));
            }
        }
    }
    report
}
