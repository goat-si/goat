//! Turmoil simulation of the control record (PRD home.md "Home이 꺼졌을 때 시간표", PART4 R-I done
//! criteria): three voters over simulated TCP with length-prefixed JSON frames standing in for the
//! Pen `goat2.raft` stream. Each voter's log and state machine survive a crash, as its
//! control folder would.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_control::disk::{ControlDir, DiskLogStore};
use goat2_control::node::FenceCheckError;
use goat2_control::reclaim::HandBack;
use goat2_control::state::{Command, ControlState, LineageId, Response, TOKEN_LINEAGE_SHIFT};
use goat2_control::status::{MemberRole, PauseReason, Writes};
use goat2_control::store::{MemLogStore, StateMachineStore};
use goat2_control::wire::{Dialer, StreamTransport, serve_line};
use goat2_control::{
    ControlNode, ControlTimings, ControlTransport, NodeConfig, NodeId, PeerRoles, RaftRequest,
    RaftResponse, TransportError,
};
use openraft::async_runtime::WatchReceiver;
use openraft::{BasicNode, ServerState};
use turmoil::net::{TcpListener, TcpStream};

const PORT: u16 = 7070;
const NAMES: [&str; 3] = ["home", "studio", "epyc"];
const ALL: [NodeId; 3] = [1, 2, 3];

/// tests/failover_gated.rs runs this file a second time, with paced dials.
const GATED: bool = module_path!().len() > "failover".len();

/// Running nodes by id, so the test can look at metrics and propose from outside the hosts.
type Registry = Arc<Mutex<BTreeMap<NodeId, Arc<ControlNode>>>>;

thread_local! {
    /// Fault hook: real vote replies from this voter are lost on the way back (the vote is
    /// granted and persisted there, the candidate never hears it). PreVote is untouched. Turmoil
    /// runs every host on the test's thread, so this is per test.
    static LOSE_VOTE_REPLIES_FROM: std::cell::Cell<Option<NodeId>> =
        const { std::cell::Cell::new(None) };
    /// Snapshot sends started, per target.
    static SNAPSHOT_SENDS: std::cell::RefCell<BTreeMap<NodeId, u32>> =
        std::cell::RefCell::default();
}

/// Dials a peer's control line over simulated TCP, as goat2-mesh `open_service` will over Pen.
struct TurmoilDialer;

impl Dialer for TurmoilDialer {
    type Stream = TcpStream;
    async fn dial(&self, _: NodeId, addr: &str) -> std::io::Result<TcpStream> {
        TcpStream::connect((addr, PORT)).await
    }
}

/// The crate's own line transport (one multiplexed line per peer), plus the test's fault hook.
struct SimTransport(StreamTransport<TurmoilDialer>);

impl ControlTransport for SimTransport {
    async fn call(
        &self,
        target: NodeId,
        addr: &str,
        rpc: RaftRequest,
    ) -> Result<RaftResponse, TransportError> {
        let lose_reply = matches!(rpc.rpc, goat2_control::transport::RaftRpc::Vote(_))
            && LOSE_VOTE_REPLIES_FROM.with(|l| l.get()) == Some(target);
        if matches!(
            rpc.rpc,
            goat2_control::transport::RaftRpc::Snapshot { .. }
                | goat2_control::transport::RaftRpc::SnapshotChunk { chunk_index: 0, .. }
        ) {
            SNAPSHOT_SENDS.with(|m| *m.borrow_mut().entry(target).or_default() += 1);
        }
        let reply = self.0.call(target, addr, rpc).await?;
        if lose_reply {
            return Err(TransportError::Network("vote reply lost".into()));
        }
        Ok(reply)
    }

    fn set_peers(&self, roles: &PeerRoles) {
        self.0.set_peers(roles);
    }

    fn retry_now(&self, target: NodeId) {
        self.0.retry_now(target);
    }
}

fn sim_clock() -> goat2_control::node::Clock {
    Arc::new(|| turmoil::sim_elapsed().unwrap_or_default().as_millis() as u64)
}

fn voters() -> BTreeMap<NodeId, BasicNode> {
    NAMES
        .iter()
        .enumerate()
        .map(|(i, n)| (i as NodeId + 1, BasicNode::new(*n)))
        .collect()
}

struct Cluster<'a> {
    sim: turmoil::Sim<'a>,
    registry: Registry,
    /// What each host starts from on its next (re)start.
    plans: Vec<Arc<Mutex<Plan>>>,
}

/// A host's control folder in memory: lineage, log and state machine, and, for a new Home, the
/// old state to seed.
struct Plan {
    lineage: LineageId,
    log: MemLogStore,
    state: StateMachineStore,
    seed: Option<(ControlState, u64)>,
    /// False makes the host a witness (votes, never campaigns).
    campaign: bool,
}

impl Plan {
    fn new() -> Self {
        Self {
            lineage: LineageId::first(),
            log: MemLogStore::default(),
            state: StateMachineStore::default(),
            seed: None,
            campaign: true,
        }
    }
}

impl Cluster<'_> {
    fn new(timings: ControlTimings, sim: turmoil::Sim<'static>) -> Cluster<'static> {
        Self::with_disk(timings, sim, None)
    }

    /// Each voter keeps its log and state machine in memory (shared across its restarts), or,
    /// with \`disk\`, in \`<disk>/<name>/control\` through the stores the host uses, reopened from
    /// the folder alone on every restart.
    fn with_disk(
        timings: ControlTimings,
        sim: turmoil::Sim<'static>,
        disk: Option<PathBuf>,
    ) -> Cluster<'static> {
        let mut c = Cluster {
            sim,
            registry: Arc::default(),
            plans: Vec::new(),
        };
        for id in ALL {
            let name = NAMES[id as usize - 1];
            let plan: Arc<Mutex<Plan>> = Arc::new(Mutex::new(Plan::new()));
            c.plans.push(plan.clone());
            let registry = c.registry.clone();
            let folder = disk.as_ref().map(|d| d.join(name));
            c.sim.host(name, move || {
                let (plan, registry) = (plan.clone(), registry.clone());
                let folder = folder.clone();
                async move {
                    let listener = TcpListener::bind(("0.0.0.0", PORT)).await?;
                    let line = if GATED {
                        StreamTransport::gated(TurmoilDialer, timings, |_| {})
                    } else {
                        StreamTransport::new(TurmoilDialer)
                    };
                    let transport = Arc::new(SimTransport(line));
                    let (lineage, log, state, seed, campaign) = {
                        let mut p = plan.lock().unwrap();
                        (
                            p.lineage.clone(),
                            p.log.clone(),
                            p.state.clone(),
                            p.seed.take(),
                            p.campaign,
                        )
                    };
                    let me = NodeConfig {
                        campaign,
                        ..NodeConfig::voter(id, lineage.clone(), timings)
                    };
                    let node = match (folder, seed) {
                        (None, Some((old, applied))) => {
                            ControlNode::start_new_home(
                                me,
                                name,
                                old,
                                applied,
                                transport,
                                log,
                                state,
                                sim_clock(),
                            )
                            .await?
                        }
                        (None, None) => {
                            ControlNode::start(me, transport, log, state, sim_clock()).await?
                        }
                        (Some(folder), seed) => {
                            // One data dir per lineage: a new Home starts on an empty folder.
                            // The fixture's "studio:t1" is not a valid NTFS component.
                            let id = lineage.id.replace('%', "%25").replace(':', "%3A");
                            let dir =
                                ControlDir::open(&folder.join(format!("l{}-{id}", lineage.n)))?;
                            let log = DiskLogStore::open(&dir)?;
                            let state = StateMachineStore::open(&dir)?;
                            match seed {
                                Some((old, applied)) => {
                                    ControlNode::start_new_home(
                                        me,
                                        name,
                                        old,
                                        applied,
                                        transport,
                                        log,
                                        state,
                                        sim_clock(),
                                    )
                                    .await?
                                }
                                None => {
                                    ControlNode::start(me, transport, log, state, sim_clock())
                                        .await?
                                }
                            }
                        }
                    };
                    let node = Arc::new(node);
                    if id == 1
                        && lineage == LineageId::first()
                        && !node.raft().is_initialized().await?
                    {
                        node.initialize(voters()).await?;
                    }
                    registry.lock().unwrap().insert(id, node.clone());
                    loop {
                        let (s, _) = listener.accept().await?;
                        let node = node.clone();
                        tokio::spawn(serve_line(s, move |r| {
                            let node = node.clone();
                            async move { node.handle(r).await }
                        }));
                    }
                }
            });
        }
        c
    }

    fn node(&self, id: NodeId) -> Arc<ControlNode> {
        self.registry.lock().unwrap()[&id].clone()
    }

    /// The leader every listed node agrees on, if they all do and it is one of them.
    fn agreed_leader(&self, running: &[NodeId]) -> Option<NodeId> {
        let reg = self.registry.lock().unwrap();
        let mut leader = None;
        for id in running {
            let l = reg
                .get(id)?
                .raft()
                .metrics()
                .borrow_watched()
                .current_leader?;
            if leader.is_some_and(|x| x != l) || !running.contains(&l) {
                return None;
            }
            leader = Some(l);
        }
        let l = leader?;
        (reg.get(&l)?.raft().metrics().borrow_watched().state == ServerState::Leader).then_some(l)
    }

    fn step_until(&mut self, limit: Duration, mut done: impl FnMut(&Self) -> bool) -> Duration {
        let start = self.sim.elapsed();
        while !done(self) {
            assert!(
                self.sim.elapsed() - start < limit,
                "not reached within {limit:?}"
            );
            self.sim.step().expect("simulation step");
        }
        self.sim.elapsed() - start
    }

    fn advance(&mut self, by: Duration) {
        let end = self.sim.elapsed() + by;
        while self.sim.elapsed() < end {
            self.sim.step().expect("simulation step");
        }
    }

    fn wait_leader(&mut self, running: &[NodeId], limit: Duration) -> (NodeId, Duration) {
        let took = self.step_until(limit, |c| c.agreed_leader(running).is_some());
        (self.agreed_leader(running).unwrap(), took)
    }

    /// Runs \`f\` against \`node\` inside the simulation and returns its result.
    fn run<R: Send + 'static, F>(
        &mut self,
        name: &str,
        node: NodeId,
        f: impl FnOnce(Arc<ControlNode>) -> F + 'static,
    ) -> R
    where
        F: std::future::Future<Output = R> + 'static,
    {
        let node = self.node(node);
        let out: Arc<Mutex<Option<R>>> = Arc::default();
        let slot = out.clone();
        self.sim.client(name, async move {
            let r = f(node).await;
            *slot.lock().unwrap() = Some(r);
            Ok(())
        });
        self.step_until(Duration::from_secs(60), |_| out.lock().unwrap().is_some());
        out.lock().unwrap().take().expect("answered")
    }

    /// Proposes through \`leader\`; a new leader refuses writes until a quorum has acknowledged it
    /// (CheckQuorum), so this retries briefly.
    fn propose(&mut self, name: &str, leader: NodeId, cmd: Command) -> Response {
        self.run(name, leader, move |node| async move {
            loop {
                if let Ok((_, r)) = node.propose(cmd.clone()).await {
                    return r;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
    }

    fn crash(&mut self, id: NodeId) {
        self.sim.crash(NAMES[id as usize - 1]);
        self.registry.lock().unwrap().remove(&id);
    }
}

/// The lineage the new-Home tests promote to.
fn second() -> LineageId {
    LineageId::first().next("studio:t1")
}

fn sim(secs: u64) -> turmoil::Sim<'static> {
    turmoil::Builder::new()
        .simulation_duration(Duration::from_secs(secs))
        .build()
}

fn acquire(holder: &str) -> Command {
    Command::LeaseAcquire {
        key: "bot:main".into(),
        holder: holder.into(),
        ttl_ms: 15_000,
    }
}

fn others(off: NodeId) -> Vec<NodeId> {
    ALL.into_iter().filter(|&i| i != off).collect()
}

#[test]
fn home_off_moves_the_leader_within_5s_and_the_bot_lease_keeps_its_grace() {
    let mut c = Cluster::new(ControlTimings::direct(), sim(120));
    let (first, _) = c.wait_leader(&ALL, Duration::from_secs(10));
    assert_eq!(
        c.propose(
            "p-home",
            first,
            Command::SetHome {
                machine: "home".into()
            }
        ),
        Response::HomeSet
    );
    let Response::LeaseGranted {
        fence: home_fence, ..
    } = c.propose("p-lease", first, acquire("home"))
    else {
        panic!("home takes the bot lease")
    };
    // 13 of the lease's 15 s pass, then Home (the leader) goes off.
    c.advance(Duration::from_secs(13));
    c.crash(first);
    let rest = others(first);
    let (next, took) = c.wait_leader(&rest, Duration::from_secs(10));
    eprintln!("FAILOVER_MS {}", took.as_millis());
    assert!(took < Duration::from_secs(5), "new leader after {took:?}");
    // The lease's own 15 s are over now; only the grace from the new term keeps it held.
    let r = c.propose("p-take1", next, acquire("studio"));
    assert!(
        matches!(r, Response::LeaseHeld { fence, .. } if fence == home_fence),
        "{r:?}"
    );
    c.advance(Duration::from_secs(16));
    let r = c.propose("p-take2", next, acquire("studio"));
    let Response::LeaseGranted { fence, .. } = r else {
        panic!("lease passes on: {r:?}")
    };
    assert!(fence > home_fence);
}

#[test]
fn grace_starts_at_the_new_leaders_first_commit() {
    let mut c = Cluster::new(ControlTimings::direct(), sim(120));
    let (first, _) = c.wait_leader(&ALL, Duration::from_secs(10));
    let Response::LeaseGranted { fence: old, .. } = c.propose("p-lease", first, acquire("home"))
    else {
        panic!()
    };
    c.crash(first);
    let (next, _) = c.wait_leader(&others(first), Duration::from_secs(10));
    // No application command for 20 s: the new leader's own TermStart started the grace.
    c.advance(Duration::from_secs(20));
    let r = c.propose("p-take", next, acquire("studio"));
    assert!(
        matches!(r, Response::LeaseGranted { fence, .. } if fence > old),
        "{r:?}"
    );
}

#[test]
fn a_cut_off_leader_cannot_confirm_a_stale_fence() {
    let mut c = Cluster::new(ControlTimings::direct(), sim(120));
    let (old, _) = c.wait_leader(&ALL, Duration::from_secs(10));
    let Response::LeaseGranted { fence: stale, .. } = c.propose("p-lease", old, acquire("home"))
    else {
        panic!()
    };
    assert!(c.run("f-ok", old, move |n| async move {
        n.check_fence("bot:main", "home", stale).await.unwrap()
    }));
    for other in others(old) {
        c.sim
            .partition(NAMES[old as usize - 1], NAMES[other as usize - 1]);
    }
    let rest = others(old);
    let (next, _) = c.wait_leader(&rest, Duration::from_secs(10));
    c.advance(Duration::from_secs(20));
    let Response::LeaseGranted { fence: fresh, .. } = c.propose("p-take", next, acquire("studio"))
    else {
        panic!()
    };
    assert!(fresh > stale);
    // The cut-off old leader still holds the stale lease in its copy, but cannot vouch for it.
    let r = c.run("f-old", old, move |n| async move {
        n.check_fence("bot:main", "home", stale).await
    });
    assert!(
        matches!(
            r,
            Err(FenceCheckError::Refused(_) | FenceCheckError::Unconfirmed)
        ),
        "{r:?}"
    );
    // The real leader says the stale token is dead and the fresh one lives.
    assert!(!c.run("f-new1", next, move |n| async move {
        n.check_fence("bot:main", "home", stale).await.unwrap()
    }));
    assert!(c.run("f-new2", next, move |n| async move {
        n.check_fence("bot:main", "studio", fresh).await.unwrap()
    }));
    let other = rest.into_iter().find(|&i| i != next).unwrap();
    let r = c.run("f-follower", other, move |n| async move {
        n.check_fence("bot:main", "studio", fresh).await
    });
    assert!(r.is_err(), "a follower refuses: {r:?}");
}

#[test]
fn a_voter_restarts_after_its_log_was_purged_behind_a_snapshot() {
    restart_after_purge(Cluster::new(ControlTimings::direct(), sim(120)));
}

/// The host's path: voters on DiskLogStore + StateMachineStore::open, each restart reading only
/// its control folder (snapshot file, purged log, vote).
#[test]
fn a_voter_restarts_from_its_control_folder_after_a_purge() {
    let tmp = tempfile::TempDir::new().expect("tmp");
    let c = Cluster::with_disk(
        ControlTimings::direct(),
        sim(120),
        Some(tmp.path().to_owned()),
    );
    restart_after_purge(c);
    for name in NAMES {
        let snaps = std::fs::read_dir(tmp.path().join(name).join("l1-/control/raft/snapshots"))
            .expect("folder");
        assert!(snaps.count() >= 1, "{name} wrote a snapshot");
    }
}

fn restart_after_purge(mut c: Cluster<'static>) {
    let (leader, _) = c.wait_leader(&ALL, Duration::from_secs(10));
    assert_eq!(
        c.propose(
            "p-home",
            leader,
            Command::SetHome {
                machine: "home".into()
            }
        ),
        Response::HomeSet
    );
    // Every voter applies SetHome before it snapshots, or its snapshot would not hold it.
    for id in ALL {
        c.run(&format!("applied{id}"), id, |n| async move {
            while n.read(|s| s.home.is_none()).await {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        });
    }
    for id in ALL {
        c.run(&format!("snap{id}"), id, |n| async move {
            n.raft().trigger().snapshot().await.unwrap();
            loop {
                if let Some(s) = n.raft().metrics().borrow_watched().snapshot {
                    n.raft().trigger().purge_log(s.index()).await.unwrap();
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            loop {
                if n.raft().metrics().borrow_watched().purged.is_some() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        });
    }
    for id in ALL {
        c.crash(id);
        c.sim.bounce(NAMES[id as usize - 1]);
        let running: Vec<NodeId> = ALL.to_vec();
        c.step_until(Duration::from_secs(15), |c| {
            c.agreed_leader(&running).is_some()
        });
        let home = c.run(&format!("read{id}"), id, |n| async move {
            n.read(|s| s.home.clone()).await
        });
        assert_eq!(home.as_deref(), Some("home"), "node {id} after restart");
    }
}

#[test]
fn relay_voters_wait_at_least_10s_and_elect_within_20s() {
    let sim = turmoil::Builder::new()
        .simulation_duration(Duration::from_secs(180))
        .min_message_latency(Duration::from_millis(450))
        .max_message_latency(Duration::from_millis(950))
        .build();
    let mut c = Cluster::new(ControlTimings::relay(), sim);
    let (first, _) = c.wait_leader(&ALL, Duration::from_secs(60));
    c.advance(Duration::from_secs(5));
    c.crash(first);
    let (_, took) = c.wait_leader(&others(first), Duration::from_secs(30));
    eprintln!("RELAY_FAILOVER_MS {}", took.as_millis());
    assert!(
        took >= Duration::from_secs(10) && took < Duration::from_secs(20),
        "relay failover {took:?}"
    );
}

#[test]
fn a_fence_the_old_leader_found_expired_stays_expired_after_failover() {
    let mut c = Cluster::new(ControlTimings::direct(), sim(120));
    let (old, _) = c.wait_leader(&ALL, Duration::from_secs(10));
    let Response::LeaseGranted { fence: stale, .. } = c.propose("p-lease", old, acquire("home"))
    else {
        panic!()
    };
    c.advance(Duration::from_secs(16));
    assert!(!c.run("f-old", old, move |n| async move {
        n.check_fence("bot:main", "home", stale).await.unwrap()
    }));
    c.crash(old);
    let (next, took) = c.wait_leader(&others(old), Duration::from_secs(10));
    assert!(took < Duration::from_secs(5));
    assert!(!c.run("f-new", next, move |n| async move {
        n.check_fence("bot:main", "home", stale).await.unwrap()
    }));
    let r = c.propose("p-take", next, acquire("studio"));
    assert!(
        matches!(r, Response::LeaseGranted { fence, .. } if fence > stale),
        "{r:?}"
    );
}

fn term_of(c: &Cluster<'_>, id: NodeId) -> u64 {
    c.node(id).raft().metrics().borrow_watched().current_term
}

#[test]
fn home_back_leads_again_only_after_five_steady_minutes() {
    reclaim_after_return(ControlTimings::direct(), sim(900));
}

/// Relay-only voters (0.45-0.95 s one way): heartbeats must still be acknowledged in time, or
/// Home could never count as answering and would never lead again.
/// Perf-R8: once Home leads, no node has a hand-back to follow: the reclaim task waits for the
/// leader's metrics to change instead of looking every second.
#[test]
fn a_leading_home_leaves_the_reclaim_task_asleep() {
    let mut c = Cluster::new(ControlTimings::direct(), sim(900));
    let (first, _) = c.wait_leader(&ALL, Duration::from_secs(60));
    assert_eq!(
        c.propose(
            "p-home",
            first,
            Command::SetHome {
                machine: "home".into()
            }
        ),
        Response::HomeSet
    );
    c.step_until(Duration::from_secs(400), |c| {
        c.agreed_leader(&ALL) == Some(1)
    });
    c.advance(Duration::from_secs(5));
    let before: Vec<u64> = ALL.iter().map(|id| c.node(*id).reclaim_looks()).collect();
    c.advance(Duration::from_secs(60));
    let after: Vec<u64> = ALL.iter().map(|id| c.node(*id).reclaim_looks()).collect();
    for ((id, b), a) in ALL.iter().zip(&before).zip(&after) {
        assert!(
            a - b <= 2,
            "node {id} looked {} times in a steady minute",
            a - b
        );
    }
    assert_eq!(c.agreed_leader(&ALL), Some(1));
}

#[test]
fn relay_home_back_leads_again_after_five_steady_minutes() {
    let sim = turmoil::Builder::new()
        .simulation_duration(Duration::from_secs(1200))
        .min_message_latency(Duration::from_millis(450))
        .max_message_latency(Duration::from_millis(950))
        .build();
    reclaim_after_return(ControlTimings::relay(), sim);
}

fn reclaim_after_return(timings: ControlTimings, sim: turmoil::Sim<'static>) {
    let mut c = Cluster::new(timings, sim);
    let (first, _) = c.wait_leader(&ALL, Duration::from_secs(60));
    assert_eq!(
        c.propose(
            "p-home",
            first,
            Command::SetHome {
                machine: "home".into()
            }
        ),
        Response::HomeSet
    );
    // Home leads (straight away, or after the reclaim's 5 steady minutes if another voter won).
    c.step_until(Duration::from_secs(400), |c| {
        c.agreed_leader(&ALL) == Some(1)
    });

    c.crash(1);
    let (stand_in, _) = c.wait_leader(&[2, 3], Duration::from_secs(30));
    let term = term_of(&c, stand_in);
    c.advance(Duration::from_secs(30));
    // Settings › Home while Home is off: the stand-in sees 2 of 3 answering, writes still go
    // through, and it waits for Home; a follower knows who leads, not who answers.
    let st = c.run("st-out", stand_in, |n| async move {
        n.status().await.expect("status")
    });
    assert!(st.standing_in, "{st:?}");
    assert_eq!(st.home.as_deref(), Some("home"));
    assert_eq!(st.leader.as_deref(), Some(NAMES[stand_in as usize - 1]));
    assert_eq!(st.hand_back, Some(HandBack::WaitingForHome));
    assert_eq!(
        st.quorum.map(|q| (q.voters, q.answering, q.needed)),
        Some((3, 2, 2))
    );
    assert_eq!(st.writes, Writes::Open);
    assert_eq!(st.members.iter().filter(|m| m.voter).count(), 3);
    let other = if stand_in == 2 { 3 } else { 2 };
    let fo = c.run("st-follower", other, |n| async move {
        n.status().await.expect("status")
    });
    assert_eq!(fo.leader, st.leader);
    assert_eq!(fo.role, MemberRole::Voter);
    assert!(fo.quorum.is_none() && fo.hand_back.is_none(), "{fo:?}");

    // Home comes back on its own log and state. PreVote: it rejoins without a new term.
    c.sim.bounce("home");
    let back = c.sim.elapsed();
    c.step_until(Duration::from_secs(30), |c| {
        c.agreed_leader(&ALL) == Some(stand_in)
    });
    let mut seen_steady = false;
    while c.agreed_leader(&ALL) != Some(1) {
        let since = c.sim.elapsed() - back;
        if !seen_steady && since >= Duration::from_secs(120) {
            // Home is back and steady: the stand-in counts down the 5 minutes.
            let st = c.run("st-back", stand_in, |n| async move {
                n.status().await.expect("status")
            });
            let Some(HandBack::Steady { remaining_ms, .. }) = st.hand_back else {
                panic!("{st:?}")
            };
            assert!((60_000..=200_000).contains(&remaining_ms), "{remaining_ms}");
            assert_eq!(st.quorum.map(|q| q.answering), Some(3));
            seen_steady = true;
            continue;
        }
        assert!(since < Duration::from_secs(360), "Home never led again");
        assert!(
            since >= Duration::from_secs(300) || c.agreed_leader(&ALL) == Some(stand_in),
            "stand-in keeps leading at {since:?}"
        );
        if since < Duration::from_secs(300) {
            assert_eq!(
                term_of(&c, stand_in),
                term,
                "no new term while Home catches up"
            );
        }
        c.advance(Duration::from_millis(100));
    }
    let took = c.sim.elapsed() - back;
    eprintln!("RECLAIM_MS {}", took.as_millis());
    assert!(seen_steady);
    let st = c.run("st-home", 1, |n| async move {
        n.status().await.expect("status")
    });
    assert!(!st.standing_in && st.hand_back.is_none(), "{st:?}");
    assert_eq!(st.leader.as_deref(), Some("home"));
    assert!(
        took >= Duration::from_secs(300),
        "Home led again after only {took:?}"
    );
}

#[test]
fn a_new_home_starts_a_new_lineage_and_the_old_home_follows() {
    new_home_and_rejoin(ControlTimings::direct(), sim(300), 1);
}

/// The same over relay latency: the joining member still gets the snapshot in one send
/// (openraft's default 200 ms snapshot deadline timed out and resent it).
#[test]
fn over_a_relay_a_joining_member_gets_the_snapshot_in_one_send() {
    let sim = turmoil::Builder::new()
        .simulation_duration(Duration::from_secs(1200))
        .min_message_latency(Duration::from_millis(450))
        .max_message_latency(Duration::from_millis(950))
        .build();
    new_home_and_rejoin(ControlTimings::relay(), sim, 4);
}

/// `k` scales every wait for slower paths.
fn new_home_and_rejoin(timings: ControlTimings, sim: turmoil::Sim<'static>, k: u32) {
    let mut c = Cluster::new(timings, sim);
    let (first, _) = c.wait_leader(&ALL, k * Duration::from_secs(10));
    assert_eq!(
        c.propose(
            "p-home",
            first,
            Command::SetHome {
                machine: "home".into()
            }
        ),
        Response::HomeSet
    );
    let Response::LeaseGranted {
        fence: old_fence, ..
    } = c.propose("p-lease", first, acquire("home"))
    else {
        panic!("home takes the bot lease")
    };
    // Home and epyc are gone for good; studio alone has no quorum.
    let studio = 2;
    c.run("applied", studio, |n| async move {
        while n.read(|s| !s.leases.contains_key("bot:main")).await {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    c.crash(1);
    c.crash(3);
    // Alone, studio cannot write: Settings › Home says so.
    c.advance(k * Duration::from_secs(10));
    let st = c.run("st-alone", studio, |n| async move {
        n.status().await.expect("status")
    });
    assert_eq!(
        st.writes,
        Writes::Paused {
            reason: PauseReason::NoLeader
        },
        "{st:?}"
    );
    // ... and names no leader (its last one is gone), so the UI never shows both.
    assert!(st.leader.is_none() && !st.standing_in, "{st:?}");
    assert!(st.members.iter().all(|m| !m.leading), "{st:?}");
    let (old, applied) = c.run("read-old", studio, |n| async move {
        let applied = n
            .raft()
            .metrics()
            .borrow_watched()
            .last_applied
            .map(|l| l.index())
            .unwrap_or(0);
        (n.read(|s| s.clone()).await, applied)
    });
    assert!(old.leases.contains_key("bot:main"));

    // A person makes studio the new Home: lineage 2, one voter, seeded from its old state.
    {
        let mut p = c.plans[studio as usize - 1].lock().unwrap();
        p.lineage = second();
        p.log = MemLogStore::default();
        p.state = StateMachineStore::default();
        p.seed = Some((old, applied));
    }
    c.crash(studio);
    c.sim.bounce("studio");
    c.step_until(k * Duration::from_secs(30), |c| {
        c.agreed_leader(&[studio]) == Some(studio)
    });
    assert_eq!(
        c.run("lin", studio, |n| async move { n.lineage().clone() }),
        second()
    );
    let home = c.run("home2", studio, |n| async move {
        n.read(|s| s.home.clone()).await
    });
    assert_eq!(home.as_deref(), Some("studio"));
    // The carried-over lease waits out its time; the next grant's token is above every old one.
    c.advance(k * Duration::from_secs(16));
    let r = c.propose("p-take", studio, acquire("studio"));
    assert!(
        matches!(r, Response::LeaseGranted { fence, .. } if fence > old_fence),
        "{r:?} vs old {old_fence}"
    );

    // The old Home comes back on lineage 1: refused, and it learns it was replaced.
    c.sim.bounce("home");
    c.step_until(k * Duration::from_secs(30), |c| {
        c.registry
            .lock()
            .unwrap()
            .get(&1)
            .is_some_and(|n| *n.superseded().borrow() == Some(second()))
    });
    assert_eq!(
        c.agreed_leader(&[studio]),
        Some(studio),
        "the new Home keeps leading"
    );

    // It rejoins: empty control folder on lineage 2, added as a learner, gets the state.
    {
        let mut p = c.plans[0].lock().unwrap();
        p.lineage = second();
        p.log = MemLogStore::default();
        p.state = StateMachineStore::default();
    }
    c.crash(1);
    c.sim.bounce("home");
    c.step_until(k * Duration::from_secs(10), |c| {
        c.registry.lock().unwrap().contains_key(&1)
    });
    c.run("learner", studio, |n| async move {
        loop {
            if n.add_learner(1, "home").await.is_ok() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    });
    c.step_until(k * Duration::from_secs(30), |c| {
        c.registry
            .lock()
            .unwrap()
            .get(&1)
            .is_some_and(|n| n.raft().metrics().borrow_watched().last_applied.is_some())
    });
    // The learner got the carried state as a snapshot: same lineage, same recovery point and the
    // same tokens as the new Home (a replay from index 1 onto a blank state would differ).
    let view = |c: &mut Cluster<'static>, id: NodeId| {
        c.run(&format!("view{id}"), id, |n| async move {
            n.read(|s| {
                (
                    s.lineage.clone(),
                    s.recovered_from.clone(),
                    s.leases
                        .get("bot:main")
                        .map(|l| (l.holder.clone(), l.fence)),
                )
            })
            .await
        })
    };
    let learner = view(&mut c, 1);
    let leader = view(&mut c, studio);
    assert_eq!(learner, leader);
    assert_eq!(learner.0, second());
    assert!(learner.1.is_some(), "recovered_from carried");
    assert_eq!(learner.2.as_ref().map(|l| l.0.as_str()), Some("studio"));
    assert!(learner.2.is_some_and(|l| l.1 >> TOKEN_LINEAGE_SHIFT == 1));
    // One snapshot carried the state: a deadline shorter than the path left openraft resending it.
    let sends = SNAPSHOT_SENDS.with(|m| m.borrow().get(&1).copied().unwrap_or(0));
    assert_eq!(sends, 1, "snapshot sends to the joining member");
}

/// On the host's stores: the new Home restarts from its control folder alone and still holds the
/// carried-over state (the seed snapshot file, then the snapshot sealed before anyone joins).
#[test]
fn a_new_home_on_disk_keeps_its_state_across_a_restart() {
    let tmp = tempfile::TempDir::new().expect("tmp");
    let mut c = Cluster::with_disk(
        ControlTimings::direct(),
        sim(120),
        Some(tmp.path().to_owned()),
    );
    let (first, _) = c.wait_leader(&ALL, Duration::from_secs(10));
    let Response::LeaseGranted {
        fence: old_fence, ..
    } = c.propose("p-lease", first, acquire("home"))
    else {
        panic!()
    };
    let studio = 2;
    c.run("applied", studio, |n| async move {
        while n.read(|s| !s.leases.contains_key("bot:main")).await {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    let (old, applied) = c.run("read-old", studio, |n| async move {
        let applied = n
            .raft()
            .metrics()
            .borrow_watched()
            .last_applied
            .map(|l| l.index())
            .unwrap_or(0);
        (n.read(|s| s.clone()).await, applied)
    });
    c.crash(1);
    c.crash(3);
    c.crash(studio);
    {
        let mut p = c.plans[studio as usize - 1].lock().unwrap();
        p.lineage = second();
        p.seed = Some((old, applied));
    }
    c.sim.bounce("studio");
    c.step_until(Duration::from_secs(30), |c| {
        c.agreed_leader(&[studio]) == Some(studio)
    });
    // Restart from the lineage-2 folder alone.
    c.crash(studio);
    c.sim.bounce("studio");
    c.step_until(Duration::from_secs(30), |c| {
        c.agreed_leader(&[studio]) == Some(studio)
    });
    let (home, lease, lineage) = c.run("read", studio, |n| async move {
        n.read(|s| {
            (
                s.home.clone(),
                s.leases.get("bot:main").map(|l| l.fence),
                s.lineage.n,
            )
        })
        .await
    });
    assert_eq!(
        (home.as_deref(), lease, lineage),
        (Some("studio"), Some(old_fence), 2)
    );
}

#[test]
fn a_witness_votes_but_never_leads() {
    let mut c = Cluster::new(ControlTimings::direct(), sim(180));
    c.plans[2].lock().unwrap().campaign = false; // epyc is the witness
    let (first, _) = c.wait_leader(&ALL, Duration::from_secs(10));
    assert_ne!(first, 3, "the witness never campaigns");
    // Both others hold the membership (followers, not learners) before the leader goes.
    c.step_until(Duration::from_secs(10), |c| {
        others(first)
            .iter()
            .all(|&id| c.node(id).raft().metrics().borrow_watched().state == ServerState::Follower)
    });
    c.crash(first);
    let rest = others(first);
    // The other voter leads: by its own election, or, if the witness alone held the newest
    // entries, after the witness's last-resort election and hand-over.
    let took = c.step_until(Duration::from_secs(20), |c| {
        let l = c.agreed_leader(&rest);
        l.is_some() && l != Some(3)
    });
    let next = c.agreed_leader(&rest).unwrap();
    eprintln!("WITNESS_FAILOVER_MS {}", took.as_millis());
    assert_ne!(next, 3);
    // With the last campaigning voter gone too, the witness never leads (no quorum for it).
    c.crash(next);
    let start = c.sim.elapsed();
    while c.sim.elapsed() - start < Duration::from_secs(60) {
        assert_ne!(
            c.node(3).raft().metrics().borrow_watched().state,
            ServerState::Leader
        );
        c.advance(Duration::from_millis(500));
    }
}

#[test]
fn paused_elections_wait_out_a_relay_restart() {
    let mut c = Cluster::new(ControlTimings::direct(), sim(120));
    let (first, _) = c.wait_leader(&ALL, Duration::from_secs(10));
    let rest = others(first);
    c.step_until(Duration::from_secs(10), |c| {
        rest.iter()
            .all(|&id| c.node(id).raft().metrics().borrow_watched().state == ServerState::Follower)
    });
    // The relay announced a 20 s restart: followers hold their elections.
    for &id in &rest {
        c.node(id).pause_elections(Duration::from_secs(20));
    }
    c.crash(first);
    let start = c.sim.elapsed();
    while c.sim.elapsed() - start < Duration::from_secs(19) {
        assert!(
            c.agreed_leader(&rest).is_none(),
            "no election during the pause"
        );
        c.advance(Duration::from_millis(200));
    }
    let (_, took) = c.wait_leader(&rest, Duration::from_secs(10));
    assert!(
        took < Duration::from_secs(6),
        "elections resume after the pause: {took:?}"
    );
}

#[test]
fn timings_follow_the_slowest_voter_pair() {
    use goat2_control::node::VoterPath::{Direct, Relay};
    assert_eq!(
        ControlTimings::for_voter_paths([Direct, Direct, Direct]),
        ControlTimings::direct()
    );
    assert_eq!(
        ControlTimings::for_voter_paths([Direct, Relay, Direct]),
        ControlTimings::relay()
    );
    assert_eq!(
        ControlTimings::for_voter_paths([]),
        ControlTimings::direct()
    );
}

/// Survivor promotion when it missed a committed entry: its new tokens are still above the one it
/// never saw (review: lagging survivor could reuse an issued fence).
#[test]
fn a_promoted_survivor_that_missed_a_grant_still_issues_higher_tokens() {
    let mut c = Cluster::new(ControlTimings::direct(), sim(300));
    let (first, _) = c.wait_leader(&ALL, Duration::from_secs(10));
    assert_eq!(first, 1, "home leads first in this cluster");
    let studio = 2;
    c.run("applied", studio, |n| async move {
        while n.raft().metrics().borrow_watched().last_applied.is_none() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    // Studio is cut off; home and epyc commit a grant studio never sees.
    c.sim.partition("studio", "home");
    c.sim.partition("studio", "epyc");
    let Response::LeaseGranted { fence: unseen, .. } = c.propose("p-lease", 1, acquire("home"))
    else {
        panic!()
    };
    let (old, applied) = c.run("read-old", studio, |n| async move {
        let applied = n
            .raft()
            .metrics()
            .borrow_watched()
            .last_applied
            .map(|l| l.index())
            .unwrap_or(0);
        (n.read(|s| s.clone()).await, applied)
    });
    assert!(
        !old.leases.contains_key("bot:main"),
        "studio missed the grant"
    );
    c.crash(1);
    c.crash(3);
    c.crash(studio);
    {
        let mut p = c.plans[studio as usize - 1].lock().unwrap();
        p.lineage = second();
        p.log = MemLogStore::default();
        p.state = StateMachineStore::default();
        p.seed = Some((old, applied));
    }
    c.sim.bounce("studio");
    c.step_until(Duration::from_secs(30), |c| {
        c.agreed_leader(&[studio]) == Some(studio)
    });
    let r = c.propose("p-new", studio, acquire("studio"));
    let Response::LeaseGranted { fence, .. } = r else {
        panic!("{r:?}")
    };
    assert!(
        fence > unseen,
        "new token {fence} above the unseen {unseen}"
    );
}

/// Two survivors promote from the same record; the lower lineage is superseded on first contact,
/// refuses writes, and its record stops.
#[test]
fn competing_promotions_resolve_and_the_loser_fails_closed() {
    let mut c = Cluster::new(ControlTimings::direct(), sim(300));
    c.wait_leader(&ALL, Duration::from_secs(10));
    c.run("applied", 2, |n| async move {
        while n.raft().metrics().borrow_watched().last_applied.is_none() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    c.run("applied3", 3, |n| async move {
        while n.raft().metrics().borrow_watched().last_applied.is_none() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    let read = |c: &mut Cluster<'static>, id: NodeId| {
        c.run(&format!("read{id}"), id, |n| async move {
            let applied = n
                .raft()
                .metrics()
                .borrow_watched()
                .last_applied
                .map(|l| l.index())
                .unwrap_or(0);
            (n.read(|s| s.clone()).await, applied)
        })
    };
    let (s2, a2) = read(&mut c, 2);
    let (s3, a3) = read(&mut c, 3);
    c.crash(1);
    c.crash(2);
    c.crash(3);
    let winner = LineageId::first().next("studio:t1");
    let loser = LineageId::first().next("epyc:t1");
    assert!(loser < winner);
    for (id, lineage, seed) in [(2, winner.clone(), (s2, a2)), (3, loser.clone(), (s3, a3))] {
        let mut p = c.plans[id as usize - 1].lock().unwrap();
        p.lineage = lineage;
        p.log = MemLogStore::default();
        p.state = StateMachineStore::default();
        p.seed = Some(seed);
    }
    c.sim.bounce("studio");
    c.sim.bounce("epyc");
    c.step_until(Duration::from_secs(30), |c| {
        c.agreed_leader(&[2]) == Some(2) && c.agreed_leader(&[3]) == Some(3)
    });
    // Contact: the winner tries to add the loser.
    c.run("contact", 2, |n| async move {
        let _ = tokio::time::timeout(Duration::from_secs(5), n.add_learner(3, "epyc")).await;
    });
    c.step_until(Duration::from_secs(30), |c| {
        *c.node(3).superseded().borrow() == Some(winner.clone())
    });
    let refused = c.run("loser-write", 3, |n| async move {
        n.propose(Command::SetHome {
            machine: "epyc".into(),
        })
        .await
    });
    assert!(
        matches!(
            refused,
            Err(goat2_control::node::ProposeError::Superseded(_))
        ),
        "{refused:?}"
    );
    assert!(
        c.node(2).superseded().borrow().is_none(),
        "the winner is not superseded"
    );
}

/// A witness left alone with the newest log cannot win; when the other voter comes back with an
/// older log, only the witness can win (it refuses the older candidate). Here studio's vote reply
/// is lost: the witness wins PreVote, studio grants and persists its vote, the witness never hears
/// it and is left a Candidate with its own election timer off, while studio's PreVotes fail
/// against the newer log and never raise the term. Only the witness's retry from Candidate gets
/// it out: it wins, and hands over to the campaigner, which by then has the entry only the
/// witness had.
#[test]
fn a_witness_stranded_as_candidate_recovers_and_hands_over() {
    let mut c = Cluster::new(ControlTimings::direct(), sim(300));
    c.plans[2].lock().unwrap().campaign = false; // epyc is the witness
    let (first, _) = c.wait_leader(&ALL, Duration::from_secs(10));
    assert_eq!(first, 1);
    c.step_until(Duration::from_secs(10), |c| {
        [2, 3]
            .iter()
            .all(|&id| c.node(id).raft().metrics().borrow_watched().state == ServerState::Follower)
    });
    // Studio goes; home commits an entry only the witness gets; home goes.
    c.crash(2);
    assert_eq!(
        c.propose(
            "p-home",
            1,
            Command::SetHome {
                machine: "home".into()
            }
        ),
        Response::HomeSet
    );
    c.run("w-applied", 3, |n| async move {
        while n.read(|s| s.home.is_none()).await {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    c.crash(1);
    // Alone, the witness tries its last-resort election and cannot win; nobody leads.
    c.advance(Duration::from_secs(15));
    assert_ne!(
        c.node(3).raft().metrics().borrow_watched().state,
        ServerState::Leader
    );
    // Studio returns with the older log, and its vote replies are lost: the witness is stranded.
    LOSE_VOTE_REPLIES_FROM.with(|l| l.set(Some(2)));
    c.sim.bounce("studio");
    c.step_until(Duration::from_secs(30), |c| {
        c.node(3).raft().metrics().borrow_watched().state == ServerState::Candidate
    });
    c.advance(Duration::from_secs(10));
    assert_eq!(
        c.node(3).raft().metrics().borrow_watched().state,
        ServerState::Candidate,
        "studio's own PreVotes cannot unstick the witness"
    );
    LOSE_VOTE_REPLIES_FROM.with(|l| l.set(None));
    let took = c.step_until(Duration::from_secs(60), |c| {
        c.agreed_leader(&[2, 3]) == Some(2)
    });
    eprintln!("STRANDED_RECOVERY_MS {}", took.as_millis());
    let home = c.run(
        "read",
        2,
        |n| async move { n.read(|s| s.home.clone()).await },
    );
    assert_eq!(
        home.as_deref(),
        Some("home"),
        "the entry only the witness had survived"
    );
}

struct NoPeers;

impl ControlTransport for NoPeers {
    async fn call(
        &self,
        _: NodeId,
        _: &str,
        _: RaftRequest,
    ) -> Result<RaftResponse, TransportError> {
        Err(TransportError::Unreachable("one-voter record".into()))
    }
}

/// A promotion that crashed after seeding (or after initialize) finishes when run again on the
/// same folder, with the carried state.
#[tokio::test]
async fn an_interrupted_promotion_finishes_on_retry() {
    let tmp = tempfile::TempDir::new().expect("tmp");
    let mut old = ControlState::default();
    old.apply(
        5,
        &goat2_control::ControlEntry::new(1_000, &acquire("home")),
    );
    let open = || {
        let dir = ControlDir::open(tmp.path()).expect("dir");
        (
            DiskLogStore::open(&dir).expect("log"),
            StateMachineStore::open(&dir).expect("sm"),
        )
    };
    // Crash 1: right after the seed was made durable.
    {
        let (_log, state) = open();
        state
            .seed_durable(old.clone().into_new_lineage(5, second()))
            .await
            .expect("seed");
    }
    let (log, state) = open();
    assert_eq!(
        state.read(|s| s.lineage.clone()).await,
        second(),
        "the seed survived"
    );
    let me = NodeConfig::voter(2, second(), ControlTimings::direct());
    let node = ControlNode::start_new_home(
        me.clone(),
        "studio",
        old.clone(),
        5,
        Arc::new(NoPeers),
        log,
        state,
        goat2_control::node::system_clock(),
    )
    .await
    .expect("finishes");
    node.shutdown().await;
    drop(node);
    // Crash 2: after everything; running it again is harmless.
    let (log, state) = open();
    let node = ControlNode::start_new_home(
        me,
        "studio",
        old,
        5,
        Arc::new(NoPeers),
        log,
        state,
        goat2_control::node::system_clock(),
    )
    .await
    .expect("again");
    let (home, lease) = node
        .read(|s| (s.home.clone(), s.leases.get("bot:main").map(|l| l.fence)))
        .await;
    assert_eq!((home.as_deref(), lease), (Some("studio"), Some(5)));
    node.shutdown().await;
}

/// A promotion under another id refuses a folder that already holds a record, instead of seeding
/// over a log that may already be purged behind a snapshot.
#[tokio::test]
async fn a_promotion_refuses_a_folder_of_another_lineage() {
    let tmp = tempfile::TempDir::new().expect("tmp");
    let open = || {
        let dir = ControlDir::open(tmp.path()).expect("dir");
        (
            DiskLogStore::open(&dir).expect("log"),
            StateMachineStore::open(&dir).expect("sm"),
        )
    };
    {
        let (_log, state) = open();
        state
            .seed_durable(ControlState::default().into_new_lineage(5, second()))
            .await
            .expect("seed");
    }
    let (log, state) = open();
    let other = LineageId::first().next("epyc:t9");
    let r = ControlNode::start_new_home(
        NodeConfig::voter(3, other, ControlTimings::direct()),
        "epyc",
        ControlState::default(),
        5,
        Arc::new(NoPeers),
        log,
        state,
        goat2_control::node::system_clock(),
    )
    .await;
    assert!(r.is_err(), "refused");
    let (_log, state) = open();
    assert_eq!(
        state.read(|s| s.lineage.clone()).await,
        second(),
        "seed kept"
    );
}

/// A record that wrote entries but never snapshotted has a blank state machine until its log is
/// replayed: its folder is still refused.
#[tokio::test]
async fn a_promotion_refuses_a_folder_with_a_log_and_no_snapshot() {
    let tmp = tempfile::TempDir::new().expect("tmp");
    let open = || {
        let dir = ControlDir::open(tmp.path()).expect("dir");
        (
            DiskLogStore::open(&dir).expect("log"),
            StateMachineStore::open(&dir).expect("sm"),
        )
    };
    {
        let (log, state) = open();
        let me = NodeConfig::voter(1, LineageId::first(), ControlTimings::direct());
        let node = ControlNode::start(
            me,
            Arc::new(NoPeers),
            log,
            state,
            goat2_control::node::system_clock(),
        )
        .await
        .expect("start");
        node.initialize(BTreeMap::from([(1, BasicNode::new("home"))]))
            .await
            .expect("init");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while node
            .propose(Command::SetHome {
                machine: "home".into(),
            })
            .await
            .is_err()
        {
            assert!(tokio::time::Instant::now() < deadline, "SetHome");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        node.shutdown().await;
    }
    let (log, state) = open();
    let r = ControlNode::start_new_home(
        NodeConfig::voter(2, second(), ControlTimings::direct()),
        "studio",
        ControlState::default(),
        0,
        Arc::new(NoPeers),
        log,
        state,
        goat2_control::node::system_clock(),
    )
    .await;
    let err = r.err().expect("refused").to_string();
    assert!(err.contains("holds another record"), "{err}");
}

/// A leader that no longer hears a majority reports writes paused as soon as openraft refuses
/// them (CheckQuorum: no quorum ack within election max), not two heartbeats later.
#[test]
fn a_leader_without_a_majority_reports_writes_paused() {
    let mut c = Cluster::new(ControlTimings::direct(), sim(60));
    let (leader, _) = c.wait_leader(&ALL, Duration::from_secs(10));
    c.advance(Duration::from_secs(1));
    let st = c.run("st-ok", leader, |n| async move {
        n.status().await.expect("status")
    });
    assert_eq!(st.writes, Writes::Open, "{st:?}");
    for o in others(leader) {
        c.crash(o);
    }
    // Past election max (1.8 s), within election max + 2 heartbeats (2.4 s).
    c.advance(Duration::from_millis(2_100));
    let st = c.run("st-alone", leader, |n| async move {
        n.status().await.expect("status")
    });
    assert_eq!(
        st.writes,
        Writes::Paused {
            reason: PauseReason::TooFewAnswering
        },
        "{st:?}"
    );
    let refused = c.run("p-alone", leader, |n| async move {
        n.propose(Command::SetHome {
            machine: "home".into(),
        })
        .await
        .is_err()
    });
    assert!(refused, "openraft refuses the write too");
}
