// The zero-idle cards subscription, group pages and group reads on the UI socket.
use super::*;
use goat2_contracts::ThreadStatus;
use goat2_mesh::remote::{Feed, RemoteCards};
use goat2_mesh::rollups::RollupFrame;
use std::num::NonZeroUsize;

fn news(text: &str) -> LogEvent {
    LogEvent::UserNotified(goat2_contracts::UserNotified {
        work: None,
        stall: None,
        webhook: None,
        run_id: None,
        kind: goat2_contracts::NotifyKind::Result,
        text: text.into(),
        source: None,
    })
}

fn running(run: &str) -> LogEvent {
    LogEvent::RunStarted(goat2_contracts::RunStarted {
        run_id: run.into(),
        input_ids: vec![],
        generation: 1,
        engine_ref: None,
    })
}

fn create(host: &Fake, id: &str, owner: Option<&str>) {
    host.store
        .create(
            &ThreadId::from(id),
            ThreadCreated {
                title: id.into(),
                project_id: Some("p".into()),
                side_chat_of: owner.map(ThreadId::from),
                ..created()
            },
        )
        .unwrap();
}

/// 40 owners with 25 finished, unread children each, and 3 children that run.
fn seed(host: &Fake) {
    for o in 0..40 {
        create(host, &format!("o{o:02}"), None);
    }
    for c in 0..1000 {
        let id = format!("c{c:04}");
        create(host, &id, Some(&format!("o{:02}", c % 40)));
        host.store
            .append(&id.as_str().into(), vec![news("done")])
            .unwrap();
    }
    for r in 0..3 {
        let id = format!("run{r}");
        create(host, &id, Some(&format!("o{r:02}")));
        host.store
            .append(&id.as_str().into(), vec![running("r")])
            .unwrap();
    }
}

fn zero(sub: &str, budget: u32) -> Value {
    json!({"type":"subscribe_cards","subId":sub,"after":null,"includeRemote":true,
        "projectPage":{"kind":"initial","zeroIdleChildren":true,"initialBudget":budget}})
}

fn group_read(sub: &str, page: Value) -> Value {
    json!({"type":"subscribe_cards","subId":sub,"after":null,"includeRemote":true,"projectPage":page})
}

fn card_ids(frames: &[(Value, usize)]) -> Vec<String> {
    frames
        .iter()
        .filter(|(f, _)| f["type"] == "card_changed")
        .map(|(f, _)| f["card"]["id"].as_str().unwrap().to_owned())
        .collect()
}

fn local_rows(frames: &[(Value, usize)]) -> &Value {
    let mut rows = frames
        .iter()
        .filter(|(f, _)| f["type"] == "group_rollups" && f["nodeId"].is_null());
    let (first, _) = rows.next().expect("a group_rollups frame");
    assert!(rows.next().is_none(), "one frame");
    first
}

fn row<'a>(frame: &'a Value, key: &str) -> &'a Value {
    frame["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["groupKey"] == key)
        .unwrap_or_else(|| panic!("no row {key} in {frame}"))
}

/// Frames that arrive within `wait`, none being fine.
async fn within(ws: &mut Socket, wait: Duration) -> Vec<Value> {
    let until = tokio::time::Instant::now() + wait;
    let mut out = Vec::new();
    while let Ok(Some(Ok(msg))) = tokio::time::timeout_at(until, ws.next()).await {
        let Ok(text) = msg.to_text() else { continue };
        let Ok(frame) = serde_json::from_str::<Value>(text) else {
            continue;
        };
        if !test_ping::answered_ping(ws, &frame).await {
            out.push(frame);
        }
    }
    out
}

#[tokio::test]
async fn the_first_answer_holds_active_cards_a_window_and_exact_rows() {
    let (_dir, host, url) = push_host().await;
    seed(&host);
    let mut ws = connect(&url).await;
    let first = subscribe(&mut ws, None, zero("z", 35)).await;
    let ids = card_ids(&first);
    assert!(ids.len() <= 35 + 3, "{} cards", ids.len());
    for r in 0..3 {
        assert!(ids.contains(&format!("run{r}")));
        assert!(
            ids.contains(&format!("o{r:02}")),
            "the owner of an active thread"
        );
    }
    assert!(!ids.iter().any(|id| id.starts_with('c')), "no idle child");
    let tail: Vec<&str> = first[first.len() - 3..]
        .iter()
        .map(|(f, _)| f["type"].as_str().unwrap())
        .collect();
    assert_eq!(tail, ["group_rollups", "card_page", "cards_caught_up"]);

    let rows = local_rows(&first);
    assert_eq!(rows["reset"], true);
    // the fixture host has one thread of its own
    assert_eq!(rows["totals"]["total"], 1000 + 40 + 3 + 1);
    assert_eq!(rows["totals"]["running"], 3);
    assert_eq!(rows["totals"]["unread"], 1000);
    for id in ids.iter().filter(|id| id.starts_with('o')) {
        let n: u32 = id[1..].parse().unwrap();
        let row = row(rows, &format!("thread:{id}"));
        assert_eq!(row["ownerThreadId"], json!(id));
        assert_eq!(row["total"], 25 + u32::from(n < 3));
        assert_eq!(row["unread"], 25);
    }

    // a client that did not ask gets what it always got
    let mut old = connect(&url).await;
    let full = subscribe(
        &mut old,
        None,
        json!({"type":"subscribe_cards","subId":"c"}),
    )
    .await;
    assert_eq!(card_ids(&full).len(), 1044);
    assert!(!types(&full).iter().any(|t| t == "group_rollups"));
    println!(
        "bytes of the first answer: zero-idle {}, all cards {}",
        bytes(&first),
        bytes(&full)
    );
    assert!(bytes(&first) < bytes(&full) / 10);
}

#[tokio::test]
async fn a_group_is_paged_whole_and_its_cards_stay_fresh() {
    let (_dir, host, url) = push_host().await;
    seed(&host);
    let mut ws = connect(&url).await;
    subscribe(&mut ws, None, zero("z", 5)).await;
    let mut seen = Vec::new();
    let mut before = Value::Null;
    for (n, remaining) in [(10, 15), (10, 5), (5, 0)] {
        write(
            &mut ws,
            group_read(
                &format!("g{}", seen.len()),
                json!({"kind":"group","groupKey":"thread:o07","filter":"completed","limit":10,"before":before}),
            ),
        )
        .await;
        let page = until_type(&mut ws, "card_page").await;
        let ids = card_ids(&page);
        assert_eq!(ids.len(), n);
        assert!(
            page.iter()
                .filter(|(f, _)| f["type"] == "card_changed")
                .all(|(f, _)| f["card"]["unread"] == true)
        );
        let end = &page.last().unwrap().0["pages"][0];
        assert_eq!(end["groupKey"], "thread:o07");
        assert_eq!(end["totalCount"], 25);
        assert_eq!(end["remaining"], remaining);
        before = end["before"].clone();
        seen.extend(ids);
    }
    assert!(before.is_null());
    assert_eq!(seen.iter().collect::<HashSet<_>>().len(), 25);

    // a refresh (same cardSeq) of a paged card arrives, one of a card the client never got does not
    let store = host.store();
    let refreshed = |id: &str| CardUpdate::Refreshed(Arc::new(store.card(&id.into()).unwrap()));
    host.cards.send(refreshed("c0001")).unwrap();
    host.cards.send(refreshed(&seen[3])).unwrap();
    let got = until_type(&mut ws, "card_changed").await;
    assert_eq!(card_ids(&got), std::slice::from_ref(&seen[3]));

    // the phones know a thread without any threads under it by this message (side_chats.rs in goat2-client-core)
    for (bad, message) in [
        (
            json!({"kind":"group","groupKey":"thread:nobody","before":null}),
            "there is no such group",
        ),
        (
            json!({"kind":"group","groupKey":"thread:o07","before":"garbage"}),
            "invalid group cursor",
        ),
    ] {
        write(&mut ws, group_read("bad", bad)).await;
        let got = until_type(&mut ws, "error").await;
        let error = &got.last().unwrap().0;
        assert_eq!(error["code"], "bad_frame");
        assert_eq!(error["message"], message);
    }
}

#[tokio::test]
async fn a_group_read_answers_and_sends_one_rows_frame() {
    let (_dir, host, url) = push_host().await;
    seed(&host);
    let mut ws = connect(&url).await;
    let first = subscribe(&mut ws, None, zero("z", 40)).await;
    let rows = local_rows(&first).clone();
    let seen = row(&rows, "thread:o05")["latestSeq"].as_u64().unwrap();
    let late: ThreadId = "c0005".into();
    host.store
        .append(&late, vec![news("after the person looked")])
        .unwrap();
    within(&mut ws, Duration::from_millis(900)).await;

    let mark = |until: u64, epoch: &Value| {
        json!({"type":"mark_group_read","reqId":"m","clientRequestId":format!("k{until}"),
            "groupKey":"thread:o05","untilSeq":until,"epoch":epoch})
    };
    write(&mut ws, mark(seen, &rows["epoch"])).await;
    let got = within(&mut ws, Duration::from_millis(1500)).await;
    let answer = got.iter().find(|f| f["type"] == "command_result").unwrap();
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(answer["value"]["groupRead"]["marked"], 24);
    assert_eq!(answer["value"]["groupRead"]["unread"], 1);
    let frames: Vec<&Value> = got
        .iter()
        .filter(|f| f["type"] == "group_rollups")
        .collect();
    assert_eq!(frames.len(), 1, "{got:?}");
    assert_eq!(frames[0]["rows"].as_array().unwrap().len(), 1);
    assert_eq!(row(frames[0], "thread:o05")["unread"], 1);
    assert!(
        !got.iter().any(|f| f["type"] == "card_changed"),
        "no card of the 24"
    );
    let store = host.store();
    let rollups = store.rollups().unwrap();
    assert_eq!(rollups.unread_of(&[late, "c0045".into()]), [true, false]);

    // another epoch and a sequence nobody was shown change nothing
    for refused in [mark(seen, &json!("gone")), mark(9_000_000, &rows["epoch"])] {
        write(&mut ws, refused).await;
        let got = until_type(&mut ws, "command_result").await;
        let answer = &got.last().unwrap().0;
        assert_eq!(answer["ok"], false);
        assert_eq!(answer["error"]["reason"], "invalid_request");
    }
    assert_eq!(rollups.unread_of(&["c0005".into()]), [true]);
}

#[tokio::test]
async fn requests_that_do_not_fit_together_are_refused() {
    let (_dir, _host, url) = push_host().await;
    let mut ws = connect(&url).await;
    for page in [
        json!({"kind":"initial","initialBudget":35}),
        json!({"kind":"initial","zeroIdleChildren":true,"launchChildren":true}),
        json!({"kind":"initial","zeroIdleChildren":true,"crossMachineLaunchChildren":true}),
        json!({"kind":"initial","zeroIdleChildren":true,"foldDescendants":true}),
        json!({"kind":"initial","zeroIdleChildren":true,"archivedPages":true}),
        json!({"kind":"initial","zeroIdleChildren":true,"foldExternalJobs":true}),
        json!({"kind":"initial","zeroIdleChildren":true,"sort":"created_at"}),
        json!({"kind":"group","groupKey":"thread:o07","nodeId":"elsewhere","before":null}),
    ] {
        write(&mut ws, group_read("bad", page.clone())).await;
        let got = until_type(&mut ws, "error").await;
        assert_eq!(got.last().unwrap().0["code"], "bad_frame", "{page}");
    }
}

#[tokio::test]
async fn an_overflow_starts_over_with_a_bounded_answer() {
    let (_dir, host, url) = push_host().await;
    seed(&host);
    let mut ws = connect(&url).await;
    subscribe(&mut ws, None, zero("z", 10)).await;
    assert_eq!(host.overflow.trigger(), 1);
    host.store
        .append(&"c0003".into(), vec![news("more")])
        .unwrap();
    let card = host.store.card(&"c0003".into()).unwrap();
    host.cards
        .send(CardUpdate::Changed(Arc::new(card)))
        .unwrap();
    let again = until_type(&mut ws, "cards_caught_up").await;
    let at = again
        .iter()
        .position(|(f, _)| f["type"] == "cards_reset")
        .expect("a reset");
    assert!(again[at].0["machine"].is_null());
    let after = &again[at..];
    assert!(card_ids(after).len() <= 13);
    assert_eq!(local_rows(after)["reset"], true);
}

fn remote_card(id: &str, seq: u64, minute: usize, owner: Option<&str>) -> ThreadCard {
    let mut c: ThreadCard = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    c.id = ThreadId::from(id);
    c.card_seq = seq;
    c.parent = None;
    c.launched_by = None;
    c.bot_id = None;
    c.pinned_at = None;
    c.archived_at = None;
    c.needs_you = None;
    c.open_asks = 0;
    c.open_resends = None;
    c.active_run_id = None;
    c.unread = false;
    c.status = ThreadStatus::Idle;
    c.side_chat_of = owner.map(ThreadId::from);
    c.organized_parent_thread_id = None;
    c.last_activity_at = None;
    c.updated_at = format!("2026-12-01T{:02}:{:02}:00Z", minute / 60, minute % 60);
    c
}

fn sync(feed: &mut Feed, cards: Vec<ThreadCard>, top: u64) {
    feed.apply(|p| {
        let mut out = Vec::new();
        for card in cards {
            out.extend(p.changed(card));
        }
        out.extend(p.caught_up(Epoch::new("owner-log"), top));
        (out, ())
    });
}

fn owner_rows(seq: u64, reset: bool, total: u32, unread: u32) -> RollupFrame {
    let counts = goat2_contracts::GroupRollupCounts {
        total,
        unread,
        ..Default::default()
    };
    RollupFrame {
        epoch: Epoch::new("owner-store"),
        seq,
        reset,
        rows: vec![goat2_contracts::GroupRollupSummary {
            group_key: "thread:far".into(),
            kind: goat2_contracts::GroupKind::Thread,
            owner_thread_id: Some("far".into()),
            owner_node_id: None,
            owner_missing: false,
            bot_id: None,
            project_id: None,
            total,
            running: 0,
            needs_you: 0,
            failed_unread: 0,
            unread,
            latest_activity_at: None,
            latest_seq: seq,
        }],
        totals: counts,
        group_count: 1,
        unread_pending: 0,
    }
}

fn machine_rows<'a>(frames: &'a [Value], node: &str) -> Vec<&'a Value> {
    frames
        .iter()
        .filter(|f| f["type"] == "group_rollups" && f["nodeId"] == node)
        .collect()
}

#[tokio::test]
async fn a_linked_machine_shows_its_own_counts_beyond_what_this_host_holds() {
    let (_dir, host, url) = push_host().await;
    let hub = RemoteCards::new(NonZeroUsize::new(100).unwrap());
    *host.remote.lock().unwrap() = Some(hub.clone());
    let mut feed = hub
        .attach(serde_json::from_value(json!({"nodeId":"m1","name":"m1"})).unwrap())
        .unwrap();
    let mut cards = vec![remote_card("far", 1, 900, None)];
    for i in 0..400 {
        cards.push(remote_card(
            &format!("k{i:03}"),
            2 + i as u64,
            i,
            Some("far"),
        ));
    }
    let mut busy = remote_card("busy", 402, 5, Some("far"));
    busy.status = ThreadStatus::Running;
    cards.push(busy);
    sync(&mut feed, cards, 402);
    feed.rollups(vec![owner_rows(7, true, 5_001, 3_000)]);

    let mut ws = connect(&url).await;
    let first: Vec<Value> = subscribe(&mut ws, None, zero("z", 20))
        .await
        .into_iter()
        .map(|(f, _)| f)
        .collect();
    let remote: Vec<&str> = first
        .iter()
        .filter(|f| f["type"] == "card_changed" && f["card"]["machine"]["nodeId"] == "m1")
        .map(|f| f["card"]["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        remote.iter().copied().collect::<HashSet<_>>(),
        HashSet::from(["busy", "far"])
    );
    let rows = machine_rows(&first, "m1");
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (&rows[0]["reset"], &rows[0]["epoch"]),
        (&json!(true), &json!("owner-store"))
    );
    assert_eq!(rows[0]["totals"]["total"], 5_001);
    assert_eq!(row(rows[0], "thread:far")["unread"], 3_000);
    assert!(rows[0]["omittedCount"].is_null());

    // its next counts come as a change, not a reset
    feed.rollups(vec![owner_rows(8, false, 5_002, 0)]);
    let got = within(&mut ws, Duration::from_millis(1200)).await;
    let rows = machine_rows(&got, "m1");
    assert_eq!(rows.len(), 1, "{got:?}");
    assert!(rows[0]["reset"].is_null());
    assert_eq!(row(rows[0], "thread:far")["total"], 5_002);

    // a card this host drops to stay under its cap is no removal, a deleted one is
    feed.apply(|p| {
        let mut out = Vec::new();
        for i in 0..150u64 {
            out.extend(p.changed(remote_card(
                &format!("n{i:03}"),
                500 + i,
                1000 + i as usize % 60,
                Some("far"),
            )));
        }
        (out, ())
    });
    feed.apply(|p| (p.removed("busy".into(), 900), ()));
    let got = within(&mut ws, Duration::from_millis(800)).await;
    let gone: Vec<&str> = got
        .iter()
        .filter(|f| f["type"] == "card_removed")
        .map(|f| f["threadId"].as_str().unwrap())
        .collect();
    assert_eq!(gone, ["busy"], "{got:?}");
    assert!(
        !got.iter().any(|f| f["type"] == "card_changed"),
        "no idle child: {got:?}"
    );

    // offline: the last counts, marked
    feed.set_reachable(false);
    let got = within(&mut ws, Duration::from_millis(1200)).await;
    let rows = machine_rows(&got, "m1");
    assert_eq!(rows.len(), 1, "{got:?}");
    assert_eq!(rows[0]["stale"], true);

    drop(feed);
    let got = within(&mut ws, Duration::from_millis(500)).await;
    assert!(
        got.iter()
            .any(|f| f["type"] == "cards_reset" && f["machine"]["nodeId"] == "m1"),
        "{got:?}"
    );
}

#[tokio::test]
async fn an_older_machine_is_counted_from_its_held_cards_and_says_what_is_missing() {
    let (_dir, host, url) = push_host().await;
    let hub = RemoteCards::new(NonZeroUsize::new(100).unwrap());
    *host.remote.lock().unwrap() = Some(hub.clone());
    let mut ws = connect(&url).await;
    subscribe(&mut ws, None, zero("z", 20)).await;
    // it joins after the first answer
    let mut feed = hub
        .attach(serde_json::from_value(json!({"nodeId":"old","name":"old"})).unwrap())
        .unwrap();
    let cards = (0..130)
        .map(|i| remote_card(&format!("k{i:03}"), 1 + i as u64, i, Some("far")))
        .collect();
    sync(&mut feed, cards, 130);
    let got = within(&mut ws, Duration::from_millis(1200)).await;
    let order: Vec<&str> = got.iter().map(|f| f["type"].as_str().unwrap()).collect();
    let reset = order
        .iter()
        .position(|t| *t == "cards_reset")
        .expect("its reset first");
    let rows_at = order
        .iter()
        .position(|t| *t == "group_rollups")
        .expect("its rows");
    assert!(reset < rows_at, "{order:?}");
    let rows = machine_rows(&got, "old");
    assert_eq!(rows[0]["reset"], true);
    assert_eq!(rows[0]["omittedCount"], 30);
    assert_eq!(row(rows[0], "thread:far")["total"], 100);
    assert!(!got.iter().any(|f| f["type"] == "card_changed"));
}

#[tokio::test]
async fn counts_of_an_older_machine_never_go_back_in_number() {
    let (_dir, host, url) = push_host().await;
    let hub = RemoteCards::new(NonZeroUsize::new(100).unwrap());
    *host.remote.lock().unwrap() = Some(hub.clone());
    let mut feed = hub
        .attach(serde_json::from_value(json!({"nodeId":"old","name":"old"})).unwrap())
        .unwrap();
    let mut cards = vec![remote_card("far", 1, 900, None)];
    for i in 0..10u64 {
        cards.push(remote_card(
            &format!("k{i}"),
            2 + i,
            i as usize,
            Some("far"),
        ));
    }
    sync(&mut feed, cards, 11);
    let mut ws = connect(&url).await;
    let first: Vec<Value> = subscribe(&mut ws, None, zero("z", 20))
        .await
        .into_iter()
        .map(|(f, _)| f)
        .collect();
    let rows = machine_rows(&first, "old");
    assert_eq!(row(rows[0], "thread:far")["total"], 10);
    let before = rows[0]["seq"].as_u64().unwrap();

    // phones ignore a frame whose seq is below the last one
    feed.apply(|p| {
        let mut out = p.removed("k1".into(), 20);
        out.extend(p.removed("k2".into(), 21));
        (out, ())
    });
    let got = within(&mut ws, Duration::from_millis(1200)).await;
    let rows = machine_rows(&got, "old");
    let last = rows.last().expect("new counts");
    assert_eq!(row(last, "thread:far")["total"], 8);
    assert!(last["seq"].as_u64().unwrap() >= before, "{last}");
}

#[tokio::test]
async fn only_threads_the_client_was_sent_are_told_as_removed() {
    let (_dir, host, url) = push_host().await;
    seed(&host);
    let mut ws = connect(&url).await;
    let first = subscribe(&mut ws, None, zero("z", 5)).await;
    let sent = card_ids(&first);
    assert!(sent.contains(&"run1".to_owned()) && !sent.contains(&"c0001".to_owned()));
    let top = host.store.cards().iter().map(|c| c.card_seq).max().unwrap();
    for (n, id) in ["c0001", "run1"].into_iter().enumerate() {
        host.cards
            .send(CardUpdate::Removed {
                thread_id: id.into(),
                card_seq: top + 1 + n as u64,
            })
            .unwrap();
    }
    let got = until_type(&mut ws, "card_removed").await;
    assert_eq!(got.last().unwrap().0["threadId"], "run1", "{got:?}");
}

#[tokio::test]
async fn cards_refreshed_together_reach_a_client_that_was_sent_them() {
    let (_dir, host, url) = push_host().await;
    seed(&host);
    let mut ws = connect(&url).await;
    let first = subscribe(&mut ws, None, zero("z", 5)).await;
    let sent = card_ids(&first);
    let (a, b) = ("run0".to_owned(), "run2".to_owned());
    assert!(sent.contains(&a) && sent.contains(&b) && !sent.contains(&"c0001".to_owned()));
    // mark_read_many publishes all of its cards in one update
    let store = host.store();
    let card = |id: &str| Arc::new(store.card(&id.into()).unwrap());
    host.cards
        .send(CardUpdate::RefreshedMany(
            vec![card(&a), card("c0001"), card(&b)].into(),
        ))
        .unwrap();
    let mut got = card_ids(&until_type(&mut ws, "card_changed").await);
    got.extend(card_ids(&until_type(&mut ws, "card_changed").await));
    assert_eq!(got, [a, b]);
}
