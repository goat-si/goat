use super::*;
use crate::remote::{RemoteCards, RemoteEvent};
use goat2_contracts::MachineRef;
use std::num::NonZeroUsize;
use tokio::sync::mpsc;

const CARD: &str = include_str!("../../goat2-contracts/tests/fixtures/thread_card/example.json");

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

/// A remote whose dials the test answers: each open reports its cursor and gets a frame sender back, or fails.
struct Fake {
    opened: mpsc::UnboundedSender<Dialed>,
    fail: bool,
    open_delay: Duration,
    live: Arc<std::sync::atomic::AtomicUsize>,
    most: Arc<std::sync::atomic::AtomicUsize>,
}

struct FakeConn(mpsc::UnboundedReceiver<SourceFrame>);

impl CardConn for FakeConn {
    async fn next(&mut self) -> Option<SourceFrame> {
        self.0.recv().await
    }
}

impl CardSource for Fake {
    type Conn = FakeConn;
    async fn open(&mut self, after: Option<(Epoch, u64)>) -> Result<FakeConn, LinkError> {
        use std::sync::atomic::Ordering::SeqCst;
        let now = self.live.fetch_add(1, SeqCst) + 1;
        self.most.fetch_max(now, SeqCst);
        tokio::time::sleep(self.open_delay).await;
        self.live.fetch_sub(1, SeqCst);
        if self.fail {
            return Err(LinkError::Unreachable);
        }
        let (tx, rx) = mpsc::unbounded_channel();
        let _ = self.opened.send((after, tx));
        Ok(FakeConn(rx))
    }
}

type Opened = mpsc::UnboundedReceiver<Dialed>;

fn fake(fail: bool, open_delay: Duration) -> (Fake, Opened) {
    let (opened, rx) = mpsc::unbounded_channel();
    let f = Fake {
        opened,
        fail,
        open_delay,
        live: Default::default(),
        most: Default::default(),
    };
    (f, rx)
}

fn start(
    hub: &Arc<RemoteCards>,
    node: &str,
    source: Fake,
    gate: &DialGate,
) -> (tokio::task::JoinHandle<()>, Arc<Mutex<LinkStats>>) {
    let feed = hub.attach(machine(node)).unwrap();
    let stats = Arc::new(Mutex::new(LinkStats::default()));
    let task = tokio::spawn(run_link(
        feed,
        source,
        gate.clone(),
        DialRank::Direct,
        stats.clone(),
    ));
    (task, stats)
}

const T: &str = "2026-11-30T00:00:00Z";

struct ObservedSource {
    inner: Fake,
    statuses: mpsc::UnboundedSender<MachineLinkStatus>,
}

impl CardSource for ObservedSource {
    type Conn = FakeConn;
    fn link_status_changed(&self, status: MachineLinkStatus) {
        self.statuses.send(status).unwrap();
    }
    async fn open(&mut self, after: Option<(Epoch, u64)>) -> Result<FakeConn, LinkError> {
        self.inner.open(after).await
    }
}

#[tokio::test(start_paused = true)]
async fn retry_wakes_only_the_current_backoff_and_reports_its_deadline() {
    let hub = RemoteCards::new(NonZeroUsize::new(10).unwrap());
    let (inner, _opened) = fake(true, Duration::ZERO);
    let (tx, mut statuses) = mpsc::unbounded_channel();
    let retry = RetryWake::default();
    let stats = Arc::new(Mutex::new(LinkStats::default()));
    let task = tokio::spawn(run_link_with_retry(
        hub.attach(machine("m")).unwrap(),
        ObservedSource {
            inner,
            statuses: tx,
        },
        DialGate::default(),
        DialRank::Direct,
        stats.clone(),
        Arc::new(tokio::sync::Notify::new()),
        retry.clone(),
    ));
    assert_eq!(
        statuses.recv().await.unwrap().phase,
        MachineLinkPhase::Connecting
    );
    let backoff = statuses.recv().await.unwrap();
    assert_eq!(backoff.phase, MachineLinkPhase::Reconnecting);
    assert_eq!(backoff.reason, Some(MachineLinkReason::Unreachable));
    let delta = backoff.retry_at.unwrap().saturating_sub(now_ms());
    assert!((999..=2000).contains(&delta), "{delta}");
    assert!(retry.request());
    assert!(!retry.request());
    let dialing = statuses.recv().await.unwrap();
    assert_eq!(dialing.phase, MachineLinkPhase::Reconnecting);
    assert_eq!(dialing.retry_at, None);
    let next = statuses.recv().await.unwrap();
    assert!(next.retry_at.is_some());
    assert_eq!(stats.lock().unwrap().dials, 2);
    tokio::time::advance(Duration::from_millis(500)).await;
    tokio::task::yield_now().await;
    assert_eq!(stats.lock().unwrap().dials, 2, "no stale permit");
    task.abort();
}

#[tokio::test(start_paused = true)]
async fn explicit_retry_resets_escalated_backoff() {
    let hub = RemoteCards::new(NonZeroUsize::new(10).unwrap());
    let (inner, _) = fake(true, Duration::ZERO);
    let (tx, mut statuses) = mpsc::unbounded_channel();
    let retry = RetryWake::default();
    let task = tokio::spawn(run_link_with_retry(
        hub.attach(machine("m")).unwrap(),
        ObservedSource {
            inner,
            statuses: tx,
        },
        DialGate::default(),
        DialRank::Direct,
        Arc::new(Mutex::new(LinkStats::default())),
        Arc::new(tokio::sync::Notify::new()),
        retry.clone(),
    ));
    statuses.recv().await.unwrap();
    for _ in 0..3 {
        assert!(statuses.recv().await.unwrap().retry_at.is_some());
        assert!(statuses.recv().await.unwrap().retry_at.is_none());
    }
    let escalated = statuses
        .recv()
        .await
        .unwrap()
        .retry_at
        .unwrap()
        .saturating_sub(now_ms());
    assert!(escalated >= 8000, "{escalated}");
    let before = tokio::time::Instant::now();
    assert!(retry.request());
    assert!(statuses.recv().await.unwrap().retry_at.is_none());
    assert_eq!(before.elapsed(), Duration::ZERO);
    let next = statuses
        .recv()
        .await
        .unwrap()
        .retry_at
        .unwrap()
        .saturating_sub(now_ms());
    assert!((999..=2000).contains(&next), "{next}");
    task.abort();
}

#[tokio::test(start_paused = true)]
async fn reported_deadline_tracks_the_timer_that_actually_fires() {
    let hub = RemoteCards::new(NonZeroUsize::new(10).unwrap());
    let (inner, _) = fake(true, Duration::ZERO);
    let (tx, mut statuses) = mpsc::unbounded_channel();
    let task = tokio::spawn(run_link_with_retry(
        hub.attach(machine("m")).unwrap(),
        ObservedSource {
            inner,
            statuses: tx,
        },
        DialGate::default(),
        DialRank::Direct,
        Arc::new(Mutex::new(LinkStats::default())),
        Arc::new(tokio::sync::Notify::new()),
        RetryWake::default(),
    ));
    statuses.recv().await.unwrap();
    let backoff = statuses.recv().await.unwrap();
    let remaining = backoff.retry_at.unwrap().saturating_sub(now_ms());
    let start = tokio::time::Instant::now();
    let dialing = statuses.recv().await.unwrap();
    let elapsed = start.elapsed().as_millis() as u64;
    assert_eq!(dialing.retry_at, None);
    assert!(
        elapsed.abs_diff(remaining) <= 10,
        "elapsed={elapsed} reported={remaining}"
    );
    task.abort();
}

#[tokio::test(start_paused = true)]
async fn connected_and_resumed_link_reports_clean_state_and_no_stale_retry() {
    let hub = RemoteCards::new(NonZeroUsize::new(10).unwrap());
    let (inner, mut opened) = fake(false, Duration::ZERO);
    let (tx, mut statuses) = mpsc::unbounded_channel();
    let retry = RetryWake::default();
    let task = tokio::spawn(run_link_with_retry(
        hub.attach(machine("m")).unwrap(),
        ObservedSource {
            inner,
            statuses: tx,
        },
        DialGate::default(),
        DialRank::Direct,
        Arc::new(Mutex::new(LinkStats::default())),
        Arc::new(tokio::sync::Notify::new()),
        retry.clone(),
    ));
    assert_eq!(
        statuses.recv().await.unwrap().phase,
        MachineLinkPhase::Connecting
    );
    let (_, frames) = opened.recv().await.unwrap();
    let connected = statuses.recv().await.unwrap();
    assert_eq!(
        connected,
        MachineLinkStatus {
            phase: MachineLinkPhase::Connected,
            retry_at: None,
            reason: None
        }
    );
    assert!(!retry.request());
    frames
        .send(SourceFrame::CaughtUp {
            epoch: Epoch::new("e"),
            card_seq: 7,
        })
        .unwrap();
    let mut events = hub.subscribe();
    while !matches!(
        events.recv().await.unwrap(),
        RemoteEvent::Changes { synced: true, .. }
    ) {}
    drop(frames);
    let backoff = statuses.recv().await.unwrap();
    assert_eq!(backoff.reason, Some(MachineLinkReason::Disconnected));
    let delta = backoff.retry_at.unwrap().saturating_sub(now_ms());
    assert!((499..=2_500).contains(&delta), "{delta}");
    assert!(retry.request());
    let dialing = statuses.recv().await.unwrap();
    assert_eq!(dialing.retry_at, None);
    let (cursor, _frames) = opened.recv().await.unwrap();
    assert_eq!(cursor, Some((Epoch::new("e"), 7)));
    assert_eq!(statuses.recv().await.unwrap(), connected);
    assert!(!retry.request());
    task.abort();
}

/// The first dial replays (no cursor); after the link drops, the next dial resumes from the remote's last
/// caught_up cursor, never re-snapshotting the machine (lane E's S9 condition).
#[tokio::test(start_paused = true)]
async fn a_dropped_link_resumes_from_the_last_caught_up_cursor() {
    let hub = RemoteCards::new(NonZeroUsize::new(100).unwrap());
    let (source, mut opened) = fake(false, Duration::ZERO);
    let (_task, stats) = start(&hub, "m", source, &DialGate::default());
    let (after, tx) = opened.recv().await.unwrap();
    assert_eq!(after, None);
    tx.send(SourceFrame::Changed(Box::new(card("x", 10, T))))
        .unwrap();
    tx.send(SourceFrame::CaughtUp {
        epoch: Epoch::new("e"),
        card_seq: 10,
    })
    .unwrap();
    let mut rx = hub.subscribe();
    tx.send(SourceFrame::Changed(Box::new(card("x", 11, T))))
        .unwrap();
    while !matches!(rx.recv().await.unwrap(), RemoteEvent::Changes { synced: true, ref changes, .. } if !changes.is_empty())
    {
    }
    drop(tx);
    let (after, _tx) = opened.recv().await.unwrap();
    assert_eq!(
        after,
        Some((Epoch::new("e"), 10)),
        "the caught_up cursor, not the newest live seq"
    );
    let s = stats.lock().unwrap().clone();
    assert_eq!(s.dials, 2);
    assert!(s.history[0].connected_ms.is_some() && s.history[0].failed_ms.is_none());
    assert_eq!(s.history[1].cursor, Some((Epoch::new("e"), 10)));
    assert_eq!(hub.counters()[0].held, 1);
}

/// Frames that arrive together are applied under one lock and published as one event.
#[tokio::test(start_paused = true)]
async fn frames_of_one_window_are_one_event() {
    let hub = RemoteCards::new(NonZeroUsize::new(1000).unwrap());
    let mut rx = hub.subscribe();
    let (source, mut opened) = fake(false, Duration::ZERO);
    let (_task, _) = start(&hub, "m", source, &DialGate::default());
    let (_, tx) = opened.recv().await.unwrap();
    for i in 1..=100u64 {
        tx.send(SourceFrame::Changed(Box::new(card(&format!("t{i}"), i, T))))
            .unwrap();
    }
    tx.send(SourceFrame::CaughtUp {
        epoch: Epoch::new("e"),
        card_seq: 100,
    })
    .unwrap();
    let mut events = Vec::new();
    loop {
        match rx.recv().await.unwrap() {
            RemoteEvent::Changes {
                changes, synced, ..
            } => {
                events.push(changes.len());
                if synced {
                    break;
                }
            }
            RemoteEvent::Reachable { .. } => {}
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(events, [100], "one batch, one event");
}

/// Ten unreachable remotes waking at once: never more than four dials in flight, and each link backs off with
/// v1's growing, jittered delay.
#[tokio::test(start_paused = true)]
async fn unreachable_remotes_dial_four_at_a_time_and_back_off() {
    let hub = RemoteCards::new(NonZeroUsize::new(10).unwrap());
    let gate = DialGate::default();
    let mut links = Vec::new();
    let mut most = Vec::new();
    for i in 0..10 {
        let (source, opened) = fake(true, Duration::from_millis(300));
        most.push(source.most.clone());
        let live = source.live.clone();
        let (task, stats) = start(&hub, &format!("m{i}"), source, &gate);
        links.push((task, stats, opened, live));
    }
    tokio::time::sleep(Duration::from_secs(120)).await;
    assert!(gate.max_in_flight() <= 4, "{}", gate.max_in_flight());
    for (_, stats, _, _) in &links {
        let s = stats.lock().unwrap().clone();
        // The newest dial may still be opening at the 120 s mark (each fake open takes 300 ms): until its open
        // returns (ended_seq) it has no failed_ms. Every finished dial has failed and none ever connected.
        let (newest, earlier) = s.history.split_last().expect("at least one dial");
        assert!(
            newest.connected_ms.is_none()
                && (newest.failed_ms.is_some() || newest.ended_seq.is_none())
        );
        assert!(
            earlier
                .iter()
                .all(|d| d.connected_ms.is_none() && d.failed_ms.is_some())
        );
        // v1 retryDelayMs: failure n waits 1-2 s, 2-4 s, 4-8 s ... (doubling): in 120 s a link dials 5 to 8 times
        // (cumulative floors 1+2+4+8+16+32+64 > 120, ceilings 2+4+8+16+32 < 120); without backoff it would be hundreds
        assert!((5..=8).contains(&s.dials), "{} dials in 120 s", s.dials);
    }
    assert!(hub.counters().iter().all(|c| !c.reachable));
}

/// A flood closes a window at BATCH_MAX_FRAMES: 5000 ready frames are two events (4096, then the rest).
#[tokio::test(start_paused = true)]
async fn a_flood_is_cut_into_batches_of_at_most_4096() {
    let hub = RemoteCards::new(NonZeroUsize::new(10_000).unwrap());
    let mut rx = hub.subscribe();
    let (source, mut opened) = fake(false, Duration::ZERO);
    let (_task, _) = start(&hub, "m", source, &DialGate::default());
    let (_, tx) = opened.recv().await.unwrap();
    // synced first (an empty replay), so the flood is live and not staged
    tx.send(SourceFrame::CaughtUp {
        epoch: Epoch::new("e"),
        card_seq: 0,
    })
    .unwrap();
    while !matches!(
        rx.recv().await.unwrap(),
        RemoteEvent::Changes { synced: true, .. }
    ) {}
    for i in 1..=5000u64 {
        tx.send(SourceFrame::Changed(Box::new(card(&format!("t{i}"), i, T))))
            .unwrap();
    }
    let mut sizes = Vec::new();
    while sizes.iter().sum::<usize>() < 5000 {
        if let RemoteEvent::Changes { changes, .. } = rx.recv().await.unwrap() {
            sizes.push(changes.len());
        }
    }
    assert_eq!(sizes, [BATCH_MAX_FRAMES, 5000 - BATCH_MAX_FRAMES]);
}

/// A link stopped while its dial is still open (the machine left) settles that dial and clears connected.
#[tokio::test(start_paused = true)]
async fn a_link_stopped_mid_dial_settles_its_stats() {
    let hub = RemoteCards::new(NonZeroUsize::new(10).unwrap());
    let (source, _opened) = fake(false, Duration::from_secs(20));
    let live = source.live.clone();
    let (task, stats) = start(&hub, "m", source, &DialGate::default());
    while live.load(std::sync::atomic::Ordering::SeqCst) == 0 {
        // paused time advances only while the runtime idles: sleep, never spin
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    let s = stats.lock().unwrap().clone();
    assert!(!s.connected);
    assert!(s.history[0].failed_ms.is_some(), "{s:?}");
    assert!(hub.counters().is_empty(), "the machine left with the link");
}

/// A capped machine that removes a held card while cards are left out wants a full replay: the link reconnects
/// without a cursor.
#[tokio::test(start_paused = true)]
async fn a_projection_that_wants_a_replay_reconnects_without_a_cursor() {
    let hub = RemoteCards::new(NonZeroUsize::new(1).unwrap());
    let (source, mut opened) = fake(false, Duration::ZERO);
    let (_task, _) = start(&hub, "m", source, &DialGate::default());
    let (_, tx) = opened.recv().await.unwrap();
    tx.send(SourceFrame::Changed(Box::new(card(
        "new",
        1,
        "2026-11-30T00:00:02Z",
    ))))
    .unwrap();
    tx.send(SourceFrame::Changed(Box::new(card(
        "old",
        2,
        "2026-11-30T00:00:01Z",
    ))))
    .unwrap();
    tx.send(SourceFrame::CaughtUp {
        epoch: Epoch::new("e"),
        card_seq: 2,
    })
    .unwrap();
    let mut rx = hub.subscribe();
    while !matches!(
        rx.recv().await.unwrap(),
        RemoteEvent::Changes { synced: true, .. }
    ) {}
    assert_eq!(hub.counters()[0].omitted, 1);
    tx.send(SourceFrame::Removed {
        thread_id: ThreadId::new("new"),
        card_seq: 3,
    })
    .unwrap();
    let (after, _tx) = opened.recv().await.unwrap();
    assert_eq!(after, None, "a refill replays the machine");
}

/// Lane D: a dial still opening past v1's 5 s hold shows its slot released (releasedSeq) before it ends (endedSeq).
#[tokio::test(start_paused = true)]
async fn a_slot_released_by_the_hold_shows_before_the_dial_ends() {
    let hub = RemoteCards::new(NonZeroUsize::new(10).unwrap());
    let (source, _opened) = fake(true, Duration::from_secs(20));
    let (_task, stats) = start(&hub, "m", source, &DialGate::default());
    tokio::time::sleep(Duration::from_secs(7)).await;
    let v = stats.lock().unwrap().view();
    let d = &v.history[0];
    assert_eq!(d.ended_seq, None, "still opening");
    assert!(d.released_seq.is_some_and(|r| r > d.started_seq), "{d:?}");
    tokio::time::sleep(Duration::from_secs(15)).await;
    let v = stats.lock().unwrap().view();
    let d = &v.history[0];
    assert!(
        d.ended_seq.is_some_and(|e| e > d.released_seq.unwrap()),
        "{d:?}"
    );
}

/// Plays `script` on every dial and records when each one opened. A script ends its connection by
/// returning; paused time makes the gaps between dials exactly the link's own waits.
fn scripted<F, Fut>(
    hub: &Arc<RemoteCards>,
    script: F,
) -> (
    tokio::task::JoinHandle<()>,
    Arc<Mutex<Vec<tokio::time::Instant>>>,
)
where
    F: Fn(mpsc::UnboundedSender<SourceFrame>) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ()> + Send,
{
    let (source, mut opened) = fake(false, Duration::ZERO);
    let (link, _) = start(hub, "m", source, &DialGate::default());
    let dials = Arc::new(Mutex::new(Vec::new()));
    let seen = dials.clone();
    let task = tokio::spawn(async move {
        // Dropped with this task: the link ends with the test.
        let _link = AbortOnDrop(link);
        while let Some((_, tx)) = opened.recv().await {
            seen.lock().unwrap().push(tokio::time::Instant::now());
            script(tx).await;
        }
    });
    (task, dials)
}

/// Lets this much simulated time pass: every caller runs on the paused clock.
async fn simulated(time: Duration) {
    // discipline-allow: test-fixed-sleep simulated time on a paused clock
    tokio::time::sleep(time).await;
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn caught_up(card_seq: u64) -> SourceFrame {
    SourceFrame::CaughtUp {
        epoch: Epoch::new("e"),
        card_seq,
    }
}

fn gaps(dials: &[tokio::time::Instant]) -> Vec<Duration> {
    dials.windows(2).map(|w| w[1] - w[0]).collect()
}

/// A peer that takes the link and drops it at once was dialed again every 0.5 to 2.5 s forever.
#[tokio::test(start_paused = true)]
async fn links_that_drop_at_once_are_dialed_less_and_less_often() {
    let hub = RemoteCards::new(NonZeroUsize::new(10).unwrap());
    let (task, dials) = scripted(&hub, |_tx| async {});
    simulated(Duration::from_secs(3600)).await;
    task.abort();
    let gaps = gaps(&dials.lock().unwrap());
    assert!(
        gaps.len() <= 490,
        "{} dials in an hour, first waits {:?}",
        gaps.len() + 1,
        &gaps[..8]
    );
    assert!(
        gaps[0] <= Duration::from_millis(2600),
        "the first retry stays quick: {:?}",
        gaps[0]
    );
    assert!(
        gaps[4..]
            .iter()
            .all(|gap| (7_000..=16_000).contains(&gap.as_millis())),
        "later ones settle between 7.5 and 15 s: {gaps:?}"
    );
}

/// A link that works for 20 s at a time is never left offline for long.
#[tokio::test(start_paused = true)]
async fn a_link_that_keeps_working_for_twenty_seconds_is_back_within_fifteen() {
    let hub = RemoteCards::new(NonZeroUsize::new(10).unwrap());
    let (task, dials) = scripted(&hub, |tx| async move {
        let _ = tx.send(caught_up(1));
        simulated(Duration::from_secs(20)).await;
    });
    simulated(Duration::from_secs(1800)).await;
    task.abort();
    let gaps = gaps(&dials.lock().unwrap());
    assert!(gaps.len() > 45, "{} dials", gaps.len());
    let longest = gaps.iter().max().unwrap();
    assert!(
        *longest <= Duration::from_secs(36),
        "20 s up and at most 15 s away: {longest:?}"
    );
}

/// A machine whose every replay is refused was dialed again with no wait at all.
#[tokio::test(start_paused = true)]
async fn replays_that_are_always_refused_do_not_redial_in_a_tight_loop() {
    let hub = RemoteCards::new(NonZeroUsize::new(10).unwrap());
    let (task, dials) = scripted(&hub, |tx| async move {
        // Announced under one epoch, ended under another: the projection refuses the stream.
        let _ = tx.send(SourceFrame::Reset(Epoch::new("a")));
        let _ = tx.send(caught_up(1));
        simulated(Duration::from_millis(100)).await;
    });
    simulated(Duration::from_secs(600)).await;
    task.abort();
    let gaps = gaps(&dials.lock().unwrap());
    assert!(gaps.len() > 10, "it keeps trying: {}", gaps.len());
    assert!(gaps.len() <= 100, "{} dials in ten minutes", gaps.len() + 1);
    assert!(
        gaps[0] < Duration::from_millis(500),
        "the first refused replay is asked for again at once: {:?}",
        gaps[0]
    );
}

/// Over the cap, each removed card wanted a full replay of the machine: a bulk delete replayed it
/// back to back.
#[tokio::test(start_paused = true)]
async fn a_bulk_delete_over_the_cap_replays_at_most_every_five_seconds() {
    use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
    let hub = RemoteCards::new(NonZeroUsize::new(1).unwrap());
    // 200 cards; every 200 ms the machine removes its newest one.
    let left = Arc::new(AtomicU64::new(200));
    let seq = Arc::new(AtomicU64::new(200));
    let (task, dials) = scripted(&hub, move |tx| {
        let (left, seq) = (left.clone(), seq.clone());
        async move {
            for i in 1..=left.load(SeqCst) {
                let at = format!("2026-11-30T00:{:02}:{:02}Z", i / 60, i % 60);
                let _ = tx.send(SourceFrame::Changed(Box::new(card(
                    &format!("t{i}"),
                    i,
                    &at,
                ))));
            }
            let _ = tx.send(caught_up(seq.load(SeqCst)));
            while !tx.is_closed() {
                simulated(Duration::from_millis(200)).await;
                let i = left.load(SeqCst);
                if i > 1 {
                    left.store(i - 1, SeqCst);
                    let _ = tx.send(SourceFrame::Removed {
                        thread_id: ThreadId::new(format!("t{i}")),
                        card_seq: seq.fetch_add(1, SeqCst) + 1,
                    });
                }
            }
        }
    });
    // Less than the 40 s the deletes take, so one is always waiting.
    simulated(Duration::from_secs(35)).await;
    task.abort();
    let gaps = gaps(&dials.lock().unwrap());
    assert!(gaps.len() >= 4, "freed places are still refilled: {gaps:?}");
    assert!(
        gaps[1..]
            .iter()
            .all(|gap| *gap >= Duration::from_millis(4900)),
        "replays are spaced: {} in 35 s, {gaps:?}",
        gaps.len()
    );
}

#[tokio::test]
async fn pinning_an_omitted_card_wakes_an_idle_link_for_a_full_replay() {
    let hub = RemoteCards::new(NonZeroUsize::new(1).unwrap());
    let (source, mut opened) = fake(false, Duration::ZERO);
    let (task, _) = start(&hub, "m", source, &DialGate::default());
    let (_, tx) = opened.recv().await.unwrap();
    let mut events = hub.subscribe();
    tx.send(SourceFrame::Changed(Box::new(card(
        "cold",
        1,
        "2026-01-01T00:00:00Z",
    ))))
    .unwrap();
    tx.send(SourceFrame::Changed(Box::new(card("hot", 2, T))))
        .unwrap();
    tx.send(SourceFrame::CaughtUp {
        epoch: Epoch::new("e"),
        card_seq: 2,
    })
    .unwrap();
    loop {
        if matches!(
            events.recv().await.unwrap(),
            RemoteEvent::Changes {
                synced: true,
                omitted: 1,
                ..
            }
        ) {
            break;
        }
    }
    assert!(hub.pin_thread("m", ThreadId::new("cold")));
    let (after, replay) = tokio::time::timeout(Duration::from_secs(2), opened.recv())
        .await
        .expect("idle link must wake")
        .unwrap();
    assert_eq!(after, None);
    replay
        .send(SourceFrame::Changed(Box::new(card(
            "cold",
            1,
            "2026-01-01T00:00:00Z",
        ))))
        .unwrap();
    replay
        .send(SourceFrame::Changed(Box::new(card("hot", 2, T))))
        .unwrap();
    replay
        .send(SourceFrame::CaughtUp {
            epoch: Epoch::new("e"),
            card_seq: 2,
        })
        .unwrap();
    loop {
        if matches!(events.recv().await.unwrap(), RemoteEvent::Changes { ref changes, .. } if changes.iter().any(|c| matches!(c, CardChange::Changed(card) if card.id == ThreadId::new("cold"))))
        {
            break;
        }
    }
    task.abort();
}

/// Refills replace the link of a busy machine over the cap every few seconds. They do not count as the end of it:
/// a drop now and then, minutes apart, is always followed by a quick first retry.
#[tokio::test(start_paused = true)]
async fn refills_do_not_keep_a_working_link_from_counting_as_stable() {
    use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
    let hub = RemoteCards::new(NonZeroUsize::new(1).unwrap());
    let links = Arc::new(AtomicU64::new(0));
    let (task, dials) = scripted(&hub, move |tx| {
        let links = links.clone();
        async move {
            let n = links.fetch_add(1, SeqCst) + 1;
            for i in 1..=3u64 {
                let at = format!("2026-11-30T00:00:0{i}Z");
                let _ = tx.send(SourceFrame::Changed(Box::new(card(
                    &format!("t{i}"),
                    i,
                    &at,
                ))));
            }
            let _ = tx.send(caught_up(n * 10));
            simulated(Duration::from_secs(10)).await;
            // Every sixth link drops; the others end in a refill.
            if !n.is_multiple_of(6) {
                let _ = tx.send(SourceFrame::Removed {
                    thread_id: ThreadId::new("t3"),
                    card_seq: n * 10 + 1,
                });
                tx.closed().await;
            }
        }
    });
    simulated(Duration::from_secs(1200)).await;
    task.abort();
    let gaps = gaps(&dials.lock().unwrap());
    assert!(gaps.len() > 100, "{} links", gaps.len());
    let longest = gaps.iter().max().unwrap();
    assert!(
        *longest <= Duration::from_millis(12_600),
        "10 s up, then at most 2.5 s away: {longest:?}"
    );
}

/// Answers the first dials with failures, then opens links that drop at once.
struct FailsThenDrops {
    fails: u32,
    dials: Arc<Mutex<Vec<tokio::time::Instant>>>,
}

impl CardSource for FailsThenDrops {
    type Conn = FakeConn;
    async fn open(&mut self, _after: Option<(Epoch, u64)>) -> Result<FakeConn, LinkError> {
        self.dials.lock().unwrap().push(tokio::time::Instant::now());
        if self.fails > 0 {
            self.fails -= 1;
            return Err(LinkError::Unreachable);
        }
        Ok(FakeConn(mpsc::unbounded_channel().1))
    }
}

/// A machine that wakes up after many failed dials and drops its first link is dialed again quickly:
/// failed dials and short links are counted apart.
#[tokio::test(start_paused = true)]
async fn failed_dials_do_not_slow_the_first_retry_of_a_link_that_dropped() {
    let hub = RemoteCards::new(NonZeroUsize::new(10).unwrap());
    let dials = Arc::new(Mutex::new(Vec::new()));
    let source = FailsThenDrops {
        fails: 5,
        dials: dials.clone(),
    };
    let link = tokio::spawn(run_link(
        hub.attach(machine("m")).unwrap(),
        source,
        DialGate::default(),
        DialRank::Direct,
        Arc::new(Mutex::new(LinkStats::default())),
    ));
    while dials.lock().unwrap().len() < 7 {
        simulated(Duration::from_secs(1)).await;
    }
    link.abort();
    let gaps = gaps(&dials.lock().unwrap());
    assert!(
        gaps[4] >= Duration::from_secs(8),
        "the failures had backed off: {gaps:?}"
    );
    assert!(gaps[5] <= Duration::from_millis(2600), "{gaps:?}");
}

/// A person opening a thread whose card was left out does not wait for the spacing of the refills
/// that only fill freed places, even while one of those is already waiting.
#[tokio::test(start_paused = true)]
async fn opening_a_left_out_thread_replays_at_once_while_a_refill_waits() {
    let hub = RemoteCards::new(NonZeroUsize::new(1).unwrap());
    let (source, mut opened) = fake(false, Duration::ZERO);
    let (task, _) = start(&hub, "m", source, &DialGate::default());
    let send_cards = |tx: &mpsc::UnboundedSender<SourceFrame>, ids: &[&str], seq: u64| {
        for (i, id) in ids.iter().enumerate() {
            let at = format!("2026-11-30T00:00:{:02}Z", 30 - i);
            tx.send(SourceFrame::Changed(Box::new(card(id, i as u64 + 1, &at))))
                .unwrap();
        }
        tx.send(caught_up(seq)).unwrap();
    };
    let remove = |tx: &mpsc::UnboundedSender<SourceFrame>, id: &str, seq: u64| {
        tx.send(SourceFrame::Removed {
            thread_id: ThreadId::new(id),
            card_seq: seq,
        })
        .unwrap();
    };
    let (_, tx) = opened.recv().await.unwrap();
    send_cards(&tx, &["a", "b", "c", "d"], 10);
    remove(&tx, "a", 11);
    let (after, tx) = opened.recv().await.unwrap();
    assert_eq!(after, None, "the first freed place is refilled at once");
    send_cards(&tx, &["b", "c", "d"], 11);
    remove(&tx, "b", 12);
    let waited = tokio::time::timeout(Duration::from_secs(2), opened.recv()).await;
    assert!(waited.is_err(), "the next refill waits");
    assert!(hub.pin_thread("m", ThreadId::new("d")));
    let (after, _tx) = tokio::time::timeout(Duration::from_millis(100), opened.recv())
        .await
        .expect("the opened thread does not wait")
        .unwrap();
    assert_eq!(after, None);
    task.abort();
}
