// 100-machine fleet scale (10,000-20,000 threads + 50-100 concurrent needs_you inbox items)
// contract & benchmark tests over the real WebSocket router.

use super::*;
use crate::ws::phone::{PhoneServices, phone_hello_for};
use std::collections::HashSet;

fn fleet_machine(n: usize) -> MachineRef {
    serde_json::from_value(json!({
        "nodeId": format!("node-{n:03}"),
        "name": format!("Machine {n:03}"),
    }))
    .unwrap()
}

fn fleet_card(m: usize, t: usize, seq: u64, needs_you: bool) -> ThreadCard {
    let mut c: ThreadCard = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    c.id = ThreadId::new(format!("m{m:03}-t{t:04}"));
    c.title = format!("Machine {m:03} thread {t:04}");
    c.kind = ThreadKind::User;
    c.project_id = Some("proj-main".into());
    c.bot_id = None;
    c.parent = None;
    c.children = Default::default();
    c.card_seq = seq;
    // Older threads have earlier timestamps so page order is deterministic across all 20,000 threads.
    let total_secs = (t as u64) * 100 + (m as u64);
    let days = (total_secs / 86_400) % 28 + 1;
    let rem = total_secs % 86_400;
    let hours = rem / 3600;
    let mins = (rem % 3600) / 60;
    let secs = rem % 60;
    let ts = format!("2026-11-{days:02}T{hours:02}:{mins:02}:{secs:02}Z");
    c.updated_at = ts.clone();
    c.last_activity_at = Some(ts.clone());
    if needs_you {
        c.status = goat2_contracts::ThreadStatus::NeedsYou;
        c.needs_you = Some(goat2_contracts::NeedsYou {
            kind: goat2_contracts::RequestKind::Approval,
            summary: format!("Approve task on node-{m:03}"),
            request_id: None,
        });
        c.needs_you_at = Some(ts);
        c.open_asks = 1;
    } else {
        c.status = goat2_contracts::ThreadStatus::Idle;
        c.needs_you = None;
        c.needs_you_at = None;
        c.open_asks = 0;
    }
    c
}

#[tokio::test]
async fn hundred_machines_20k_threads_inbox_completeness_bounded_boot_and_paged_list() {
    let (_dir, host, url) = push_host().await;
    host.serves_inbox
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let _ = host.inbox.send_replace(Ok(Arc::new(
        Vec::<goat2_contracts::DecisionItem>::new().into(),
    )));

    let hub = RemoteCards::new(NonZeroUsize::new(1_500).unwrap());
    *host.remote.lock().unwrap() = Some(hub.clone());

    // 100 machines × 200 threads = 20,000 remote threads + 50 concurrent needs_you items
    // spread across machines #1..#100 (explicitly covering #95 and #100).
    let mut feeds = Vec::with_capacity(100);
    let mut expected_inbox_nodes = HashSet::new();
    for m in 1..=100usize {
        let mut feed = hub.attach(fleet_machine(m)).unwrap();
        let has_ask = (m % 2 == 0 || m == 95) && m != 96;
        if has_ask {
            expected_inbox_nodes.insert(format!("node-{m:03}"));
        }
        feed.apply(|p| {
            let mut out = Vec::new();
            for t in 0..200usize {
                // Put the needs_you item on the OLDEST thread (t == 0) to prove it is never
                // evicted or hidden even behind 199 newer quiet threads on the same machine.
                let needs = has_ask && t == 0;
                out.extend(p.changed(fleet_card(m, t, (t + 1) as u64, needs)));
            }
            out.extend(p.caught_up(Epoch::new(format!("ep-{m:03}")), 200));
            (out, ())
        });
        feeds.push(feed);
    }
    assert_eq!(expected_inbox_nodes.len(), 50);

    let mut ws = connect(&url).await;

    // 1. Dedicated Hub Inbox fan-in across all 100 machines: 50/50 arrive with 0 dropped items.
    write(
        &mut ws,
        json!({"type":"subscribe_inbox","subId":"inbox-100","acceptParts":true}),
    )
    .await;
    let first_inbox = read(&mut ws).await;
    assert_eq!(first_inbox["type"], "inbox");
    let items = first_inbox["items"].as_array().unwrap();
    assert_eq!(
        items.len(),
        50,
        "all 50 remote needs_you items across 100 machines must reach Inbox"
    );
    let got_nodes: HashSet<String> = items
        .iter()
        .map(|item| item["machine"]["nodeId"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(got_nodes, expected_inbox_nodes);
    assert!(got_nodes.contains("node-095"));
    assert!(got_nodes.contains("node-100"));

    // Quiet churn across all 100 machines emits 0 redundant inbox frames on the live WS.
    for (idx, feed) in feeds.iter_mut().enumerate() {
        let m = idx + 1;
        let mut quiet = fleet_card(m, 199, 201, false);
        quiet.title = format!("Machine {m:03} thread 0199 updated");
        feed.apply(|p| (p.changed(quiet), ()));
    }
    let unexpected = tokio::time::timeout(Duration::from_millis(80), ws.next()).await;
    assert!(
        unexpected.is_err(),
        "quiet card churn must emit 0 inbox frames, got: {unexpected:?}"
    );
    write(&mut ws, json!({"type":"unsubscribe","subId":"inbox-100"})).await;

    // 2. Bounded initial shell push: keeps initial cards tiny (10 per project per machine + 50
    //    needs_you + 1 local fixture = 1,051 cards instead of 20,001!).
    let initial = subscribe(
        &mut ws,
        None,
        json!({"type":"subscribe_cards","subId":"live","includeRemote":true,"projectPage":{"kind":"initial"}}),
    )
    .await;
    let initial_cards: Vec<&Value> = initial
        .iter()
        .filter(|(f, _)| f["type"] == "card_changed")
        .map(|(f, _)| &f["card"])
        .collect();
    assert_eq!(
        initial_cards.len(),
        1 + 100 * 10 + 50,
        "initial push must stay bounded (~1,051 vs 20,001 total threads)"
    );
    let initial_needs_you_nodes: HashSet<&str> = initial_cards
        .iter()
        .filter(|c| c["status"] == "needs_you")
        .filter_map(|c| c["machine"]["nodeId"].as_str())
        .collect();
    assert_eq!(initial_needs_you_nodes.len(), 50);

    // 3. Cursor-paged `list` on machine #100 reaches ALL 200/200 threads across 4 pages of 50.
    let mut seen_m100 = HashSet::new();
    let mut cursor: Option<String> = None;
    let mut page_num = 0usize;
    loop {
        page_num += 1;
        let mut req = json!({"kind":"list","nodeId":"node-100","limit":50});
        if let Some(tok) = &cursor {
            req["before"] = json!(tok);
        }
        write(
            &mut ws,
            json!({"type":"subscribe_cards","subId":format!("list-m100-{page_num}"),"includeRemote":true,"projectPage":req}),
        )
        .await;
        let frames = until_type(&mut ws, "card_page").await;
        let card_count = frames
            .iter()
            .filter(|(f, _)| f["type"] == "card_changed")
            .count();
        assert_eq!(card_count, 50, "page {page_num} should carry 50 cards");
        for (f, _) in &frames {
            if f["type"] == "card_changed" {
                assert_eq!(f["card"]["machine"]["nodeId"], "node-100");
                assert!(
                    seen_m100.insert(f["card"]["id"].as_str().unwrap().to_owned()),
                    "duplicate card across list pages"
                );
            }
        }
        let page = &frames.last().unwrap().0["pages"][0];
        assert_eq!(page["totalCount"], 200);
        assert_eq!(page["nodeId"], "node-100");
        assert_eq!(page["remaining"], 200 - page_num * 50);
        cursor = page["before"].as_str().map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(page_num, 4);
    assert_eq!(seen_m100.len(), 200);
    assert!(seen_m100.contains("m100-t0000"));
    assert!(seen_m100.contains("m100-t0199"));

    // 4. Cross-fleet `list` filtered by `status: "needs_you"` reaches all 50 items across 100 machines.
    let mut seen_needs = HashSet::new();
    let mut cursor: Option<String> = None;
    let mut page_num = 0usize;
    loop {
        page_num += 1;
        let mut req = json!({"kind":"list","status":"needs_you","limit":25});
        if let Some(tok) = &cursor {
            req["before"] = json!(tok);
        }
        write(
            &mut ws,
            json!({"type":"subscribe_cards","subId":format!("list-needs-{page_num}"),"includeRemote":true,"projectPage":req}),
        )
        .await;
        let frames = until_type(&mut ws, "card_page").await;
        for (f, _) in &frames {
            if f["type"] == "card_changed" {
                seen_needs.insert((
                    f["card"]["machine"]["nodeId"].as_str().unwrap().to_owned(),
                    f["card"]["id"].as_str().unwrap().to_owned(),
                ));
            }
        }
        let page = &frames.last().unwrap().0["pages"][0];
        assert_eq!(page["totalCount"], 50);
        cursor = page["before"].as_str().map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(page_num, 2);
    assert_eq!(seen_needs.len(), 50);
    assert!(seen_needs.contains(&("node-095".into(), "m095-t0000".into())));
    assert!(seen_needs.contains(&("node-100".into(), "m100-t0000".into())));

    // 5. Cross-fleet `list` + `search` title queries reach oldest thread on machine #100 cleanly.
    write(
        &mut ws,
        json!({"type":"subscribe_cards","subId":"list-q","includeRemote":true,"projectPage":{"kind":"list","query":"Machine 100 thread 0000","limit":10}}),
    )
    .await;
    let list_q = until_type(&mut ws, "card_page").await;
    let list_q_ids: Vec<&str> = list_q
        .iter()
        .filter(|(f, _)| f["type"] == "card_changed")
        .map(|(f, _)| f["card"]["id"].as_str().unwrap())
        .collect();
    assert_eq!(list_q_ids, ["m100-t0000"]);

    write(
        &mut ws,
        json!({"type":"subscribe_cards","subId":"search-m100","includeRemote":true,"projectPage":{"kind":"search","query":"Machine 100 thread 0000"}}),
    )
    .await;
    let search_q = until_type(&mut ws, "card_page").await;
    let search_q_ids: Vec<&str> = search_q
        .iter()
        .filter(|(f, _)| f["type"] == "card_changed")
        .map(|(f, _)| f["card"]["id"].as_str().unwrap())
        .collect();
    assert_eq!(search_q_ids, ["m100-t0000"]);

    // Grab one valid fleet list cursor (includeRemote: true) and one valid search cursor to test
    // strict scope/query cursor binding.
    write(
        &mut ws,
        json!({"type":"subscribe_cards","subId":"list-cursor-seed","includeRemote":true,"projectPage":{"kind":"list","limit":25}}),
    )
    .await;
    let list_seed = until_type(&mut ws, "card_page").await;
    let list_cursor = list_seed.last().unwrap().0["pages"][0]["before"]
        .as_str()
        .expect("list seed cursor")
        .to_owned();

    write(
        &mut ws,
        json!({"type":"subscribe_cards","subId":"search-cursor-seed","includeRemote":true,"projectPage":{"kind":"search","query":"Machine"}}),
    )
    .await;
    let search_seed = until_type(&mut ws, "card_page").await;
    let search_cursor = search_seed.last().unwrap().0["pages"][0]["before"]
        .as_str()
        .expect("search seed cursor")
        .to_owned();

    // 6. Negative contract checks: bad status, bad limit (0, 101, null), remote nodeId without
    //    includeRemote, unknown nodeId, and mismatched list/search cursor scopes all fail with
    //    `bad_frame`.
    for (sub, frame) in [
        (
            "bad-status",
            json!({"type":"subscribe_cards","subId":"bad-status","includeRemote":true,"projectPage":{"kind":"list","status":"bogus"}}),
        ),
        (
            "bad-limit-0",
            json!({"type":"subscribe_cards","subId":"bad-limit-0","includeRemote":true,"projectPage":{"kind":"list","limit":0}}),
        ),
        (
            "bad-limit-big",
            json!({"type":"subscribe_cards","subId":"bad-limit-big","includeRemote":true,"projectPage":{"kind":"list","limit":101}}),
        ),
        (
            "bad-limit-null",
            json!({"type":"subscribe_cards","subId":"bad-limit-null","includeRemote":true,"projectPage":{"kind":"list","limit":null}}),
        ),
        (
            "bad-remote-flag",
            json!({"type":"subscribe_cards","subId":"bad-remote-flag","projectPage":{"kind":"list","nodeId":"node-100"}}),
        ),
        (
            "bad-unknown-node",
            json!({"type":"subscribe_cards","subId":"bad-unknown-node","includeRemote":true,"projectPage":{"kind":"list","nodeId":"node-999"}}),
        ),
        (
            "bad-list-cursor-remote-mismatch",
            json!({"type":"subscribe_cards","subId":"bad-list-cursor-remote-mismatch","includeRemote":false,"projectPage":{"kind":"list","before":list_cursor}}),
        ),
        (
            "bad-list-cursor-status-mismatch",
            json!({"type":"subscribe_cards","subId":"bad-list-cursor-status-mismatch","includeRemote":true,"projectPage":{"kind":"list","status":"needs_you","before":list_cursor}}),
        ),
        (
            "bad-list-cursor-sort-mismatch",
            json!({"type":"subscribe_cards","subId":"bad-list-cursor-sort-mismatch","includeRemote":true,"projectPage":{"kind":"list","sort":"created_at","before":list_cursor}}),
        ),
        (
            "bad-list-cursor-node-mismatch",
            json!({"type":"subscribe_cards","subId":"bad-list-cursor-node-mismatch","includeRemote":true,"projectPage":{"kind":"list","nodeId":"node-100","before":list_cursor}}),
        ),
        (
            "bad-search-cursor-query-mismatch",
            json!({"type":"subscribe_cards","subId":"bad-search-cursor-query-mismatch","includeRemote":true,"projectPage":{"kind":"search","query":"Different","before":search_cursor}}),
        ),
        (
            "bad-search-cursor-remote-mismatch",
            json!({"type":"subscribe_cards","subId":"bad-search-cursor-remote-mismatch","includeRemote":false,"projectPage":{"kind":"search","query":"Machine","before":search_cursor}}),
        ),
    ] {
        write(&mut ws, frame).await;
        let err = read(&mut ws).await;
        assert_eq!(err["type"], "error", "expected error for {sub}: {err}");
        assert_eq!(
            err["code"], "bad_frame",
            "expected bad_frame for {sub}: {err}"
        );
    }
}

#[tokio::test]
async fn fleet_list_and_search_report_omitted_count_when_remote_projection_exceeds_cap() {
    let (_dir, host, url) = push_host().await;
    // Cap 5 on one peer with 8 quiet cards -> 3 cards omitted from Hub mirror.
    let hub = goat2_mesh::remote::RemoteCards::new(std::num::NonZeroUsize::new(5).unwrap());
    let mut feed = hub.attach(fleet_machine(1)).unwrap();
    feed.apply(|p| {
        p.reset(Epoch::new("ep-cap"));
        for t in 0..8usize {
            p.changed(fleet_card(1, t, (t + 1) as u64, false));
        }
        (p.caught_up(Epoch::new("ep-cap"), 8), ())
    });
    *host.remote.lock().unwrap() = Some(hub.clone());

    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_cards","subId":"list-omitted","includeRemote":true,"projectPage":{"kind":"list","nodeId":"node-001","limit":10}}),
    )
    .await;
    let list_frames = until_type(&mut ws, "card_page").await;
    let list_page = &list_frames.last().unwrap().0["pages"][0];
    assert_eq!(list_page["totalCount"], 5);
    assert_eq!(list_page["remaining"], 0);
    assert_eq!(list_page["omittedCount"], 3);

    write(
        &mut ws,
        json!({"type":"subscribe_cards","subId":"search-omitted","includeRemote":true,"projectPage":{"kind":"search","query":"Machine 001"}}),
    )
    .await;
    let search_frames = until_type(&mut ws, "card_page").await;
    let search_page = &search_frames.last().unwrap().0["pages"][0];
    assert_eq!(search_page["omittedCount"], 3);
    assert_eq!(search_page["remaining"], 0);
    assert!(search_page["before"].is_null());

    // Scoped search restricted to local-only or an unrelated machine must NOT leak node-001's omittedCount.
    let mut feed2 = hub.attach(fleet_machine(2)).unwrap();
    feed2.apply(|p| {
        p.reset(Epoch::new("ep-cap-2"));
        p.changed(fleet_card(2, 0, 1, false));
        (p.caught_up(Epoch::new("ep-cap-2"), 1), ())
    });
    write(
        &mut ws,
        json!({"type":"subscribe_cards","subId":"search-scoped-clean","includeRemote":true,"projectPage":{"kind":"search","query":"Machine 002","scopes":[{"nodeId":"node-002","projectId":"proj-main"}]}}),
    )
    .await;
    let scoped_frames = until_type(&mut ws, "card_page").await;
    assert_eq!(
        scoped_frames.last().unwrap().0["pages"]
            .as_array()
            .unwrap()
            .len(),
        0,
        "scoped search on node-002 must not leak node-001 omittedCount"
    );
}

#[tokio::test]
async fn search_cursor_with_200_scopes_stays_compact_and_continues_cleanly() {
    let (_dir, host, url) = push_host().await;
    let hub = goat2_mesh::remote::RemoteCards::with_machine_cap(
        std::num::NonZeroUsize::new(50).unwrap(),
        goat2_mesh::MAX_FLEET_MACHINES,
    );
    let mut _feeds = Vec::new();
    for m in 1..=100usize {
        let mut feed = hub.attach(fleet_machine(m)).unwrap();
        feed.apply(|p| {
            p.reset(Epoch::new(format!("ep-s-{m}")));
            p.changed(fleet_card(m, 0, 1, false));
            (p.caught_up(Epoch::new(format!("ep-s-{m}")), 1), ())
        });
        _feeds.push(feed);
    }
    *host.remote.lock().unwrap() = Some(hub.clone());

    let mut scopes = Vec::with_capacity(200);
    for m in 1..=100usize {
        scopes.push(json!({"nodeId": format!("node-{m:03}"), "projectId": "proj-main"}));
        scopes.push(json!({"nodeId": format!("node-{m:03}"), "projectId": "proj-secondary"}));
    }
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_cards","subId":"s200-1","includeRemote":true,"projectPage":{"kind":"search","query":"Machine","scopes":scopes}}),
    )
    .await;
    let page1 = until_type(&mut ws, "card_page").await;
    let cursor = page1.last().unwrap().0["pages"][0]["before"]
        .as_str()
        .expect("200-scope search cursor")
        .to_owned();
    assert!(
        cursor.len() <= 256,
        "digest-based 200-scope cursor must stay compact (<=256 chars), got {}",
        cursor.len()
    );

    // Continue page 2 using the compact cursor with the exact same 200 scopes.
    write(
        &mut ws,
        json!({"type":"subscribe_cards","subId":"s200-2","includeRemote":true,"projectPage":{"kind":"search","query":"Machine","scopes":scopes,"before":cursor}}),
    )
    .await;
    let page2 = until_type(&mut ws, "card_page").await;
    let p2_cards: usize = page2
        .iter()
        .filter(|(f, _)| f["type"] == "card_changed")
        .count();
    assert_eq!(
        p2_cards, 20,
        "200-scope search continuation must succeed and return page 2"
    );
}

#[tokio::test]
async fn host_status_and_phone_hello_advertise_fleet_thread_pages() {
    let (_dir, host, url) = push_host().await;
    *host.test_host_status.lock().unwrap() = Some(host_status_fixture());
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_host_status","subId":"hs"}),
    )
    .await;
    let status = read_until(&mut ws, |f| f["type"] == "host_status").await;
    assert_eq!(status["type"], "host_status");
    assert_eq!(status["fleetThreadPages"], true);
    assert_eq!(status["archivedPages"], true);
    assert!(status.get("secretIntake").is_none());

    let hello = phone_hello_for(&PhoneServices::default(), true, false);
    assert!(
        hello
            .capabilities
            .iter()
            .any(|c| c == goat2_contracts::FLEET_THREAD_PAGES_CAPABILITY)
    );
    assert!(
        hello
            .capabilities
            .iter()
            .any(|c| c == goat2_contracts::ARCHIVED_PAGES_CAPABILITY)
    );
}
