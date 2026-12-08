// Remote cards on a cards subscription (R-D S8; lane E's conditions on the remote-card design, 2026-11-30).
use super::*;
use goat2_mesh::remote::{Feed, RemoteCards};
use std::num::NonZeroUsize;

const CARD: &str = include_str!("../../../goat2-contracts/tests/fixtures/thread_card/example.json");

fn card(id: &str, remote_seq: u64) -> ThreadCard {
    let mut c: ThreadCard = serde_json::from_str(CARD).unwrap();
    c.id = ThreadId::from(id);
    c.card_seq = remote_seq;
    c.updated_at = "2026-11-30T00:00:00Z".into();
    c.last_activity_at = None;
    c
}

fn machine(node: &str) -> MachineRef {
    serde_json::from_value(json!({"nodeId": node, "name": node})).unwrap()
}

/// A host whose first-caught-up wait is `wait`: tests that need the wait never to expire use a long one, so a loaded
/// machine (the Dev gate runs RUST_TEST_THREADS=4 under load) cannot race it (AGENTS.md: no short deadline before
/// the awaited thing can happen).
async fn setup_wait(wait: Duration) -> (tempfile::TempDir, Arc<Fake>, String) {
    setup_with_options(WsOptions {
        first_remote_wait: wait,
        ..Default::default()
    })
    .await
}

/// Long enough never to expire in a test.
const NEVER: Duration = Duration::from_secs(120);

fn hub(host: &Fake) -> Arc<RemoteCards> {
    let hub = RemoteCards::new(NonZeroUsize::new(1000).unwrap());
    *host.remote.lock().unwrap() = Some(hub.clone());
    hub
}

/// The machine's cards (or none) then its caught_up, as one batch.
fn sync(feed: &mut Feed, cards: &[(&str, u64)], top: u64) {
    feed.apply(|p| {
        let mut out = Vec::new();
        for (id, seq) in cards {
            out.extend(p.changed(card(id, *seq)));
        }
        out.extend(p.caught_up(Epoch::new("remote-1"), top));
        (out, ())
    });
}

fn change(feed: &mut Feed, id: &str, remote_seq: u64) {
    feed.apply(|p| (p.changed(card(id, remote_seq)), ()));
}

/// Frames up to and including the next cards_caught_up (5 s for the whole phase); pings are
/// answered and skipped ([crate::ws::test_ping]).
async fn until_caught_up(ws: &mut Socket) -> Vec<Value> {
    let mut frames = Vec::new();
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("a frame within 5 s")
            .unwrap()
            .unwrap();
        let frame: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
        if test_ping::answered_ping(ws, &frame).await {
            continue;
        }
        let done = frame["type"] == "cards_caught_up";
        frames.push(frame);
        if done {
            return frames;
        }
    }
}

/// One line per frame: type, machine, card or thread id, cardSeq.
fn short(frames: &[Value]) -> Vec<String> {
    frames
        .iter()
        .map(|f| {
            let machine = f["machine"]["nodeId"]
                .as_str()
                .or(f["card"]["machine"]["nodeId"].as_str())
                .unwrap_or("local");
            match f["type"].as_str().unwrap() {
                "card_changed" => format!("+{machine}/{}@{}", f["card"]["id"].as_str().unwrap(), f["card"]["cardSeq"]),
                "card_removed" => format!("-{machine}/{}@{}", f["threadId"].as_str().unwrap(), f["cardSeq"]),
                "cards_reset" => format!("reset {machine} {}", f["reason"].as_str().unwrap()),
                other => other.to_owned(),
            }
        })
        .collect()
}

/// Condition 5: a subscription without includeRemote gets exactly today's frames, hub or not, and no remote card
/// ever reaches it.
#[tokio::test]
async fn a_subscription_without_include_remote_is_unchanged_frame_for_frame() {
    let (_dir, host, url) = setup().await;
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
    let before = until_caught_up(&mut ws).await;
    let hub = hub(&host);
    let mut m1 = hub.attach(machine("m1")).unwrap();
    sync(&mut m1, &[("x", 1)], 1);
    let mut again = connect(&url).await;
    write(&mut again, json!({"type":"subscribe_cards","subId":"c"})).await;
    assert_eq!(until_caught_up(&mut again).await, before, "byte for byte the same frames");
    change(&mut m1, "x", 2);
    let base: ThreadCard = serde_json::from_value(before[0]["card"].clone()).unwrap();
    let mut next = base.clone();
    next.card_seq += 1;
    next.title = "local".into();
    host.cards.send(CardUpdate::Changed(Arc::new(next))).unwrap();
    let got = read(&mut again).await;
    assert_eq!((got["card"]["title"].as_str(), got["card"].get("machine")), (Some("local"), None), "{got}");
}

/// A cursorless includeRemote subscription gets the local cards, every machine's cards (tagged with their
/// machine and numbered by the host), then one cards_caught_up with the whole cursor sorted by node id.
#[tokio::test]
async fn include_remote_gets_every_machine_then_one_caught_up_with_the_whole_cursor() {
    let (_dir, host, url) = setup().await;
    let hub = hub(&host);
    let mut b = hub.attach(machine("b")).unwrap();
    let mut a = hub.attach(machine("a")).unwrap();
    sync(&mut a, &[("x", 10), ("y", 11)], 11);
    sync(&mut b, &[("x", 5)], 5);
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c","includeRemote":true})).await;
    let frames = until_caught_up(&mut ws).await;
    assert_eq!(short(&frames), ["+local/t@1", "+a/x@1", "+a/y@2", "+b/x@1", "cards_caught_up"]);
    let cursor = &frames[4]["cursor"];
    assert_eq!(cursor["cardSeq"], host.store.cards_after(None).cursor.card_seq);
    let remotes: Vec<(String, u64)> = cursor["remotes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["nodeId"].as_str().unwrap().to_owned(), r["cardSeq"].as_u64().unwrap()))
        .collect();
    assert_eq!(remotes, [("a".to_owned(), 2), ("b".to_owned(), 1)]);
}

/// Condition 3: each machine's changes reach the subscriber in that machine's seq order, two machines
/// interleaving; a removal carries its machine.
#[tokio::test]
async fn each_machine_keeps_its_order_while_two_machines_interleave() {
    let (_dir, host, url) = setup().await;
    let hub = hub(&host);
    let mut a = hub.attach(machine("a")).unwrap();
    let mut b = hub.attach(machine("b")).unwrap();
    sync(&mut a, &[], 0);
    sync(&mut b, &[], 0);
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c","includeRemote":true})).await;
    until_caught_up(&mut ws).await;
    for i in 1..=20u64 {
        change(&mut a, &format!("t{}", i % 3), i);
        change(&mut b, &format!("t{}", i % 2), i);
    }
    b.apply(|p| (p.removed(ThreadId::from("t0"), 21), ()));
    let mut per: HashMap<String, Vec<u64>> = HashMap::new();
    let mut removed = None;
    for _ in 0..41 {
        let f = read(&mut ws).await;
        let node = f["machine"]["nodeId"].as_str().or(f["card"]["machine"]["nodeId"].as_str()).unwrap().to_owned();
        let seq = f["cardSeq"].as_u64().or(f["card"]["cardSeq"].as_u64()).unwrap();
        if f["type"] == "card_removed" {
            removed = Some((node.clone(), f["threadId"].clone()));
        }
        per.entry(node).or_default().push(seq);
    }
    assert_eq!(per["a"], (1..=20).collect::<Vec<_>>());
    assert_eq!(per["b"], (1..=21).collect::<Vec<_>>());
    assert_eq!(removed, Some(("b".to_owned(), json!("t0"))));
}

/// Resubscribing with a cursor: only what changed after each machine's entry; an entry from another generation
/// gets that machine's scoped reset first and its cards, and the local cards are untouched (no reset).
#[tokio::test]
async fn a_cursor_catches_each_machine_up_and_resets_only_an_unservable_one() {
    let (_dir, host, url) = setup().await;
    let hub = hub(&host);
    let mut a = hub.attach(machine("a")).unwrap();
    let mut b = hub.attach(machine("b")).unwrap();
    sync(&mut a, &[("x", 1), ("y", 2)], 2);
    sync(&mut b, &[("z", 1)], 1);
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c","includeRemote":true})).await;
    let mut cursor = until_caught_up(&mut ws).await.pop().unwrap()["cursor"].clone();
    change(&mut a, "y", 3);
    let mut again = connect(&url).await;
    write(&mut again, json!({"type":"subscribe_cards","subId":"c","includeRemote":true,"after":cursor.clone()})).await;
    assert_eq!(short(&until_caught_up(&mut again).await), ["+a/y@3", "cards_caught_up"]);
    let mut c = hub.attach(machine("c")).unwrap();
    sync(&mut c, &[("w", 1)], 1);
    cursor["remotes"][1]["epoch"] = json!("a generation before a host restart");
    let mut third = connect(&url).await;
    write(&mut third, json!({"type":"subscribe_cards","subId":"c","includeRemote":true,"after":cursor})).await;
    assert_eq!(
        short(&until_caught_up(&mut third).await),
        [
            "+a/y@3",
            "reset b epoch_changed",
            "+b/z@1",
            "reset c epoch_changed",
            "+c/w@1",
            "cards_caught_up"
        ],
        "a machine without an entry in the cursor gets its reset first too (lane C (b))"
    );
}

/// Condition 2: local cards never wait; the first cards_caught_up waits for a reachable machine that has not
/// synced, and goes out once it has.
#[tokio::test]
async fn the_first_caught_up_waits_for_a_slow_machine_but_local_cards_do_not() {
    let (_dir, host, url) = setup_wait(NEVER).await;
    let hub = hub(&host);
    let mut slow = hub.attach(machine("slow")).unwrap();
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c","includeRemote":true})).await;
    assert_eq!(short(&[read(&mut ws).await]), ["+local/t@1"], "local cards at once");
    sync(&mut slow, &[("x", 1)], 1);
    let frames = until_caught_up(&mut ws).await;
    assert_eq!(short(&frames), ["+slow/x@1", "cards_caught_up"]);
    assert_eq!(frames[1]["cursor"]["remotes"][0]["cardSeq"], 1);
}

/// A caught_up dropped on an overflowing queue must not become the client's cursor: the slow machine's card queued
/// before it is dropped too, and a recovery from that cursor would skip it (the card would never reach the client).
/// The subscription is marked behind before the machine syncs, so both its card and the caught_up are dropped; the
/// recovery answer must send them (lane C flake report on the test above, reproduced 4/200 under load).
#[tokio::test]
async fn a_caught_up_dropped_on_the_queue_does_not_skip_the_cards_before_it() {
    let (_dir, host, url) = setup_wait(NEVER).await;
    let hub = hub(&host);
    let mut slow = hub.attach(machine("slow")).unwrap();
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c","includeRemote":true})).await;
    assert_eq!(short(&[read(&mut ws).await]), ["+local/t@1"]);
    assert_eq!(host.overflow.trigger(), 1);
    sync(&mut slow, &[("x", 1)], 1);
    let frames = until_caught_up(&mut ws).await;
    assert_eq!(short(&frames), ["+local/t@1", "+slow/x@1", "cards_caught_up"]);
    assert_eq!(frames[2]["cursor"]["remotes"][0]["cardSeq"], 1);
}

/// Condition 2: a machine that never syncs holds the first cards_caught_up for the host's wait and no longer (in
/// production FIRST_REMOTE_CAUGHT_UP_WAIT, 2 s); one that goes unreachable stops the wait at once.
#[tokio::test]
async fn a_machine_that_never_syncs_holds_the_first_caught_up_two_seconds_at_most() {
    let wait = Duration::from_millis(800);
    let (_dir, host, url) = setup_wait(wait).await;
    let hub = hub(&host);
    let _never = hub.attach(machine("never")).unwrap();
    let started = Instant::now();
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c","includeRemote":true})).await;
    let frames = until_caught_up(&mut ws).await;
    let waited = started.elapsed();
    assert_eq!(short(&frames), ["+local/t@1", "cards_caught_up"]);
    assert!(waited >= wait, "{waited:?}");
    assert!(waited < wait + Duration::from_secs(10), "bounded: {waited:?}");
    assert_eq!(frames[1]["cursor"]["remotes"][0]["cardSeq"], 0, "counted with what the host holds of it");

    // a host that would wait "forever": an unreachable machine ends the wait at once
    let (_dir2, host2, url2) = setup_wait(NEVER).await;
    let hub2 = self::hub(&host2);
    let mut down = hub2.attach(machine("down")).unwrap();
    let mut again = connect(&url2).await;
    write(&mut again, json!({"type":"subscribe_cards","subId":"c2","includeRemote":true})).await;
    assert_eq!(short(&[read(&mut again).await]), ["+local/t@1"]);
    let started = Instant::now();
    down.set_reachable(false);
    let frames = until_caught_up(&mut again).await;
    assert_eq!(short(&frames), ["cards_caught_up"]);
    assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
}

/// A machine leaving: one scoped reset and no card of it after; condition 7: a rejoin under a new generation
/// starts from nothing, so its first cards are not judged against the old seqs.
#[tokio::test]
async fn a_machine_that_leaves_is_one_scoped_reset_and_a_rejoin_starts_over() {
    let (_dir, host, url) = setup().await;
    let hub = hub(&host);
    let mut a = hub.attach(machine("a")).unwrap();
    sync(&mut a, &[("x", 1), ("y", 2), ("z", 3)], 3);
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c","includeRemote":true})).await;
    until_caught_up(&mut ws).await;
    drop(a);
    // the reset, then a caught_up whose cursor has no entry for it (lane C (a))
    let frames = until_caught_up(&mut ws).await;
    assert_eq!(short(&frames), ["reset a thread_missing", "cards_caught_up"]);
    assert!(frames[1]["cursor"].get("remotes").is_none(), "{}", frames[1]);
    let mut a = hub.attach(machine("a")).unwrap();
    sync(&mut a, &[("x", 9)], 9);
    // the client holds a cursor without an entry for the new generation: reset, cards, caught_up (lane C (b))
    let frames = until_caught_up(&mut ws).await;
    assert_eq!(
        short(&frames),
        ["reset a epoch_changed", "+a/x@1", "cards_caught_up"],
        "a rejoin starts from nothing"
    );
    assert_eq!(frames[2]["cursor"]["remotes"][0]["cardSeq"], 1);
}

/// Condition 4: a client that lags only on the remote source catches up in place from its cursor: that
/// machine's changed cards at their latest state, no reset, nothing local.
#[tokio::test]
async fn lagging_on_the_remote_source_catches_up_in_place() {
    let (_dir, host, url) = setup().await;
    let hub = hub(&host);
    let mut a = hub.attach(machine("a")).unwrap();
    sync(&mut a, &[("x", 1), ("y", 2)], 2);
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c","includeRemote":true})).await;
    until_caught_up(&mut ws).await;
    // More events than the broadcast holds, published without yielding: the subscription's receiver lags.
    let n = goat2_mesh::remote::REMOTE_EVENTS_CAPACITY as u64 + 50;
    for i in 0..n {
        change(&mut a, if i % 2 == 0 { "x" } else { "y" }, 3 + i);
    }
    let frames = until_caught_up(&mut ws).await;
    let s = short(&frames);
    assert!(!s.iter().any(|f| f.starts_with("reset")), "{s:?}");
    assert!(!s.iter().any(|f| f.contains("local")), "{s:?}");
    // the catch-up holds each thread once, at its latest seq
    let tail: Vec<&String> = s.iter().rev().take(3).collect();
    assert_eq!(tail[0], "cards_caught_up");
    let top = 2 + n;
    let mut last_two = vec![tail[1].clone(), tail[2].clone()];
    last_two.sort();
    assert_eq!(last_two, [format!("+a/x@{}", top - 1), format!("+a/y@{top}")]);
    assert_eq!(frames.last().unwrap()["cursor"]["remotes"][0]["cardSeq"], top);
}

/// Lane E P2 on 24168a6ca0: after local churn, a lag on the remote source alone re-answers only the remote side:
/// no local card goes out again, and the caught_up keeps the local cursor.
#[tokio::test]
async fn a_remote_only_lag_sends_no_local_card_again() {
    let (_dir, host, url) = setup().await;
    let hub = hub(&host);
    let mut a = hub.attach(machine("a")).unwrap();
    sync(&mut a, &[("x", 1)], 1);
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c","includeRemote":true})).await;
    let first = until_caught_up(&mut ws).await.pop().unwrap();
    // local churn after the caught_up: stored and delivered live, so a full re-answer would send it again
    for title in ["one", "two", "three"] {
        let result = host
            .store
            .append(
                &ThreadId::from("t"),
                vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                    title: Some(title.into()),
                    ..Default::default()
                }))],
            )
            .unwrap();
        host.cards
            .send(CardUpdate::Changed(Arc::new(result.card)))
            .unwrap();
        assert_eq!(read(&mut ws).await["card"]["title"], title);
    }
    let n = goat2_mesh::remote::REMOTE_EVENTS_CAPACITY as u64 + 50;
    for i in 0..n {
        change(&mut a, "x", 2 + i);
    }
    let frames = until_caught_up(&mut ws).await;
    assert_eq!(short(&frames), [format!("+a/x@{}", n + 1), "cards_caught_up".to_owned()]);
    assert_eq!(frames[1]["cursor"]["cardSeq"], first["cursor"]["cardSeq"], "the local cursor is unchanged");
}

/// Review of 25fac5f8ee1, P1: live changes delivered after the caught_up, then a lag on the remote source alone: the
/// catch-up starts from what was already sent of the machine, so nothing is sent twice, the machine's seq never
/// goes back, and there is no reset.
#[tokio::test]
async fn a_remote_lag_after_live_changes_resends_nothing_and_never_goes_back() {
    let (_dir, host, url) = setup().await;
    let hub = hub(&host);
    let mut a = hub.attach(machine("a")).unwrap();
    sync(&mut a, &[("w", 1)], 1);
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c","includeRemote":true})).await;
    until_caught_up(&mut ws).await;
    change(&mut a, "x", 2);
    change(&mut a, "y", 3);
    assert_eq!(short(&[read(&mut ws).await, read(&mut ws).await]), ["+a/x@2", "+a/y@3"]);
    let n = goat2_mesh::remote::REMOTE_EVENTS_CAPACITY as u64 + 50;
    for i in 0..n {
        change(&mut a, "z", 4 + i);
    }
    let frames = until_caught_up(&mut ws).await;
    assert_eq!(short(&frames), [format!("+a/z@{}", n + 3), "cards_caught_up".to_owned()]);
    assert_eq!(frames[1]["cursor"]["remotes"][0]["cardSeq"], n + 3);
}

/// Reviews of 25fac5f8ee1 (P2 2) and e13fc1e2575 (P2 3): a machine that leaves and rejoins (a new generation)
/// before a cursorless subscription's first caught_up starts over right after it: one reset (the old generation's
/// cards go), its current cards, a caught_up; never a reset that wipes cards it does not send again.
#[tokio::test]
async fn a_machine_that_leaves_and_rejoins_before_the_first_caught_up_gets_no_stale_reset() {
    let (_dir, host, url) = setup_wait(NEVER).await;
    let hub = hub(&host);
    let mut slow = hub.attach(machine("slow")).unwrap();
    let mut a = hub.attach(machine("a")).unwrap();
    sync(&mut a, &[("x", 1)], 1);
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c","includeRemote":true})).await;
    assert_eq!(short(&[read(&mut ws).await, read(&mut ws).await]), ["+local/t@1", "+a/x@1"]);
    drop(a);
    let mut a = hub.attach(machine("a")).unwrap();
    sync(&mut a, &[("y", 1)], 1);
    assert_eq!(short(&[read(&mut ws).await]), ["+a/y@1"]);
    sync(&mut slow, &[], 0);
    let first = until_caught_up(&mut ws).await;
    assert_eq!(short(&first), ["cards_caught_up"]);
    // the machine about to start over has no entry yet: a socket drop here still gets its reset first on reconnect
    // (review of 3ba00cf9701, P2 1)
    let nodes: Vec<&str> = first[0]["cursor"]["remotes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["nodeId"].as_str().unwrap())
        .collect();
    assert_eq!(nodes, ["slow"]);
    let frames = until_caught_up(&mut ws).await;
    assert_eq!(short(&frames), ["reset a epoch_changed", "+a/y@1", "cards_caught_up"]);
    let nodes: Vec<&str> = frames[2]["cursor"]["remotes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["nodeId"].as_str().unwrap())
        .collect();
    assert_eq!(nodes, ["a", "slow"]);
    change(&mut a, "y", 2);
    assert_eq!(short(&[read(&mut ws).await]), ["+a/y@2"]);
}

/// The test-only overflow trigger (R-D S10, lane D mesh-30): a marked subscription drops its next frame and catches
/// up in place from its cursor, with no reset.
#[tokio::test]
async fn the_debug_overflow_trigger_makes_a_subscription_catch_up_in_place() {
    let (_dir, host, url) = setup().await;
    let hub = hub(&host);
    let mut a = hub.attach(machine("a")).unwrap();
    sync(&mut a, &[("x", 1)], 1);
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c","includeRemote":true})).await;
    until_caught_up(&mut ws).await;
    assert_eq!(host.overflow.trigger(), 1, "this host's own subscription only");
    change(&mut a, "x", 2);
    assert_eq!(short(&until_caught_up(&mut ws).await), ["+a/x@2", "cards_caught_up"]);
}

/// Review of e13fc1e2575, P2 2: a cursorless subscription whose remote receiver lags before its first caught_up
/// catches up from what it was already sent: the removal it missed arrives, nothing is sent twice, and no reset goes
/// out before that first caught_up.
#[tokio::test]
async fn a_lag_before_the_first_caught_up_catches_up_without_repeats_or_ghosts() {
    let (_dir, host, url) = setup_wait(NEVER).await;
    let hub = hub(&host);
    let mut slow = hub.attach(machine("slow")).unwrap();
    let mut a = hub.attach(machine("a")).unwrap();
    sync(&mut a, &[("x", 1), ("y", 2)], 2);
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c","includeRemote":true})).await;
    let first: Vec<Value> = vec![read(&mut ws).await, read(&mut ws).await, read(&mut ws).await];
    assert_eq!(short(&first), ["+local/t@1", "+a/x@1", "+a/y@2"]);
    a.apply(|p| (p.removed(ThreadId::from("x"), 3), ()));
    let n = goat2_mesh::remote::REMOTE_EVENTS_CAPACITY as u64 + 50;
    for i in 0..n {
        change(&mut a, "z", 4 + i);
    }
    sync(&mut slow, &[], 0);
    let frames = until_caught_up(&mut ws).await;
    assert_eq!(
        short(&frames),
        ["-a/x@3".to_owned(), format!("+a/z@{}", n + 3), "cards_caught_up".to_owned()]
    );
}

/// Condition 5 (review of e13fc1e2575, P2 4): includeRemote false is the old path too, frame for frame.
#[tokio::test]
async fn include_remote_false_is_the_old_path() {
    let (_dir, host, url) = setup().await;
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
    let before = until_caught_up(&mut ws).await;
    let hub = hub(&host);
    let mut m1 = hub.attach(machine("m1")).unwrap();
    sync(&mut m1, &[("x", 1)], 1);
    let mut again = connect(&url).await;
    write(&mut again, json!({"type":"subscribe_cards","subId":"c","includeRemote":false})).await;
    assert_eq!(until_caught_up(&mut again).await, before);
}

/// P0-B over the wire: 1,000 policy evictions (the hub detaches the machine, its link reattaches and the machine
/// finishes one more thread) send no cards_reset to an includeRemote subscription, and a new subscription still gets
/// every completed card.
#[tokio::test]
async fn thousand_detach_cycles_send_no_cards_reset_and_keep_every_card() {
    const CYCLES: u64 = 1_000;
    let (_dir, host, url) = setup().await;
    let hub = RemoteCards::new(NonZeroUsize::new(2_000).unwrap());
    *host.remote.lock().unwrap() = Some(hub.clone());
    let mut a = hub.attach(machine("a")).unwrap();
    sync(&mut a, &[], 0);
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c","includeRemote":true})).await;
    until_caught_up(&mut ws).await;
    let mut resets = 0u64;
    for i in 1..=CYCLES {
        assert!(hub.detach("a"));
        drop(a);
        a = hub.attach(machine("a")).unwrap();
        change(&mut a, &format!("done-{i}"), i);
        let want = format!("done-{i}");
        loop {
            let frame = read(&mut ws).await;
            if frame["type"] == "cards_reset" {
                resets += 1;
            }
            if frame["type"] == "card_changed" && frame["card"]["id"] == want.as_str() {
                break;
            }
        }
    }
    assert_eq!(resets, 0, "no spurious cards_reset");
    let mut fresh = connect(&url).await;
    write(&mut fresh, json!({"type":"subscribe_cards","subId":"c","includeRemote":true})).await;
    let frames = until_caught_up(&mut fresh).await;
    let remote = frames
        .iter()
        .filter(|f| f["type"] == "card_changed" && f["card"]["machine"]["nodeId"] == "a")
        .count() as u64;
    assert_eq!(remote, CYCLES, "0 completed cards lost");
    assert!(!short(&frames).iter().any(|f| f.starts_with("reset")));
}
