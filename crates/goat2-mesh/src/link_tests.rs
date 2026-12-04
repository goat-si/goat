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
