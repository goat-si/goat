//! Raft against machines that are off for a long time, on paused time and a mock network: the dials
//! a leader makes to them stay bounded, the healthy majority never notices, and a machine that comes
//! back catches up within a stated time without a new term.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_control::state::{Command, LineageId};
use goat2_control::store::{MemLogStore, StateMachineStore};
use goat2_control::wire::{Dialer, PeerReport, PeerReportKind, StreamTransport, serve_line};
use goat2_control::{
    ControlAccess, ControlNode, ControlTimings, NodeConfig, NodeId, RaftRequest, RaftRpc,
};
use openraft::BasicNode;
use openraft::async_runtime::WatchReceiver;
use tokio::io::DuplexStream;
use tokio::time::Instant;

/// How a machine answers while it is in this state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Link {
    /// Dials take 100 ms.
    Up,
    /// Dials fail after 50 ms. Open lines go silent.
    Refuses,
    /// Dials never end, even if the machine comes back later. Open lines go silent.
    Hangs,
    /// Dials take this long, then work.
    Slow(Duration),
}

impl Link {
    fn answers(self) -> bool {
        matches!(self, Link::Up | Link::Slow(_))
    }
}

#[derive(Default)]
struct Net {
    nodes: Mutex<BTreeMap<NodeId, Arc<ControlNode>>>,
    links: Mutex<BTreeMap<NodeId, Link>>,
    /// Dials started per (caller, target).
    dials: Mutex<BTreeMap<(NodeId, NodeId), u32>>,
    /// Appends with no entries received per target.
    heartbeats: Mutex<BTreeMap<NodeId, u32>>,
    /// What each machine's transport said about its peers.
    reports: Mutex<Vec<(NodeId, PeerReport)>>,
    servers: Mutex<Vec<tokio::task::AbortHandle>>,
    /// Runs the machines on the transport without a gate, to compare with.
    gate_off: bool,
    /// Pen remembers who was offline: see [`Refusals`].
    pen_remembers: bool,
    refusals: Mutex<BTreeMap<(NodeId, NodeId), Refusals>>,
}

/// After two refusals in a row Pen refuses further dials to the machine itself for this long after
/// the last one it really made, even if the machine is already back. Pen forgets this when the
/// machine opens a session itself, which here is its announced return.
const PEN_HOLD: Duration = Duration::from_secs(2);

#[derive(Default)]
struct Refusals {
    in_a_row: u32,
    last: Option<Instant>,
}

impl Net {
    fn set(&self, id: NodeId, link: Link) {
        self.links.lock().unwrap().insert(id, link);
    }

    /// The worse end decides.
    fn link(&self, a: NodeId, b: NodeId) -> Link {
        let links = self.links.lock().unwrap();
        let of = |id| links.get(&id).copied().unwrap_or(Link::Up);
        match (of(a), of(b)) {
            (Link::Up, other) | (other, Link::Up) => other,
            (a, _) if !a.answers() => a,
            (_, b) => b,
        }
    }

    fn dials(&self, from: NodeId, to: NodeId) -> u32 {
        let dials = self.dials.lock().unwrap();
        dials.get(&(from, to)).copied().unwrap_or(0)
    }

    fn heartbeats(&self) -> u32 {
        self.heartbeats.lock().unwrap().values().sum()
    }

    /// Every open line ends, as when a relay restarts.
    fn cut_lines(&self) {
        for server in self.servers.lock().unwrap().drain(..) {
            server.abort();
        }
    }
}

struct NetDialer {
    me: NodeId,
    net: Arc<Net>,
}

impl Dialer for NetDialer {
    type Stream = DuplexStream;

    async fn dial(&self, target: NodeId, _: &str) -> io::Result<DuplexStream> {
        let (me, net) = (self.me, self.net.clone());
        *net.dials.lock().unwrap().entry((me, target)).or_default() += 1;
        let held = {
            let refusals = net.refusals.lock().unwrap();
            let known = refusals.get(&(me, target)).filter(|r| r.in_a_row >= 2);
            known.is_some_and(|r| r.last.is_some_and(|last| last.elapsed() < PEN_HOLD))
        };
        if net.pen_remembers && held {
            return Err(io::Error::other("remembered as offline"));
        }
        match net.link(me, target) {
            Link::Up => pause(Duration::from_millis(100)).await,
            Link::Slow(d) => pause(d).await,
            Link::Hangs => std::future::pending().await,
            Link::Refuses => {
                pause(Duration::from_millis(50)).await;
                let mut refusals = net.refusals.lock().unwrap();
                let refusals = refusals.entry((me, target)).or_default();
                refusals.in_a_row += 1;
                refusals.last = Some(Instant::now());
                return Err(io::ErrorKind::ConnectionRefused.into());
            }
        }
        net.refusals.lock().unwrap().remove(&(me, target));
        let node = net.nodes.lock().unwrap().get(&target).cloned();
        let node = node.ok_or(io::ErrorKind::ConnectionRefused)?;
        let (near, far) = tokio::io::duplex(1 << 20);
        let served = net.clone();
        let server = tokio::spawn(serve_line(far, move |request: RaftRequest| {
            let (node, net) = (node.clone(), served.clone());
            async move {
                if !net.link(me, target).answers() {
                    std::future::pending::<()>().await;
                }
                pause(Duration::from_millis(50)).await;
                if matches!(&request.rpc, RaftRpc::Append(a) if a.entries.is_empty()) {
                    *net.heartbeats.lock().unwrap().entry(target).or_default() += 1;
                }
                node.handle(request).await
            }
        }));
        net.servers.lock().unwrap().push(server.abort_handle());
        Ok(near)
    }
}

/// Virtual time only: every test here runs on a paused clock.
async fn pause(d: Duration) {
    // discipline-allow: test-fixed-sleep paused clock, no real time passes
    tokio::time::sleep(d).await;
}

fn transport(net: &Arc<Net>, me: NodeId, timings: ControlTimings) -> StreamTransport<NetDialer> {
    let reports = net.clone();
    let dialer = NetDialer {
        me,
        net: net.clone(),
    };
    if net.gate_off {
        return StreamTransport::new(dialer);
    }
    StreamTransport::gated(dialer, timings, move |report| {
        reports.reports.lock().unwrap().push((me, report));
    })
}

fn lineage() -> LineageId {
    LineageId {
        n: 1,
        id: "c31966bf-b92d-43d7-8419-5ad101390c78".into(),
    }
}

async fn start(net: &Arc<Net>, id: NodeId, timings: ControlTimings) -> Arc<ControlNode> {
    let mut config = NodeConfig::voter(id, lineage(), timings);
    config.authorizer = Some(Arc::new(|_, access| {
        access == ControlAccess::BootstrapReplication
    }));
    let begin = Instant::now();
    let node = ControlNode::start(
        config,
        Arc::new(transport(net, id, timings)),
        MemLogStore::default(),
        StateMachineStore::default(),
        Arc::new(move || begin.elapsed().as_millis() as u64 + 1),
    )
    .await
    .expect("start");
    let node = Arc::new(node);
    net.nodes.lock().unwrap().insert(id, node.clone());
    node
}

async fn retry<T, E: std::fmt::Display>(mut step: impl AsyncFnMut() -> Result<T, E>) -> T {
    let limit = Instant::now() + Duration::from_secs(60);
    loop {
        match step().await {
            Ok(value) => return value,
            // discipline-allow: test-wall-clock tokio's paused clock
            Err(e) => assert!(Instant::now() < limit, "{e}"),
        }
        pause(Duration::from_millis(100)).await;
    }
}

struct Fleet {
    net: Arc<Net>,
    nodes: BTreeMap<NodeId, Arc<ControlNode>>,
    leader: NodeId,
    writes: u64,
}

impl Fleet {
    /// Machines 1 to 3 vote, 4 and up learn.
    async fn new(learners: u64) -> Self {
        Self::with(learners, ControlTimings::relay()).await
    }

    async fn with(learners: u64, timings: ControlTimings) -> Self {
        Self::on(Net::default(), learners, timings).await
    }

    /// One learner, relay timings, and a Pen that remembers who was offline or not.
    async fn behind_pen(pen_remembers: bool) -> Self {
        let net = Net {
            pen_remembers,
            ..Net::default()
        };
        Self::on(net, 1, ControlTimings::relay()).await
    }

    async fn on(net: Net, learners: u64, timings: ControlTimings) -> Self {
        let net = Arc::new(net);
        let mut nodes = BTreeMap::new();
        for id in 1..=3 + learners {
            nodes.insert(id, start(&net, id, timings).await);
        }
        let solo = BTreeMap::from([(1, BasicNode::new("m1"))]);
        nodes[&1].initialize(solo).await.expect("initialize");
        let mut fleet = Self {
            net,
            nodes,
            leader: 1,
            writes: 0,
        };
        retry(async || fleet.lead().record_entry_format().await).await;
        for id in 2..=3 + learners {
            retry(async || fleet.admit(id).await).await;
            retry(async || fleet.nodes[&id].record_entry_format().await).await;
        }
        fleet.promote([1, 2, 3].into()).await;
        fleet.write().await;
        pause(Duration::from_secs(5)).await;
        fleet
    }

    /// Runs a voter change to its end, as the Hub does.
    async fn promote(&self, voters: BTreeSet<NodeId>) {
        let begin = async || self.lead().auto_begin_voters(voters.clone()).await;
        let asked = retry(begin).await.expect("a change to make");
        let mut receipts = BTreeMap::new();
        for (machine, challenge) in asked {
            let id: NodeId = machine[1..].parse().unwrap();
            let ack = async || self.nodes[&id].auto_ack_voters("m1", &challenge).await;
            receipts.insert(machine.clone(), retry(ack).await);
        }
        let finish = self.lead().auto_finish_voters(receipts).await;
        finish.expect("the change ends");
    }

    async fn admit(&self, id: NodeId) -> Result<(), String> {
        let added = self.lead().add_learner(id, &format!("m{id}")).await;
        added.map_err(|e| e.to_string())
    }

    fn lead(&self) -> &Arc<ControlNode> {
        &self.nodes[&self.leader]
    }

    /// A voter that does not lead.
    fn follower(&self) -> NodeId {
        (1..=3).find(|id| *id != self.leader).unwrap()
    }

    async fn write(&mut self) {
        self.writes += 1;
        let cmd = Command::DesiredSet {
            key: format!("k{}", self.writes % 8),
            spec_json: self.writes.to_string(),
            expected: None,
        };
        let write = tokio::time::timeout(Duration::from_secs(3), self.lead().propose(cmd));
        write
            .await
            .expect("a write commits in time")
            .expect("write");
    }

    fn term(&self) -> u64 {
        let m = self.lead().raft().metrics().borrow_watched().clone();
        assert_eq!(m.current_leader, Some(self.leader), "the leader changed");
        m.current_term
    }

    fn applied(&self, id: NodeId) -> u64 {
        let m = self.nodes[&id].raft().metrics().borrow_watched().clone();
        m.last_applied.map_or(0, |l| l.index)
    }

    /// Runs for `time` with a write every `every`; the term, the lease and the writes must hold.
    async fn run(&mut self, time: Duration, every: Duration) {
        let (term, end) = (self.term(), Instant::now() + time);
        let mut next = Instant::now();
        while Instant::now() < end {
            if Instant::now() >= next {
                self.write().await;
                next += every;
            }
            pause(Duration::from_millis(250)).await;
            assert_eq!(self.term(), term, "a new term");
            assert!(self.lead().metrics_view().quorum_fresh, "the lease lapsed");
        }
    }

    async fn caught_up_in(&self, id: NodeId, limit: Duration) -> Duration {
        let (start, target) = (Instant::now(), self.applied(self.leader));
        while self.applied(id) < target {
            let waited = start.elapsed();
            assert!(waited < limit, "node {id} still behind after {waited:?}");
            pause(Duration::from_millis(50)).await;
        }
        start.elapsed()
    }

    async fn stop(self) {
        for node in self.nodes.values() {
            node.shutdown().await;
        }
    }
}

/// One minute of heartbeats and replication to a machine that is off.
#[tokio::test(start_paused = true)]
async fn a_minute_of_appends_to_dead_machines_makes_few_dials() {
    let mut seen = BTreeMap::new();
    for off in [Link::Refuses, Link::Hangs] {
        let mut fleet = Fleet::new(1).await;
        let (lead, voter, learner) = (fleet.leader, fleet.follower(), 4);
        fleet.net.set(voter, off);
        fleet.net.set(learner, off);
        // Off for a while first, so that this minute is one of the many of a long outage.
        fleet
            .run(Duration::from_secs(60), Duration::from_secs(2))
            .await;
        let before = (fleet.net.dials(lead, voter), fleet.net.dials(lead, learner));
        fleet
            .run(Duration::from_secs(60), Duration::from_secs(2))
            .await;
        let voter = fleet.net.dials(lead, voter) - before.0;
        let learner = fleet.net.dials(lead, learner) - before.1;
        println!("DIALS_PER_MINUTE {off:?}: voter {voter}, learner {learner}");
        seen.insert(format!("{off:?}"), (voter, learner));
        fleet.stop().await;
    }
    for (off, (voter, learner)) in seen {
        assert!(voter <= 21, "{off}: {voter} dials a minute to a voter");
        assert!(learner <= 6, "{off}: {learner} dials a minute to a learner");
    }
}

/// A dial of 3 s outlives the 2.25 s deadline of one append on relay timings.
#[tokio::test(start_paused = true)]
async fn a_dial_slower_than_one_append_still_comes_up() {
    let mut fleet = Fleet::new(1).await;
    let voter = fleet.follower();
    for id in [voter, 4] {
        fleet.net.set(id, Link::Slow(Duration::from_secs(3)));
    }
    fleet.net.cut_lines();
    fleet.write().await;
    for id in [voter, 4] {
        let took = fleet.caught_up_in(id, Duration::from_secs(12)).await;
        println!("SLOW_DIAL_CAUGHT_UP node {id}: {took:?}");
    }
    fleet.stop().await;
}

/// Three of six machines are off for ten minutes: the rest keeps its term, lease and writes.
#[tokio::test(start_paused = true)]
async fn ten_minutes_with_half_the_fleet_off_change_nothing_for_the_rest() {
    let mut fleet = Fleet::new(3).await;
    let (lead, voter) = (fleet.leader, fleet.follower());
    let off = [(voter, Link::Hangs), (4, Link::Refuses), (5, Link::Hangs)];
    for (id, link) in off {
        fleet.net.set(id, link);
    }
    let before = off.map(|(id, _)| fleet.net.dials(lead, id));
    fleet
        .run(Duration::from_secs(600), Duration::from_secs(5))
        .await;
    let dials: Vec<_> = (0..3)
        .map(|i| fleet.net.dials(lead, off[i].0) - before[i])
        .collect();
    println!("DIALS_IN_TEN_MINUTES voter hangs, learner refuses, learner hangs: {dials:?}");
    assert_eq!(fleet.applied(6), fleet.applied(lead), "the healthy learner");
    fleet.stop().await;
    assert!(
        dials[0] <= 100 && dials[1] <= 50 && dials[2] <= 35,
        "{dials:?}"
    );
}

/// An idle leader's Hub passes (one every 2 s) add no heartbeats to the ones it sends anyway.
#[tokio::test(start_paused = true)]
async fn an_idle_leader_sends_no_extra_heartbeats_for_its_hub_passes() {
    let fleet = Fleet::new(1).await;
    let quiet = fleet.net.heartbeats();
    pause(Duration::from_secs(20)).await;
    let quiet = fleet.net.heartbeats() - quiet;
    let passes = fleet.net.heartbeats();
    for _ in 0..10 {
        assert!(
            fleet
                .lead()
                .auto_resume_pending_voters()
                .await
                .unwrap()
                .is_none()
        );
        pause(Duration::from_secs(2)).await;
    }
    let passes = fleet.net.heartbeats() - passes;
    println!("HEARTBEATS_IN_20S without Hub passes {quiet}, with ten {passes}");
    fleet.stop().await;
    assert!(passes <= quiet + 3, "{passes} against {quiet}");
}

/// Machines that come back after ten minutes catch up in time, whether or not anything announces
/// them, and nobody starts a new term.
#[tokio::test(start_paused = true)]
async fn a_returning_machine_catches_up_in_time() {
    let refuses = Link::Refuses;
    for (off, pen_remembers) in [(refuses, false), (refuses, true), (Link::Hangs, false)] {
        for announced in [false, true] {
            let mut fleet = Fleet::behind_pen(pen_remembers).await;
            let voter = fleet.follower();
            for (id, silent_limit) in [(voter, 15), (4, 30)] {
                fleet.net.set(id, off);
                fleet
                    .run(Duration::from_secs(600), Duration::from_secs(20))
                    .await;
                let term = fleet.term();
                fleet.net.set(id, Link::Up);
                if announced {
                    fleet.net.refusals.lock().unwrap().clear();
                    fleet.lead().peer_returned(id);
                }
                let limit = if announced { 5 } else { silent_limit };
                let took = fleet.caught_up_in(id, Duration::from_secs(limit)).await;
                println!(
                    "RETURNED {off:?}, Pen remembers {pen_remembers}, node {id} announced {announced}: {took:?}"
                );
                fleet
                    .run(Duration::from_secs(30), Duration::from_secs(5))
                    .await;
                assert_eq!(fleet.term(), term);
            }
            fleet.stop().await;
        }
    }
}

/// An outage of every path at once, as when a relay restarts: open lines end, dials are refused
/// for a while and then hang for good, until the path is back.
#[derive(Clone, Copy, Debug)]
struct Restart {
    refuses: Duration,
    hangs: Duration,
}

/// Whether a new term starts, for a restart that begins at this phase of the heartbeat. Writes go
/// on all the time, so replication mixes with the heartbeats and backs off once it is refused.
async fn elects(
    (gate, pen_remembers): (bool, bool),
    timings: ControlTimings,
    phase: Duration,
    restart: Restart,
) -> bool {
    let net = Net {
        gate_off: !gate,
        pen_remembers,
        ..Net::default()
    };
    let fleet = Fleet::on(net, 1, timings).await;
    let all: Vec<NodeId> = fleet.nodes.keys().copied().collect();
    let set = |link| {
        for id in &all {
            fleet.net.set(*id, link);
        }
    };
    let lead = fleet.lead().clone();
    let every = Duration::from_millis(timings.heartbeat_ms * 2 / 3);
    let writes = tokio::spawn(async move {
        for n in 0_u64.. {
            let cmd = Command::DesiredSet {
                key: "outage".into(),
                spec_json: n.to_string(),
                expected: None,
            };
            let _ = tokio::time::timeout(every, lead.propose(cmd)).await;
            pause(every).await;
        }
    });
    pause(Duration::from_millis(timings.heartbeat_ms) + phase).await;
    let term = fleet.term();
    set(Link::Refuses);
    fleet.net.cut_lines();
    pause(restart.refuses).await;
    set(Link::Hangs);
    pause(restart.hangs).await;
    set(Link::Up);
    pause(Duration::from_millis(3 * timings.election_max_ms)).await;
    writes.abort();
    let nodes = fleet.nodes.values();
    let terms = nodes.map(|n| n.raft().metrics().borrow_watched().current_term);
    let elected = terms.max() != Some(term);
    fleet.stop().await;
    elected
}

/// Elections over twelve phases of the heartbeat without the gate, with it, and with it over a Pen
/// that remembers. Returns the cases in which only the gate has one.
async fn compare(timings: ControlTimings, restart: Restart, pen: bool) -> Vec<(Duration, bool)> {
    let (mut off, mut on, mut worse) = (0, [0, 0], Vec::new());
    // A path that only hangs refuses nothing, so there is nothing to remember.
    let pens = [false, true];
    let pens = &pens[..=usize::from(pen && !restart.refuses.is_zero())];
    for phase in 0..12 {
        let phase = Duration::from_millis(timings.heartbeat_ms * phase / 12);
        let without = elects((false, false), timings, phase, restart).await;
        off += u32::from(without);
        for &pen_remembers in pens {
            let with = elects((true, pen_remembers), timings, phase, restart).await;
            on[usize::from(pen_remembers)] += u32::from(with);
            if with && !without {
                worse.push((phase, pen_remembers));
            }
        }
    }
    let [on, remembered] = on;
    println!(
        "ELECTIONS of 12, heartbeat {} ms, {restart:?}: gate off {off}, on {on}, on with Pen's memory {}",
        timings.heartbeat_ms,
        if pens.len() == 2 {
            remembered.to_string()
        } else {
            "not run".into()
        }
    );
    worse
}

/// Outages this long cause no election without the gate, whatever the phase. A little longer and
/// they do now and then, with or without it: election timeouts are random.
async fn gate_adds_no_election(timings: ControlTimings, outages: &[u64], hangs: &[u64], pen: bool) {
    for &down in outages {
        for hangs in hangs.iter().map(|&ms| ms.min(down)).chain([down]) {
            let restart = Restart {
                refuses: Duration::from_millis(down - hangs),
                hangs: Duration::from_millis(hangs),
            };
            let worse = compare(timings, restart, pen).await;
            assert!(
                worse.is_empty(),
                "{restart:?}, phase and Pen memory {worse:?}"
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_relay_restart_elects_nobody_the_base_would_not() {
    let outages = [3_000, 4_500, 6_500];
    gate_adds_no_election(ControlTimings::relay(), &outages, &[100, 1_000], true).await;
}

/// Without Pen's memory, which is about relays: Pen dials direct addresses every time. Somebody who
/// sets direct timings by hand for machines behind a relay does get elections from it. Its 2 s on
/// top of such an outage are longer than the 2.8 s a follower waits, with the gate or without.
#[tokio::test(start_paused = true)]
async fn a_restart_on_direct_paths_elects_nobody_the_base_would_not() {
    let outages = [700, 1_500, 2_200];
    gate_adds_no_election(ControlTimings::direct(), &outages, &[50, 300], false).await;
}

/// A learner removed after a long outage and added again catches up inside the 20 s its admission
/// has, also when it only comes back after the admission began.
#[tokio::test(start_paused = true)]
async fn a_learner_added_again_after_a_long_outage_makes_its_deadline() {
    let refuses = Link::Refuses;
    for (off, pen_remembers) in [(refuses, false), (refuses, true), (Link::Hangs, false)] {
        for late in [0, 5_000, 8_500, 9_000, 9_500, 10_000, 11_000, 12_000] {
            let mut fleet = Fleet::behind_pen(pen_remembers).await;
            fleet.net.set(4, off);
            fleet
                .run(Duration::from_secs(600), Duration::from_secs(20))
                .await;
            assert!(fleet.lead().remove_learner(4).await.expect("removed"));
            let (net, start) = (fleet.net.clone(), Instant::now());
            let (added, ()) = tokio::join!(fleet.admit(4), async move {
                pause(Duration::from_millis(late)).await;
                net.set(4, Link::Up);
            });
            added.expect("the first attempt succeeds");
            println!(
                "ADDED_AGAIN {off:?}, Pen remembers {pen_remembers}, back after {late} ms: {:?}",
                start.elapsed()
            );
            fleet.stop().await;
        }
    }
}

/// Two learners that come back unannounced and are promoted at once: their part of the joint
/// change does not wait out what they earned as learners.
#[tokio::test(start_paused = true)]
async fn waiting_learners_are_promoted_without_their_wait() {
    let mut fleet = Fleet::new(2).await;
    for id in [4, 5] {
        fleet.net.set(id, Link::Refuses);
    }
    fleet
        .run(Duration::from_secs(600), Duration::from_secs(20))
        .await;
    for id in [4, 5] {
        fleet.net.set(id, Link::Up);
    }
    let start = Instant::now();
    fleet.promote((1..=5).collect()).await;
    println!("PROMOTED in {:?}", start.elapsed());
    assert!(
        start.elapsed() < Duration::from_secs(8),
        "{:?}",
        start.elapsed()
    );
    fleet.stop().await;
}

/// What the leader says about a machine that is off for a minute, and about nobody else.
#[tokio::test(start_paused = true)]
async fn a_dead_machine_is_reported_once_a_minute_of_silence_and_once_when_back() {
    let mut fleet = Fleet::new(1).await;
    fleet.net.reports.lock().unwrap().clear();
    for off in [Link::Refuses, Link::Hangs] {
        // Past the time in which a machine that comes and goes is not reported again.
        fleet
            .run(Duration::from_secs(301), Duration::from_secs(20))
            .await;
        fleet.net.set(4, off);
        fleet
            .run(Duration::from_secs(60), Duration::from_secs(2))
            .await;
        fleet.net.set(4, Link::Up);
        fleet
            .run(Duration::from_secs(30), Duration::from_secs(2))
            .await;
        let said = std::mem::take(&mut *fleet.net.reports.lock().unwrap());
        let kinds: Vec<_> = said.iter().map(|(_, r)| (r.target, r.kind)).collect();
        let expected = [PeerReportKind::Unreachable, PeerReportKind::Recovered];
        assert_eq!(kinds, expected.map(|kind| (4, kind)), "{off:?}: {said:?}");
    }
    fleet.stop().await;
}
