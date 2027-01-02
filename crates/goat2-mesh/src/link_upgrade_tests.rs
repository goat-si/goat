//! PERF-P1-08: a connected link that runs through a relay moves onto a direct path (tokio paused time only).

use super::*;
use crate::remote::{RemoteCards, RemoteEvent};
use goat2_contracts::MachineRef;
use std::num::NonZeroUsize;
use tokio::sync::mpsc;

const CARD: &str = include_str!("../../goat2-contracts/tests/fixtures/thread_card/example.json");
const T: &str = "2026-11-30T00:00:00Z";

fn card(id: &str, remote_seq: u64, at: &str) -> ThreadCard {
    let mut c: ThreadCard = serde_json::from_str(CARD).unwrap();
    c.id = ThreadId::new(id);
    c.card_seq = remote_seq;
    c.updated_at = at.into();
    c.last_activity_at = None;
    c
}

fn machine(node: &str) -> MachineRef {
    serde_json::from_value(serde_json::json!({"nodeId": node, "name": node})).unwrap()
}

type Dialed = (Option<(Epoch, u64)>, mpsc::UnboundedSender<SourceFrame>);
type Opened = mpsc::UnboundedReceiver<Dialed>;

/// Awaits `f` for at most an hour of virtual time: a wait for something that never comes fails instead of hanging.
async fn bounded<F: Future>(f: F) -> F::Output {
    tokio::time::timeout(Duration::from_secs(3600), f)
        .await
        .expect("not within an hour of virtual time")
}

type DirectReply = tokio::sync::oneshot::Sender<Option<mpsc::UnboundedReceiver<SourceFrame>>>;

/// A remote whose regular dials are relayed (or not) and whose direct-only opens the test answers: each one reports
/// the cursor it subscribes from and waits for the test to hand it a frame stream, None (no direct path), or
/// nothing at all (a stalled open).
struct PathFake {
    opened: mpsc::UnboundedSender<Dialed>,
    relayed: bool,
    direct: mpsc::UnboundedSender<((Epoch, u64), DirectReply)>,
    commit: Arc<std::sync::atomic::AtomicBool>,
    commits: Arc<std::sync::atomic::AtomicUsize>,
    statuses: mpsc::UnboundedSender<MachineLinkStatus>,
    primary_enabled: Arc<std::sync::atomic::AtomicBool>,
    primary: mpsc::UnboundedSender<((Epoch, u64), String, DirectReply)>,
}

struct PathConn {
    rx: mpsc::UnboundedReceiver<SourceFrame>,
    relayed: bool,
    primary_enabled: Arc<std::sync::atomic::AtomicBool>,
}

impl CardConn for PathConn {
    async fn next(&mut self) -> Option<SourceFrame> {
        self.rx.recv().await
    }
    fn relayed(&self) -> bool {
        self.relayed
    }
    fn relay(&self) -> Option<String> {
        (self.relayed
            && self
                .primary_enabled
                .load(std::sync::atomic::Ordering::SeqCst))
        .then(|| "https://fallback.example".to_owned())
    }
}

impl CardSource for PathFake {
    type Conn = PathConn;
    fn link_status_changed(&self, status: MachineLinkStatus) {
        let _ = self.statuses.send(status);
    }
    async fn open(&mut self, after: Option<(Epoch, u64)>) -> Result<PathConn, LinkError> {
        let (tx, rx) = mpsc::unbounded_channel();
        let _ = self.opened.send((after, tx));
        Ok(PathConn {
            rx,
            relayed: self.relayed,
            primary_enabled: self.primary_enabled.clone(),
        })
    }
    fn open_direct(&self, after: (Epoch, u64)) -> impl Future<Output = Option<PathConn>> + Send {
        let (reply, answer) = tokio::sync::oneshot::channel();
        let _ = self.direct.send((after, reply));
        let primary_enabled = self.primary_enabled.clone();
        async move {
            answer.await.ok().flatten().map(|rx| PathConn {
                rx,
                relayed: false,
                primary_enabled,
            })
        }
    }
    fn open_primary_relay(
        &self,
        after: (Epoch, u64),
        relay: String,
    ) -> impl Future<Output = Option<PathConn>> + Send {
        let (reply, answer) = tokio::sync::oneshot::channel();
        let _ = self.primary.send((after, relay, reply));
        let primary_enabled = self.primary_enabled.clone();
        async move {
            answer.await.ok().flatten().map(|rx| PathConn {
                rx,
                relayed: true,
                primary_enabled,
            })
        }
    }
    fn commit_upgrade(&self, _candidate: &mut PathConn) -> bool {
        self.commits
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.commit.load(std::sync::atomic::Ordering::SeqCst)
    }
}

struct PathLink {
    hub: Arc<RemoteCards>,
    opened: Opened,
    direct: mpsc::UnboundedReceiver<((Epoch, u64), DirectReply)>,
    statuses: mpsc::UnboundedReceiver<MachineLinkStatus>,
    primary: mpsc::UnboundedReceiver<((Epoch, u64), String, DirectReply)>,
    primary_enabled: Arc<std::sync::atomic::AtomicBool>,
    commit: Arc<std::sync::atomic::AtomicBool>,
    commits: Arc<std::sync::atomic::AtomicUsize>,
    stats: Arc<Mutex<LinkStats>>,
    task: tokio::task::JoinHandle<()>,
    events: tokio::sync::broadcast::Receiver<RemoteEvent>,
}

fn path_link(relayed: bool) -> PathLink {
    let hub = RemoteCards::new(NonZeroUsize::new(100).unwrap());
    let events = hub.subscribe();
    let (opened, opened_rx) = mpsc::unbounded_channel();
    let (direct, direct_rx) = mpsc::unbounded_channel();
    let (statuses, statuses_rx) = mpsc::unbounded_channel();
    let (primary, primary_rx) = mpsc::unbounded_channel();
    let primary_enabled = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let commit = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let commits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let stats = Arc::new(Mutex::new(LinkStats::default()));
    let task = tokio::spawn(run_link(
        hub.attach(machine("m")).unwrap(),
        PathFake {
            opened,
            relayed,
            direct,
            commit: commit.clone(),
            commits: commits.clone(),
            statuses,
            primary,
            primary_enabled: primary_enabled.clone(),
        },
        DialGate::default(),
        DialRank::Relayed,
        stats.clone(),
    ));
    PathLink {
        hub,
        opened: opened_rx,
        direct: direct_rx,
        statuses: statuses_rx,
        primary: primary_rx,
        primary_enabled,
        commit,
        commits,
        stats,
        task,
        events,
    }
}

impl PathLink {
    /// The next upgrade attempt's direct open.
    async fn attempt(&mut self) -> ((Epoch, u64), DirectReply) {
        bounded(self.direct.recv()).await.unwrap()
    }

    /// The projection's own seq: it grows by one for every change the projection applied.
    fn applied(&self) -> u64 {
        self.hub.answer_one("m").unwrap().cursor.card_seq
    }

    /// Waits for the next published change batch with at least one change.
    async fn changed(&mut self) {
        while !matches!(self.events.recv().await.unwrap(), RemoteEvent::Changes { ref changes, .. } if !changes.is_empty())
        {
        }
    }

    /// Connects, replays card x at 10 and catches up there: the projection resumes from (e, 10).
    async fn connect_and_catch_up(&mut self) -> mpsc::UnboundedSender<SourceFrame> {
        let (after, tx) = self.opened.recv().await.unwrap();
        assert_eq!(after, None);
        tx.send(SourceFrame::Changed(Box::new(card("x", 10, T))))
            .unwrap();
        tx.send(SourceFrame::CaughtUp {
            epoch: Epoch::new("e"),
            card_seq: 10,
        })
        .unwrap();
        while !matches!(
            self.events.recv().await.unwrap(),
            RemoteEvent::Changes { synced: true, .. }
        ) {}
        tx
    }

    /// The statuses seen so far, after Connecting and Connected.
    fn later_statuses(&mut self) -> Vec<MachineLinkStatus> {
        let mut out = Vec::new();
        while let Ok(s) = self.statuses.try_recv() {
            out.push(s);
        }
        out
    }
}

/// The relayed link tries a direct path about a minute after connecting, keeps delivering frames on the relay while
/// the attempt runs, and moves onto the direct candidate once it answers: no disconnect, no Reconnecting status, no
/// change applied twice, and the relayed connection is dropped.
#[tokio::test(start_paused = true)]
async fn a_relayed_link_moves_onto_a_direct_path_without_a_disconnect() {
    let mut l = path_link(true);
    l.primary_enabled
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let relayed = l.connect_and_catch_up().await;
    let connected_at = tokio::time::Instant::now();
    let ((after, reply), at) = (l.attempt().await, tokio::time::Instant::now());
    let waited = at - connected_at;
    assert!(
        waited >= DIRECT_UPGRADE_INTERVAL && waited <= DIRECT_UPGRADE_INTERVAL + UPGRADE_JITTER,
        "the first attempt came after {waited:?}"
    );
    assert_eq!(
        after,
        (Epoch::new("e"), 10),
        "the attempt subscribes from the cursor"
    );
    // While the direct open runs, the relayed connection still delivers.
    relayed
        .send(SourceFrame::Changed(Box::new(card("y", 11, T))))
        .unwrap();
    l.changed().await;
    let before = l.applied();
    let (direct_tx, direct_rx) = mpsc::unbounded_channel();
    reply.send(Some(direct_rx)).unwrap();
    bounded(relayed.closed()).await;
    assert!(
        l.primary.try_recv().is_err(),
        "a direct candidate takes precedence"
    );
    assert_eq!(l.commits.load(std::sync::atomic::Ordering::SeqCst), 1);
    // The direct connection resends what came after the cursor: the repeat of y at 11 is dropped, y at 12 applies.
    direct_tx
        .send(SourceFrame::Changed(Box::new(card("y", 11, T))))
        .unwrap();
    direct_tx
        .send(SourceFrame::Changed(Box::new(card("y", 12, T))))
        .unwrap();
    l.changed().await;
    assert_eq!(l.applied(), before + 1, "only y at 12 was applied");
    let s = l.stats.lock().unwrap().clone();
    assert_eq!((s.dials, s.upgrade_attempts, s.upgrades), (1, 1, 1));
    assert!(s.connected);
    let statuses: Vec<_> = l.later_statuses().into_iter().map(|s| s.phase).collect();
    assert_eq!(
        statuses,
        [MachineLinkPhase::Connecting, MachineLinkPhase::Connected],
        "the link never left Connected"
    );
    assert!(l.hub.answer_one("m").unwrap().reachable);
    // A direct connection never tries again.
    assert!(
        tokio::time::timeout(Duration::from_secs(600), l.direct.recv())
            .await
            .is_err()
    );
    l.task.abort();
}

/// No direct path answers: the relayed connection runs on and the link tries again about a minute later.
#[tokio::test(start_paused = true)]
async fn a_relayed_link_with_no_direct_path_keeps_its_connection_and_tries_again() {
    let mut l = path_link(true);
    let relayed = l.connect_and_catch_up().await;
    let (_, reply) = l.attempt().await;
    reply.send(None).unwrap();
    let first = tokio::time::Instant::now();
    let (_, reply) = l.attempt().await;
    let waited = tokio::time::Instant::now() - first;
    assert!(
        waited >= DIRECT_UPGRADE_INTERVAL && waited <= DIRECT_UPGRADE_INTERVAL + UPGRADE_JITTER,
        "{waited:?}"
    );
    reply.send(None).unwrap();
    relayed
        .send(SourceFrame::Changed(Box::new(card("y", 11, T))))
        .unwrap();
    l.changed().await;
    assert!(!relayed.is_closed());
    assert_eq!(l.commits.load(std::sync::atomic::Ordering::SeqCst), 0);
    let s = l.stats.lock().unwrap().clone();
    assert_eq!((s.dials, s.upgrade_attempts, s.upgrades), (1, 2, 0));
    l.task.abort();
}

/// A direct connection, or a relayed one whose projection has no cursor yet (still replaying), never tries.
#[tokio::test(start_paused = true)]
async fn a_direct_link_or_one_without_a_cursor_never_tries() {
    let mut l = path_link(false);
    let _direct = l.connect_and_catch_up().await;
    assert!(
        tokio::time::timeout(Duration::from_secs(600), l.direct.recv())
            .await
            .is_err()
    );
    assert_eq!(l.stats.lock().unwrap().upgrade_attempts, 0);
    l.task.abort();

    let mut l = path_link(true);
    let (_, _replaying) = l.opened.recv().await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_secs(600), l.direct.recv())
            .await
            .is_err()
    );
    assert_eq!(l.stats.lock().unwrap().upgrade_attempts, 0);
    l.task.abort();
}

/// A direct open that never answers is given up after UPGRADE_TIMEOUT; the relayed connection delivers throughout
/// and the next attempt comes.
#[tokio::test(start_paused = true)]
async fn a_stalled_direct_open_is_given_up_and_the_relay_keeps_delivering() {
    let mut l = path_link(true);
    let relayed = l.connect_and_catch_up().await;
    let (_, mut stalled) = l.attempt().await;
    let started = tokio::time::Instant::now();
    relayed
        .send(SourceFrame::Changed(Box::new(card("y", 11, T))))
        .unwrap();
    l.changed().await;
    bounded(stalled.closed()).await;
    // discipline-allow: test-wall-clock tokio's paused virtual clock (start_paused), never the wall clock
    assert_eq!(tokio::time::Instant::now() - started, UPGRADE_TIMEOUT);
    let (_, _next) = l.attempt().await;
    assert!(!relayed.is_closed());
    assert_eq!(l.later_statuses().len(), 2, "Connecting and Connected only");
    l.task.abort();
}

/// The source refuses the commit (the link moved on): the candidate is dropped, the relayed connection stays.
#[tokio::test(start_paused = true)]
async fn a_refused_commit_drops_the_candidate_and_keeps_the_relay() {
    let mut l = path_link(true);
    l.commit.store(false, std::sync::atomic::Ordering::SeqCst);
    let relayed = l.connect_and_catch_up().await;
    let (_, reply) = l.attempt().await;
    let (direct_tx, direct_rx) = mpsc::unbounded_channel();
    reply.send(Some(direct_rx)).unwrap();
    bounded(direct_tx.closed()).await;
    assert_eq!(l.commits.load(std::sync::atomic::Ordering::SeqCst), 1);
    relayed
        .send(SourceFrame::Changed(Box::new(card("y", 11, T))))
        .unwrap();
    l.changed().await;
    assert_eq!(l.stats.lock().unwrap().upgrades, 0);
    l.task.abort();
}

/// A reset on the relayed connection while the attempt runs (the projection replays under another epoch): the
/// candidate, subscribed under the old cursor, is dropped uncommitted.
#[tokio::test(start_paused = true)]
async fn a_reset_during_the_attempt_drops_the_candidate_uncommitted() {
    let mut l = path_link(true);
    let relayed = l.connect_and_catch_up().await;
    let (_, reply) = l.attempt().await;
    relayed.send(SourceFrame::Reset(Epoch::new("e2"))).unwrap();
    // The replay under e2 holds another card than before, so committing it publishes a change.
    relayed
        .send(SourceFrame::Changed(Box::new(card("z", 1, T))))
        .unwrap();
    relayed
        .send(SourceFrame::CaughtUp {
            epoch: Epoch::new("e2"),
            card_seq: 1,
        })
        .unwrap();
    // z exists only through the committed replay: the projection now resumes under e2.
    bounded(l.changed()).await;
    let (direct_tx, direct_rx) = mpsc::unbounded_channel();
    reply.send(Some(direct_rx)).unwrap();
    bounded(direct_tx.closed()).await;
    assert_eq!(
        l.commits.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "never committed"
    );
    assert!(!relayed.is_closed());
    l.task.abort();
}

/// The relayed connection ends while the attempt runs: the attempt is dropped uncommitted and the link reconnects
/// through its normal path.
#[tokio::test(start_paused = true)]
async fn a_relay_that_ends_during_the_attempt_drops_it_and_reconnects() {
    let mut l = path_link(true);
    let relayed = l.connect_and_catch_up().await;
    let (_, mut reply) = l.attempt().await;
    drop(relayed);
    bounded(reply.closed()).await;
    let (after, _again) = l.opened.recv().await.unwrap();
    assert_eq!(after, Some((Epoch::new("e"), 10)));
    assert_eq!(l.commits.load(std::sync::atomic::Ordering::SeqCst), 0);
    l.task.abort();
}

/// A same-cardSeq refresh (C5-3, e.g. mark_read) that the relay delivered before the commit, and that the candidate
/// also holds behind the older content in its buffer: the candidate's buffered frames apply in one batch window under
/// one hub lock, published as one event, so the refreshed content is what the projection ends with.
#[tokio::test(start_paused = true)]
async fn a_same_seq_refresh_across_the_handoff_ends_with_the_refreshed_content() {
    const REFRESHED: &str = "2026-11-30T00:00:01Z";
    let mut l = path_link(true);
    let relayed = l.connect_and_catch_up().await;
    let (_, reply) = l.attempt().await;
    relayed
        .send(SourceFrame::Changed(Box::new(card("y", 11, T))))
        .unwrap();
    relayed
        .send(SourceFrame::Changed(Box::new(card("y", 11, REFRESHED))))
        .unwrap();
    bounded(l.changed()).await;
    let (direct_tx, direct_rx) = mpsc::unbounded_channel();
    // The candidate subscribed before the refresh: its buffer holds the older content, then the refresh.
    direct_tx
        .send(SourceFrame::Changed(Box::new(card("y", 11, T))))
        .unwrap();
    direct_tx
        .send(SourceFrame::Changed(Box::new(card("y", 11, REFRESHED))))
        .unwrap();
    reply.send(Some(direct_rx)).unwrap();
    bounded(relayed.closed()).await;
    bounded(l.changed()).await;
    let y = l
        .hub
        .answer_one("m")
        .unwrap()
        .changes
        .into_iter()
        .find_map(|c| match c {
            crate::cards::CardChange::Changed(card) if card.id == ThreadId::new("y") => {
                Some(card.updated_at.clone())
            }
            _ => None,
        });
    assert_eq!(y.as_deref(), Some(REFRESHED));
    assert!(
        tokio::time::timeout(Duration::from_millis(100), l.changed())
            .await
            .is_err(),
        "the candidate's buffered frames were one batch"
    );
    l.task.abort();
}

#[tokio::test(start_paused = true)]
async fn primary_relay_upgrade_preserves_cursor_and_old_delivery() {
    let mut l = path_link(true);
    l.primary_enabled
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let old = l.connect_and_catch_up().await;
    let (after, direct) = l.attempt().await;
    direct.send(None).unwrap();
    let (primary_after, relay, reply) = bounded(l.primary.recv()).await.unwrap();
    assert_eq!(primary_after, after);
    assert_eq!(relay, "https://fallback.example");
    old.send(SourceFrame::Changed(Box::new(card("y", 11, T))))
        .unwrap();
    l.changed().await;
    let before = l.applied();
    let (tx, rx) = mpsc::unbounded_channel();
    reply.send(Some(rx)).unwrap();
    bounded(old.closed()).await;
    tx.send(SourceFrame::Changed(Box::new(card("y", 11, T))))
        .unwrap();
    tx.send(SourceFrame::Changed(Box::new(card("y", 12, T))))
        .unwrap();
    l.changed().await;
    assert_eq!(l.applied(), before + 1);
    l.task.abort();
}

#[tokio::test(start_paused = true)]
async fn primary_relay_none_keeps_old_connection() {
    let mut l = path_link(true);
    l.primary_enabled
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let old = l.connect_and_catch_up().await;
    let (_, direct) = l.attempt().await;
    direct.send(None).unwrap();
    let (_, _, reply) = bounded(l.primary.recv()).await.unwrap();
    reply.send(None).unwrap();
    old.send(SourceFrame::Changed(Box::new(card("y", 11, T))))
        .unwrap();
    l.changed().await;
    assert!(!old.is_closed());
    assert_eq!(l.commits.load(std::sync::atomic::Ordering::SeqCst), 0);
    l.task.abort();
}

#[tokio::test(start_paused = true)]
async fn a_stalled_direct_open_still_lets_the_primary_relay_upgrade_run() {
    let mut l = path_link(true);
    l.primary_enabled
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let old = l.connect_and_catch_up().await;
    // The direct-only open never answers (a blackholed LAN or Tailnet candidate): primary relay
    // starts after the direct head start (before UPGRADE_TIMEOUT) and cancels the stalled direct
    // branch as soon as primary wins.
    let (after, stalled) = l.attempt().await;
    let started = tokio::time::Instant::now();
    let (primary_after, _, reply) = bounded(l.primary.recv()).await.unwrap();
    assert_eq!(primary_after, after);
    let elapsed = started.elapsed();
    assert!(elapsed >= crate::pen::DEFAULT_DIRECT_HEAD_START);
    assert!(elapsed < UPGRADE_TIMEOUT);
    let (tx, rx) = mpsc::unbounded_channel();
    reply.send(Some(rx)).unwrap();
    bounded(old.closed()).await;
    assert!(stalled.is_closed(), "losing direct probe must be cancelled");
    tx.send(SourceFrame::Changed(Box::new(card("y", 12, T))))
        .unwrap();
    l.changed().await;
    assert_eq!(l.commits.load(std::sync::atomic::Ordering::SeqCst), 1);
    let diag = l.stats.lock().unwrap().direct_diagnostics.clone();
    assert_eq!(diag.cancelled_by_fallback, 1);
    assert_eq!(diag.timeout, 0);
    l.task.abort();
}
