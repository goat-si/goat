use super::*;

fn seed_project(host: &Fake, project: &str, count: usize) {
    for i in 0..count {
        let id = format!("{project}-{i:04}");
        host.store
            .create(
                &ThreadId::from(id.clone()),
                ThreadCreated {
                    title: id,
                    project_id: Some(project.into()),
                    ..created()
                },
            )
            .unwrap();
    }
}

#[tokio::test]
async fn project_page_bounds_thousand_card_bootstrap() {
    let (_dir, host, url) = push_host().await;
    seed_project(&host, "p", 1000);
    let measure = |frames: &[(Value, usize)]| {
        (
            frames
                .iter()
                .filter(|(f, _)| f["type"] == "card_changed" && f["card"]["projectId"] == "p")
                .count(),
            bytes(frames),
        )
    };
    let mut legacy = connect(&url).await;
    let full = subscribe(
        &mut legacy,
        None,
        json!({"type":"subscribe_cards","subId":"c"}),
    )
    .await;
    let mut ws = connect(&url).await;
    let first = subscribe(
        &mut ws,
        None,
        json!({"type":"subscribe_cards","subId":"c","projectPage":{"kind":"initial"}}),
    )
    .await;
    eprintln!(
        "project cards (count, JSON bytes) legacy {:?}, initial {:?}",
        measure(&full),
        measure(&first)
    );
    assert_eq!(measure(&full).0, 1000);
    assert!(!types(&full).iter().any(|t| t == "card_page"));
    assert_eq!(measure(&first).0, 10);
    assert!(bytes(&first) < bytes(&full) / 50);
    assert!(first.iter().any(|(f, _)| f["card"]["id"] == "t"));
    let ack = &first[first.len() - 2].0;
    assert_eq!(ack["type"], "card_page");
    assert_eq!(ack["pages"][0]["projectId"], "p");
    assert_eq!(ack["pages"][0]["totalCount"], 1000);
    assert_eq!(ack["pages"][0]["remaining"], 990);
    assert!(ack["pages"][0]["before"].is_string());
}

fn initial_request() -> Value {
    json!({"type":"subscribe_cards","subId":"live","includeRemote":true,"projectPage":{"kind":"initial"}})
}

fn ids(frames: &[(Value, usize)]) -> Vec<String> {
    frames
        .iter()
        .filter_map(|(frame, _)| frame["card"]["id"].as_str().map(str::to_owned))
        .collect()
}

fn metadata(frames: &[(Value, usize)]) -> &Value {
    let (ack, _) = &frames[frames.len() - 2];
    assert_eq!(ack["type"], "card_page");
    assert_eq!(frames.last().unwrap().0["type"], "cards_caught_up");
    ack
}

async fn terminal_read(ws: &mut Socket, sub: &str, request: Value) -> Vec<(Value, usize)> {
    write(
        ws,
        json!({"type":"subscribe_cards","subId":sub,"includeRemote":true,"projectPage":request}),
    )
    .await;
    let frames = until_type(ws, "card_page").await;
    assert!(frames.iter().all(|(f, _)| f["subId"] == sub));
    assert!(
        frames[..frames.len() - 1]
            .iter()
            .all(|(f, _)| f["type"] == "card_changed")
    );
    assert!(frames.len() <= 21);
    frames
}

#[tokio::test]
async fn project_pages_are_terminal_disjoint_and_reset_only_on_replacement() {
    let (_dir, host, url) = push_host().await;
    seed_project(&host, "p", 34);
    seed_project(&host, "q", 11);
    let mut ws = connect(&url).await;
    let initial = subscribe(&mut ws, None, initial_request()).await;
    let pages = &metadata(&initial)["pages"];
    assert_eq!(pages[0]["remaining"], 24);
    assert_eq!(pages[1]["remaining"], 1);
    let mut seen: HashSet<_> = ids(&initial)
        .into_iter()
        .filter(|id| id.starts_with("p-"))
        .collect();
    assert_eq!(seen.len(), 10);
    let hidden = (0..34)
        .map(|i| format!("p-{i:04}"))
        .find(|id| !seen.contains(id))
        .unwrap();
    let lookup = terminal_read(
        &mut ws,
        "lookup",
        json!({"kind":"lookup","threadIds":[hidden,hidden,"missing"]}),
    )
    .await;
    assert_eq!(ids(&lookup), std::slice::from_ref(&hidden));
    assert_eq!(lookup.last().unwrap().0["pages"], json!([]));
    let search = terminal_read(&mut ws, "search", json!({"kind":"search","query":"P-"})).await;
    assert_eq!(ids(&search).len(), 20);
    let title_page = &search.last().unwrap().0["pages"][0];
    assert!(title_page["projectId"].is_null());
    assert_eq!(title_page["remaining"], 14);
    assert!(title_page["before"].is_string());
    let mut token = pages[0]["before"].clone();
    for (sub, count, remaining) in [("next", 20, 4), ("last", 4, 0)] {
        let frames = terminal_read(
            &mut ws,
            sub,
            json!({"kind":"next","projectId":"p","before":token}),
        )
        .await;
        assert_eq!(ids(&frames).len(), count);
        for id in ids(&frames) {
            assert!(id.starts_with("p-") && seen.insert(id));
        }
        let page = &frames.last().unwrap().0["pages"][0];
        assert_eq!(page["remaining"], remaining);
        assert_eq!(page["totalCount"], 34);
        token = page["before"].clone();
    }
    assert!(token.is_null());
    assert_eq!(seen.len(), 34);
    assert_eq!(host.cards.receiver_count(), 1);
    let refresh = host.store.card(&ThreadId::from(hidden)).unwrap();
    host.cards
        .send(CardUpdate::Refreshed(Arc::new(refresh)))
        .unwrap();
    assert_eq!(read(&mut ws).await["subId"], "live");
    host.store.delete(&"q-0000".into()).unwrap();
    host.cards
        .send(CardUpdate::Reset(ResetReason::ThreadMissing))
        .unwrap();
    let reset = until_type(&mut ws, "cards_caught_up").await;
    assert_eq!(reset[0].0["type"], "cards_reset");
    assert_eq!(ids(&reset).len(), 21);
    assert_eq!(metadata(&reset)["pages"].as_array().unwrap().len(), 1);
    host.cards
        .send(CardUpdate::Reset(ResetReason::ThreadMissing))
        .unwrap();
    assert_eq!(
        types(&until_type(&mut ws, "cards_caught_up").await),
        ["cards_caught_up"]
    );
}

#[tokio::test]
async fn hidden_refresh_promotions_and_actual_changes_reach_the_live_feed() {
    let (_dir, host, url) = push_host().await;
    seed_project(&host, "p", 13);
    let mut ws = connect(&url).await;
    let initial = subscribe(&mut ws, None, initial_request()).await;
    let shown = ids(&initial);
    let hidden: Vec<_> = host
        .store
        .cards()
        .into_iter()
        .filter(|c| !shown.contains(&c.id.0))
        .collect();
    assert_eq!(hidden.len(), 3);
    host.cards
        .send(CardUpdate::Refreshed(Arc::new(hidden[0].clone())))
        .unwrap();
    let mut unread = hidden[1].clone();
    unread.unread = true;
    host.cards
        .send(CardUpdate::Refreshed(Arc::new(unread.clone())))
        .unwrap();
    let promoted = read(&mut ws).await;
    assert_eq!(promoted["card"]["id"], unread.id.0);
    assert_eq!(promoted["card"]["unread"], true);
    unread.unread = false;
    host.cards
        .send(CardUpdate::Refreshed(Arc::new(unread)))
        .unwrap();
    assert_ne!(read(&mut ws).await["card"]["unread"], true);
    host.cards
        .send(CardUpdate::Changed(Arc::new(line(&hidden[2], 100))))
        .unwrap();
    assert_eq!(read(&mut ws).await["card"]["id"], hidden[2].id.0);
}

fn peer_roots(n: usize) -> Vec<ThreadCard> {
    (0..n)
        .map(|i| {
            let mut card = remote_card(&format!("p-{i:04}"), (i + 1) as u64);
            card.kind = ThreadKind::User;
            card.project_id = Some("p".into());
            card.children = Default::default();
            card
        })
        .collect()
}

#[tokio::test]
async fn same_project_and_thread_ids_stay_machine_scoped_through_resets() {
    let (_dir, host, url) = push_host().await;
    seed_project(&host, "p", 14);
    let hub = RemoteCards::new(NonZeroUsize::new(1000).unwrap());
    *host.remote.lock().unwrap() = Some(hub.clone());
    let mut feed = hub.attach(machine("remote")).unwrap();
    sync(&mut feed, &peer_roots(32));
    let mut ws = connect(&url).await;
    let initial = subscribe(&mut ws, None, initial_request()).await;
    let pages = &metadata(&initial)["pages"];
    assert_eq!(pages[0]["remaining"], 4);
    assert_eq!(pages[1]["remaining"], 22);
    assert_eq!(pages[1]["nodeId"], "remote");
    assert_eq!(ids(&initial).len(), 21);
    let lookup = terminal_read(
        &mut ws,
        "lookup",
        json!({"kind":"lookup","threadIds":["p-0001"],"nodeId":"remote"}),
    )
    .await;
    assert_eq!(lookup[0].0["card"]["machine"]["nodeId"], "remote");
    let next = terminal_read(
        &mut ws,
        "next",
        json!({"kind":"next","nodeId":"remote","projectId":"p","before":pages[1]["before"]}),
    )
    .await;
    assert_eq!(
        ids(&next),
        (10..30).map(|i| format!("p-{i:04}")).collect::<Vec<_>>()
    );
    assert!(
        next[..20]
            .iter()
            .all(|(f, _)| f["card"]["machine"]["nodeId"] == "remote")
    );
    assert_eq!(next.last().unwrap().0["pages"][0]["remaining"], 2);
    host.store.delete(&"p-0000".into()).unwrap();
    host.cards
        .send(CardUpdate::Reset(ResetReason::ThreadMissing))
        .unwrap();
    let reset = until_type(&mut ws, "cards_caught_up").await;
    assert_eq!(metadata(&reset)["pages"][1], pages[1]);
    assert_eq!(ids(&reset).len(), 21);
    assert!(hub.forget("remote"));
    let gone = until_type(&mut ws, "cards_caught_up").await;
    assert_eq!(gone[0].0["type"], "cards_reset");
    let mut new_feed = hub.attach(machine("remote")).unwrap();
    sync(&mut new_feed, &peer_roots(45));
    let remote = until_type(&mut ws, "cards_caught_up").await;
    assert_eq!(remote[0].0["type"], "cards_reset");
    assert_eq!(ids(&remote).len(), 10);
    assert_eq!(metadata(&remote)["nodeId"], "remote");
    assert_eq!(metadata(&remote)["pages"][0]["remaining"], 35);
}

#[tokio::test]
async fn malformed_mixed_and_unscoped_pages_are_refused() {
    let (_dir, host, url) = push_host().await;
    seed_project(&host, "p", 12);
    let mut ws = connect(&url).await;
    let first = subscribe(&mut ws, None, initial_request()).await;
    let token = &metadata(&first)["pages"][0]["before"];
    for request in [
        json!({"kind":"next","projectId":"p","before":"invalid"}),
        json!({"kind":"next","projectId":"q","before":token}),
        json!({"kind":"next","projectId":"p","before":token,"sort":"settled"}),
        json!({"kind":"next","projectId":"p","before":null,"nodeId":"remote"}),
        json!({"kind":"lookup","threadIds":["t"],"nodeId":"remote"}),
        json!({"kind":"lookup","threadIds":vec!["t";21]}),
        json!({"kind":"search","query":"a".repeat(257)}),
        json!({"kind":"initial","sort":"other"}),
    ] {
        write(
            &mut ws,
            json!({"type":"subscribe_cards","subId":"bad","projectPage":request}),
        )
        .await;
        assert_eq!(read(&mut ws).await["code"], "bad_frame");
    }
    for (field, value) in [
        ("after", first.last().unwrap().0["cursor"].clone()),
        ("options", json!({"known":{"epoch":"e","cards":[]}})),
    ] {
        let mut request = initial_request();
        request[field] = value;
        write(&mut ws, request).await;
        assert_eq!(read(&mut ws).await["code"], "bad_frame");
    }
    assert_eq!(host.cards.receiver_count(), 1);
}

#[tokio::test]
async fn cold_remote_snapshot_preserves_context_and_distinct_sort_frontiers() {
    let (_dir, host, url) = push_host().await;
    let hub = RemoteCards::new(NonZeroUsize::new(1000).unwrap());
    *host.remote.lock().unwrap() = Some(hub.clone());
    let mut feed = hub.attach(machine("remote")).unwrap();
    feed.set_reachable(true);
    let mut ws = connect(&url).await;
    let mut start = initial_request();
    start["projectPage"]["sort"] = json!("settled");
    write(&mut ws, start).await;
    // The local fixture arriving proves the live subscription is already watching.
    assert_eq!(read(&mut ws).await["card"]["id"], "t");
    let mut cards = peer_roots(30);
    let later = "2026-12-01T00:00:00Z";
    cards[11].settled_at = Some(later.into());
    cards[12].last_activity_at = Some(later.into());
    cards[13].created_at = Some(serde_json::from_value(json!(later)).unwrap());
    cards[14].updated_at = "2026-12-02T00:00:00Z".into();
    cards[14].settled_at = Some("2026-11-20T00:00:00Z".into());
    cards[20].pinned_at = Some(later.into());
    cards[21].unread = true;
    cards[21].woke_at = Some(later.into());
    cards[22].status = goat2_contracts::ThreadStatus::Running;
    cards[23].status = goat2_contracts::ThreadStatus::Queued;
    cards[24].open_asks = 1;
    cards[25].side_chat_of = Some(cards[26].id.clone());
    cards[27].kind = ThreadKind::Bot;
    cards[28].snoozed_until = Some(later.into());
    cards[29].settled_override = Some(goat2_contracts::SettledOverride::Active);
    for card in &cards {
        feed.apply(|p| (p.changed(card.clone()), ()));
    }
    feed.apply(|p| (p.caught_up(Epoch::new("remote-1"), 30), ()));
    let first = until_type(&mut ws, "cards_caught_up").await;
    let shown = ids(&first);
    assert_eq!(shown.len(), 20);
    for card in &cards[20..] {
        assert!(shown.contains(&card.id.0));
    }
    assert!(shown.contains(&cards[11].id.0) && shown.contains(&cards[12].id.0));
    assert!(!shown.contains(&cards[13].id.0) && !shown.contains(&cards[14].id.0));
    let meta = &metadata(&first)["pages"][0];
    assert_eq!(meta["remaining"], 10);
    assert_eq!(meta["totalCount"], 20);
    for (sort, expected) in [("created_at", 13), ("updated_at", 14), ("settled", 11)] {
        let page = terminal_read(
            &mut ws,
            sort,
            json!({"kind":"next","sort":sort,"before":null,"projectId":"p","nodeId":"remote"}),
        )
        .await;
        let expected_order = ids(&page);
        assert_eq!(expected_order.len(), 20);
        if sort == "created_at" {
            // An absent creation time falls back to the newer updatedAt of 14.
            assert_eq!(expected_order[1], cards[expected].id.0);
        } else {
            assert_eq!(expected_order[0], cards[expected].id.0);
        }
        assert_eq!(page.last().unwrap().0["pages"][0]["before"], Value::Null);
    }
}

#[tokio::test]
async fn cursor_survives_anchor_deletion_and_newer_insert_without_a_live_receiver() {
    let (_dir, host, url) = push_host().await;
    let hub = RemoteCards::new(NonZeroUsize::new(1000).unwrap());
    *host.remote.lock().unwrap() = Some(hub.clone());
    let mut feed = hub.attach(machine("other")).unwrap();
    sync(&mut feed, &peer_roots(23));
    let mut ws = connect(&url).await;
    let page = terminal_read(
        &mut ws,
        "one",
        json!({"kind":"next","projectId":"p","nodeId":"other","before":null}),
    )
    .await;
    assert_eq!(ids(&page).len(), 20);
    let cursor = &page.last().unwrap().0["pages"][0]["before"];
    feed.apply(|p| (p.removed("p-0019".into(), 24), ()));
    let mut newer = peer_roots(1).pop().unwrap();
    newer.id = "a-new".into();
    newer.card_seq = 25;
    feed.apply(|p| (p.changed(newer), ()));
    let second = terminal_read(
        &mut ws,
        "two",
        json!({"kind":"next","projectId":"p","nodeId":"other","before":cursor}),
    )
    .await;
    assert_eq!(ids(&second), ["p-0020", "p-0021", "p-0022"]);
    assert_eq!(second.last().unwrap().0["pages"][0]["remaining"], 0);
    assert_eq!(host.cards.receiver_count(), 0);
    let no_results = terminal_read(
        &mut ws,
        "empty",
        json!({"kind":"search","query":"nonexistent"}),
    )
    .await;
    assert_eq!(types(&no_results), ["card_page"]);
    write(&mut ws,json!({"type":"subscribe_cards","subId":"local","projectPage":{"kind":"search","query":"example"}})).await;
    let local_only = until_type(&mut ws, "card_page").await;
    assert_eq!(types(&local_only), ["card_page"]);
    let all = terminal_read(&mut ws, "all", json!({"kind":"search","query":"example"})).await;
    assert_eq!(ids(&all).len(), 20);
    assert!(
        all[..20]
            .iter()
            .all(|(f, _)| f["card"]["machine"]["nodeId"] == "other")
    );
}

#[tokio::test]
async fn project_title_filter_runs_before_the_twenty_hit_limit() {
    let (_dir, host, url) = push_host().await;
    seed_project(&host, "z", 1);
    seed_project(&host, "a", 25);
    let mut ws = connect(&url).await;
    let all = terminal_read(&mut ws, "all", json!({"kind":"search","query":"-00"})).await;
    assert_eq!(ids(&all).len(), 20);
    assert!(!ids(&all).iter().any(|id| id == "z-0000"));
    let filtered = terminal_read(
        &mut ws,
        "only-z",
        json!({"kind":"search","query":"-00","scopes":[{"projectId":"z"}]}),
    )
    .await;
    assert_eq!(ids(&filtered), ["z-0000"]);
    let peer = terminal_read(
        &mut ws,
        "peer-z",
        json!({"kind":"search","query":"-00","scopes":[{"projectId":"z","nodeId":"another"}]}),
    )
    .await;
    assert!(ids(&peer).is_empty());
}

#[tokio::test]
async fn idle_unread_history_has_a_bounded_first_window() {
    let (_dir, host, url) = push_host().await;
    let hub = RemoteCards::new(NonZeroUsize::new(1000).unwrap());
    *host.remote.lock().unwrap() = Some(hub.clone());
    let mut feed = hub.attach(machine("peer")).unwrap();
    for mut card in peer_roots(30) {
        card.unread = true;
        feed.apply(|p| (p.changed(card), ()));
    }
    feed.apply(|p| (p.caught_up(Epoch::new("peer"), 30), ()));
    let mut ws = connect(&url).await;
    let first = subscribe(&mut ws, None, initial_request()).await;
    assert_eq!(ids(&first).len(), 11); // one local fixture, ten unread
    let page = &metadata(&first)["pages"][0];
    assert_eq!(page["remaining"], 20);
    let more = terminal_read(
        &mut ws,
        "more-unread",
        json!({"kind":"next","projectId":"p","nodeId":"peer","before":page["before"]}),
    )
    .await;
    assert_eq!(ids(&more).len(), 20);
    assert!(
        more.iter()
            .take(20)
            .all(|(f, _)| f["card"]["unread"] == true)
    );
}

#[tokio::test]
async fn short_title_queries_continue_after_twenty_matches() {
    let (_dir, host, url) = push_host().await;
    seed_project(&host, "p", 31);
    let mut ws = connect(&url).await;
    let first = terminal_read(&mut ws, "first", json!({"kind":"search","query":"p-"})).await;
    let page = &first.last().unwrap().0["pages"][0];
    assert_eq!(page["remaining"], 11);
    let second = terminal_read(
        &mut ws,
        "more",
        json!({"kind":"search","query":"p-","before":page["before"]}),
    )
    .await;
    let all: HashSet<_> = ids(&first).into_iter().chain(ids(&second)).collect();
    assert_eq!(all.len(), 31);
}

/// \`n\` launched threads of one launcher, and the launcher itself (the last card), as another machine sends them.
fn peer_launch(n: usize, launch: serde_json::Value) -> Vec<ThreadCard> {
    let mut cards: Vec<ThreadCard> = peer_roots(n)
        .into_iter()
        .map(|card| {
            let mut value = serde_json::to_value(&card).unwrap();
            value["launchedBy"] = launch.clone();
            serde_json::from_value(value).unwrap()
        })
        .collect();
    let mut launcher = remote_card("launcher", (n + 1) as u64);
    launcher.kind = ThreadKind::User;
    launcher.project_id = Some("p".into());
    launcher.children = Default::default();
    cards.push(launcher);
    cards
}

fn plain_launch() -> serde_json::Value {
    json!({"kind":"launch","threadId":"launcher","environmentId":null,"environmentLabel":null,"threadTitle":null})
}

#[tokio::test]
async fn launch_window_pages_remote_children() {
    let (_dir, host, url) = push_host().await;
    let hub = RemoteCards::new(NonZeroUsize::new(1000).unwrap());
    *host.remote.lock().unwrap() = Some(hub.clone());
    let mut feed = hub.attach(machine("remote")).unwrap();
    let cards = peer_launch(40, plain_launch());
    sync(&mut feed, &cards);
    let mut ws = connect(&url).await;
    let mut request = initial_request();
    request["projectPage"]["launchChildren"] = json!(true);
    let first = subscribe(&mut ws, None, request).await;
    // The local fixture, the launcher and its ten newest launched threads.
    assert_eq!(ids(&first).len(), 12);
    let page = &metadata(&first)["pages"][0];
    assert_eq!(page["parentThreadId"], "launcher");
    assert_eq!(page["nodeId"], "remote");
    assert_eq!(page["totalCount"], 40);
    assert_eq!(page["remaining"], 30);
    let cursor = page["before"].clone();
    write(&mut ws, json!({"type":"subscribe_cards","subId":"bad","includeRemote":true,"projectPage":{"kind":"children","parentThreadId":"other","nodeId":"remote","before":cursor}})).await;
    assert_eq!(read(&mut ws).await["code"], "bad_frame");
    write(&mut ws, json!({"type":"subscribe_cards","subId":"next","includeRemote":true,"projectPage":{"kind":"children","parentThreadId":"launcher","nodeId":"remote","before":cursor}})).await;
    let next = until_type(&mut ws, "card_page").await;
    assert_eq!(ids(&next).len(), 25);
    let page = &next.last().unwrap().0["pages"][0];
    assert_eq!(page["remaining"], 5);
    write(&mut ws, json!({"type":"subscribe_cards","subId":"last","includeRemote":true,"projectPage":{"kind":"children","parentThreadId":"launcher","nodeId":"remote","before":page["before"]}})).await;
    let last = until_type(&mut ws, "card_page").await;
    assert_eq!(ids(&last).len(), 5);
    assert_eq!(last.last().unwrap().0["pages"][0]["remaining"], 0);
    assert!(last.last().unwrap().0["pages"][0]["before"].is_null());
}

#[tokio::test]
async fn launch_hidden_refresh_is_revealed_when_it_needs_attention() {
    let (_dir, host, url) = push_host().await;
    let lineage: goat2_contracts::LaunchLineage = serde_json::from_value(json!({"kind":"launch","threadId":"t","environmentId":null,"environmentLabel":null,"threadTitle":null})).unwrap();
    for i in 0..13 {
        let id = format!("launch-{i:04}");
        host.store
            .create(
                &id.clone().into(),
                ThreadCreated {
                    title: id,
                    launched_by: Some(lineage.clone()),
                    ..created()
                },
            )
            .unwrap();
    }
    let mut ws = connect(&url).await;
    let mut request = initial_request();
    request["projectPage"]["launchChildren"] = json!(true);
    let initial = subscribe(&mut ws, None, request).await;
    let shown = ids(&initial);
    assert!(shown.contains(&"t".to_owned()));
    let hidden: Vec<_> = host
        .store
        .cards()
        .into_iter()
        .filter(|c| c.launched_by.is_some() && !shown.contains(&c.id.0))
        .collect();
    assert_eq!(hidden.len(), 3);
    host.cards
        .send(CardUpdate::Refreshed(Arc::new(hidden[0].clone())))
        .unwrap();
    let mut ask = hidden[0].clone();
    ask.open_asks = 1;
    host.cards
        .send(CardUpdate::Refreshed(Arc::new(ask.clone())))
        .unwrap();
    assert_eq!(read(&mut ws).await["card"]["id"], ask.id.0);
}

#[test]
fn launch_opt_in_request_round_trips_without_changing_legacy_wire() {
    for (wire, expected) in [
        (json!({"kind":"initial"}), false),
        (json!({"kind":"initial","launchChildren":true}), true),
    ] {
        let request: goat2_contracts::ProjectCardRequest =
            serde_json::from_value(wire.clone()).unwrap();
        assert!(
            matches!(&request, goat2_contracts::ProjectCardRequest::Initial { launch_children, .. } if *launch_children == expected)
        );
        assert_eq!(serde_json::to_value(request).unwrap(), wire);
    }
}

#[tokio::test]
async fn launch_opt_out_keeps_the_same_project_frames() {
    let (_dir, host, url) = push_host().await;
    seed_project(&host, "p", 15);
    let lineage: goat2_contracts::LaunchLineage = serde_json::from_value(json!({"kind":"launch","threadId":"t","environmentId":null,"environmentLabel":null,"threadTitle":null})).unwrap();
    for i in 0..12 {
        let id = format!("launched-{i:04}");
        host.store
            .create(
                &id.clone().into(),
                ThreadCreated {
                    title: id,
                    launched_by: Some(lineage.clone()),
                    ..created()
                },
            )
            .unwrap();
    }
    let mut a = connect(&url).await;
    let mut b = connect(&url).await;
    let first = subscribe(&mut a, None, initial_request()).await;
    let mut explicit = initial_request();
    explicit["projectPage"]["launchChildren"] = json!(false);
    let second = subscribe(&mut b, None, explicit).await;
    assert_eq!(first, second);
}

#[tokio::test]
async fn remote_hidden_child_goes_out_on_any_change() {
    let (_dir, host, url) = push_host().await;
    let hub = RemoteCards::new(NonZeroUsize::new(1000).unwrap());
    *host.remote.lock().unwrap() = Some(hub.clone());
    let mut feed = hub.attach(machine("remote")).unwrap();
    let cards = peer_launch(12, plain_launch());
    sync(&mut feed, &cards);
    let mut ws = connect(&url).await;
    let mut request = initial_request();
    request["projectPage"]["launchChildren"] = json!(true);
    let shown = ids(&subscribe(&mut ws, None, request).await);
    let mut hidden: Vec<_> = cards
        .into_iter()
        .filter(|c| !shown.contains(&c.id.0))
        .collect();
    assert_eq!(hidden.len(), 2);
    // A quiet change moves the row above the launch cursor, so it goes out too.
    hidden[0].card_seq = 20;
    hidden[0].updated_at = "2030-01-01T00:00:00Z".into();
    feed.apply(|p| (p.changed(hidden[0].clone()), ()));
    assert_eq!(read(&mut ws).await["card"]["id"], hidden[0].id.0);
}

#[tokio::test]
async fn launched_threads_clients_do_not_fold_are_never_hidden() {
    let delegated = json!({"kind":"launch","threadId":"launcher","environmentId":null,"environmentLabel":null,"threadTitle":null,"via":"delegate_task"});
    let elsewhere = json!({"kind":"launch","threadId":"launcher","environmentId":"another","environmentLabel":null,"threadTitle":null});
    let cases: Vec<(&str, Vec<ThreadCard>)> = vec![
        ("delegated task", peer_launch(15, delegated)),
        ("launcher on another machine", peer_launch(15, elsewhere)),
        ("launcher not held", {
            let mut cards = peer_launch(15, plain_launch());
            cards.pop();
            cards
        }),
        ("archived launcher", {
            let mut cards = peer_launch(15, plain_launch());
            cards.last_mut().unwrap().archived_at = Some("2026-01-01T00:00:00Z".into());
            cards
        }),
        ("unread", peer_launch(15, plain_launch()).into_iter().map(|mut card| { card.unread = card.launched_by.is_some(); card }).collect()),
    ];
    for (name, cards) in cases {
        let (_dir, host, url) = push_host().await;
        let hub = RemoteCards::new(NonZeroUsize::new(1000).unwrap());
        *host.remote.lock().unwrap() = Some(hub.clone());
        let mut feed = hub.attach(machine("remote")).unwrap();
        sync(&mut feed, &cards);
        let mut ws = connect(&url).await;
        let mut request = initial_request();
        request["projectPage"]["launchChildren"] = json!(true);
        let first = subscribe(&mut ws, None, request).await;
        let launched = ids(&first).into_iter().filter(|id| id.starts_with("p-")).count();
        assert_eq!(launched, 15, "{name}");
        assert!(
            metadata(&first)["pages"].as_array().unwrap().iter().all(|page| page.get("parentThreadId").is_none()),
            "{name}"
        );
    }
}


#[tokio::test]
async fn a_settled_launcher_keeps_its_unsettled_launched_threads() {
    for (child_settled, hidden) in [(false, 0), (true, 5)] {
        let (_dir, host, url) = push_host().await;
        let hub = RemoteCards::new(NonZeroUsize::new(1000).unwrap());
        *host.remote.lock().unwrap() = Some(hub.clone());
        let mut feed = hub.attach(machine("remote")).unwrap();
        let mut cards = peer_launch(15, plain_launch());
        for card in &mut cards {
            if card.launched_by.is_none() || child_settled {
                card.settled_override = Some(goat2_contracts::SettledOverride::Settled);
            }
        }
        sync(&mut feed, &cards);
        let mut ws = connect(&url).await;
        let mut request = initial_request();
        request["projectPage"]["launchChildren"] = json!(true);
        let first = subscribe(&mut ws, None, request).await;
        let launched = ids(&first).into_iter().filter(|id| id.starts_with("p-")).count();
        assert_eq!(launched, 15 - hidden, "children settled: {child_settled}");
    }
}

#[tokio::test]
async fn an_archived_local_launcher_sends_its_hidden_launched_threads() {
    let (_dir, host, url) = push_host().await;
    let lineage: goat2_contracts::LaunchLineage = serde_json::from_value(json!({"kind":"launch","threadId":"t","environmentId":null,"environmentLabel":null,"threadTitle":null})).unwrap();
    for i in 0..13 {
        let id = format!("launch-{i:04}");
        host.store
            .create(
                &id.clone().into(),
                ThreadCreated {
                    title: id,
                    launched_by: Some(lineage.clone()),
                    ..created()
                },
            )
            .unwrap();
    }
    let mut ws = connect(&url).await;
    let mut request = initial_request();
    request["projectPage"]["launchChildren"] = json!(true);
    let shown = ids(&subscribe(&mut ws, None, request).await);
    let hidden: HashSet<String> = host
        .store
        .cards()
        .into_iter()
        .filter(|c| c.launched_by.is_some() && !shown.contains(&c.id.0))
        .map(|c| c.id.0)
        .collect();
    assert_eq!(hidden.len(), 3);
    let mut launcher = host
        .store
        .cards()
        .into_iter()
        .find(|c| c.id.0 == "t")
        .unwrap();
    launcher.archived_at = Some("2026-12-18T00:00:00Z".into());
    launcher.card_seq += 100;
    host.cards
        .send(CardUpdate::Changed(Arc::new(launcher)))
        .unwrap();
    let mut sent = HashSet::new();
    while sent.len() < hidden.len() + 1 {
        let frame = read(&mut ws).await;
        if let Some(id) = frame["card"]["id"].as_str() {
            sent.insert(id.to_owned());
        }
    }
    assert!(hidden.iter().all(|id| sent.contains(id)), "{sent:?}");
}

#[tokio::test]
async fn a_removed_remote_launcher_sends_its_hidden_launched_threads() {
    let (_dir, host, url) = push_host().await;
    let hub = RemoteCards::new(NonZeroUsize::new(1000).unwrap());
    *host.remote.lock().unwrap() = Some(hub.clone());
    let mut feed = hub.attach(machine("remote")).unwrap();
    let cards = peer_launch(14, plain_launch());
    sync(&mut feed, &cards);
    let mut ws = connect(&url).await;
    let mut request = initial_request();
    request["projectPage"]["launchChildren"] = json!(true);
    let shown = ids(&subscribe(&mut ws, None, request).await);
    let hidden: HashSet<String> = cards
        .iter()
        .filter(|c| c.launched_by.is_some() && !shown.contains(&c.id.0))
        .map(|c| c.id.0.clone())
        .collect();
    assert_eq!(hidden.len(), 4);
    feed.apply(|p| (p.removed("launcher".into(), 30), ()));
    let mut sent = HashSet::new();
    while !hidden.iter().all(|id| sent.contains(id)) {
        let frame = read(&mut ws).await;
        if let Some(id) = frame["card"]["id"].as_str() {
            sent.insert(id.to_owned());
        }
    }
}
