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
use goat2_control::state::{Command, Response};
use goat2_control::store::{MemLogStore, StateMachineStore};
use goat2_control::{
    ControlNode, ControlTimings, ControlTransport, NodeId, RaftReply, RaftRpc, TransportError,
};
use openraft::async_runtime::WatchReceiver;
use openraft::{BasicNode, ServerState};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use turmoil::net::{TcpListener, TcpStream};

const PORT: u16 = 7070;
const NAMES: [&str; 3] = ["home", "studio", "epyc"];
const ALL: [NodeId; 3] = [1, 2, 3];

/// Running nodes by id, so the test can look at metrics and propose from outside the hosts.
type Registry = Arc<Mutex<BTreeMap<NodeId, Arc<ControlNode>>>>;

struct SimTransport;

async fn write_frame<T: serde::Serialize>(s: &mut TcpStream, v: &T) -> std::io::Result<()> {
    let body = serde_json::to_vec(v)?;
    s.write_u32(body.len() as u32).await?;
    s.write_all(&body).await
}

async fn read_frame<T: serde::de::DeserializeOwned>(s: &mut TcpStream) -> std::io::Result<T> {
    let len = s.read_u32().await? as usize;
    let mut body = vec![0; len];
    s.read_exact(&mut body).await?;
    Ok(serde_json::from_slice(&body)?)
}

impl ControlTransport for SimTransport {
    async fn call(
        &self,
        _target: NodeId,
        addr: &str,
        rpc: RaftRpc,
    ) -> Result<RaftReply, TransportError> {
        let mut s = TcpStream::connect((addr, PORT))
            .await
            .map_err(|e| TransportError::Unreachable(e.to_string()))?;
        write_frame(&mut s, &rpc)
            .await
            .map_err(|e| TransportError::Network(e.to_string()))?;
        read_frame(&mut s)
            .await
            .map_err(|e| TransportError::Network(e.to_string()))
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
        };
        for id in ALL {
            let name = NAMES[id as usize - 1];
            let (log, state, registry) = (
                MemLogStore::default(),
                StateMachineStore::default(),
                c.registry.clone(),
            );
            let folder = disk.as_ref().map(|d| d.join(name));
            c.sim.host(name, move || {
                let (log, state, registry) = (log.clone(), state.clone(), registry.clone());
                let folder = folder.clone();
                async move {
                    let listener = TcpListener::bind(("0.0.0.0", PORT)).await?;
                    let transport = Arc::new(SimTransport);
                    let node = match folder {
                        None => {
                            ControlNode::start(id, timings, transport, log, state, sim_clock())
                                .await?
                        }
                        Some(folder) => {
                            let dir = ControlDir::open(&folder)?;
                            let log = DiskLogStore::open(&dir)?;
                            let state = StateMachineStore::open(&dir)?;
                            ControlNode::start(id, timings, transport, log, state, sim_clock())
                                .await?
                        }
                    };
                    let node = Arc::new(node);
                    if id == 1 && !node.raft().is_initialized().await? {
                        node.initialize(voters()).await?;
                    }
                    registry.lock().unwrap().insert(id, node.clone());
                    loop {
                        let (mut s, _) = listener.accept().await?;
                        let node = node.clone();
                        tokio::spawn(async move {
                            let Ok(rpc) = read_frame::<RaftRpc>(&mut s).await else {
                                return;
                            };
                            let reply = node.handle(rpc).await;
                            let _ = write_frame(&mut s, &reply).await;
                        });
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
        self.step_until(Duration::from_secs(10), |_| out.lock().unwrap().is_some());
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
        n.check_fence("bot:main", stale).await.unwrap()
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
        n.check_fence("bot:main", stale).await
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
        n.check_fence("bot:main", stale).await.unwrap()
    }));
    assert!(c.run("f-new2", next, move |n| async move {
        n.check_fence("bot:main", fresh).await.unwrap()
    }));
    let other = rest.into_iter().find(|&i| i != next).unwrap();
    let r = c.run("f-follower", other, move |n| async move {
        n.check_fence("bot:main", fresh).await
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
        let snaps = std::fs::read_dir(tmp.path().join(name).join("control/raft/snapshots"))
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
        n.check_fence("bot:main", stale).await.unwrap()
    }));
    c.crash(old);
    let (next, took) = c.wait_leader(&others(old), Duration::from_secs(10));
    assert!(took < Duration::from_secs(5));
    assert!(!c.run("f-new", next, move |n| async move {
        n.check_fence("bot:main", stale).await.unwrap()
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

    // Home comes back on its own log and state. PreVote: it rejoins without a new term.
    c.sim.bounce("home");
    let back = c.sim.elapsed();
    c.step_until(Duration::from_secs(30), |c| {
        c.agreed_leader(&ALL) == Some(stand_in)
    });
    while c.agreed_leader(&ALL) != Some(1) {
        let since = c.sim.elapsed() - back;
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
    assert!(
        took >= Duration::from_secs(300),
        "Home led again after only {took:?}"
    );
}
