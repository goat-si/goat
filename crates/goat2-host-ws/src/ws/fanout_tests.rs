//! Perf-R8: shared frames are the bytes of each subscription's own frame, built once per broadcast
//! value, kept within bounds; and the fanout benchmark (16 subscribers x 1,000 frames, old path
//! against shared frames, run with `--ignored`).

use super::*;
use crate::store::LaneAStore;
use goat2_contracts::{ItemCompleted, LogEvent, ThreadCard, ThreadChanged};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

/// Counts the allocations (and bytes asked for) of the thread it runs on, for the benchmark.
struct Counting;

thread_local! {
    static ALLOCATED: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
}

fn count(bytes: usize) {
    let _ = ALLOCATED.try_with(|c| {
        let (n, b) = c.get();
        c.set((n + 1, b + bytes as u64));
    });
}

// SAFETY: every call goes to the system allocator unchanged; only a thread-local counter is added.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout.size());
        // SAFETY: the caller's layout, passed on as it came.
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count(layout.size());
        // SAFETY: as alloc.
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: ptr came from System with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count(new_size);
        // SAFETY: ptr came from System with this layout.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

fn allocated() -> (u64, u64) {
    ALLOCATED.with(Cell::get)
}

const AT: &str = "2026-12-12T10:00:00Z";

/// A finished assistant message of about `text_bytes` bytes, with characters JSON escapes.
fn line(seq: u64, text_bytes: usize) -> Arc<LogLine> {
    let sentence = "I found the \"replay\" call site in crates\\goat2-host-ws; reading it next.\n";
    let text = sentence.repeat(text_bytes / sentence.len() + 1);
    let item = json!({
        "id": format!("i{seq}"), "threadId": "t", "runId": "r", "providerThreadId": null,
        "providerTurnId": null, "nativeItemRef": null, "parentItemId": null, "ordinal": seq,
        "status": "completed", "title": null, "startedAt": AT, "completedAt": AT, "updatedAt": AT,
        "type": "assistant_message", "messageId": format!("m{seq}"), "text": text, "streaming": false,
    });
    Arc::new(LogLine::new(
        seq,
        AT,
        LogEvent::ItemCompleted(Box::new(ItemCompleted {
            run_id: "r".into(),
            item: serde_json::from_value(item).unwrap(),
            engine_locator: None,
            blob: None,
            full_item: None,
        })),
    ))
}

fn item(n: u64) -> Arc<TurnItem> {
    Arc::new(
        serde_json::from_value(json!({
            "id": format!("run{n}"), "threadId": "t", "runId": "r", "providerThreadId": null,
            "providerTurnId": null, "nativeItemRef": null, "parentItemId": null, "ordinal": n,
            "status": "in_progress", "title": "Run the tests", "startedAt": AT, "completedAt": null,
            "updatedAt": AT, "type": "command_execution", "input": "cargo test -p goat2-host-ws",
            "exitCode": null,
        }))
        .unwrap(),
    )
}

/// Real cards from a store: one per title.
fn cards(n: usize) -> (tempfile::TempDir, Vec<Arc<ThreadCard>>) {
    let dir = tempfile::tempdir().unwrap();
    let store = LaneAStore::open_unsynced(dir.path()).unwrap().0;
    for t in 0..8 {
        store
            .create(&ThreadId::from(format!("t{t}")), super::tests::created())
            .unwrap();
    }
    let cards = (0..n)
        .map(|i| {
            let changed = ThreadChanged {
                title: Some(format!("Fix the \"fanout\" path, step {i}")),
                ..Default::default()
            };
            let result = store
                .append(
                    &ThreadId::from(format!("t{}", i % 8)),
                    vec![LogEvent::ThreadChanged(Box::new(changed))],
                )
                .unwrap();
            Arc::new(result.card)
        })
        .collect();
    (dir, cards)
}

fn subscriber(cap: usize) -> (Tx, mpsc::UnboundedReceiver<Outgoing>) {
    let (sender, rx) = mpsc::unbounded_channel();
    (Tx::new(sender, cap).for_subscription(), rx)
}

/// What the socket writer would write, in order.
fn written(rx: &mut mpsc::UnboundedReceiver<Outgoing>) -> Vec<String> {
    let mut out = Vec::new();
    while let Ok(frame) = rx.try_recv() {
        out.push(frame.into_text());
    }
    out
}

/// Ids a client may pick: plain, and with characters JSON escapes.
const SUB_IDS: [&str; 5] = ["c", "thread-1", "a\"b", "back\\slash", "ctl\u{1}\u{1f}é한"];

#[test]
fn shared_frames_are_the_bytes_of_each_subscriptions_own_frame() {
    let wires = FanoutWires::default();
    let id = ThreadId::from("t");
    let line = line(7, 1500);
    let item = item(3);
    let (_dir, cards) = cards(1);
    for sub in SUB_IDS {
        let (tx, mut rx) = subscriber(8 << 20);
        let full = tx.unbounded();
        send_line(&wires, &tx, &full, sub, &id, &line);
        send_item(&wires, &tx, &full, sub, &id, &item);
        send_card(&wires, &tx, sub, &cards[0], (*cards[0]).clone());
        let expected = [
            serde_json::to_string(&HostFrame::ThreadEvent {
                machine: None,
                sub_id: sub.to_owned(),
                thread_id: id.clone(),
                line: Box::new((*line).clone()),
            })
            .unwrap(),
            serde_json::to_string(&started_frame(sub, &id, &item)).unwrap(),
            serde_json::to_string(&HostFrame::CardChanged {
                sub_id: sub.to_owned(),
                card: Box::new((*cards[0]).clone()),
            })
            .unwrap(),
        ];
        assert_eq!(written(&mut rx), expected, "subId {sub:?}");
    }
    // One serialization per value, whatever the number of subscriptions.
    assert_eq!(wires.built.load(Ordering::SeqCst), 3);
}

#[test]
fn a_card_served_differently_sends_its_own_frame() {
    let wires = FanoutWires::default();
    let (_dir, cards) = cards(1);
    let source = &cards[0];
    let (tx, mut rx) = subscriber(8 << 20);
    send_card(&wires, &tx, "a", source, (**source).clone());
    // Host-derived state changed between two subscriptions serving the same broadcast card.
    let mut read = (**source).clone();
    read.unread = !read.unread;
    send_card(&wires, &tx, "b", source, read.clone());
    send_card(&wires, &tx, "c", source, (**source).clone());
    let frame = |sub: &str, card: &ThreadCard| {
        serde_json::to_string(&HostFrame::CardChanged {
            sub_id: sub.to_owned(),
            card: Box::new(card.clone()),
        })
        .unwrap()
    };
    assert_eq!(
        written(&mut rx),
        [frame("a", source), frame("b", &read), frame("c", source)]
    );
    assert_eq!(wires.built.load(Ordering::SeqCst), 1);
}

#[test]
fn subscriptions_on_many_threads_build_one_frame() {
    let wires = FanoutWires::default();
    let id = ThreadId::from("t");
    let line = line(1, 4000);
    let expected = |sub: &str| {
        serde_json::to_string(&HostFrame::ThreadEvent {
            machine: None,
            sub_id: sub.to_owned(),
            thread_id: id.clone(),
            line: Box::new((*line).clone()),
        })
        .unwrap()
    };
    let barrier = std::sync::Barrier::new(16);
    std::thread::scope(|s| {
        for n in 0..16 {
            let (wires, id, line, barrier) = (&wires, &id, &line, &barrier);
            let expected = &expected;
            s.spawn(move || {
                let sub = format!("s{n}");
                let (tx, mut rx) = subscriber(8 << 20);
                barrier.wait();
                send_line(wires, &tx, &tx.unbounded(), &sub, id, line);
                assert_eq!(written(&mut rx), [expected(&sub)]);
            });
        }
    });
    assert_eq!(wires.built.load(Ordering::SeqCst), 1);
}

#[test]
fn the_kept_frames_stay_within_their_bounds() {
    let wires = FanoutWires::default();
    let id = ThreadId::from("t");
    let (tx, mut rx) = subscriber(usize::MAX);
    let lines: Vec<_> = (0..FANOUT_MAX_FRAMES as u64 + 40)
        .map(|n| line(n, 64))
        .collect();
    for l in &lines {
        send_line(&wires, &tx, &tx, "c", &id, l);
    }
    assert_eq!(wires.kept().0, FANOUT_MAX_FRAMES);
    // The oldest was evicted: sending it again builds it again, with the same bytes.
    let before = wires.built.load(Ordering::SeqCst);
    send_line(&wires, &tx, &tx, "c", &id, &lines[0]);
    assert_eq!(wires.built.load(Ordering::SeqCst), before + 1);
    let frames = written(&mut rx);
    assert_eq!(frames.first(), frames.last());
    // Large frames: never more than FANOUT_MAX_BYTES kept, the newest always.
    let big: Vec<_> = (0..12).map(|n| line(1000 + n, 2 << 20)).collect();
    for l in &big {
        send_line(&wires, &tx, &tx, "c", &id, l);
        let (frames, bytes) = wires.kept();
        assert!(
            frames >= 1 && bytes <= FANOUT_MAX_BYTES,
            "{frames} frames, {bytes} bytes"
        );
    }
    drop(written(&mut rx));
}

#[test]
fn a_shared_frame_over_the_cap_goes_out_as_the_same_refusal() {
    let wires = FanoutWires::default();
    let id = ThreadId::from("t");
    let line = line(9, limits::HOST_FRAME_MAX_BYTES + 1024);
    let (tx, mut rx) = subscriber(64 << 20);
    send_line(&wires, &tx, &tx.unbounded(), "big", &id, &line);
    let (old_tx, mut old_rx) = subscriber(64 << 20);
    send_whole_if_large(
        &old_tx,
        &old_tx.unbounded(),
        HostFrame::ThreadEvent {
            machine: None,
            sub_id: "big".into(),
            thread_id: id.clone(),
            line: Box::new((*line).clone()),
        },
    );
    let shared = written(&mut rx);
    assert_eq!(shared, written(&mut old_rx));
    // Never kept: it would only hold memory for a frame no client receives.
    assert_eq!(wires.kept(), (0, 0));
    let refusal: Value = serde_json::from_str(&shared[0]).unwrap();
    assert_eq!(refusal["code"], frames::PAYLOAD_TOO_LARGE);
    assert_eq!(refusal["subId"], "big");
}

/// One benchmark arm: time (median of runs), allocations and bytes asked for per run on this
/// thread, and the frames written (to compare the arms byte for byte).
struct Arm {
    nanos: u128,
    allocs: u64,
    bytes: u64,
    frames: Vec<Vec<String>>,
}

fn arm(runs: usize, mut run: impl FnMut() -> Vec<Vec<String>>) -> Arm {
    let mut times = Vec::new();
    let (mut allocs, mut bytes, mut frames) = (0, 0, Vec::new());
    for _ in 0..runs {
        let (n0, b0) = allocated();
        let start = std::time::Instant::now();
        frames = run();
        times.push(start.elapsed().as_nanos());
        let (n1, b1) = allocated();
        (allocs, bytes) = (n1 - n0, b1 - b0);
    }
    times.sort_unstable();
    Arm {
        nanos: times[times.len() / 2],
        allocs,
        bytes,
        frames,
    }
}

const SUBSCRIBERS: usize = 16;
const FRAMES: usize = 1_000;

fn report(name: &str, old: &Arm, new: &Arm) {
    assert_eq!(
        old.frames, new.frames,
        "{name}: the arms wrote different bytes"
    );
    let ms = |n: u128| n as f64 / 1e6;
    println!(
        "{name}: {SUBSCRIBERS} subscribers x {FRAMES} frames ({} frames, {} MB written)\n  before: {:8.2} ms {:8} allocs {:8.1} MB allocated\n  after:  {:8.2} ms {:8} allocs {:8.1} MB allocated\n  ratio:  {:8.2}x time {:6.2}x allocs {:6.2}x bytes",
        old.frames.iter().map(Vec::len).sum::<usize>(),
        old.frames.iter().flatten().map(String::len).sum::<usize>() / 1_000_000,
        ms(old.nanos),
        old.allocs,
        old.bytes as f64 / 1e6,
        ms(new.nanos),
        new.allocs,
        new.bytes as f64 / 1e6,
        old.nanos as f64 / new.nanos.max(1) as f64,
        old.allocs as f64 / new.allocs.max(1) as f64,
        old.bytes as f64 / new.bytes.max(1) as f64,
    );
}

/// Each broadcast value goes to every subscription in turn, as the subscription tasks take it off
/// the broadcast; then every queue is written out ([Outgoing::into_text], as the socket writer does).
fn fan_out(each: impl Fn(&str, &Tx, &Tx, usize)) -> Vec<Vec<String>> {
    let mut subs: Vec<_> = (0..SUBSCRIBERS).map(|_| subscriber(64 << 20)).collect();
    for n in 0..FRAMES {
        for (s, (tx, _)) in subs.iter().enumerate() {
            each(&format!("sub-{s}"), tx, &tx.unbounded(), n);
        }
    }
    subs.iter_mut().map(|(_, rx)| written(rx)).collect()
}

#[test]
#[ignore = "benchmark: cargo test --release -p goat2-host-ws --lib fanout_bench -- --ignored --nocapture"]
fn fanout_bench() {
    let id = ThreadId::from("t");
    let lines: Vec<_> = (0..FRAMES as u64).map(|n| line(n + 1, 1500)).collect();
    let old = arm(5, || {
        fan_out(|sub, tx, full, n| {
            send_whole_if_large(
                tx,
                full,
                HostFrame::ThreadEvent {
                    machine: None,
                    sub_id: sub.to_owned(),
                    thread_id: id.clone(),
                    line: Box::new((*lines[n]).clone()),
                },
            );
        })
    });
    let new = arm(5, || {
        let wires = FanoutWires::default();
        fan_out(|sub, tx, full, n| send_line(&wires, tx, full, sub, &id, &lines[n]))
    });
    report("thread_event (1.5 KB lines)", &old, &new);

    let (_dir, cards) = cards(FRAMES);
    // Both arms clone the broadcast card per subscription, as serve_card takes it by value.
    let old = arm(5, || {
        fan_out(|sub, tx, _, n| {
            send(
                tx,
                HostFrame::CardChanged {
                    sub_id: sub.to_owned(),
                    card: Box::new((*cards[n]).clone()),
                },
            );
        })
    });
    let new = arm(5, || {
        let wires = FanoutWires::default();
        fan_out(|sub, tx, _, n| send_card(&wires, tx, sub, &cards[n], (*cards[n]).clone()))
    });
    report("card_changed", &old, &new);

    let items: Vec<_> = (0..FRAMES as u64).map(item).collect();
    let old = arm(5, || {
        fan_out(|sub, tx, full, n| {
            send_whole_if_large(tx, full, started_frame(sub, &id, &items[n]))
        })
    });
    let new = arm(5, || {
        let wires = FanoutWires::default();
        fan_out(|sub, tx, full, n| send_item(&wires, tx, full, sub, &id, &items[n]))
    });
    report("item_started", &old, &new);
}

#[test]
fn dropped_sources_are_pruned_before_cap_and_free_kept_bytes() {
    let wires = FanoutWires::default();
    let id = ThreadId::from("t");
    let (tx, mut rx) = subscriber(usize::MAX);
    {
        let ephemeral: Vec<_> = (0..16u64).map(|n| line(n + 1, 2048)).collect();
        for l in &ephemeral {
            send_line(&wires, &tx, &tx, "s", &id, l);
        }
        assert_eq!(wires.kept().0, 16);
    }
    // Every previous Arc<LogLine> is now dropped; the next live entry must prune all 16 dead entries.
    let fresh = line(999, 64);
    send_line(&wires, &tx, &tx, "s", &id, &fresh);
    let (frames, bytes) = wires.kept();
    assert_eq!(frames, 1, "dead Weak entries must be pruned on next build");
    assert!(bytes < 1024, "dead frame bytes must be subtracted: {bytes}");
    assert_eq!(written(&mut rx).len(), 17);
}

#[test]
fn send_card_ref_matches_source_without_doubling_kept_bytes() {
    let wires = FanoutWires::default();
    let (_dir, cards) = cards(1);
    let source = &cards[0];
    let (tx, mut rx) = subscriber(8 << 20);
    send_card_ref(&wires, &tx, "sub-1", source);
    send_card_ref(&wires, &tx, "sub-2", source);
    let out = written(&mut rx);
    let expected = |sub: &str| {
        serde_json::to_string(&HostFrame::CardChanged {
            sub_id: sub.to_owned(),
            card: Box::new((**source).clone()),
        })
        .unwrap()
    };
    assert_eq!(out, [expected("sub-1"), expected("sub-2")]);
    assert_eq!(wires.built.load(Ordering::SeqCst), 1);
    let (frames, bytes) = wires.kept();
    assert_eq!(frames, 1);
    // Stored as CachedCard::MatchesSource (no duplicate ThreadCard clone retained).
    let base_len = serde_json::to_string(&HostFrame::CardChanged {
        sub_id: String::new(),
        card: Box::new((**source).clone()),
    })
    .unwrap()
    .len();
    assert_eq!(bytes, base_len);
}

#[test]
fn bot_and_proactive_updates_serialize_once_byte_identically() {
    let wires = FanoutWires::default();
    let bot: Arc<goat2_contracts::BotProfile> = Arc::new(
        serde_json::from_value(serde_json::json!({
            "botId": "bot-1",
            "name": "Scout",
            "purpose": "watch",
            "role": "member",
            "sessionThreadId": "thr_bot",
            "face": {"color": "#336699", "goat": false, "shape": "circle"},
            "defaultModelSelection": {"instanceId": "codex", "model": "m"},
        }))
        .unwrap(),
    );
    let rows: Arc<Vec<goat2_contracts::BotWorkRow>> = Arc::new(vec![
        serde_json::from_value(serde_json::json!({
            "workKey": "audit",
            "title": "Audit",
            "state": "queued",
            "since": "2026-12-29T00:00:00Z",
        }))
        .unwrap(),
    ]);
    let status: Arc<goat2_contracts::ProactiveStatusSnapshot> = Arc::new(
        serde_json::from_value(serde_json::json!({
            "enabled": true,
            "paused": false,
            "unreadBriefings": 2,
            "pendingDrafts": 1,
            "dailyTokensUsed": 100,
            "dailyTokenBudget": 1000,
            "discordTokenConfigured": false,
        }))
        .unwrap(),
    );
    let bot_id = goat2_contracts::BotId::from("bot-1");

    for sub in ["s1", "s2", "s3"] {
        let (tx, mut rx) = subscriber(8 << 20);
        send_bot_changed(&wires, &tx, sub, &bot);
        send_bot_work_changed(&wires, &tx, sub, &bot_id, &rows);
        send_proactive_changed(&wires, &tx, sub, &status);
        let expected = [
            serde_json::to_string(&HostFrame::BotChanged {
                sub_id: sub.to_owned(),
                bot: Box::new((*bot).clone()),
            })
            .unwrap(),
            serde_json::to_string(&HostFrame::BotWorkChanged {
                sub_id: sub.to_owned(),
                bot_id: bot_id.clone(),
                rows: (*rows).clone(),
            })
            .unwrap(),
            serde_json::to_string(&HostFrame::ProactiveChanged {
                sub_id: sub.to_owned(),
                status: Box::new((*status).clone()),
            })
            .unwrap(),
        ];
        assert_eq!(written(&mut rx), expected);
    }
    assert_eq!(wires.built.load(Ordering::SeqCst), 3);
}
