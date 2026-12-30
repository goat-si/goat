// push/1 on the UI and phone socket (lane goat2_perf_host_push): frame and byte counts before and after,
// on the same scenario. Numbers are printed (`--nocapture`) for the lane doc.
use super::*;
use goat2_mesh::remote::{Feed, RemoteCards};
use std::num::NonZeroUsize;

/// One whole phase: long enough for a loaded machine (AGENTS.md: no short deadline before the awaited thing).
const PHASE: Duration = Duration::from_secs(20);
/// The coalescing window the tests ask for: every burst a test sends fits in it on a loaded machine.
const WINDOW_MS: u32 = 2000;

async fn push_host() -> (tempfile::TempDir, Arc<Fake>, String) {
    setup_with_options(WsOptions {
        push: true,
        first_remote_wait: Duration::from_secs(120),
        ..Default::default()
    })
    .await
}

/// The next frame other than a ping, within the phase deadline.
async fn next(ws: &mut Socket, until: tokio::time::Instant) -> Value {
    loop {
        let msg = tokio::time::timeout_at(until, ws.next())
            .await
            .expect("a frame before the phase deadline")
            .unwrap()
            .unwrap();
        let frame: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
        if !test_ping::answered_ping(ws, &frame).await {
            return frame;
        }
    }
}

/// Frames up to and including the next one of type `last`, with their byte sizes.
async fn until_type(ws: &mut Socket, last: &str) -> Vec<(Value, usize)> {
    let until = tokio::time::Instant::now() + PHASE;
    let mut out = Vec::new();
    loop {
        let frame = next(ws, until).await;
        let len = frame.to_string().len();
        let done = frame["type"] == last;
        out.push((frame, len));
        if done {
            return out;
        }
    }
}

/// Exactly `n` frames.
async fn take(ws: &mut Socket, n: usize) -> Vec<(Value, usize)> {
    let until = tokio::time::Instant::now() + PHASE;
    let mut out = Vec::new();
    while out.len() < n {
        let frame = next(ws, until).await;
        let len = frame.to_string().len();
        out.push((frame, len));
    }
    out
}

/// Nothing arrives for `quiet` (pings answered).
async fn silent(ws: &mut Socket, quiet: Duration) {
    let until = tokio::time::Instant::now() + quiet;
    loop {
        match tokio::time::timeout_at(until, ws.next()).await {
            Err(_) => return,
            Ok(msg) => {
                let frame: Value =
                    serde_json::from_str(msg.unwrap().unwrap().to_text().unwrap()).unwrap();
                if !test_ping::answered_ping(ws, &frame).await {
                    panic!("expected no frame, got {frame}");
                }
            }
        }
    }
}

fn bytes(frames: &[(Value, usize)]) -> usize {
    frames.iter().map(|(_, n)| n).sum()
}

fn types(frames: &[(Value, usize)]) -> Vec<String> {
    frames
        .iter()
        .map(|(f, _)| f["type"].as_str().unwrap().to_owned())
        .collect()
}

/// A running thread's routine card change: one log line moves appliedSeq, updatedAt and cardSeq, an answer item the
/// excerpt (what the live host on cursor showed for 29 of 39 card changes, docs/lanes/goat2_perf_host_push.md).
fn line(card: &ThreadCard, seq: u64) -> ThreadCard {
    let mut next = card.clone();
    next.card_seq = seq;
    next.applied_seq += 1;
    next.updated_at = format!("2026-12-04T18:{:02}:{:02}Z", (seq / 60) % 60, seq % 60);
    next.latest_answer_excerpt = format!("working on step {seq}");
    next
}

async fn local_cards(host: &Fake, n: usize) -> Vec<ThreadCard> {
    (0..n)
        .map(|i| {
            let id = ThreadId::from(format!("t{i}"));
            host.store.create(&id, created()).unwrap();
            host.store.card(&id).unwrap()
        })
        .collect()
}

async fn subscribe(ws: &mut Socket, push_ms: Option<u32>, frame: Value) -> Vec<(Value, usize)> {
    if let Some(ms) = push_ms {
        write(ws, json!({"type":"set_push","coalesceMs": ms})).await;
    }
    write(ws, frame).await;
    until_type(ws, "cards_caught_up").await
}

/// (a) One running thread per card, 29 log lines each (a median run on cursor): today one card_changed per line;
/// with set_push one cards_changed with each card's newest version, then one cards_caught_up that carries them.
#[tokio::test]
async fn coalescing_sends_the_newest_version_of_each_card_once_per_window() {
    let (_dir, host, url) = push_host().await;
    let cards = local_cards(&host, 6).await;
    let top = cards.iter().map(|c| c.card_seq).max().unwrap();
    let run = |host: &Fake| {
        let mut seq = top;
        let mut last = cards.clone();
        for _ in 0..29 {
            for card in last.iter_mut() {
                seq += 1;
                *card = line(card, seq);
                host.cards
                    .send(CardUpdate::Changed(Arc::new(card.clone())))
                    .unwrap();
            }
        }
        (last, seq)
    };

    let mut before_ws = connect(&url).await;
    subscribe(
        &mut before_ws,
        None,
        json!({"type":"subscribe_cards","subId":"c"}),
    )
    .await;
    let mut after_ws = connect(&url).await;
    subscribe(
        &mut after_ws,
        Some(WINDOW_MS),
        json!({"type":"subscribe_cards","subId":"c"}),
    )
    .await;
    let (last, seq) = run(&host);

    let before = take(&mut before_ws, 6 * 29).await;
    assert!(types(&before).iter().all(|t| t == "card_changed"));
    let after = until_type(&mut after_ws, "cards_caught_up").await;
    eprintln!(
        "push/1 coalescing, 6 running threads x 29 lines: before {} frames {} bytes; after {} frames {} bytes",
        before.len(),
        bytes(&before),
        after.len(),
        bytes(&after)
    );
    assert_eq!(types(&after), ["cards_changed", "cards_caught_up"]);
    let sent: Vec<ThreadCard> = serde_json::from_value(after[0].0["cards"].clone()).unwrap();
    assert_eq!(
        sent, last,
        "each card's newest version, in first-held order"
    );
    assert_eq!(
        after[1].0["cursor"]["cardSeq"],
        json!(seq),
        "the cursor carries what was sent"
    );
    assert_eq!(
        after[1].0.get("delta"),
        None,
        "a local-only cursor goes whole"
    );
    silent(&mut after_ws, Duration::from_millis(300)).await;
}

/// mark_read_many: a coalescing connection gets the batch in as few cards_changed as the 256-card limit allows,
/// a plain one the card_changed frames it knows.
#[tokio::test]
async fn a_batch_of_read_marks_goes_out_as_batched_frames() {
    let (_dir, host, url) = push_host().await;
    let cards = local_cards(&host, 500).await;
    let mut plain = connect(&url).await;
    subscribe(&mut plain, None, json!({"type":"subscribe_cards","subId":"c"})).await;
    let mut held = connect(&url).await;
    subscribe(&mut held, Some(WINDOW_MS), json!({"type":"subscribe_cards","subId":"c"})).await;
    let update = CardUpdate::refreshed(cards.iter().cloned().map(Arc::new).collect()).unwrap();
    host.cards.send(update).unwrap();
    let batched = take(&mut held, 2).await;
    assert_eq!(types(&batched), ["cards_changed", "cards_changed"]);
    let sizes: Vec<_> = batched.iter().map(|(f, _)| f["cards"].as_array().unwrap().len()).collect();
    assert_eq!(sizes, [256, 244]);
    let single = take(&mut plain, 500).await;
    assert!(types(&single).iter().all(|t| t == "card_changed"));
}

/// (a) A thread the connection has open is never held; the others still are.
#[tokio::test]
async fn the_open_thread_is_never_held() {
    let (_dir, host, url) = push_host().await;
    let cards = local_cards(&host, 2).await;
    let mut ws = connect(&url).await;
    subscribe(
        &mut ws,
        Some(WINDOW_MS),
        json!({"type":"subscribe_cards","subId":"c"}),
    )
    .await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"open","threadId":"t1","after":null}),
    )
    .await;
    until_type(&mut ws, "thread_caught_up").await;
    let top = cards.iter().map(|c| c.card_seq).max().unwrap();
    host.cards
        .send(CardUpdate::Changed(Arc::new(line(&cards[0], top + 1))))
        .unwrap();
    host.cards
        .send(CardUpdate::Changed(Arc::new(line(&cards[1], top + 2))))
        .unwrap();
    // order, not time: the held t0 waits for the window, the open t1 goes out at once
    let half = tokio::time::Instant::now() + PHASE;
    let first = loop {
        let f = next(&mut ws, half).await;
        if f["subId"] == "c" {
            break f;
        }
    };
    assert_eq!(
        (first["type"].as_str(), first["card"]["id"].as_str()),
        (Some("card_changed"), Some("t1")),
        "{first}"
    );
    let rest: Vec<(Value, usize)> = until_type(&mut ws, "cards_caught_up")
        .await
        .into_iter()
        .filter(|(f, _)| f["subId"] == "c")
        .collect();
    assert_eq!(types(&rest), ["card_changed", "cards_caught_up"]);
    assert_eq!(rest[0].0["card"]["id"], "t0");
    // closing the thread ends the exemption
    write(&mut ws, json!({"type":"unsubscribe","subId":"open"})).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    host.cards
        .send(CardUpdate::Changed(Arc::new(line(&cards[1], top + 3))))
        .unwrap();
    silent(&mut ws, Duration::from_millis(300)).await;
    let held = until_type(&mut ws, "cards_caught_up").await;
    assert_eq!(held[0].0["card"]["id"], "t1");
}

/// (a) Snapshot feeds: at most one frame per window, the latest.
#[tokio::test]
async fn fleet_sends_the_latest_snapshot_once_per_window() {
    let (_dir, host, url) = push_host().await;
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/host_frame/fleet.json"
    ))
    .unwrap();
    let snapshot: goat2_contracts::FleetSnapshot =
        serde_json::from_value(fixture["snapshot"].clone()).unwrap();
    *host.fleet_snapshot.lock().unwrap() = Some(Ok(snapshot.clone()));
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"set_push","coalesceMs": WINDOW_MS})).await;
    write(&mut ws, json!({"type":"subscribe_fleet","subId":"f"})).await;
    let first = take(&mut ws, 1).await;
    assert_eq!(types(&first), ["fleet"]);
    let mut latest = snapshot.clone();
    for i in 0..5 {
        latest = snapshot.clone();
        latest.machines[0].status.machine.name = format!("renamed {i}");
        *host.fleet_snapshot.lock().unwrap() = Some(Ok(latest.clone()));
        host.host_status_tick.send_modify(|n| *n += 1);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let second = take(&mut ws, 1).await;
    let got: goat2_contracts::FleetSnapshot =
        serde_json::from_value(second[0].0["snapshot"].clone()).unwrap();
    assert_eq!(got, latest, "the latest of five changes, in one frame");
    silent(&mut ws, Duration::from_millis(WINDOW_MS as u64 + 500)).await;
}

/// Full `subscribe_fleet` respects `FULL_FLEET_MIN_PACE` (2s) even when `set_push` sets 100ms for text/cards.
#[tokio::test]
async fn full_fleet_enforces_minimum_pace_when_push_window_is_100ms() {
    let (_dir, host, url) = push_host().await;
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/host_frame/fleet.json"
    ))
    .unwrap();
    let snapshot: goat2_contracts::FleetSnapshot =
        serde_json::from_value(fixture["snapshot"].clone()).unwrap();
    *host.fleet_snapshot.lock().unwrap() = Some(Ok(snapshot.clone()));
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"set_push","coalesceMs": 100})).await;
    write(&mut ws, json!({"type":"subscribe_fleet","subId":"f-min"})).await;
    let first = take(&mut ws, 1).await;
    assert_eq!(types(&first), ["fleet"]);

    // Burst changes immediately; full fleet must coalesce and wait for FULL_FLEET_MIN_PACE (2s).
    let started = tokio::time::Instant::now();
    let mut latest = snapshot.clone();
    latest.machines[0].status.machine.name = "burst-latest".into();
    *host.fleet_snapshot.lock().unwrap() = Some(Ok(latest.clone()));
    host.host_status_tick.send_modify(|n| *n += 1);

    let second = take(&mut ws, 1).await;
    let elapsed = started.elapsed();
    let got: goat2_contracts::FleetSnapshot =
        serde_json::from_value(second[0].0["snapshot"].clone()).unwrap();
    assert_eq!(got, latest);
    assert!(
        elapsed >= Duration::from_millis(1_500),
        "expected full subscribe_fleet to enforce >= 1.5s minimum pace under 100ms set_push, got {elapsed:?}"
    );
}

/// (c) A client without a cursor that names the cards it holds gets only what differs, and a removal for what is gone.
#[tokio::test]
async fn known_cards_skip_what_the_client_holds() {
    let (_dir, host, url) = push_host().await;
    local_cards(&host, 40).await;
    let mut before_ws = connect(&url).await;
    let before = subscribe(
        &mut before_ws,
        None,
        json!({"type":"subscribe_cards","subId":"c","after":null}),
    )
    .await;
    // the client holds every card but t39, and one the host no longer has, under the card index's epoch
    let epoch = before.last().unwrap().0["cursor"]["epoch"].clone();
    let mut known: Vec<Value> = before
        .iter()
        .filter(|(f, _)| f["type"] == "card_changed" && f["card"]["id"] != "t39")
        .map(|(f, _)| json!({"threadId": f["card"]["id"], "cardSeq": f["card"]["cardSeq"]}))
        .collect();
    known.push(json!({"threadId": "gone", "cardSeq": 1}));
    let mut ws = connect(&url).await;
    let after = subscribe(
        &mut ws,
        None,
        json!({"type":"subscribe_cards","subId":"c","after":null,"options":{"known":{"epoch": epoch,"cards": known}}}),
    )
    .await;
    eprintln!(
        "push/1 known cards, 41 cards, client holds 40: before {} frames {} bytes; after {} frames {} bytes",
        before.len(),
        bytes(&before),
        after.len(),
        bytes(&after)
    );
    assert_eq!(
        types(&after),
        ["card_changed", "card_removed", "cards_caught_up"],
        "{after:?}"
    );
    assert_eq!(after[0].0["card"]["id"], "t39");
    assert_eq!(after[1].0["threadId"], "gone");
    assert_eq!(
        after[2].0["cursor"],
        before.last().unwrap().0["cursor"],
        "the same cursor as a full answer"
    );
    // A historical unread refresh keeps the same cardSeq. A known-card reconnect that
    // missed it must get that card even when its cached version number still matches.
    host.read_refreshed
        .lock()
        .unwrap()
        .push((ThreadId::from("t1"), 1));
    let mut returning = connect(&url).await;
    let refreshed = subscribe(
        &mut returning,
        None,
        json!({"type":"subscribe_cards","subId":"c","after":null,"options":{"known":{"epoch":epoch,"cards":known}}}),
    ).await;
    assert!(
        refreshed
            .iter()
            .any(|(frame, _)| frame["card"]["id"] == "t1")
    );
    host.read_refreshed.lock().unwrap().clear();
    // another epoch confirms nothing: every card again, no removal
    let mut other = connect(&url).await;
    let all = subscribe(
        &mut other,
        None,
        json!({"type":"subscribe_cards","subId":"c","after":null,"options":{"known":{"epoch":"old","cards":[{"threadId":"gone","cardSeq":1}]}}}),
    )
    .await;
    assert_eq!(all.len(), before.len());
    // known with a cursor is refused
    write(&mut other, json!({"type":"subscribe_cards","subId":"d","after": after[2].0["cursor"],"options":{"known":{"epoch":"e","cards":[]}}})).await;
    let refused = take(&mut other, 1).await;
    assert_eq!(
        (refused[0].0["type"].as_str(), refused[0].0["code"].as_str()),
        (Some("error"), Some("bad_frame"))
    );
}

/// Without push/1 on the host: set_push is refused, options ignored, host_status says nothing.
#[tokio::test]
async fn a_host_without_push_keeps_todays_frames() {
    let (_dir, host, url) = setup_with_options(WsOptions {
        push: false,
        ..Default::default()
    })
    .await;
    let cards = local_cards(&host, 2).await;
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"set_push","coalesceMs": 300})).await;
    let refused = take(&mut ws, 1).await;
    assert_eq!(refused[0].0["code"], "not_available");
    let known =
        json!({"epoch": cards[0].epoch, "cards":[{"threadId":"t0","cardSeq":cards[0].card_seq}]});
    let frames = subscribe(
        &mut ws,
        None,
        json!({"type":"subscribe_cards","subId":"c","options":{"known": known}}),
    )
    .await;
    assert_eq!(
        frames.len(),
        cards.len() + 2,
        "every card (and t), options ignored"
    );
    host.cards
        .send(CardUpdate::Changed(Arc::new(line(&cards[0], 100))))
        .unwrap();
    assert_eq!(types(&take(&mut ws, 1).await), ["card_changed"]);
}

fn machine(node: &str) -> MachineRef {
    serde_json::from_value(json!({"nodeId": node, "name": node})).unwrap()
}

fn remote_card(id: &str, seq: u64) -> ThreadCard {
    let mut c: ThreadCard = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    c.id = ThreadId::from(id);
    c.card_seq = seq;
    c.parent = None;
    c.pinned_at = None;
    c.snoozed_until = None;
    c.settled_at = None;
    c.needs_you = None;
    c.launched_by = None;
    c
}

fn sync(feed: &mut Feed, cards: &[ThreadCard]) {
    feed.apply(|p| {
        let mut out = Vec::new();
        for c in cards {
            out.extend(p.changed(c.clone()));
        }
        out.extend(p.caught_up(Epoch::new("remote-1"), cards.len() as u64));
        (out, ())
    });
}

/// (a) Remote cards through a coalescing connection: one cards_changed for the window, then one cards_caught_up whose
/// cursor lists only the machines that moved (delta); the client's merged cursor equals a whole one.
#[tokio::test]
async fn remote_flush_ends_with_a_delta_caught_up() {
    let (_dir, host, url) = push_host().await;
    let hub = RemoteCards::new(NonZeroUsize::new(1000).unwrap());
    *host.remote.lock().unwrap() = Some(hub.clone());
    let mut feeds = Vec::new();
    for m in 0..10 {
        let mut feed = hub.attach(machine(&format!("m{m:02}"))).unwrap();
        sync(&mut feed, &[remote_card("a", 1), remote_card("b", 2)]);
        feeds.push(feed);
    }
    let mut ws = connect(&url).await;
    let first = subscribe(
        &mut ws,
        Some(WINDOW_MS),
        json!({"type":"subscribe_cards","subId":"c","includeRemote":true}),
    )
    .await;
    let whole = first.last().unwrap().0["cursor"].clone();
    assert_eq!(whole["remotes"].as_array().unwrap().len(), 10);
    for feed in feeds.iter_mut().take(3) {
        for seq in 0..5 {
            let mut c = remote_card("a", 10 + seq);
            c.latest_answer_excerpt = format!("step {seq}");
            feed.apply(|p| (p.changed(c), ()));
        }
    }
    let after = until_type(&mut ws, "cards_caught_up").await;
    assert_eq!(types(&after), ["cards_changed", "cards_caught_up"]);
    assert_eq!(
        after[0].0["cards"].as_array().unwrap().len(),
        3,
        "the newest of 5 versions per card"
    );
    assert!(
        after[0].0["cards"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["latestAnswerExcerpt"] == "step 4")
    );
    let delta = &after[1].0;
    assert_eq!(delta["delta"], true);
    let moved: Vec<&str> = delta["cursor"]["remotes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["nodeId"].as_str().unwrap())
        .collect();
    assert_eq!(moved, ["m00", "m01", "m02"]);
    // merged by nodeId, the client's cursor is what a whole caught_up would carry
    let mut merged = whole.clone();
    for r in delta["cursor"]["remotes"].as_array().unwrap() {
        let slot = merged["remotes"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|e| e["nodeId"] == r["nodeId"])
            .unwrap();
        *slot = r.clone();
    }
    let mut resumed = connect(&url).await;
    write(
        &mut resumed,
        json!({"type":"subscribe_cards","subId":"c","includeRemote":true,"after": merged}),
    )
    .await;
    let replay = until_type(&mut resumed, "cards_caught_up").await;
    eprintln!(
        "push/1 remote flush: 15 remote card changes -> {} frames {} bytes (caught_up {} bytes, whole cursor {} bytes); resume replays {} frames",
        after.len(),
        bytes(&after),
        after[1].1,
        whole.to_string().len(),
        replay.len()
    );
    assert_eq!(
        types(&replay),
        ["cards_caught_up"],
        "nothing to replay after the merged cursor"
    );
    // a machine joins: its reset and cards, then a WHOLE caught_up (a reset makes the next one whole, so a client
    // that dropped entries on a reset never merges a delta into a cursor missing them)
    let mut joined = hub.attach(machine("m10")).unwrap();
    sync(&mut joined, &[remote_card("a", 1)]);
    let join = until_type(&mut ws, "cards_caught_up").await;
    assert_eq!(
        types(&join),
        ["cards_reset", "card_changed", "cards_caught_up"],
        "{join:?}"
    );
    let whole_after_reset = &join[2].0;
    assert_eq!(whole_after_reset.get("delta"), None, "{whole_after_reset}");
    let listed: Vec<&str> = whole_after_reset["cursor"]["remotes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["nodeId"].as_str().unwrap())
        .collect();
    assert_eq!(listed.len(), 11, "every machine, m10 included: {listed:?}");
    let merged2 = whole_after_reset["cursor"].clone();
    // the next flush is a delta again
    for seq in 0..2 {
        let mut c = remote_card("b", 20 + seq);
        c.latest_answer_excerpt = format!("again {seq}");
        feeds[5].apply(|p| (p.changed(c), ()));
    }
    let next = until_type(&mut ws, "cards_caught_up").await;
    assert_eq!(types(&next), ["card_changed", "cards_caught_up"]);
    assert_eq!(next[1].0["delta"], true);
    let moved: Vec<&str> = next[1].0["cursor"]["remotes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["nodeId"].as_str().unwrap())
        .collect();
    assert_eq!(moved, ["m05"]);
    let mut merged2 = merged2;
    for r in next[1].0["cursor"]["remotes"].as_array().unwrap() {
        let slot = merged2["remotes"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|e| e["nodeId"] == r["nodeId"])
            .unwrap();
        *slot = r.clone();
    }
    let mut again = connect(&url).await;
    write(
        &mut again,
        json!({"type":"subscribe_cards","subId":"c","includeRemote":true,"after": merged2}),
    )
    .await;
    assert_eq!(
        types(&until_type(&mut again, "cards_caught_up").await),
        ["cards_caught_up"]
    );
}

/// (a) Held changes go out before a removal; a change and a removal of the same card in one window send only the
/// removal, so a stale version never follows it (goat2_perf_mobile_fleet relies on this order).
#[tokio::test]
async fn a_removal_sends_the_held_cards_first_and_drops_its_own() {
    let (_dir, host, url) = push_host().await;
    let cards = local_cards(&host, 3).await;
    let top = cards.iter().map(|c| c.card_seq).max().unwrap();
    let mut ws = connect(&url).await;
    subscribe(
        &mut ws,
        Some(WINDOW_MS),
        json!({"type":"subscribe_cards","subId":"c"}),
    )
    .await;
    for (i, card) in cards.iter().enumerate() {
        host.cards
            .send(CardUpdate::Changed(Arc::new(line(
                card,
                top + 1 + i as u64,
            ))))
            .unwrap();
    }
    host.cards
        .send(CardUpdate::Removed {
            thread_id: cards[2].id.clone(),
            card_seq: top + 4,
        })
        .unwrap();
    let frames = take(&mut ws, 2).await;
    assert_eq!(types(&frames), ["cards_changed", "card_removed"]);
    let ids: Vec<&str> = frames[0].0["cards"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["t0", "t1"]);
    assert_eq!(frames[1].0["threadId"], "t2");
    silent(&mut ws, Duration::from_millis(WINDOW_MS as u64 + 500)).await;
}

/// GOAT2_PUSH: on unless the opt-out says 0, false or off.
#[test]
fn push_is_on_unless_opted_out() {
    assert!(push_from_env(None), "unset: on");
    for on in ["1", "true", "on", ""] {
        assert!(push_from_env(Some(on)), "{on:?}");
    }
    for off in ["0", "false", "off", " OFF "] {
        assert!(!push_from_env(Some(off)), "{off:?}");
    }
}

mod project_pages {
    include!("project_pages_tests.rs");
}

mod project_pages_fold {
    include!("project_pages_fold_ws_tests.rs");
}

mod zero_idle {
    include!("zero_idle_tests.rs");
}

mod fleet_scale_100 {
    include!("fleet_scale_100_tests.rs");
}
