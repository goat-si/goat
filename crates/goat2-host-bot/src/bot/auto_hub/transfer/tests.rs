use super::*;

fn receipt() -> HubReceipt {
    HubReceipt {
        generation: 1,
        revision: 5,
        roster_revision: 3,
        operation: "op".into(),
        fence: 23,
        digest: "a".repeat(64),
        replica: "B".into(),
    }
}

#[test]
fn no_ack_from_another_revision_or_device_can_clean_the_write() {
    let expected = receipt();
    for n in 0..7 {
        let mut reply = receipt();
        match n {
            0 => reply.generation += 1,
            1 => reply.revision += 1,
            2 => reply.roster_revision += 1,
            3 => reply.operation.push('a'),
            4 => reply.fence += 1,
            5 => reply.digest = "b".repeat(64),
            _ => reply.replica = "C".into(),
        }
        assert!(validate_receipt(&expected, "B", reply).is_err());
    }
    assert!(validate_receipt(&expected, "C", receipt()).is_err());
    assert_eq!(
        validate_receipt(&expected, "B", receipt()).unwrap(),
        expected
    );
}

#[test]
fn version_sender_target_and_revision_are_mandatory() {
    let scope = Scope {
        v: 1,
        cluster: "cluster".into(),
        term: 2,
        generation: 1,
        roster_revision: 1,
        revision: 3,
        from: "A".into(),
        to: "B".into(),
    };
    let value = serde_json::to_value(Message {
        scope: scope.clone(),
        request: Request::Probe {},
    })
    .unwrap();
    assert!(decode(&scope, value.clone()).is_ok());
    for key in [
        "term",
        "generation",
        "revision",
        "roster_revision",
        "v",
        "extra",
        "cluster",
        "from",
        "to",
    ] {
        let mut other = value.clone();
        other["scope"][key] = serde_json::json!(9);
        assert!(decode(&scope, other).is_err());
    }
    let mut other = value;
    other["request"]["extra"] = serde_json::json!(true);
    assert!(decode(&scope, other).is_err());
}

#[tokio::test]
async fn solo_must_drain_and_verify_the_exact_seal_before_retirement() {
    use crate::bot::HostBots as _;
    use crate::control_plane::{ControlPlaneConfig, ControlPlaneHandle, ControlPlaneMode};
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use goat2_control::Command;

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let mut options = HostOptions::new(
        dir.path().to_owned(),
        0,
        "fixture".into(),
        "/local-only".into(),
    );
    options.bot_runtime = Some(crate::BotService::FACTORY);
    let host = Host::open(
        options,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.bot_services().pool_switch.set(false).unwrap();
    host.start(&[]).await.unwrap();
    let mut config = ControlPlaneConfig::standalone(dir.path().to_owned(), "solo".into());
    config.mode = ControlPlaneMode::Auto;
    let cp = ControlPlaneHandle::start(config).await.unwrap();
    assert!(host.control_plane_slot().set(cp.clone()).is_ok());
    let node = cp.node().unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(12), async {
        while !node
            .read(|s| s.home.as_deref() == Some("solo") && s.entry_format_of(node.id()) >= 4)
            .await
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("automatic solo Home and format");
    let claim = node
        .propose(Command::PoolMainClaim {
            machine: "solo".into(),
            bot_id: "goat".into(),
            node: node.id(),
        })
        .await
        .unwrap()
        .1;
    assert!(node.read(|s| s.pool.main.is_some()).await, "{claim:?}");
    let result = node
        .propose(
            HubCommand::Initialize {
                owner: "solo".into(),
                node: node.id(),
                roster: [("solo/goat".into(), "goat".into())].into(),
            }
            .into(),
        )
        .await
        .unwrap()
        .1;
    assert!(matches!(result, Response::HubApplied { .. }), "{result:?}");
    let destination = LineageId {
        n: 1,
        id: uuid::Uuid::new_v4().to_string(),
    };
    // The desktop may be frozen before the first regular keeper tick, or
    // resume from a freeze marker after a crash with no live lease.
    crate::bot::auto_hub::barrier::freeze(&host).await.unwrap();
    seal(&host, destination.clone(), 2, 42, "early")
        .await
        .unwrap();
    assert!(host.bot_runtime().bot_writes_frozen(&host));
    crate::bot::auto_hub::barrier::thaw(&host);
    let lease = node
        .propose(Command::PoolBrainAcquire {
            machine: "solo".into(),
            node: node.id(),
            ttl_ms: 60_000,
            wall_ms: node.now_ms(),
            waited_ms: 0,
        })
        .await
        .unwrap()
        .1;
    assert!(
        matches!(lease, Response::PoolBrain { granted: true, .. }),
        "{lease:?}"
    );
    let guard = begin(&host).await.unwrap();
    assert!(
        seal(&host, destination.clone(), 2, 42, "join")
            .await
            .is_err()
    );
    assert!(flush(&host).await.is_err());
    drop(guard);
    flush(&host).await.unwrap();
    let grant = seal(&host, destination.clone(), 2, 42, "join")
        .await
        .unwrap();
    assert_eq!(
        seal(&host, destination.clone(), 2, 42, "join")
            .await
            .unwrap(),
        grant
    );
    assert!(seal(&host, destination, 2, 43, "join").await.is_err());
    for i in 0..8 {
        let mut changed = grant.clone();
        match i {
            0 => changed.grant.generation += 1,
            1 => changed.grant.operation.push('x'),
            2 => changed.grant.source.id.push('x'),
            3 => changed.grant.destination.id.push('x'),
            4 => changed.grant.machine.push('x'),
            5 => changed.grant.node += 1,
            6 => changed.seal_digest.push('x'),
            _ => changed.grant.digest.push('x'),
        }
        assert!(verify_grant(&host, &changed).await.is_err());
    }
    verify_grant(&host, &grant).await.unwrap();
    verify_grant(&host, &grant).await.unwrap();
    node.propose(Command::ScheduleFire {
        task_id: "new-task".into(),
        occurrence: "2026-01-03T00:00:00.000Z".into(),
        firing_id: "receipt".into(),
    })
    .await
    .unwrap();
    assert!(
        verify_grant(&host, &grant).await.is_err(),
        "inventory changed after sealing"
    );
    assert!(switch(&host, "unbound", true).await.is_err());
    assert!(node.read(|s| s.hub.as_ref().unwrap().ready()).await);
    host.shutdown().await;
    cp.shutdown().await;
}

#[tokio::test]
async fn auto_hub_writer_waits_out_exclusive_seal_then_rechecks_authority() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        crate::core::HostOptions::new(
            dir.path().to_owned(),
            0,
            "fixture".into(),
            "/local-only".into(),
        ),
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let g = gates(&host).unwrap();
    let seal = g.writes.try_write().unwrap();
    let mut writer = std::pin::pin!(begin(&host));
    assert!(futures_util::poll!(&mut writer).is_pending());
    drop(seal);
    assert!(matches!(writer.await, Err(e) if e == "inactive Hub"));
    host.shutdown().await;
}

async fn wait_receivers_caught_up(owner: &Host, receivers: &[&Host]) {
    let owner_node = owner.control_plane().node().unwrap();
    let target = owner_node
        .raft()
        .wait(Some(std::time::Duration::ZERO))
        .metrics(|_| true, "leader log")
        .await
        .expect("leader metrics")
        .last_log_index
        .unwrap_or(0);
    let ids: Vec<u64> = receivers
        .iter()
        .map(|r| r.control_plane().node().unwrap().id())
        .collect();
    owner_node
        .raft()
        .wait(Some(std::time::Duration::from_secs(10)))
        .metrics(
            |m| {
                ids.iter().all(|id| {
                    m.replication
                        .as_ref()
                        .and_then(|r| r.get(id))
                        .copied()
                        .flatten()
                        .is_some_and(|log| log.index() >= target)
                })
            },
            "owner sees receivers caught up",
        )
        .await
        .expect("receivers matched leader log");
    for receiver in receivers {
        let node = receiver.control_plane().node().unwrap();
        node.raft()
            .wait(Some(std::time::Duration::from_secs(10)))
            .metrics(
                |m| m.last_applied.is_some_and(|log| log.index() >= target),
                "receiver applied leader log",
            )
            .await
            .expect("receiver applied leader log");
    }
}

fn receiver_gates(receivers: &[&Host]) -> Vec<Arc<Gates>> {
    receivers.iter().map(|r| gates(r).unwrap()).collect()
}

async fn lock_gates(all_gates: &[Arc<Gates>]) -> Vec<tokio::sync::MutexGuard<'_, ()>> {
    let mut guards = Vec::with_capacity(all_gates.len());
    for g in all_gates {
        let guard = g.incoming.lock().await;
        // Drain any stale permit left over from an earlier offer on this gate.
        let _ = futures_util::poll!(std::pin::pin!(g.offered.notified()));
        guards.push(guard);
    }
    guards
}

async fn wait_any_offered(all_gates: &[Arc<Gates>]) {
    let waiters: Vec<_> = all_gates
        .iter()
        .map(|g| Box::pin(g.offered.notified()))
        .collect();
    let _ = futures_util::future::select_all(waiters).await;
}

pub(in crate::bot::auto_hub) async fn blocked_receiver(owner: &Host, receivers: &[&Host]) {
    use std::time::Duration;
    use tokio::time::timeout;
    let all_gates = receiver_gates(receivers);
    let blocked = lock_gates(&all_gates).await;
    let first = owner.bot_runtime().begin_bot_write(owner).await.unwrap();
    let peer = owner.bot_runtime().begin_bot_write(owner).await.unwrap();
    peer.finish(owner).await.expect("overlapping local write");
    timeout(Duration::from_secs(5), first.finish(owner))
        .await
        .expect("local completion waited for a receiver")
        .unwrap();
    wait_receivers_caught_up(owner, receivers).await;
    let v = View::read(owner).await.unwrap();
    assert!(v.hub.clean.is_none());
    let copying = tick(owner);
    tokio::pin!(copying);
    tokio::select! {
        result = &mut copying => panic!("copy finished despite blocked receiver: {result:?}"),
        result = timeout(Duration::from_secs(15), wait_any_offered(&all_gates)) => result.expect("immutable sender snapshot"),
    }
    let next = timeout(
        Duration::from_secs(5),
        owner.bot_runtime().begin_bot_write(owner),
    )
    .await
    .expect("new admission waited for a receiver")
    .unwrap();
    let pending = View::read(owner).await.unwrap();
    assert!(pending.hub.revision > v.hub.revision && pending.hub.clean.is_none());
    next.finish(owner).await.unwrap();
    drop(blocked);
    let _superseded = copying.await;
    assert!(View::read(owner).await.unwrap().hub.clean.is_none());
    let receipt = super::super::tests::clean(owner).await;
    assert!(receipt.revision >= pending.hub.revision);
}

pub(in crate::bot::auto_hub) async fn timer_admission(owner: &Host, receivers: &[&Host]) {
    let turn = owner.bot_runtime().begin_bot_write(owner).await.unwrap();
    let mut claims = 0;
    let result = owner
        .bot_runtime()
        .claim_bot_timers(owner, &mut || claims += 1, &mut |_: &str| ())
        .await;
    assert!(result.is_err());
    assert_eq!(
        claims, 0,
        "must not advance a timer under another active turn"
    );
    turn.finish(owner).await.unwrap();
    wait_receivers_caught_up(owner, receivers).await;
    let all_gates = receiver_gates(receivers);
    let blocked = lock_gates(&all_gates).await;
    {
        let mut claim = || claims += 1;
        let mut release = |error: &str| panic!("a sealed claim was released: {error}");
        let sealing = owner
            .bot_runtime()
            .claim_bot_timers(owner, &mut claim, &mut release);
        tokio::pin!(sealing);
        tokio::select! {
            result = &mut sealing => panic!("timer sealed despite blocked receiver: {result:?}"),
            result = tokio::time::timeout(std::time::Duration::from_secs(15), wait_any_offered(&all_gates)) => result.unwrap(),
        }
        // The claim is captured. A bot write must not wait for the receiver.
        assert!(gates(owner).unwrap().writes.try_read().is_ok());
        drop(blocked);
        sealing.await.unwrap();
    }
    assert_eq!(claims, 1);
    assert!(View::read(owner).await.unwrap().hub.clean.is_some());
}

/// Runs a copy whose receivers do not answer and starts an ordinary bot write next to it. The
/// write must be admitted while the copy still waits, under a revision of its own.
pub(in crate::bot) async fn write_during_copy<T>(
    owner: &Host,
    receivers: &[&Host],
    copy: impl Future<Output = T>,
) -> T {
    use std::time::Duration;
    use tokio::time::timeout;
    wait_receivers_caught_up(owner, receivers).await;
    let all_gates = receiver_gates(receivers);
    let blocked = lock_gates(&all_gates).await;
    tokio::pin!(copy);
    tokio::select! {
        _ = &mut copy => panic!("copy finished despite blocked receivers"),
        result = timeout(Duration::from_secs(15), wait_any_offered(&all_gates)) => result.expect("copy offered"),
    }
    let copied = View::read(owner).await.unwrap().hub;
    let write = timeout(
        Duration::from_secs(5),
        owner.bot_runtime().begin_bot_write(owner),
    )
    .await
    .expect("a bot write waited for a slow receiver")
    .unwrap();
    let pending = View::read(owner).await.unwrap().hub;
    assert!(
        pending.revision > copied.revision && pending.clean.is_none(),
        "the write needs a revision of its own"
    );
    write.finish(owner).await.unwrap();
    drop(blocked);
    copy.await
}

/// Copies go off while a copy is still at receivers that do not answer (#7510). The copy ends, so
/// `work` does not wait for those receivers, and the revision is released without a certificate.
pub(in crate::bot::auto_hub) async fn off_during_copy(
    owner: &Host,
    receivers: &[&Host],
    work: impl Future<Output = ()>,
) {
    use std::time::Duration;
    use tokio::time::timeout;
    let write = owner.bot_runtime().begin_bot_write(owner).await.unwrap();
    write.finish(owner).await.unwrap();
    wait_receivers_caught_up(owner, receivers).await;
    let all_gates = receiver_gates(receivers);
    let blocked = lock_gates(&all_gates).await;
    let copying = tick(owner);
    tokio::pin!(copying);
    tokio::select! {
        result = &mut copying => panic!("copy finished despite blocked receivers: {result:?}"),
        result = timeout(Duration::from_secs(15), wait_any_offered(&all_gates)) => result.expect("copy offered"),
    }
    super::super::tests::replicate(owner, false);
    let (ended, ()) = tokio::join!(copying, work);
    ended.expect("a copy nobody wants any more is no failure");
    tick(owner).await.expect("coordinator pass");
    let released = View::read(owner).await.unwrap().hub;
    assert!(released.dirty.is_none() && released.clean.is_none());
    drop(blocked);
}

/// Copies go off while a timer claim is being sealed (#7510): its occurrences are put back, and the
/// next claim fires them without a copy.
pub(in crate::bot::auto_hub) async fn off_during_claim(owner: &Host, receivers: &[&Host]) {
    use std::time::Duration;
    use tokio::time::timeout;
    super::super::tests::clean(owner).await;
    wait_receivers_caught_up(owner, receivers).await;
    let all_gates = receiver_gates(receivers);
    let blocked = lock_gates(&all_gates).await;
    let (mut claims, mut released) = (0, Vec::new());
    {
        let mut claim = || claims += 1;
        let mut release = |why: &str| released.push(why.to_owned());
        let sealing = claim_timers(owner, &mut claim, &mut release);
        tokio::pin!(sealing);
        tokio::select! {
            result = &mut sealing => panic!("timer sealed despite blocked receiver: {result:?}"),
            result = timeout(Duration::from_secs(15), wait_any_offered(&all_gates)) => result.unwrap(),
        }
        super::super::tests::replicate(owner, false);
        let ended = timeout(Duration::from_secs(5), sealing).await;
        ended
            .expect("a claim waited for a copy nobody wants")
            .expect_err("an unsealed claim must not fire");
    }
    assert_eq!((claims, released.len()), (1, 1));
    claim_timers(owner, &mut || claims += 1, &mut |why| {
        panic!("released: {why}")
    })
    .await
    .expect("the next claim needs no copy");
    assert_eq!(claims, 2);
    let hub = View::read(owner).await.unwrap().hub;
    assert!(hub.dirty.is_none() && hub.clean.is_none());
    drop(blocked);
}

/// Copies the pending revision to a receiver that does not answer and to a healthy one. The healthy
/// one gets the whole copy meanwhile, and the stalled one gives up its own copy after a bound.
pub(in crate::bot::auto_hub) async fn stalled_receiver(
    owner: &Host,
    stalled: &Host,
    healthy: &Host,
) {
    use std::time::Duration;
    use tokio::time::timeout;
    let g = gates(owner).unwrap();
    let write = owner.bot_runtime().begin_bot_write(owner).await.unwrap();
    write.finish(owner).await.unwrap();
    let v = View::read(owner).await.unwrap();
    let dirty = HubDirty {
        previous_revision: v.hub.revision,
        replicas: ["second".to_owned(), "third".to_owned()].into(),
        ..v.hub.dirty.clone().unwrap()
    };
    v.apply(HubCommand::Dirty { dirty }).await.unwrap();
    wait_receivers_caught_up(owner, &[stalled, healthy]).await;
    let v = View::read(owner).await.unwrap();
    let key = v.stream().unwrap();
    let blocked_gate = receiver_gates(&[stalled]);
    let blocked = lock_gates(&blocked_gate).await;
    // Far beyond this test: only a concurrent copy can reach the healthy receiver.
    *g.stall.lock().unwrap() = Some(Duration::from_secs(600));
    {
        let copying = seal_once(owner, &v, g.drain().unwrap());
        tokio::pin!(copying);
        let received = timeout(Duration::from_secs(15), async {
            loop {
                let key = key.clone();
                if spool(healthy, move |db| db.load(COPY, &key)).await.is_ok() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
        tokio::select! {
            _ = &mut copying => panic!("the copy ignored its stalled receiver"),
            result = received => result.expect("a stalled receiver held up the healthy one"),
        }
    }

    // The bound ends the stalled copy, and the healthy voter certifies the revision instead.
    *g.stall.lock().unwrap() = Some(Duration::from_millis(300));
    timeout(Duration::from_secs(20), super::super::tests::clean(owner))
        .await
        .expect("a stalled receiver kept the copy from finishing");
    assert!(g.copying.try_lock().is_ok());
    let hub = View::read(owner).await.unwrap().hub;
    let receipts = hub.clean.unwrap().receipts;
    assert_eq!(
        receipts.iter().map(|r| &r.replica).collect::<Vec<_>>(),
        ["third"]
    );
    drop(blocked);
    *g.stall.lock().unwrap() = None;
}

/// Every receiver refuses the copy: selecting another standby must not restart the export at once.
pub(in crate::bot::auto_hub) async fn refused_copies_back_off(owner: &Host) {
    let write = owner.bot_runtime().begin_bot_write(owner).await.unwrap();
    write.finish(owner).await.unwrap();
    let mut last: Option<Outcome<()>> = None;
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        while !matches!(&last, Some(Err(e)) if e.contains("Hub retry in")) {
            last = Some(tick(owner).await);
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("a refused copy never backed off: {last:?}"));
    let waiting = View::read(owner).await.unwrap().hub.revision;
    assert!(tick(owner).await.is_err());
    assert_eq!(View::read(owner).await.unwrap().hub.revision, waiting);
}

/// A move that starts while a timer claim is being sealed would install the claim's saved copy.
pub(in crate::bot::auto_hub) async fn move_waits_for_claim(owner: &Host, target: &str) {
    super::super::tests::clean(owner).await;
    let g = gates(owner).unwrap();
    let claim = g.claim.try_lock().unwrap();
    let error = switch(owner, target, false).await.unwrap_err();
    assert_eq!(error, "Hub is sealing a timer claim");
    let hub = View::read(owner).await.unwrap().hub;
    assert!(hub.transfer.is_none() && hub.dirty.is_none());
    drop(claim);
}

pub(in crate::bot::auto_hub) async fn flush_admits_writes(owner: &Host, receivers: &[&Host]) {
    let first = owner.bot_runtime().begin_bot_write(owner).await.unwrap();
    first.finish(owner).await.unwrap();
    let flushed = write_during_copy(
        owner,
        receivers,
        owner.bot_runtime().finish_bot_write(owner, true),
    )
    .await;
    assert!(
        flushed.is_err(),
        "a superseded copy cannot confirm the flush"
    );
    assert!(View::read(owner).await.unwrap().hub.clean.is_none());
    super::super::tests::clean(owner).await;
    owner
        .bot_runtime()
        .finish_bot_write(owner, true)
        .await
        .expect("an undisturbed flush confirms");
}

/// Debug builds give each await of a nested future its own stack slot, so a large leaf future is
/// paid again in every caller's poll frame. The ~25 KB Pen RPC future carried inline through the
/// Hub copy path (tick, flush, replicate, seal, send) overflowed 2 MiB test and tokio worker
/// stacks. With the RPC boxed in `Mesh::ask_with_features` these futures stay near 8 KB.
#[test]
fn hub_write_and_copy_futures_stay_small_for_debug_stacks() {
    fn size<'a, F: std::future::Future>(_: &impl Fn(&'a Host) -> F) -> usize {
        std::mem::size_of::<F>()
    }
    fn claim_size<'a, F: std::future::Future>(
        _: &impl Fn(&'a Host, &'a mut (dyn FnMut() + Send), &'a mut (dyn FnMut(&str) + Send)) -> F,
    ) -> usize {
        std::mem::size_of::<F>()
    }
    const BUDGET: usize = 16 * 1024;
    for (name, bytes) in [
        ("begin", size(&begin)),
        ("flush", size(&flush)),
        ("tick", size(&tick)),
        ("claim_timers", claim_size(&claim_timers)),
    ] {
        assert!(
            bytes <= BUDGET,
            "{name} future is {bytes} bytes, over {BUDGET}"
        );
    }
}

pub(in crate::bot::auto_hub) async fn race_idle_copy(owner: &Host, learner: &Host) {
    wait_receivers_caught_up(owner, &[learner]).await;
    let g = gates(owner).unwrap();
    // Suspend reserve_write after it has read the revision, before its peer probe.
    let writer = g.writes.read().await;
    let admission = g.admission.lock().await;
    let v = View::read(owner).await.unwrap();
    assert_eq!(v.me, v.leader);
    assert_eq!(v.me, v.hub.owner);
    assert!(v.hub.ready() && v.fence.is_some());
    assert!(v.hub.clean.is_none() && v.hub.dirty.is_none());
    assert!(v.online.contains("second"));

    let idle = tick(owner).await;
    reserve(owner, &v, None)
        .await
        .unwrap_or_else(|e| panic!("first write refused: {e}, idle copy: {idle:?}"))
        .expect("committed reservation");
    idle.unwrap();
    drop(admission);
    drop(writer);
    let receipt = super::super::tests::clean(owner).await;
    assert_eq!(receipt.replica, "second");
    assert_eq!(receipt.revision, v.hub.revision + 1);
}

#[test]
fn block_wire_codec_compresses_for_capable_peers_stays_legacy_compatible_and_rejects_bombs() {
    // Highly compressible JSON-like 64 KiB archive block.
    let sample = br#"{"type":"user.notified","text":"hello world repeated payload "}"#;
    let mut payload = Vec::with_capacity(CHUNK);
    while payload.len() < CHUNK {
        let take = (CHUNK - payload.len()).min(sample.len());
        payload.extend_from_slice(&sample[..take]);
    }
    let digest = hash(&payload);

    // Capable peer: BlockEncoded with zstd+base64 is vastly smaller than legacy JSON int array.
    let encoded_req = encode_block("op".into(), 0, digest.clone(), &payload, true);
    let legacy_req = encode_block("op".into(), 0, digest.clone(), &payload, false);
    let encoded_json = serde_json::to_vec(&encoded_req).unwrap();
    let legacy_json = serde_json::to_vec(&legacy_req).unwrap();
    assert!(
        encoded_json.len() * 20 < legacy_json.len(),
        "expected >=20x reduction on compressible 64 KiB JSON block (encoded={} B, legacy={} B)",
        encoded_json.len(),
        legacy_json.len()
    );
    match encoded_req {
        Request::BlockEncoded {
            encoding, data_b64, ..
        } => {
            assert_eq!(encoding, BlockEncoding::Zstd);
            assert_eq!(decode_block(encoding, &data_b64).unwrap(), payload);
        }
        _ => panic!("expected BlockEncoded for capable peer"),
    }
    match legacy_req {
        Request::Block {
            data: Some(raw), ..
        } => assert_eq!(raw, payload),
        _ => panic!("expected legacy Block for older peer"),
    }

    // Incompressible payload falls back to BlockEncoding::Raw (still base64, ~2.6x smaller than JSON int array).
    let mut prng: u64 = 0x9e37_79b9_7f4a_7c15;
    let random_chunk: Vec<u8> = (0..CHUNK)
        .map(|_| {
            prng ^= prng << 13;
            prng ^= prng >> 7;
            prng ^= prng << 17;
            prng as u8
        })
        .collect();
    let raw_req = encode_block("op".into(), 1, hash(&random_chunk), &random_chunk, true);
    let raw_json = serde_json::to_vec(&raw_req).unwrap();
    let legacy_rand_json = serde_json::to_vec(&encode_block(
        "op".into(),
        1,
        hash(&random_chunk),
        &random_chunk,
        false,
    ))
    .unwrap();
    assert!(
        raw_json.len() * 2 < legacy_rand_json.len(),
        "raw base64 must beat legacy JSON int array by >2x (raw={}, legacy={})",
        raw_json.len(),
        legacy_rand_json.len()
    );
    match raw_req {
        Request::BlockEncoded {
            encoding, data_b64, ..
        } => {
            assert_eq!(encoding, BlockEncoding::Raw);
            assert_eq!(decode_block(encoding, &data_b64).unwrap(), random_chunk);
        }
        _ => panic!("expected BlockEncoded::Raw"),
    }

    // Oversized base64 rejected before decode.
    let huge_b64 = "A".repeat(CHUNK.div_ceil(3) * 4 + 4);
    assert!(decode_block(BlockEncoding::Raw, &huge_b64).is_err());

    // Zstd decompression bomb (> CHUNK decompressed from tiny compressed frame) rejected.
    let bomb = zstd::bulk::compress(&vec![0u8; CHUNK + 1], 3).unwrap();
    let bomb_b64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &bomb);
    assert!(decode_block(BlockEncoding::Zstd, &bomb_b64).is_err());
}
