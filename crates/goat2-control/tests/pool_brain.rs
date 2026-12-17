//! The Pool's brain on a real three-voter record (W2-Pool-2): a sleeping holder loses the brain to
//! an online desktop with a higher seq and fence, the woken holder's old fence is refused (one
//! answer per request, never two), a holder cut off from the quorum is refused although its lease
//! has time left, a worker never gets the brain, and with the Pool switch off admitting a machine
//! records nothing of the Pool.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_control::node::{BrainFence, FenceCheckError, ProposeError};
use goat2_control::state::{
    Command, LineageId, POOL_FOUNDER_KEY, PoolRefusal, Response, pool_worker_key,
};
use goat2_control::store::{MemLogStore, StateMachineStore};
use goat2_control::transport::{ControlTransport, RaftRequest, RaftResponse, TransportError};
use goat2_control::{ControlNode, ControlTimings, NodeConfig, NodeId};
use openraft::async_runtime::WatchReceiver;
use openraft::{BasicNode, ServerState};

const TTL: u64 = 15_000;
const MARGIN: u64 = 5_000;

/// Nodes by id; a node in `cut` reaches nobody and nobody reaches it (a sleeping laptop).
#[derive(Default)]
struct Mesh {
    nodes: Mutex<BTreeMap<NodeId, Arc<ControlNode>>>,
    cut: Mutex<BTreeSet<NodeId>>,
}

/// One node's view of the mesh.
struct Link {
    me: NodeId,
    mesh: Arc<Mesh>,
}

impl ControlTransport for Link {
    async fn call(
        &self,
        target: NodeId,
        _addr: &str,
        request: RaftRequest,
    ) -> Result<RaftResponse, TransportError> {
        let cut = {
            let cut = self.mesh.cut.lock().unwrap();
            cut.contains(&self.me) || cut.contains(&target)
        };
        if cut {
            return Err(TransportError::Unreachable(format!(
                "{} -/- {target}",
                self.me
            )));
        }
        let node = self
            .mesh
            .nodes
            .lock()
            .unwrap()
            .get(&target)
            .cloned()
            .ok_or_else(|| TransportError::Unreachable(format!("unknown node {target}")))?;
        Ok(node.handle(request).await)
    }
}

impl Mesh {
    fn cut(&self, id: NodeId) {
        self.cut.lock().unwrap().insert(id);
    }

    fn heal(&self, id: NodeId) {
        self.cut.lock().unwrap().remove(&id);
    }
}

/// The record's clock, moved by the test (every leader stamps entries with it).
#[derive(Clone, Default)]
struct Clock(Arc<AtomicU64>);

impl Clock {
    fn set(&self, ms: u64) {
        self.0.store(ms, Ordering::SeqCst);
    }

    fn as_clock(&self) -> goat2_control::node::Clock {
        let c = self.0.clone();
        Arc::new(move || c.load(Ordering::SeqCst))
    }
}

async fn start_node(mesh: &Arc<Mesh>, clock: &Clock, id: NodeId) -> Arc<ControlNode> {
    let timings = ControlTimings {
        heartbeat_ms: 80,
        election_min_ms: 250,
        election_max_ms: 450,
    };
    start_node_with(mesh, clock, id, timings).await
}

async fn start_node_with(
    mesh: &Arc<Mesh>,
    clock: &Clock,
    id: NodeId,
    timings: ControlTimings,
) -> Arc<ControlNode> {
    let node = Arc::new(
        ControlNode::start(
            NodeConfig::voter(id, LineageId::first(), timings),
            Arc::new(Link {
                me: id,
                mesh: mesh.clone(),
            }),
            MemLogStore::default(),
            StateMachineStore::default(),
            clock.as_clock(),
        )
        .await
        .expect("start node"),
    );
    mesh.nodes.lock().unwrap().insert(id, node.clone());
    node
}

async fn leader_among(nodes: &[&Arc<ControlNode>]) -> NodeId {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        for n in nodes {
            let m = n.raft().metrics().borrow_watched().clone();
            if m.state == ServerState::Leader
                && nodes
                    .iter()
                    .all(|o| o.raft().metrics().borrow_watched().current_leader == Some(n.id()))
            {
                return n.id();
            }
        }
        assert!(tokio::time::Instant::now() < deadline, "no leader in time");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Proposes through `node` (forwarded when it is not the leader), retrying while a leader starts.
async fn propose(node: &ControlNode, cmd: Command) -> Response {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        match node.propose_or_forward(cmd.clone()).await {
            Ok((_, r)) => return r,
            Err(err) => {
                assert!(tokio::time::Instant::now() < deadline, "{err}");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    }
}

async fn record_format(node: &ControlNode) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while let Err(err) = node.record_entry_format().await {
        assert!(tokio::time::Instant::now() < deadline, "{err}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// An acquire with the requester's clock (the record's clock in these tests).
fn acquire(clock: &Clock, machine: &str, node: NodeId) -> Command {
    Command::PoolBrainAcquire {
        machine: machine.into(),
        node,
        ttl_ms: TTL,
        wall_ms: clock.0.load(Ordering::SeqCst),
        // The test's requesters ask again only after a record clock ttl, which stands for a ttl
        // of their monotonic clock (the record answers a first ask as pending whatever this says).
        waited_ms: TTL,
    }
}

/// The host's rule: the main bot's reply goes out only after a quorum confirmed its fence.
/// Returns whether it went out; `sent` counts every reply that did.
async fn reply_if_fenced(
    node: &ControlNode,
    machine: &str,
    fence: u64,
    sent: &AtomicU64,
) -> Result<BrainFence, FenceCheckError> {
    let answer = node.check_brain_fence(machine, fence, MARGIN).await;
    if matches!(answer, Ok(BrainFence { live: true, .. })) {
        sent.fetch_add(1, Ordering::SeqCst);
    }
    answer
}

/// m-a (node 1) and m-b (node 2) are desktops, cc-w (node 3) a worker; all record format 3.
async fn pool(mesh: &Arc<Mesh>, clock: &Clock) -> Vec<Arc<ControlNode>> {
    let mut nodes = Vec::new();
    for id in [1u64, 2, 3] {
        nodes.push(start_node(mesh, clock, id).await);
    }
    nodes[0]
        .initialize(BTreeMap::from([
            (1, BasicNode::new("m-a")),
            (2, BasicNode::new("m-b")),
            (3, BasicNode::new("cc-w")),
        ]))
        .await
        .expect("initialize");
    leader_among(&nodes.iter().collect::<Vec<_>>()).await;
    for n in &nodes {
        record_format(n).await;
    }
    propose(
        &nodes[2],
        Command::DesiredSet {
            key: pool_worker_key("cc-w"),
            spec_json: "1".into(),
            expected: None,
        },
    )
    .await;
    nodes
}

fn granted(r: Response) -> (u64, u64) {
    match r {
        Response::PoolBrain {
            lease,
            granted: true,
        } => (lease.lease_seq, lease.fence),
        other => panic!("not granted: {other:?}"),
    }
}

/// ① sleep -> online desktop takes over with a higher (seq, fence); ② the woken holder's old
/// fence is refused, so each request is answered once; ④ the worker is refused.
#[tokio::test]
async fn a_sleeping_holder_is_replaced_and_its_old_fence_never_answers_after_it_wakes() {
    let mesh = Arc::new(Mesh::default());
    let clock = Clock::default();
    clock.set(1_000);
    let nodes = pool(&mesh, &clock).await;
    let (a, b, w) = (&nodes[0], &nodes[1], &nodes[2]);
    let sent = AtomicU64::new(0);

    // ④ The worker never gets the brain, even with nobody holding it.
    assert_eq!(
        propose(w, acquire(&clock, "cc-w", 3)).await,
        Response::PoolRefused {
            reason: PoolRefusal::Worker
        }
    );

    let (seq_a, fence_a) = granted(propose(a, acquire(&clock, "m-a", 1)).await);
    assert_eq!(seq_a, 1);
    assert!(
        reply_if_fenced(a, "m-a", fence_a, &sent)
            .await
            .unwrap()
            .live
    );
    assert_eq!(sent.load(Ordering::SeqCst), 1);

    // m-a goes to sleep: cut off, no renewals. Its lease runs out on the record's clock.
    mesh.cut(1);
    clock.set(1_000 + TTL + 5_000);
    leader_among(&[b, w]).await;
    // ① The online desktop takes the brain with the next seq and a higher fence, once the lease
    // ran out on the record's clock (a failover gives it one more ttl from the new leader's first
    // entry, so the time is read from the record).
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let (seq_b, fence_b) = loop {
        let until = b
            .read(|s| s.pool.brain_lease.as_ref().map(|l| l.expires_at_ms))
            .await
            .expect("lease");
        clock.set(clock.0.load(Ordering::SeqCst).max(until));
        match propose(b, acquire(&clock, "m-b", 2)).await {
            Response::PoolBrain {
                lease,
                granted: true,
            } => break (lease.lease_seq, lease.fence),
            // A takeover waits one ttl of the requester's clock after its first ask.
            Response::PoolBrain { lease, .. } => {
                assert_eq!(lease.holder_machine, "m-a");
                clock.set(clock.0.load(Ordering::SeqCst) + TTL);
            }
            other => panic!("{other:?}"),
        }
        assert!(tokio::time::Instant::now() < deadline, "no takeover");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(seq_b, seq_a + 1);
    assert!(fence_b > fence_a);
    // The next request is answered by m-b.
    assert!(
        reply_if_fenced(b, "m-b", fence_b, &sent)
            .await
            .unwrap()
            .live
    );
    // While still cut off, m-a cannot confirm anything: refused, nothing sent.
    assert!(reply_if_fenced(a, "m-a", fence_a, &sent).await.is_err());
    assert_eq!(sent.load(Ordering::SeqCst), 2);

    // ② m-a wakes and tries to answer the same request under its old fence: refused (stale),
    // every time, until it has caught up (and still refused then).
    mesh.heal(1);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let refused = loop {
        match reply_if_fenced(a, "m-a", fence_a, &sent).await {
            Ok(answer) => break answer,
            Err(_) => {
                assert!(tokio::time::Instant::now() < deadline, "no answer in time");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    };
    assert!(!refused.live);
    let holder = refused.lease.expect("record has a lease");
    assert_eq!(
        (holder.holder_machine.as_str(), holder.fence),
        ("m-b", fence_b)
    );
    assert_eq!(
        sent.load(Ordering::SeqCst),
        2,
        "the stale holder sent nothing"
    );
    // It cannot take the brain back while m-b holds it.
    match propose(a, acquire(&clock, "m-a", 1)).await {
        Response::PoolBrain { lease, granted } => {
            assert!(!granted);
            assert_eq!(lease.holder_machine, "m-b");
        }
        other => panic!("{other:?}"),
    }
    // Every replica holds the same brain.
    let want = b.read(|s| s.pool.brain_lease.clone()).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    for n in &nodes {
        while n.read(|s| s.pool.brain_lease.clone()).await != want {
            assert!(
                tokio::time::Instant::now() < deadline,
                "replica {} differs",
                n.id()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    for n in &nodes {
        n.shutdown().await;
    }
}

/// ③ A holder whose lease has time left but which cannot reach a quorum is refused (fail closed):
/// no reply goes out on an unconfirmed fence.
#[tokio::test]
async fn a_holder_without_a_quorum_is_refused_although_its_lease_has_time_left() {
    let mesh = Arc::new(Mesh::default());
    let clock = Clock::default();
    clock.set(1_000);
    let nodes = pool(&mesh, &clock).await;
    let b = &nodes[1];
    let sent = AtomicU64::new(0);
    let (_, fence_b) = granted(propose(b, acquire(&clock, "m-b", 2)).await);
    assert!(
        reply_if_fenced(b, "m-b", fence_b, &sent)
            .await
            .unwrap()
            .live
    );

    // The two other voters go away: m-b alone is no quorum, whichever role it had.
    mesh.cut(1);
    mesh.cut(3);
    for _ in 0..3 {
        let answer = reply_if_fenced(b, "m-b", fence_b, &sent).await;
        assert!(
            matches!(
                answer,
                Err(FenceCheckError::Unconfirmed | FenceCheckError::Refused(_))
            ),
            "{answer:?}"
        );
    }
    assert_eq!(
        sent.load(Ordering::SeqCst),
        1,
        "nothing sent without a quorum"
    );
    for n in &nodes {
        n.shutdown().await;
    }
}

/// A primary set to a worker is refused through the record, as its acquire is.
#[tokio::test]
async fn a_worker_cannot_be_made_the_primary_computer() {
    let mesh = Arc::new(Mesh::default());
    let clock = Clock::default();
    clock.set(1_000);
    let nodes = pool(&mesh, &clock).await;
    assert_eq!(
        propose(
            &nodes[0],
            Command::PoolPrimarySet {
                machine: Some("cc-w".into())
            }
        )
        .await,
        Response::PoolRefused {
            reason: PoolRefusal::Worker
        }
    );
    assert_eq!(
        propose(
            &nodes[0],
            Command::PoolPrimarySet {
                machine: Some("m-a".into())
            }
        )
        .await,
        Response::PoolPrimary {
            machine: Some("m-a".into())
        }
    );
    for n in &nodes {
        n.shutdown().await;
    }
}

/// ⑤ A machine running with the Pool off writes nothing of the Pool when it admits another
/// machine (no `pool/founder`); with it on, the lone machine becomes the founder.
#[tokio::test]
async fn admitting_a_machine_with_the_pool_off_records_no_founder() {
    for on in [false, true] {
        let mesh = Arc::new(Mesh::default());
        let clock = Clock::default();
        clock.set(1_000);
        let first = start_node(&mesh, &clock, 1).await;
        first.set_pool_enabled(on);
        first
            .initialize(BTreeMap::from([(1, BasicNode::new("m1"))]))
            .await
            .expect("initialize");
        leader_among(&[&first]).await;
        let second = start_node(&mesh, &clock, 2).await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            match first.add_learner(2, "m2").await {
                Ok(()) => break,
                Err(err) => {
                    assert!(tokio::time::Instant::now() < deadline, "{err}");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
        let founder = first
            .read(|s| s.desired.contains_key(POOL_FOUNDER_KEY))
            .await;
        assert_eq!(founder, on, "pool switch {on}");
        second.shutdown().await;
        first.shutdown().await;
    }
}

/// The brain's format gate: no brain entry while a voter has recorded only format 2 (a
/// W2-Pool-1 build, which would skip it).
#[tokio::test]
async fn no_brain_entry_is_written_while_a_voter_reads_only_format_2() {
    let mesh = Arc::new(Mesh::default());
    let clock = Clock::default();
    clock.set(1_000);
    let mut nodes = Vec::new();
    for id in [1u64, 2, 3] {
        nodes.push(start_node(&mesh, &clock, id).await);
    }
    nodes[0]
        .initialize(BTreeMap::from([
            (1, BasicNode::new("m1")),
            (2, BasicNode::new("m2")),
            (3, BasicNode::new("m3")),
        ]))
        .await
        .expect("initialize");
    leader_among(&nodes.iter().collect::<Vec<_>>()).await;
    record_format(&nodes[0]).await;
    record_format(&nodes[1]).await;
    // Node 3 is a W2-Pool-1 build: it records format 2.
    propose(
        &nodes[2],
        Command::DesiredSet {
            key: goat2_control::state::entry_format_key(3),
            spec_json: "2".into(),
            expected: None,
        },
    )
    .await;
    for n in &nodes {
        let err = n
            .propose_or_forward(acquire(&clock, "m1", 1))
            .await
            .unwrap_err();
        assert!(
            matches!(
                err,
                ProposeError::FormatNotReady {
                    node: 3,
                    version: 3
                }
            ),
            "node {}: {err}",
            n.id()
        );
    }
    for n in &nodes {
        assert!(n.read(|s| s.pool.brain_lease.is_none()).await);
    }
    for n in &nodes {
        n.shutdown().await;
    }
}

/// #6215: right after a leader's own write a healthy learner trails by that entry, so the record's
/// status calls it not caught up (a Hub write or timer claim would count it offline).
/// `settle_followers` waits until the learner has the entry, ignores members it is not asked
/// about, and waits for nothing on a follower.
#[tokio::test]
async fn settle_followers_waits_for_a_learner_that_just_missed_the_leaders_newest_entry() {
    let mesh = Arc::new(Mesh::default());
    let clock = Clock::default();
    clock.set(1_000);
    // A wide answer window (election max 3 s) so a learner cut off a moment ago still counts as
    // heard on a busy machine.
    let timings = ControlTimings {
        heartbeat_ms: 80,
        election_min_ms: 2_000,
        election_max_ms: 3_000,
    };
    let first = start_node_with(&mesh, &clock, 1, timings).await;
    first
        .initialize(BTreeMap::from([(1, BasicNode::new("m1"))]))
        .await
        .expect("initialize");
    leader_among(&[&first]).await;
    let second = start_node_with(&mesh, &clock, 2, timings).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while let Err(err) = first.add_learner(2, "m2").await {
        assert!(tokio::time::Instant::now() < deadline, "{err}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let learner_caught_up = async || {
        let status = first.status().await.expect("status");
        status
            .members
            .iter()
            .find(|m| m.node_id == 2)
            .and_then(|m| m.caught_up)
    };
    let learner = BTreeSet::from([2]);
    assert!(
        first
            .settle_followers(&learner, Duration::from_secs(10))
            .await
    );
    assert_eq!(learner_caught_up().await, Some(true));

    // The learner stops hearing the leader just before its next write: it trails by that entry.
    mesh.cut(2);
    propose(
        &first,
        Command::DesiredSet {
            key: "settle-probe".into(),
            spec_json: "1".into(),
            expected: None,
        },
    )
    .await;
    assert_eq!(learner_caught_up().await, Some(false));
    // It is waited for, not skipped as offline: with no time left the settle reports it behind.
    // A settle about other members does not look at it.
    assert!(!first.settle_followers(&learner, Duration::ZERO).await);
    assert!(
        first
            .settle_followers(&BTreeSet::from([3]), Duration::ZERO)
            .await
    );
    // The wait starts while the learner is cut off (it cannot end then) and ends once it heals.
    let settle = first.settle_followers(&learner, Duration::from_secs(30));
    tokio::pin!(settle);
    assert!(
        tokio::time::timeout(Duration::from_millis(200), &mut settle)
            .await
            .is_err(),
        "settled while the learner was cut off"
    );
    mesh.heal(2);
    assert!(settle.await, "the learner never took the entry");
    assert_eq!(learner_caught_up().await, Some(true));
    // A follower waits for nobody.
    assert!(second.settle_followers(&learner, Duration::ZERO).await);
    second.shutdown().await;
    first.shutdown().await;
}
