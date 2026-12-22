//! The dial rules one by one, on paused time, with every dial answered by the test.

use std::collections::VecDeque;
use std::time::Duration;

use openraft::Vote;
use openraft::raft::{AppendEntriesRequest, VoteRequest};
use tokio::io::DuplexStream;
use tokio::sync::oneshot;
use tokio::time::Instant;

use super::*;
use crate::state::LineageId;
use crate::transport::{AppendReply, RaftReply};

const RELAY: ControlTimings = ControlTimings::relay();
/// The deadline openraft gives an append on relay timings.
const APPEND: Duration = Duration::from_millis(2_250);
const PEER: NodeId = 2;

type Answer = oneshot::Sender<io::Result<DuplexStream>>;

/// Hands every dial to the test.
#[derive(Clone, Default)]
struct Script {
    waiting: Arc<Mutex<VecDeque<Answer>>>,
    dials: Arc<std::sync::atomic::AtomicUsize>,
}

impl Dialer for Script {
    type Stream = DuplexStream;
    async fn dial(&self, _: NodeId, _: &str) -> io::Result<DuplexStream> {
        let (answer, dialled) = oneshot::channel();
        self.dials.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.waiting.lock().unwrap().push_back(answer);
        dialled.await.expect("the test answers or keeps the dial")
    }
}

impl Script {
    fn dials(&self) -> usize {
        self.dials.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn next(&self) -> Answer {
        self.waiting.lock().unwrap().pop_front().expect("a dial")
    }
}

struct Rig {
    script: Script,
    transport: Arc<StreamTransport<Script>>,
    reports: Arc<Mutex<Vec<PeerReport>>>,
}

fn rig() -> Rig {
    rig_with(RELAY)
}

fn rig_with(timings: ControlTimings) -> Rig {
    let (script, reports) = (Script::default(), Arc::new(Mutex::new(Vec::new())));
    let heard = reports.clone();
    let transport = StreamTransport::gated(script.clone(), timings, move |report| {
        heard.lock().unwrap().push(report);
    });
    Rig {
        script,
        transport: Arc::new(transport),
        reports,
    }
}

fn learner() -> PeerRoles {
    PeerRoles {
        voters: [1].into(),
        learners: [PEER].into(),
    }
}

fn voter() -> PeerRoles {
    PeerRoles {
        voters: [1, PEER, 3].into(),
        learners: [].into(),
    }
}

fn request(rpc: RaftRpc) -> RaftRequest {
    RaftRequest {
        lineage: LineageId::first(),
        rpc,
    }
}

fn append(term: u64) -> RaftRequest {
    request(RaftRpc::Append(AppendEntriesRequest {
        vote: Vote::new_committed(term, 1),
        prev_log_id: None,
        entries: vec![],
        leader_commit: None,
    }))
}

/// An append that carries an entry, as replication sends it.
fn replicate(term: u64) -> RaftRequest {
    let mut request = append(term);
    if let RaftRpc::Append(append) = &mut request.rpc {
        let leader = append.vote.leader_id;
        append.entries.push(openraft::Entry {
            log_id: openraft::LogId::new(leader, 1),
            payload: openraft::EntryPayload::Blank,
        });
    }
    request
}

fn vote() -> RaftRequest {
    request(RaftRpc::Vote(VoteRequest::new(Vote::new(9, 1), None)))
}

fn accepted() -> RaftResponse {
    RaftResponse::Reply(RaftReply::Append(Ok(AppendReply::Accepted(None))))
}

/// A stream whose far end accepts every append.
fn healthy() -> DuplexStream {
    let (near, far) = tokio::io::duplex(1 << 16);
    tokio::spawn(serve_line(far, |_| async { accepted() }));
    near
}

fn refused() -> io::Result<DuplexStream> {
    Err(io::ErrorKind::ConnectionRefused.into())
}

/// Lets every ready task run without moving the clock.
async fn settle() {
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
}

async fn pass(d: Duration) {
    tokio::time::advance(d).await;
    settle().await;
}

type Call = tokio::task::JoinHandle<Option<Result<RaftResponse, TransportError>>>;

/// Of the calls [`Rig::silence`] makes to a voter: each takes 2 s to fail and the next follows
/// 500 ms later.
fn every_call_dialled(at: &[&Duration]) -> bool {
    at.len() >= 7
        && at
            .windows(2)
            .all(|w| *w[1] - *w[0] <= Duration::from_millis(2_500))
}

impl Rig {
    /// Sends with an append's deadline. `None` when that passed.
    async fn send(&self, request: RaftRequest) -> Call {
        let transport = self.transport.clone();
        let call = tokio::spawn(async move {
            let call = transport.call(PEER, "peer", request);
            tokio::time::timeout(APPEND, call).await.ok()
        });
        settle().await;
        call
    }

    /// The call fails. One to a voter dials again first, and is refused again.
    async fn fails(&self, call: Call) {
        settle().await;
        while !call.is_finished() {
            pass(Duration::from_millis(100)).await;
            let again = self.script.waiting.lock().unwrap().pop_front();
            if let Some(dial) = again {
                dial.send(refused()).unwrap();
            }
            settle().await;
        }
        let failed = call.await.unwrap().expect("no deadline");
        assert!(
            matches!(failed, Err(TransportError::Unreachable(_))),
            "{failed:?}"
        );
        settle().await;
    }

    /// One append whose dials are refused, if it dials at all.
    async fn failing_append(&self, term: u64) -> bool {
        let before = self.script.dials();
        let call = self.send(append(term)).await;
        let dialled = self.script.dials() > before;
        if dialled {
            self.script.next().send(refused()).unwrap();
        }
        self.fails(call).await;
        dialled
    }

    /// Heartbeats for `time`, all refused. Returns the times of the dials.
    async fn silence(&self, term: u64, time: Duration) -> Vec<Duration> {
        let start = Instant::now();
        let mut dialled = Vec::new();
        while start.elapsed() < time {
            if self.failing_append(term).await {
                dialled.push(start.elapsed());
            }
            pass(Duration::from_millis(500)).await;
        }
        dialled
    }

    /// A long silence that ends right after a refused dial, at the start of a wait.
    async fn silence_into_a_wait(&self, term: u64) {
        self.silence(term, Duration::from_secs(60)).await;
        while !self.failing_append(term).await {
            pass(Duration::from_millis(500)).await;
        }
    }

    async fn dials_next(&self, term: u64) -> bool {
        self.failing_append(term).await
    }
}

#[tokio::test(start_paused = true)]
async fn a_learner_waits_from_its_second_failure_and_never_longer_than_15_s() {
    let rig = rig();
    rig.transport.set_peers(&learner());
    let at = rig.silence(1, Duration::from_secs(300)).await;
    let gaps: Vec<_> = at.windows(2).map(|w| w[1] - w[0]).collect();
    assert_eq!(
        gaps[0],
        Duration::from_millis(500),
        "one failure costs nothing"
    );
    assert!(gaps[1] >= Duration::from_millis(2_250), "{gaps:?}");
    let cap = Duration::from_millis(15_500);
    assert!(gaps.iter().all(|gap| *gap <= cap), "{gaps:?}");
    assert!(at.len() <= 32, "{} dials in five minutes", at.len());
}

#[tokio::test(start_paused = true)]
async fn a_voter_is_not_paced_before_its_silence_outlasts_any_failover() {
    for roles in [Some(voter()), None] {
        let rig = rig();
        if let Some(roles) = &roles {
            rig.transport.set_peers(roles);
        }
        let at = rig.silence(1, Duration::from_secs(60)).await;
        let leaderless = Duration::from_millis(RELAY.leaderless_ms());
        let early: Vec<_> = at.iter().filter(|t| **t <= leaderless).collect();
        assert!(every_call_dialled(&early), "for the first 18 s: {at:?}");
        let late: Vec<_> = at.iter().filter(|t| **t > leaderless).collect();
        let cap = Duration::from_millis(RELAY.election_min_ms + 500);
        assert!(late.windows(2).all(|w| *w[1] - *w[0] <= cap), "{late:?}");
        assert!(late.len() <= 15, "{late:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_new_leader_term_starts_a_new_streak() {
    let rig = rig();
    rig.transport.set_peers(&voter());
    rig.silence_into_a_wait(1).await;
    assert!(!rig.dials_next(1).await, "waiting in the old term");
    // The first dial of the new term fails once and the next append still dials.
    assert!(rig.dials_next(2).await);
    let call = rig.send(append(2)).await;
    rig.script.next().send(Ok(healthy())).unwrap();
    assert!(call.await.unwrap().unwrap().is_ok());
}

#[tokio::test(start_paused = true)]
async fn a_completed_dial_alone_does_not_end_a_streak() {
    let rig = rig();
    rig.transport.set_peers(&learner());
    // The far end takes the dial and hangs up without an answer, each time.
    let mut dials = 0;
    for _ in 0..120 {
        let before = rig.script.dials();
        let call = rig.send(append(1)).await;
        if rig.script.dials() > before {
            dials += 1;
            let (near, far) = tokio::io::duplex(1 << 16);
            drop(far);
            rig.script.next().send(Ok(near)).unwrap();
        }
        assert!(call.await.unwrap().unwrap().is_err());
        pass(Duration::from_millis(500)).await;
    }
    assert!(dials <= 12, "{dials} dials in a minute");
}

#[tokio::test(start_paused = true)]
async fn an_answer_ends_a_streak() {
    let rig = rig();
    rig.transport.set_peers(&learner());
    rig.silence(1, Duration::from_secs(60)).await;
    rig.transport.retry_now(PEER);
    let call = rig.send(append(1)).await;
    let (near, far) = tokio::io::duplex(1 << 16);
    let server = tokio::spawn(serve_line(far, |_| async { accepted() }));
    rig.script.next().send(Ok(near)).unwrap();
    assert!(call.await.unwrap().unwrap().is_ok());
    server.abort();
    settle().await;
    assert!(rig.dials_next(1).await);
    assert!(
        rig.dials_next(1).await,
        "one failure after an answer is the first"
    );
}

#[tokio::test(start_paused = true)]
async fn a_dial_outlives_the_append_that_started_it() {
    for roles in [learner(), voter()] {
        let rig = rig();
        rig.transport.set_peers(&roles);
        let first = rig.send(append(1)).await;
        pass(Duration::from_secs(3)).await;
        assert!(first.await.unwrap().is_none(), "out of time");
        let second = rig.send(append(1)).await;
        assert_eq!(rig.script.dials(), 2);
        // The first dial brings the line up, for whoever waits.
        rig.script.next().send(Ok(healthy())).unwrap();
        assert!(second.await.unwrap().unwrap().is_ok());
    }
}

/// A dial that hangs since a relay restart does not hold up the appends to a voter that is back.
#[tokio::test(start_paused = true)]
async fn an_append_dials_beside_a_hung_dial_older_than_its_deadline() {
    let rig = rig();
    rig.transport.set_peers(&voter());
    drop(rig.send(append(1)).await);
    let _first = rig.script.next();
    pass(Duration::from_secs(1)).await;
    drop(rig.send(append(1)).await);
    assert_eq!(rig.script.dials(), 1, "a young dial is shared");
    pass(Duration::from_secs(2)).await;
    let call = rig.send(append(1)).await;
    drop(rig.send(append(1)).await);
    assert_eq!(rig.script.dials(), 2, "the second one is shared too");
    rig.script.next().send(Ok(healthy())).unwrap();
    assert!(call.await.unwrap().unwrap().is_ok());
}

#[tokio::test(start_paused = true)]
async fn a_dial_ends_at_the_limit_of_the_peers_role() {
    for (roles, limit) in [(voter(), 4), (learner(), 8)] {
        let rig = rig();
        rig.transport.set_peers(&roles);
        drop(rig.send(append(1)).await);
        let hung = rig.script.next();
        pass(Duration::from_millis(limit * 1_000 - 10)).await;
        assert!(!hung.is_closed(), "{limit} s");
        pass(Duration::from_millis(20)).await;
        assert!(hung.is_closed(), "{limit} s");
    }
}

/// An append that joined a dial knows nothing about the peer when that dial fails: it was older.
#[tokio::test(start_paused = true)]
async fn an_append_that_joined_a_hung_dial_dials_when_it_ends() {
    let rig = rig();
    rig.transport.set_peers(&voter());
    drop(rig.send(append(1)).await);
    let _hung = rig.script.next();
    pass(Duration::from_millis(2_200)).await;
    let joined = rig.send(append(1)).await;
    assert_eq!(rig.script.dials(), 1);
    pass(Duration::from_millis(1_850)).await;
    assert_eq!(rig.script.dials(), 2);
    rig.script.next().send(Ok(healthy())).unwrap();
    assert!(joined.await.unwrap().unwrap().is_ok());
}

#[tokio::test(start_paused = true)]
async fn a_vote_never_waits_and_never_joins_a_hung_append_dial() {
    let rig = rig();
    rig.transport.set_peers(&voter());
    let _append = rig.send(append(1)).await;
    let _hung = rig.script.next();
    let ballot = rig.send(vote()).await;
    assert_eq!(rig.script.dials(), 2, "its own dial");
    rig.script.next().send(Ok(healthy())).unwrap();
    assert!(ballot.await.unwrap().unwrap().is_ok());

    let rig = self::rig();
    rig.transport.set_peers(&learner());
    rig.silence_into_a_wait(1).await;
    assert!(!rig.dials_next(1).await);
    let ballot = rig.send(vote()).await;
    rig.script.next().send(Ok(healthy())).unwrap();
    assert!(
        ballot.await.unwrap().unwrap().is_ok(),
        "in the middle of a wait"
    );
    // Its line serves the appends too.
    let dials = rig.script.dials();
    assert!(rig.send(append(1)).await.await.unwrap().unwrap().is_ok());
    assert_eq!(rig.script.dials(), dials);
}

#[tokio::test(start_paused = true)]
async fn a_dial_from_before_a_reset_sets_no_wait_and_holds_up_nobody() {
    let rig = rig();
    rig.transport.set_peers(&learner());
    rig.silence(1, Duration::from_secs(60)).await;
    pass(Duration::from_secs(15)).await;
    let old = rig.send(append(1)).await;
    let hung = rig.script.next();
    rig.transport.retry_now(PEER);
    hung.send(refused()).unwrap();
    assert!(old.await.unwrap().unwrap().is_err());
    // Had the old failure counted, these would have waited.
    assert!(rig.dials_next(1).await);
    rig.transport.retry_now(PEER);

    let _old = rig.send(append(1)).await;
    let hung = rig.script.next();
    rig.transport.retry_now(PEER);
    let fresh = rig.send(append(1)).await;
    assert!(
        hung.is_closed(),
        "the new call does not sit behind the old dial"
    );
    rig.script.next().send(Ok(healthy())).unwrap();
    assert!(fresh.await.unwrap().unwrap().is_ok());
}

#[tokio::test(start_paused = true)]
async fn a_reset_keeps_the_open_line() {
    let rig = rig();
    rig.transport.set_peers(&voter());
    let call = rig.send(append(1)).await;
    rig.script.next().send(Ok(healthy())).unwrap();
    assert!(call.await.unwrap().unwrap().is_ok());
    rig.transport.retry_now(PEER);
    rig.transport.set_peers(&learner());
    assert!(rig.send(append(1)).await.await.unwrap().unwrap().is_ok());
    assert_eq!(rig.script.dials(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_promoted_learner_is_dialled_at_once_and_then_as_a_voter() {
    let rig = rig();
    rig.transport.set_peers(&learner());
    rig.silence_into_a_wait(1).await;
    assert!(!rig.dials_next(1).await);
    // The joint configuration: the old voters and the new ones.
    rig.transport.set_peers(&voter());
    let at = rig.silence(1, Duration::from_secs(18)).await;
    assert!(every_call_dialled(&at.iter().collect::<Vec<_>>()), "{at:?}");
}

/// The id moved to another machine while a dial to the first one was on its way.
#[tokio::test(start_paused = true)]
async fn a_changed_address_drops_the_dial_and_the_wait_of_the_old_one() {
    let rig = rig();
    rig.transport.set_peers(&voter());
    let _old = rig.send(append(1)).await;
    let hung = rig.script.next();
    let transport = rig.transport.clone();
    let moved = tokio::spawn(async move { transport.call(PEER, "other", append(1)).await });
    settle().await;
    assert!(hung.is_closed());
    rig.script.next().send(Ok(healthy())).unwrap();
    assert!(moved.await.unwrap().is_ok());
}

#[tokio::test(start_paused = true)]
async fn nothing_outlives_a_removed_peer_or_the_transport() {
    for drop_all in [false, true] {
        let rig = rig();
        rig.transport.set_peers(&voter());
        let call = rig.send(append(1)).await;
        let (near, mut far) = tokio::io::duplex(1 << 16);
        rig.script.next().send(Ok(near)).unwrap();
        settle().await;
        let ballot_peer = rig.transport.clone();
        let other = tokio::spawn(async move {
            let call = ballot_peer.call(3, "third", append(1));
            tokio::time::timeout(APPEND, call).await
        });
        settle().await;
        let hung = rig.script.next();
        if drop_all {
            call.abort();
            other.abort();
            settle().await;
            drop(rig.transport);
        } else {
            let alone = PeerRoles {
                voters: [1].into(),
                learners: [].into(),
            };
            rig.transport.set_peers(&alone);
            assert!(call.await.unwrap().unwrap().is_err());
            assert!(other.await.unwrap().unwrap().is_err());
        }
        settle().await;
        assert!(hung.is_closed(), "the dial");
        let mut rest = Vec::new();
        let end = tokio::io::AsyncReadExt::read_to_end(&mut far, &mut rest);
        tokio::time::timeout(Duration::from_millis(1), end)
            .await
            .expect("the line is closed")
            .unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn a_dial_this_machine_refused_sets_no_wait() {
    let rig = rig();
    rig.transport.set_peers(&learner());
    for _ in 0..20 {
        let call = rig.send(append(1)).await;
        let local = LocalRefusal::error(io::ErrorKind::NotConnected, "no route");
        rig.script.next().send(Err(local)).unwrap();
        let failed = call.await.unwrap().unwrap();
        assert!(matches!(failed, Err(TransportError::Unreachable(_))));
    }
    assert_eq!(rig.script.dials(), 20);
}

fn kinds(rig: &Rig) -> Vec<PeerReportKind> {
    rig.reports.lock().unwrap().iter().map(|r| r.kind).collect()
}

#[tokio::test(start_paused = true)]
async fn an_outage_is_reported_once_then_every_five_minutes_then_its_end() {
    use PeerReportKind::{Recovered, StillUnreachable, Unreachable};
    let rig = rig();
    rig.transport.set_peers(&voter());
    rig.silence(1, Duration::from_secs(60)).await;
    assert_eq!(kinds(&rig), [Unreachable]);
    rig.silence(1, Duration::from_secs(600)).await;
    assert_eq!(
        kinds(&rig),
        [Unreachable, StillUnreachable, StillUnreachable]
    );
    let last = rig.reports.lock().unwrap()[2].clone();
    assert!(last.silent_for >= Duration::from_secs(600), "{last:?}");
    assert!(last.failed_calls > 1_000 && last.addr == "peer", "{last:?}");
    rig.transport.retry_now(PEER);
    let call = rig.send(append(1)).await;
    rig.script.next().send(Ok(healthy())).unwrap();
    assert!(call.await.unwrap().unwrap().is_ok());
    assert_eq!(kinds(&rig)[3..], [Recovered]);
}

#[tokio::test(start_paused = true)]
async fn one_failed_append_is_not_reported_and_a_flapping_peer_only_now_and_then() {
    let rig = rig();
    rig.transport.set_peers(&voter());
    let begin = Instant::now();
    while begin.elapsed() < Duration::from_secs(600) {
        rig.silence(1, Duration::from_secs(10)).await;
        rig.transport.retry_now(PEER);
        let call = rig.send(append(1)).await;
        let (near, far) = tokio::io::duplex(1 << 16);
        let server = tokio::spawn(serve_line(far, |_| async { accepted() }));
        rig.script.next().send(Ok(near)).unwrap();
        assert!(call.await.unwrap().unwrap().is_ok());
        server.abort();
        settle().await;
        // A blip: one failure, then an answer.
        pass(Duration::from_secs(3)).await;
    }
    assert!(kinds(&rig).len() <= 6, "{:?}", kinds(&rig));
    let quiet = self::rig();
    quiet.failing_append(1).await;
    assert!(kinds(&quiet).is_empty());
}

/// An append dropped at its deadline counts. One dropped sooner (this node stopped leading) does
/// not.
#[tokio::test(start_paused = true)]
async fn appends_openraft_gave_up_on_are_reported() {
    let rig = rig();
    rig.transport.set_peers(&voter());
    for _ in 0..3 {
        let call = rig.send(append(1)).await;
        pass(Duration::from_millis(100)).await;
        call.abort();
        settle().await;
        pass(Duration::from_secs(3)).await;
    }
    assert!(kinds(&rig).is_empty());
    for _ in 0..2 {
        let call = rig.send(append(1)).await;
        pass(APPEND).await;
        assert!(call.await.unwrap().is_none());
        pass(Duration::from_millis(750)).await;
    }
    assert_eq!(kinds(&rig), [PeerReportKind::Unreachable]);
}

/// An answer that openraft counts as a failure is one for the reports, and still proves that the
/// peer is there.
#[tokio::test(start_paused = true)]
async fn a_peer_that_refuses_our_calls_is_reported_and_not_paced() {
    let rig = rig();
    rig.transport.set_peers(&voter());
    let call = rig.send(append(1)).await;
    let (near, far) = tokio::io::duplex(1 << 16);
    tokio::spawn(serve_line(far, |_| async { RaftResponse::Unauthorized }));
    rig.script.next().send(Ok(near)).unwrap();
    assert!(call.await.unwrap().unwrap().is_ok());
    pass(Duration::from_secs(3)).await;
    assert!(rig.send(append(1)).await.await.unwrap().unwrap().is_ok());
    assert_eq!(kinds(&rig), [PeerReportKind::Unreachable]);
    assert_eq!(rig.script.dials(), 1);
}

/// On direct timings a dial may hang for longer than three heartbeats. Each heartbeat still starts
/// one, or a voter whose path is back would wait up to 900 ms for the next.
#[tokio::test(start_paused = true)]
async fn direct_appends_leave_no_gap_between_hanging_dials() {
    let timings = ControlTimings::direct();
    let rig = rig_with(timings);
    rig.transport.set_peers(&voter());
    let (begin, mut at) = (Instant::now(), Vec::new());
    let mut hung = Vec::new();
    while begin.elapsed() < Duration::from_millis(timings.leaderless_ms()) {
        let call = rig.send(append(1)).await;
        while let Some(dial) = { rig.script.waiting.lock().unwrap().pop_front() } {
            at.push(begin.elapsed());
            hung.push(dial);
        }
        pass(Duration::from_millis(225)).await;
        call.abort();
        pass(Duration::from_millis(75)).await;
        while let Some(dial) = { rig.script.waiting.lock().unwrap().pop_front() } {
            at.push(begin.elapsed());
            hung.push(dial);
        }
        let open = hung.iter().filter(|dial| !dial.is_closed()).count();
        assert!(open <= 2, "{open} dials at once");
    }
    let gap = at.windows(2).map(|w| w[1] - w[0]).max().unwrap();
    assert!(
        gap <= Duration::from_millis(300),
        "{gap:?} without a new dial: {at:?}"
    );
    // Dials given up for a newer one are failures too: the silence earns a wait in the end.
    for dial in hung {
        let _ = dial.send(refused());
    }
    settle().await;
    rig.silence(1, Duration::from_secs(10)).await;
    rig.silence_into_a_wait(1).await;
    assert!(!rig.dials_next(1).await);
}

/// Adding a machine gives it 20 s. While they can run, no wait is longer than an election timeout.
#[tokio::test(start_paused = true)]
async fn a_learner_is_dialled_often_enough_while_it_may_be_joining() {
    for _ in 0..10 {
        let rig = rig();
        rig.transport.set_peers(&learner());
        let at = rig.silence(1, Duration::from_secs(120)).await;
        let joining = at.iter().take_while(|t| **t <= Duration::from_secs(20));
        let joining: Vec<_> = joining.collect();
        let gap = joining.windows(2).map(|w| *w[1] - *w[0]).max().unwrap();
        assert!(gap <= Duration::from_millis(4_500), "{gap:?}: {at:?}");
        assert!(at.len() <= 17, "{} dials in two minutes", at.len());
    }
}

/// A peer that recovers and then dies for good is not left with "answers again" as the last word.
#[tokio::test(start_paused = true)]
async fn an_outage_soon_after_a_reported_one_is_reported_once_it_is_no_blip() {
    let rig = rig();
    rig.transport.set_peers(&voter());
    let answer = async || {
        rig.transport.retry_now(PEER);
        let call = rig.send(append(1)).await;
        let (near, far) = tokio::io::duplex(1 << 16);
        let server = tokio::spawn(serve_line(far, |_| async { accepted() }));
        rig.script.next().send(Ok(near)).unwrap();
        assert!(call.await.unwrap().unwrap().is_ok());
        server.abort();
        settle().await;
    };
    rig.silence(1, Duration::from_secs(10)).await;
    answer().await;
    // Two short outages stay out of the log.
    for _ in 0..2 {
        rig.silence(1, Duration::from_secs(5)).await;
        answer().await;
    }
    assert_eq!(
        kinds(&rig),
        [PeerReportKind::Unreachable, PeerReportKind::Recovered]
    );
    rig.silence(1, Duration::from_secs(25)).await;
    assert_eq!(kinds(&rig)[2..], [PeerReportKind::Unreachable]);
    let last = rig.reports.lock().unwrap()[2].clone();
    assert_eq!(last.unreported_outages, 2, "{last:?}");
    assert!(last.silent_for < Duration::from_secs(20), "{last:?}");
}

/// Heartbeats get their answers and replication never does, so the follower never catches up.
#[tokio::test(start_paused = true)]
async fn replication_that_fails_between_good_heartbeats_is_reported() {
    let rig = rig();
    rig.transport.set_peers(&voter());
    let (near, far) = tokio::io::duplex(1 << 16);
    tokio::spawn(serve_line(far, |request: RaftRequest| async move {
        if matches!(&request.rpc, RaftRpc::Append(a) if !a.entries.is_empty()) {
            std::future::pending::<()>().await;
        }
        accepted()
    }));
    let first = rig.send(append(1)).await;
    rig.script.next().send(Ok(near)).unwrap();
    assert!(first.await.unwrap().unwrap().is_ok());
    for _ in 0..20 {
        let copy = rig.send(replicate(1)).await;
        pass(Duration::from_millis(1_500)).await;
        assert!(rig.send(append(1)).await.await.unwrap().unwrap().is_ok());
        pass(Duration::from_millis(1_500)).await;
        assert!(copy.await.unwrap().is_none(), "out of time");
    }
    assert_eq!(kinds(&rig), [PeerReportKind::NotReplicating]);
}

/// A machine that is off fails both kinds of call and gets one line, and once it answers its
/// replication has the usual time to start again.
#[tokio::test(start_paused = true)]
async fn a_dead_peer_is_not_also_reported_for_its_replication() {
    let rig = rig();
    rig.transport.set_peers(&voter());
    for _ in 0..40 {
        for request in [append(1), replicate(1)] {
            let before = rig.script.dials();
            let call = rig.send(request).await;
            if rig.script.dials() > before {
                rig.script.next().send(refused()).unwrap();
            }
            rig.fails(call).await;
        }
        pass(Duration::from_secs(3)).await;
    }
    rig.transport.retry_now(PEER);
    let call = rig.send(append(1)).await;
    rig.script.next().send(Ok(healthy())).unwrap();
    assert!(call.await.unwrap().unwrap().is_ok());
    assert!(rig.send(replicate(1)).await.await.unwrap().unwrap().is_ok());
    let expected = [PeerReportKind::Unreachable, PeerReportKind::Recovered];
    assert_eq!(kinds(&rig), expected);
}

/// An append that joins a dial shortly before that dial is too old to rely on does not sit it out.
#[tokio::test(start_paused = true)]
async fn a_waiting_append_dials_again_when_the_dial_it_joined_gets_too_old() {
    for (timings, joins_at) in [(RELAY, 2_200), (ControlTimings::direct(), 220)] {
        let rig = rig_with(timings);
        rig.transport.set_peers(&voter());
        drop(rig.send(append(1)).await);
        let _hung = rig.script.next();
        pass(Duration::from_millis(joins_at)).await;
        let joined = rig.send(append(1)).await;
        assert_eq!(rig.script.dials(), 1);
        pass(Duration::from_millis(60)).await;
        assert_eq!(rig.script.dials(), 2, "{timings:?}");
        rig.script.next().send(Ok(healthy())).unwrap();
        assert!(joined.await.unwrap().unwrap().is_ok());
    }
}

/// A snapshot call may wait much longer than an append. New dials beside the old ones do not use
/// up its attempts.
#[tokio::test(start_paused = true)]
async fn a_long_call_lives_through_many_hung_dials() {
    let timings = ControlTimings::direct();
    let rig = rig_with(timings);
    rig.transport.set_peers(&voter());
    let transport = rig.transport.clone();
    let long = tokio::spawn(async move { transport.call(PEER, "peer", replicate(1)).await });
    settle().await;
    for _ in 0..36 {
        pass(Duration::from_millis(25)).await;
        assert!(!long.is_finished());
    }
    assert!(rig.script.dials() >= 4, "{}", rig.script.dials());
    let newest = rig.script.waiting.lock().unwrap().pop_back().unwrap();
    newest.send(Ok(healthy())).unwrap();
    assert!(long.await.unwrap().is_ok());
}

/// Every dial takes this long and then works.
struct Takes(Duration);

impl Dialer for Takes {
    type Stream = DuplexStream;
    async fn dial(&self, _: NodeId, _: &str) -> io::Result<DuplexStream> {
        // discipline-allow: test-fixed-sleep paused clock, no real time passes
        tokio::time::sleep(self.0).await;
        Ok(healthy())
    }
}

/// Direct paths slower than an append's deadline come up, with or without replication calls
/// between the heartbeats.
#[tokio::test(start_paused = true)]
async fn a_slow_direct_dial_comes_up_soon() {
    let timings = ControlTimings::direct();
    let deadline = Duration::from_millis(225);
    let mut worst = Duration::ZERO;
    for copying in [false, true] {
        for takes in (50..1_000).step_by(50) {
            let dialer = Takes(Duration::from_millis(takes));
            let transport = Arc::new(StreamTransport::gated(dialer, timings, |_| {}));
            transport.set_peers(&voter());
            let begin = Instant::now();
            let up = tokio::sync::Notify::new();
            let beats = async {
                let mut tick = tokio::time::interval(Duration::from_millis(300));
                loop {
                    tick.tick().await;
                    let call = transport.call(PEER, "peer", append(1));
                    if matches!(tokio::time::timeout(deadline, call).await, Ok(Ok(_))) {
                        up.notify_one();
                    }
                }
            };
            let copies = async {
                loop {
                    if !copying {
                        break;
                    }
                    let call = transport.call(PEER, "peer", replicate(1));
                    if matches!(tokio::time::timeout(deadline, call).await, Ok(Ok(_))) {
                        up.notify_one();
                        break;
                    }
                }
                std::future::pending::<()>().await;
            };
            tokio::select! {
                () = beats => {}
                () = copies => {}
                () = up.notified() => {}
                // discipline-allow: test-fixed-sleep paused clock, no real time passes
                () = tokio::time::sleep(Duration::from_secs(20)) => {}
            }
            worst = worst.max(begin.elapsed());
        }
    }
    println!("SLOW_DIRECT_DIAL up after at most {worst:?}");
    assert!(worst <= Duration::from_millis(1_500), "{worst:?}");
}

/// This node stops leading in the middle of an outage and leads again two hours later. The peer
/// was not silent all that time: nobody asked it.
#[tokio::test(start_paused = true)]
async fn an_outage_ends_with_its_last_failure_when_nobody_calls_any_more() {
    let healthy_append = async |rig: &Rig| {
        rig.transport.retry_now(PEER);
        let call = rig.send(append(2)).await;
        let (near, far) = tokio::io::duplex(1 << 16);
        let server = tokio::spawn(serve_line(far, |_| async { accepted() }));
        rig.script.next().send(Ok(near)).unwrap();
        assert!(call.await.unwrap().unwrap().is_ok());
        server.abort();
        settle().await;
    };
    // Reported before leadership was lost.
    let rig = rig();
    rig.transport.set_peers(&voter());
    rig.silence(1, Duration::from_secs(30)).await;
    pass(Duration::from_secs(7_200)).await;
    healthy_append(&rig).await;
    let expected = [PeerReportKind::Unreachable, PeerReportKind::Recovered];
    assert_eq!(kinds(&rig), expected);
    let last = rig.reports.lock().unwrap()[1].clone();
    assert!(last.silent_for <= Duration::from_secs(30), "{last:?}");
    rig.failing_append(2).await;
    assert_eq!(kinds(&rig), expected, "one failed heartbeat");

    // Not reported yet when leadership was lost.
    for request in [append(1), replicate(1)] {
        let rig = self::rig();
        rig.transport.set_peers(&voter());
        for _ in 0..2 {
            let call = rig.send(request.clone()).await;
            rig.script.next().send(refused()).unwrap();
            rig.fails(call).await;
            pass(Duration::from_secs(7_200)).await;
        }
        assert!(kinds(&rig).is_empty(), "{:?}", rig.reports.lock().unwrap());
    }
}

/// Panics until it is told to work.
#[derive(Clone, Default)]
struct Panics {
    works: Arc<std::sync::atomic::AtomicBool>,
    dials: Arc<std::sync::atomic::AtomicUsize>,
}

impl Dialer for Panics {
    type Stream = DuplexStream;
    async fn dial(&self, _: NodeId, _: &str) -> io::Result<DuplexStream> {
        use std::sync::atomic::Ordering::SeqCst;
        self.dials.fetch_add(1, SeqCst);
        assert!(self.works.load(SeqCst), "the dial panics");
        Ok(healthy())
    }
}

/// A dial that panics is a failed dial: its callers hear of it, also one that waits without a
/// deadline, and the next call dials again.
#[tokio::test(start_paused = true)]
async fn a_panicking_dial_fails_its_callers_and_frees_its_slot() {
    use std::sync::atomic::Ordering::SeqCst;
    for request in [append(1), replicate(1), vote()] {
        for given_up in [false, true] {
            let dialer = Panics::default();
            let transport = Arc::new(StreamTransport::gated(dialer.clone(), RELAY, |_| {}));
            transport.set_peers(&voter());
            let call = |request| {
                let transport = transport.clone();
                tokio::spawn(async move { transport.call(PEER, "peer", request).await })
            };
            let calls = [call(request.clone()), call(request.clone())];
            if given_up {
                // Both callers leave before the dial ends.
                tokio::task::yield_now().await;
                calls.iter().for_each(tokio::task::JoinHandle::abort);
            }
            settle().await;
            // An append dials a voter twice more, a second apart.
            for _ in 0..3 {
                pass(Duration::from_secs(1)).await;
            }
            for call in calls {
                assert!(call.is_finished(), "a caller spins on a dead dial");
                let ended = call.await;
                assert!(given_up || ended.unwrap().is_err());
            }
            assert!(dialer.dials.load(SeqCst) <= 6);
            dialer.works.store(true, SeqCst);
            let next = call(request.clone());
            settle().await;
            assert!(next.is_finished(), "the slot is still taken");
            assert!(next.await.unwrap().is_ok());
        }
    }
}

/// A heartbeat to a voter that refuses dials it again within the same call, twice at most: Pen can
/// refuse a little longer than the voter is away. Nobody else dials again.
#[tokio::test(start_paused = true)]
async fn an_append_dials_a_refusing_voter_again_after_a_second() {
    for (roles, dials) in [(voter(), 3), (learner(), 1)] {
        let rig = rig();
        rig.transport.set_peers(&roles);
        let call = rig.send(append(1)).await;
        for dial in 1..=dials {
            assert_eq!(rig.script.dials(), dial);
            rig.script.next().send(refused()).unwrap();
            settle().await;
            pass(Duration::from_millis(990)).await;
            assert_eq!(rig.script.dials(), dial, "not sooner than a second");
            pass(Duration::from_millis(10)).await;
        }
        assert_eq!(rig.script.dials(), dials);
        assert!(call.await.unwrap().unwrap().is_err());
    }
    // The one that gets through carries the call.
    let rig = rig();
    rig.transport.set_peers(&voter());
    let call = rig.send(append(1)).await;
    rig.script.next().send(refused()).unwrap();
    settle().await;
    pass(Duration::from_secs(1)).await;
    rig.script.next().send(Ok(healthy())).unwrap();
    assert!(call.await.unwrap().unwrap().is_ok());
    // A voter silent for longer than any failover is dialled once per call.
    let rig = self::rig();
    rig.transport.set_peers(&voter());
    rig.silence(1, Duration::from_secs(60)).await;
    pass(Duration::from_secs(5)).await;
    let before = rig.script.dials();
    let call = rig.send(append(1)).await;
    rig.script.next().send(refused()).unwrap();
    settle().await;
    assert!(call.is_finished());
    assert_eq!(rig.script.dials(), before + 1);
}

/// After a refusal a dial that takes longer than a second hangs: the last dial of one heartbeat,
/// made while the relay came back, does not hold up the next heartbeat.
#[tokio::test(start_paused = true)]
async fn an_append_does_not_rely_on_a_dial_that_hangs_after_a_refusal() {
    let rig = rig();
    rig.transport.set_peers(&voter());
    let first = rig.send(append(1)).await;
    rig.script.next().send(refused()).unwrap();
    settle().await;
    pass(Duration::from_secs(1)).await;
    let _hung = rig.script.next();
    first.abort();
    pass(Duration::from_millis(1_100)).await;
    let next = rig.send(append(1)).await;
    assert_eq!(rig.script.dials(), 3, "it waits for the hung dial");
    rig.script.next().send(Ok(healthy())).unwrap();
    assert!(next.await.unwrap().unwrap().is_ok());
}
