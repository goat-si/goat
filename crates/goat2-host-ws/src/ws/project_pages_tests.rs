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
        (
            "unread",
            peer_launch(15, plain_launch())
                .into_iter()
                .map(|mut card| {
                    card.unread = card.launched_by.is_some();
                    card
                })
                .collect(),
        ),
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
        let launched = ids(&first)
            .into_iter()
            .filter(|id| id.starts_with("p-"))
            .count();
        assert_eq!(launched, 15, "{name}");
        assert!(
            metadata(&first)["pages"]
                .as_array()
                .unwrap()
                .iter()
                .all(|page| page.get("parentThreadId").is_none()),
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
        let launched = ids(&first)
            .into_iter()
            .filter(|id| id.starts_with("p-"))
            .count();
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

fn remote_launched_cards(
    prefix: &str,
    count: usize,
    launch: serde_json::Value,
    base_minute: usize,
) -> Vec<ThreadCard> {
    (0..count)
        .map(|i| {
            let mut card = remote_card(&format!("{prefix}-{i:04}"), (i + 1) as u64);
            card.kind = ThreadKind::User;
            card.project_id = Some("p".into());
            card.children = Default::default();
            let total_sec = base_minute * 60 + i;
            let day = 1 + (total_sec / 86_400);
            let rem = total_sec % 86_400;
            let hour = rem / 3600;
            let min = (rem % 3600) / 60;
            let sec = rem % 60;
            card.updated_at = format!("2026-12-{day:02}T{hour:02}:{min:02}:{sec:02}Z");
            let mut value = serde_json::to_value(&card).unwrap();
            value["launchedBy"] = launch.clone();
            serde_json::from_value(value).unwrap()
        })
        .collect()
}

#[tokio::test]
async fn cross_machine_launch_rollup_counts_and_pages_fleet_children_for_local_launcher() {
    let (_dir, host, url) = push_host().await;
    let local_node = host.this_machine().unwrap().node_id;
    host.store
        .create(
            &ThreadId::from("GOAT2GOAT"),
            ThreadCreated {
                title: "GOAT2GOAT".into(),
                project_id: Some("p".into()),
                ..created()
            },
        )
        .unwrap();
    let local_lineage: goat2_contracts::LaunchLineage = serde_json::from_value(json!({
        "kind": "launch",
        "threadId": "GOAT2GOAT",
        "environmentId": null,
        "environmentLabel": null,
        "threadTitle": null
    }))
    .unwrap();
    for i in 0..131 {
        let id = format!("mbp-{i:04}");
        host.store
            .create(
                &ThreadId::from(id.clone()),
                ThreadCreated {
                    title: id,
                    project_id: Some("p".into()),
                    launched_by: Some(local_lineage.clone()),
                    ..created()
                },
            )
            .unwrap();
    }
    let remote_lineage = json!({
        "kind": "launch",
        "threadId": "GOAT2GOAT",
        "environmentId": local_node,
        "environmentLabel": null,
        "threadTitle": null
    });
    let hub = RemoteCards::new(NonZeroUsize::new(1000).unwrap());
    *host.remote.lock().unwrap() = Some(hub.clone());
    let mut feed_lidge = hub.attach(machine("lidge")).unwrap();
    sync(
        &mut feed_lidge,
        &remote_launched_cards("lidge", 400, remote_lineage.clone(), 100),
    );
    let mut feed_studio = hub.attach(machine("mac-studio")).unwrap();
    sync(
        &mut feed_studio,
        &remote_launched_cards("studio", 300, remote_lineage.clone(), 50),
    );
    let mut feed_mbp2 = hub.attach(machine("macbookpro2")).unwrap();
    sync(
        &mut feed_mbp2,
        &remote_launched_cards("mbp2", 169, remote_lineage, 10),
    );

    // Without crossMachineLaunchChildren, preserve launch_pages/1 behavior: only 131 same-machine children counted.
    let mut legacy_ws = connect(&url).await;
    let mut legacy_req = initial_request();
    legacy_req["projectPage"]["launchChildren"] = json!(true);
    let legacy_first = subscribe(&mut legacy_ws, None, legacy_req).await;
    let legacy_page = metadata(&legacy_first)["pages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p.get("parentThreadId") == Some(&json!("GOAT2GOAT")))
        .expect("legacy local launch page");
    assert_eq!(legacy_page["totalCount"], 131);
    assert_eq!(legacy_page["remaining"], 121);

    // With crossMachineLaunchChildren: true, all 1,000 children across local + 3 remotes roll up under GOAT2GOAT.
    let mut ws = connect(&url).await;
    let mut request = initial_request();
    request["projectPage"]["launchChildren"] = json!(true);
    request["projectPage"]["crossMachineLaunchChildren"] = json!(true);
    let first = subscribe(&mut ws, None, request).await;
    let pages = metadata(&first)["pages"].as_array().unwrap();
    let launch_page = pages
        .iter()
        .find(|p| p.get("parentThreadId") == Some(&json!("GOAT2GOAT")) && p.get("nodeId").is_none())
        .expect("cross-machine launch page for GOAT2GOAT");
    assert_eq!(launch_page["totalCount"], 1000);
    assert_eq!(launch_page["remaining"], 990);
    assert!(launch_page["before"].is_string());

    let mut seen: HashSet<(Option<String>, String)> = first
        .iter()
        .filter_map(|(f, _)| {
            let card = f.get("card")?;
            let id = card.get("id")?.as_str()?.to_owned();
            let node = card
                .get("machine")
                .and_then(|m| m.get("nodeId"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            card.get("launchedBy").map(|_| (node, id))
        })
        .collect();
    assert_eq!(seen.len(), 10);

    // Page through the first two steps (25 + 25) and verify cross-machine paging works.
    let mut cursor = launch_page["before"].clone();
    let mut expected_remaining = 990u64;
    for step_idx in 0..40 {
        let sub = format!("child-step-{step_idx}");
        write(
            &mut ws,
            json!({
                "type": "subscribe_cards",
                "subId": sub,
                "includeRemote": true,
                "projectPage": {
                    "kind": "children",
                    "parentThreadId": "GOAT2GOAT",
                    "before": cursor
                }
            }),
        )
        .await;
        let frames = until_type(&mut ws, "card_page").await;
        let page = &frames.last().unwrap().0["pages"][0];
        let returned: Vec<(Option<String>, String)> = frames
            .iter()
            .filter_map(|(f, _)| {
                let card = f.get("card")?;
                let id = card.get("id")?.as_str()?.to_owned();
                let node = card
                    .get("machine")
                    .and_then(|m| m.get("nodeId"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                Some((node, id))
            })
            .collect();
        let expected_step = expected_remaining.min(25) as usize;
        assert_eq!(returned.len(), expected_step, "step {step_idx}");
        for key in returned {
            assert!(seen.insert(key.clone()), "duplicate child {key:?}");
        }
        expected_remaining -= expected_step as u64;
        assert_eq!(page["totalCount"], 1000);
        assert_eq!(page["remaining"], expected_remaining);
        cursor = page["before"].clone();
        if expected_remaining == 0 {
            assert!(cursor.is_null());
            break;
        }
        assert!(cursor.is_string());
    }
    assert_eq!(seen.len(), 1000);
    assert!(seen.iter().any(|(n, _)| n.is_none()));
    assert!(seen.iter().any(|(n, _)| n.as_deref() == Some("lidge")));
    assert!(seen.iter().any(|(n, _)| n.as_deref() == Some("mac-studio")));
    assert!(
        seen.iter()
            .any(|(n, _)| n.as_deref() == Some("macbookpro2"))
    );
}

#[tokio::test]
async fn cross_machine_launch_rollup_for_remote_launcher_spans_local_and_other_remotes() {
    let (_dir, host, url) = push_host().await;
    let hub = RemoteCards::new(NonZeroUsize::new(1000).unwrap());
    *host.remote.lock().unwrap() = Some(hub.clone());

    // Launcher on node-a with 15 children on node-a (environmentId: null)
    let mut feed_a = hub.attach(machine("node-a")).unwrap();
    let mut cards_a = remote_launched_cards(
        "a-child",
        15,
        json!({"kind":"launch","threadId":"launcher-a","environmentId":null,"environmentLabel":null,"threadTitle":null}),
        20,
    );
    let mut launcher_a = remote_card("launcher-a", 100);
    launcher_a.kind = ThreadKind::User;
    launcher_a.project_id = Some("p".into());
    launcher_a.children = Default::default();
    cards_a.push(launcher_a);
    sync(&mut feed_a, &cards_a);

    // 13 children on node-b pointing at launcher-a on node-a
    let mut feed_b = hub.attach(machine("node-b")).unwrap();
    let cards_b = remote_launched_cards(
        "b-child",
        13,
        json!({"kind":"launch","threadId":"launcher-a","environmentId":"node-a","environmentLabel":null,"threadTitle":null}),
        40,
    );
    sync(&mut feed_b, &cards_b);

    // 12 local children pointing at launcher-a on node-a
    let local_lineage: goat2_contracts::LaunchLineage = serde_json::from_value(json!({
        "kind": "launch",
        "threadId": "launcher-a",
        "environmentId": "node-a",
        "environmentLabel": null,
        "threadTitle": null
    }))
    .unwrap();
    for i in 0..12 {
        let id = format!("local-child-{i:04}");
        host.store
            .create(
                &ThreadId::from(id.clone()),
                ThreadCreated {
                    title: id,
                    project_id: Some("p".into()),
                    launched_by: Some(local_lineage.clone()),
                    ..created()
                },
            )
            .unwrap();
    }

    let mut ws = connect(&url).await;
    let mut request = initial_request();
    request["projectPage"]["launchChildren"] = json!(true);
    request["projectPage"]["crossMachineLaunchChildren"] = json!(true);
    let first = subscribe(&mut ws, None, request).await;
    let launch_page = metadata(&first)["pages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| {
            p.get("parentThreadId") == Some(&json!("launcher-a"))
                && p.get("nodeId") == Some(&json!("node-a"))
        })
        .expect("cross-machine launch page for node-a/launcher-a");
    assert_eq!(launch_page["totalCount"], 40);
    assert_eq!(launch_page["remaining"], 30);

    let mut seen: HashSet<(Option<String>, String)> = first
        .iter()
        .filter_map(|(f, _)| {
            let card = f.get("card")?;
            let id = card.get("id")?.as_str()?.to_owned();
            let node = card
                .get("machine")
                .and_then(|m| m.get("nodeId"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            card.get("launchedBy").map(|_| (node, id))
        })
        .collect();
    assert_eq!(seen.len(), 10);

    let mut cursor = launch_page["before"].clone();
    for (sub, expected_count, expected_rem) in [("p1", 25, 5), ("p2", 5, 0)] {
        write(
            &mut ws,
            json!({
                "type": "subscribe_cards",
                "subId": sub,
                "includeRemote": true,
                "projectPage": {
                    "kind": "children",
                    "parentThreadId": "launcher-a",
                    "nodeId": "node-a",
                    "before": cursor
                }
            }),
        )
        .await;
        let frames = until_type(&mut ws, "card_page").await;
        let page = &frames.last().unwrap().0["pages"][0];
        assert_eq!(page["totalCount"], 40);
        assert_eq!(page["remaining"], expected_rem);
        let returned: Vec<(Option<String>, String)> = frames
            .iter()
            .filter_map(|(f, _)| {
                let card = f.get("card")?;
                let id = card.get("id")?.as_str()?.to_owned();
                let node = card
                    .get("machine")
                    .and_then(|m| m.get("nodeId"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                Some((node, id))
            })
            .collect();
        assert_eq!(returned.len(), expected_count);
        for key in returned {
            assert!(seen.insert(key.clone()), "duplicate child {key:?}");
        }
        cursor = page["before"].clone();
    }
    assert!(cursor.is_null());
    assert_eq!(seen.len(), 40);
    assert!(seen.iter().any(|(n, _)| n.is_none()));
    assert!(seen.iter().any(|(n, _)| n.as_deref() == Some("node-a")));
    assert!(seen.iter().any(|(n, _)| n.as_deref() == Some("node-b")));

    // Children with before: null on a cross-machine opted-in connection also gathers across local + remotes.
    write(
        &mut ws,
        json!({
            "type": "subscribe_cards",
            "subId": "fresh-null",
            "includeRemote": true,
            "projectPage": {
                "kind": "children",
                "parentThreadId": "launcher-a",
                "nodeId": "node-a",
                "before": null
            }
        }),
    )
    .await;
    let fresh = until_type(&mut ws, "card_page").await;
    assert_eq!(ids(&fresh).len(), 25);
    assert_eq!(fresh.last().unwrap().0["pages"][0]["totalCount"], 40);
    assert_eq!(fresh.last().unwrap().0["pages"][0]["remaining"], 15);
}

#[tokio::test]
async fn cross_machine_launch_unfolding_releases_hidden_children_across_all_machines() {
    // 1) Local launcher archived releases both local and remote hidden children.
    let (_dir, host, url) = push_host().await;
    let local_node = host.this_machine().unwrap().node_id;
    let local_lineage: goat2_contracts::LaunchLineage = serde_json::from_value(json!({
        "kind": "launch",
        "threadId": "t",
        "environmentId": null,
        "environmentLabel": null,
        "threadTitle": null
    }))
    .unwrap();
    for i in 0..8 {
        let id = format!("loc-c-{i:04}");
        host.store
            .create(
                &ThreadId::from(id.clone()),
                ThreadCreated {
                    title: id,
                    project_id: Some("p".into()),
                    launched_by: Some(local_lineage.clone()),
                    ..created()
                },
            )
            .unwrap();
    }
    let hub = RemoteCards::new(NonZeroUsize::new(1000).unwrap());
    *host.remote.lock().unwrap() = Some(hub.clone());
    let mut feed = hub.attach(machine("peer-1")).unwrap();
    let remote_children = remote_launched_cards(
        "rem-c",
        8,
        json!({"kind":"launch","threadId":"t","environmentId":local_node,"environmentLabel":null,"threadTitle":null}),
        50,
    );
    sync(&mut feed, &remote_children);

    let mut ws = connect(&url).await;
    let mut request = initial_request();
    request["projectPage"]["launchChildren"] = json!(true);
    request["projectPage"]["crossMachineLaunchChildren"] = json!(true);
    let first = subscribe(&mut ws, None, request).await;
    let shown: HashSet<(Option<String>, String)> = first
        .iter()
        .filter_map(|(f, _)| {
            let card = f.get("card")?;
            let id = card.get("id")?.as_str()?.to_owned();
            let node = card
                .get("machine")
                .and_then(|m| m.get("nodeId"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            Some((node, id))
        })
        .collect();
    let expected_hidden: HashSet<(Option<String>, String)> = host
        .store
        .cards()
        .into_iter()
        .filter(|c| c.launched_by.is_some())
        .map(|c| (None, c.id.0))
        .chain(
            remote_children
                .iter()
                .map(|c| (Some("peer-1".to_owned()), c.id.0.clone())),
        )
        .filter(|key| !shown.contains(key))
        .collect();
    assert_eq!(expected_hidden.len(), 6);

    let mut launcher = host
        .store
        .cards()
        .into_iter()
        .find(|c| c.id.0 == "t")
        .unwrap();
    launcher.archived_at = Some("2026-12-20T00:00:00Z".into());
    launcher.card_seq += 100;
    host.cards
        .send(CardUpdate::Changed(Arc::new(launcher)))
        .unwrap();
    let mut released = HashSet::new();
    while !expected_hidden.iter().all(|k| released.contains(k)) {
        let frame = read(&mut ws).await;
        if let Some(card) = frame.get("card") {
            let id = card["id"].as_str().unwrap().to_owned();
            let node = card
                .get("machine")
                .and_then(|m| m.get("nodeId"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            released.insert((node, id));
        }
    }

    // 2) Remote launcher archived releases hidden children on local AND another remote machine.
    let (_dir2, host2, url2) = push_host().await;
    let hub2 = RemoteCards::new(NonZeroUsize::new(1000).unwrap());
    *host2.remote.lock().unwrap() = Some(hub2.clone());
    let mut feed_a = hub2.attach(machine("node-a")).unwrap();
    let mut launcher_a = remote_card("launcher-a", 1);
    launcher_a.kind = ThreadKind::User;
    launcher_a.project_id = Some("p".into());
    launcher_a.children = Default::default();
    sync(&mut feed_a, std::slice::from_ref(&launcher_a));

    let mut feed_b = hub2.attach(machine("node-b")).unwrap();
    let b_children = remote_launched_cards(
        "b-c",
        8,
        json!({"kind":"launch","threadId":"launcher-a","environmentId":"node-a","environmentLabel":null,"threadTitle":null}),
        50,
    );
    sync(&mut feed_b, &b_children);
    let loc_lineage: goat2_contracts::LaunchLineage = serde_json::from_value(json!({
        "kind": "launch",
        "threadId": "launcher-a",
        "environmentId": "node-a",
        "environmentLabel": null,
        "threadTitle": null
    }))
    .unwrap();
    for i in 0..8 {
        let id = format!("loc-b-{i:04}");
        host2
            .store
            .create(
                &ThreadId::from(id.clone()),
                ThreadCreated {
                    title: id,
                    project_id: Some("p".into()),
                    launched_by: Some(loc_lineage.clone()),
                    ..created()
                },
            )
            .unwrap();
    }

    let mut ws2 = connect(&url2).await;
    let mut req2 = initial_request();
    req2["projectPage"]["launchChildren"] = json!(true);
    req2["projectPage"]["crossMachineLaunchChildren"] = json!(true);
    let first2 = subscribe(&mut ws2, None, req2).await;
    let shown2: HashSet<(Option<String>, String)> = first2
        .iter()
        .filter_map(|(f, _)| {
            let card = f.get("card")?;
            let id = card.get("id")?.as_str()?.to_owned();
            let node = card
                .get("machine")
                .and_then(|m| m.get("nodeId"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            Some((node, id))
        })
        .collect();
    let expected_hidden2: HashSet<(Option<String>, String)> = host2
        .store
        .cards()
        .into_iter()
        .filter(|c| c.launched_by.is_some())
        .map(|c| (None, c.id.0))
        .chain(
            b_children
                .iter()
                .map(|c| (Some("node-b".to_owned()), c.id.0.clone())),
        )
        .filter(|key| !shown2.contains(key))
        .collect();
    assert_eq!(expected_hidden2.len(), 6);

    launcher_a.archived_at = Some("2026-12-20T00:00:00Z".into());
    launcher_a.card_seq = 50;
    feed_a.apply(|p| (p.changed(launcher_a.clone()), ()));
    let mut released2 = HashSet::new();
    while !expected_hidden2.iter().all(|k| released2.contains(k)) {
        let frame = read(&mut ws2).await;
        if let Some(card) = frame.get("card") {
            let id = card["id"].as_str().unwrap().to_owned();
            let node = card
                .get("machine")
                .and_then(|m| m.get("nodeId"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            released2.insert((node, id));
        }
    }
}

#[tokio::test]
async fn cross_machine_late_remote_sync_and_forget_emit_full_card_page_and_propagate_omitted() {
    let (_dir, host, url) = push_host().await;
    let local_node = host.this_machine().unwrap().node_id;
    let local_lineage: goat2_contracts::LaunchLineage = serde_json::from_value(json!({
        "kind": "launch",
        "threadId": "t",
        "environmentId": null,
        "environmentLabel": null,
        "threadTitle": null
    }))
    .unwrap();
    for i in 0..15 {
        let id = format!("loc-{i:04}");
        host.store
            .create(
                &ThreadId::from(id.clone()),
                ThreadCreated {
                    title: id,
                    project_id: Some("p".into()),
                    launched_by: Some(local_lineage.clone()),
                    ..created()
                },
            )
            .unwrap();
    }
    // Cap remote peer at 20 cards so pushing 30 produces omitted_count = 10.
    let hub = RemoteCards::new(NonZeroUsize::new(20).unwrap());
    *host.remote.lock().unwrap() = Some(hub.clone());

    let mut ws = connect(&url).await;
    let mut request = initial_request();
    request["projectPage"]["launchChildren"] = json!(true);
    request["projectPage"]["crossMachineLaunchChildren"] = json!(true);
    let first = subscribe(&mut ws, None, request).await;
    let page0 = metadata(&first)["pages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p.get("parentThreadId") == Some(&json!("t")))
        .expect("initial local launch page");
    assert_eq!(page0["totalCount"], 15);
    assert_eq!(page0["remaining"], 5);
    assert!(page0.get("omittedCount").is_none());

    // Late peer attaches and syncs 30 children of local launcher `t` (20 held, 10 omitted).
    let mut feed = hub.attach(machine("late-peer")).unwrap();
    let remote_children = remote_launched_cards(
        "late",
        30,
        json!({"kind":"launch","threadId":"t","environmentId":local_node,"environmentLabel":null,"threadTitle":null}),
        200,
    );
    sync(&mut feed, &remote_children);
    let synced_frames = until_type(&mut ws, "cards_caught_up").await;
    let ack = metadata(&synced_frames);
    // Changing local launcher `t`'s cross-machine launch page emits a full card_page (nodeId absent).
    assert!(
        ack.get("nodeId").is_none(),
        "expected full card_page ack: {ack}"
    );
    let updated_page = ack["pages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p.get("parentThreadId") == Some(&json!("t")) && p.get("nodeId").is_none())
        .expect("updated cross-machine launch page for local t");
    assert_eq!(updated_page["totalCount"], 35); // 15 local + 20 held remote
    assert_eq!(updated_page["remaining"], 25);
    assert_eq!(updated_page["omittedCount"], 10);

    // Forgetting late-peer emits a full card_page restoring local count 15 / remaining 5 / no omittedCount.
    assert!(hub.forget("late-peer"));
    let gone_frames = until_type(&mut ws, "cards_caught_up").await;
    let gone_ack = metadata(&gone_frames);
    assert!(
        gone_ack.get("nodeId").is_none(),
        "expected full card_page ack after forget: {gone_ack}"
    );
    let restored_page = gone_ack["pages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p.get("parentThreadId") == Some(&json!("t")) && p.get("nodeId").is_none())
        .expect("restored launch page for local t");
    assert_eq!(restored_page["totalCount"], 15);
    assert_eq!(restored_page["remaining"], 5);
    assert!(restored_page.get("omittedCount").is_none());
}

#[test]
fn cross_machine_launch_opt_in_round_trips_and_phone_hello_advertises_capability() {
    for (wire, expected_launch, expected_cross) in [
        (json!({"kind":"initial"}), false, false),
        (json!({"kind":"initial","launchChildren":true}), true, false),
        (
            json!({"kind":"initial","launchChildren":true,"crossMachineLaunchChildren":true}),
            true,
            true,
        ),
    ] {
        let request: goat2_contracts::ProjectCardRequest =
            serde_json::from_value(wire.clone()).unwrap();
        assert!(matches!(
            &request,
            goat2_contracts::ProjectCardRequest::Initial {
                launch_children,
                cross_machine_launch_children,
                ..
            } if *launch_children == expected_launch
                && *cross_machine_launch_children == expected_cross
        ));
        assert_eq!(serde_json::to_value(request).unwrap(), wire);
    }

    let hello = crate::ws::phone::phone_hello_for(&Default::default(), false, false);
    assert!(
        hello
            .capabilities
            .iter()
            .any(|c| c == goat2_contracts::CROSS_MACHINE_LAUNCH_PAGES_CAPABILITY)
    );
}

#[tokio::test]
async fn cross_machine_peer_reset_releases_stranded_and_promotes_hidden_children() {
    // Case 1: Resetting peer archives/deletes its launcher -> hidden children on local AND
    // another remote machine are released and sent (never stranded).
    let (_dir, host, url) = push_host().await;
    let hub = RemoteCards::new(NonZeroUsize::new(1000).unwrap());
    *host.remote.lock().unwrap() = Some(hub.clone());

    let mut feed_a = hub.attach(machine("node-a")).unwrap();
    let mut launcher_a = remote_card("launcher-a", 1);
    launcher_a.kind = ThreadKind::User;
    launcher_a.project_id = Some("p".into());
    launcher_a.children = Default::default();
    sync(&mut feed_a, std::slice::from_ref(&launcher_a));

    let mut feed_b = hub.attach(machine("node-b")).unwrap();
    let b_children = remote_launched_cards(
        "b-c",
        8,
        json!({"kind":"launch","threadId":"launcher-a","environmentId":"node-a","environmentLabel":null,"threadTitle":null}),
        50,
    );
    sync(&mut feed_b, &b_children);

    let loc_lineage: goat2_contracts::LaunchLineage = serde_json::from_value(json!({
        "kind": "launch",
        "threadId": "launcher-a",
        "environmentId": "node-a",
        "environmentLabel": null,
        "threadTitle": null
    }))
    .unwrap();
    for i in 0..8 {
        let id = format!("loc-a-{i:04}");
        host.store
            .create(
                &ThreadId::from(id.clone()),
                ThreadCreated {
                    title: id,
                    project_id: Some("p".into()),
                    launched_by: Some(loc_lineage.clone()),
                    ..created()
                },
            )
            .unwrap();
    }

    let mut ws = connect(&url).await;
    let mut req = initial_request();
    req["projectPage"]["launchChildren"] = json!(true);
    req["projectPage"]["crossMachineLaunchChildren"] = json!(true);
    let first = subscribe(&mut ws, None, req).await;
    let shown: HashSet<(Option<String>, String)> = first
        .iter()
        .filter_map(|(f, _)| {
            let card = f.get("card")?;
            let id = card.get("id")?.as_str()?.to_owned();
            let node = card
                .get("machine")
                .and_then(|m| m.get("nodeId"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            Some((node, id))
        })
        .collect();
    let expected_hidden: HashSet<(Option<String>, String)> = host
        .store
        .cards()
        .into_iter()
        .filter(|c| c.launched_by.is_some())
        .map(|c| (None, c.id.0))
        .chain(
            b_children
                .iter()
                .map(|c| (Some("node-b".to_owned()), c.id.0.clone())),
        )
        .filter(|key| !shown.contains(key))
        .collect();
    assert_eq!(expected_hidden.len(), 6);

    // Replace node-a under a new generation with launcher-a archived, and lag the broadcast
    // receiver so the subscription skips Left and reprojects node-a via RemoteSide::answer ->
    // remote_cross_machine (ResetReason::EpochChanged).
    assert!(hub.forget("node-a"));
    let mut feed_a2 = hub.attach(machine("node-a")).unwrap();
    let mut archived_launcher = launcher_a.clone();
    archived_launcher.archived_at = Some("2026-12-20T00:00:00Z".into());
    archived_launcher.card_seq = 1;
    let mut churn = remote_card("churn-a", 2);
    churn.kind = ThreadKind::User;
    churn.project_id = Some("p".into());
    churn.children = Default::default();
    sync(&mut feed_a2, &[archived_launcher, churn.clone()]);
    let lag_count = goat2_mesh::remote::REMOTE_EVENTS_CAPACITY as u64 + 50;
    for i in 0..lag_count {
        churn.card_seq = 3 + i;
        feed_a2.apply(|p| (p.changed(churn.clone()), ()));
    }

    let mut released = HashSet::new();
    let mut saw_reset = false;
    loop {
        let frames = until_type(&mut ws, "cards_caught_up").await;
        for (f, _) in &frames {
            if f["type"] == "cards_reset" && f["machine"]["nodeId"] == "node-a" {
                saw_reset = true;
            }
            if let Some(card) = f.get("card") {
                let id = card["id"].as_str().unwrap().to_owned();
                let node = card
                    .get("machine")
                    .and_then(|m| m.get("nodeId"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                released.insert((node, id));
            }
        }
        if saw_reset && expected_hidden.iter().all(|k| released.contains(k)) {
            break;
        }
    }
    assert!(saw_reset);
    assert!(expected_hidden.iter().all(|k| released.contains(k)));

    // Case 2: Resetting peer drops newer children -> previously-hidden local children are
    // promoted into the launcher's top-10 window and sent.
    let (_dir2, host2, url2) = push_host().await;
    let local_node2 = host2.this_machine().unwrap().node_id;
    let local_lineage2: goat2_contracts::LaunchLineage = serde_json::from_value(json!({
        "kind": "launch",
        "threadId": "t",
        "environmentId": null,
        "environmentLabel": null,
        "threadTitle": null
    }))
    .unwrap();
    for i in 0..8 {
        let id = format!("loc-p-{i:04}");
        host2
            .store
            .create(
                &ThreadId::from(id.clone()),
                ThreadCreated {
                    title: id,
                    project_id: Some("p".into()),
                    launched_by: Some(local_lineage2.clone()),
                    ..created()
                },
            )
            .unwrap();
    }
    let hub2 = RemoteCards::new(NonZeroUsize::new(1000).unwrap());
    *host2.remote.lock().unwrap() = Some(hub2.clone());
    let mut feed_p = hub2.attach(machine("peer-drop")).unwrap();
    let mut remote_children = remote_launched_cards(
        "rem-p",
        8,
        json!({"kind":"launch","threadId":"t","environmentId":local_node2,"environmentLabel":null,"threadTitle":null}),
        50,
    );
    // Give remote children timestamps far in the future so all 8 sort above the 8 local children.
    for (i, c) in remote_children.iter_mut().enumerate() {
        c.updated_at = format!("2099-01-01T00:00:{i:02}Z");
    }
    sync(&mut feed_p, &remote_children);

    let mut ws2 = connect(&url2).await;
    let mut req2 = initial_request();
    req2["projectPage"]["launchChildren"] = json!(true);
    req2["projectPage"]["crossMachineLaunchChildren"] = json!(true);
    let first2 = subscribe(&mut ws2, None, req2).await;
    let shown_local2: HashSet<String> = first2
        .iter()
        .filter_map(|(f, _)| {
            let card = f.get("card")?;
            if card.get("machine").is_some() {
                return None;
            }
            let id = card["id"].as_str()?;
            id.starts_with("loc-p-").then(|| id.to_owned())
        })
        .collect();
    assert_eq!(shown_local2.len(), 2);
    let hidden_local2: HashSet<String> = (0..8)
        .map(|i| format!("loc-p-{i:04}"))
        .filter(|id| !shown_local2.contains(id))
        .collect();
    assert_eq!(hidden_local2.len(), 6);

    // Peer resets keeping only 2 remote children (dropping 6) via lagged EpochChanged reset.
    assert!(hub2.forget("peer-drop"));
    let mut feed_p2 = hub2.attach(machine("peer-drop")).unwrap();
    let mut kept = remote_children[..2].to_vec();
    for (idx, c) in kept.iter_mut().enumerate() {
        c.card_seq = (idx + 1) as u64;
    }
    let mut churn2 = remote_card("churn-p", 3);
    churn2.kind = ThreadKind::User;
    churn2.project_id = Some("other".into());
    churn2.children = Default::default();
    let mut snapshot2 = kept;
    snapshot2.push(churn2.clone());
    sync(&mut feed_p2, &snapshot2);
    for i in 0..lag_count {
        churn2.card_seq = 4 + i;
        feed_p2.apply(|p| (p.changed(churn2.clone()), ()));
    }

    let mut promoted = HashSet::new();
    let mut saw_reset2 = false;
    loop {
        let frames = until_type(&mut ws2, "cards_caught_up").await;
        for (f, _) in &frames {
            if f["type"] == "cards_reset" && f["machine"]["nodeId"] == "peer-drop" {
                saw_reset2 = true;
            }
            if let Some(card) = f.get("card")
                && card.get("machine").is_none()
            {
                let id = card["id"].as_str().unwrap();
                if hidden_local2.contains(id) {
                    promoted.insert(id.to_owned());
                }
            }
        }
        if saw_reset2 && promoted == hidden_local2 {
            break;
        }
    }
    assert!(saw_reset2);
    assert_eq!(promoted, hidden_local2);
}

#[tokio::test]
async fn cross_machine_cold_peer_sync_reveals_hidden_local_root_launcher() {
    let (_dir, host, url) = push_host().await;
    let local_node = host.this_machine().unwrap().node_id;
    seed_project(&host, "p", 15);
    let hub = RemoteCards::new(NonZeroUsize::new(1000).unwrap());
    *host.remote.lock().unwrap() = Some(hub.clone());

    let mut ws = connect(&url).await;
    let mut req = initial_request();
    req["projectPage"]["launchChildren"] = json!(true);
    req["projectPage"]["crossMachineLaunchChildren"] = json!(true);
    let first = subscribe(&mut ws, None, req).await;
    let shown: HashSet<String> = ids(&first).into_iter().collect();
    let hidden_root = (0..15)
        .map(|i| format!("p-{i:04}"))
        .find(|id| !shown.contains(id))
        .expect("a hidden ordinary local root");
    let page0 = metadata(&first)["pages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p.get("projectId") == Some(&json!("p")) && p.get("nodeId").is_none())
        .expect("initial local project page");
    assert_eq!(page0["totalCount"], 15);
    assert_eq!(page0["remaining"], 5);

    // Cold peer attaches and syncs 12 children launched by the previously-hidden local root.
    let mut feed = hub.attach(machine("cold-peer")).unwrap();
    let remote_children = remote_launched_cards(
        "cold-c",
        12,
        json!({"kind":"launch","threadId":hidden_root,"environmentId":local_node,"environmentLabel":null,"threadTitle":null}),
        100,
    );
    sync(&mut feed, &remote_children);
    let synced = until_type(&mut ws, "cards_caught_up").await;

    // The previously-hidden local root MUST be sent to the client!
    let revealed_local = synced.iter().any(|(f, _)| {
        f.get("card")
            .is_some_and(|c| c.get("machine").is_none() && c["id"] == hidden_root)
    });
    assert!(
        revealed_local,
        "hidden local root {hidden_root} was not revealed on cold peer sync"
    );

    // Full card_page ack updates both project `p` (14 total, 4 remaining) and the new launch page.
    let ack = metadata(&synced);
    assert!(
        ack.get("nodeId").is_none(),
        "expected full card_page ack: {ack}"
    );
    let updated_project = ack["pages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p.get("projectId") == Some(&json!("p")) && p.get("nodeId").is_none())
        .expect("updated local project page");
    assert_eq!(updated_project["totalCount"], 14);
    assert_eq!(updated_project["remaining"], 4);
    let launch_page = ack["pages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p.get("parentThreadId") == Some(&json!(hidden_root)) && p.get("nodeId").is_none())
        .expect("launch page for newly revealed local root");
    assert_eq!(launch_page["totalCount"], 12);
    assert_eq!(launch_page["remaining"], 2);

    // Paging Next on project `p` returns only the remaining 4 ordinary roots (never re-emitting hidden_root).
    let next = terminal_read(
        &mut ws,
        "next-after-cold",
        json!({"kind":"next","projectId":"p","before":updated_project["before"]}),
    )
    .await;
    let next_ids = ids(&next);
    assert_eq!(next_ids.len(), 4);
    assert!(!next_ids.contains(&hidden_root));
    assert_eq!(next.last().unwrap().0["pages"][0]["totalCount"], 14);
    assert_eq!(next.last().unwrap().0["pages"][0]["remaining"], 0);
}

#[tokio::test]
async fn cross_machine_next_excludes_fleet_family_launchers_on_local_and_remote_projects() {
    let (_dir, host, url) = push_host().await;
    let local_node = host.this_machine().unwrap().node_id;
    let hub = RemoteCards::new(NonZeroUsize::new(1000).unwrap());
    *host.remote.lock().unwrap() = Some(hub.clone());

    // Local project `p`: 1 old launcher (only remote children on peer-1) + 15 newer ordinary roots.
    host.store
        .create(
            &ThreadId::from("local-launcher"),
            ThreadCreated {
                title: "local-launcher".into(),
                project_id: Some("p".into()),
                ..created()
            },
        )
        .unwrap();
    seed_project(&host, "p", 15);

    // Remote `peer-1` project `rp`: 1 old launcher (only local children) + 15 newer ordinary roots,
    // plus 3 children launched by `(local_node, "local-launcher")`.
    let mut peer_cards = Vec::new();
    let mut remote_launcher = remote_card("remote-launcher", 1);
    remote_launcher.kind = ThreadKind::User;
    remote_launcher.project_id = Some("rp".into());
    remote_launcher.children = Default::default();
    remote_launcher.updated_at = "2020-01-01T00:00:00Z".into();
    peer_cards.push(remote_launcher);
    for i in 0..15 {
        let mut root = remote_card(&format!("rp-{i:04}"), (i + 2) as u64);
        root.kind = ThreadKind::User;
        root.project_id = Some("rp".into());
        root.children = Default::default();
        root.updated_at = format!("2026-11-01T00:00:{i:02}Z");
        peer_cards.push(root);
    }
    peer_cards.extend(remote_launched_cards(
        "rem-child",
        3,
        json!({"kind":"launch","threadId":"local-launcher","environmentId":local_node,"environmentLabel":null,"threadTitle":null}),
        50,
    ));
    let mut feed = hub.attach(machine("peer-1")).unwrap();
    sync(&mut feed, &peer_cards);

    // 3 local children pointing at `(peer-1, "remote-launcher")`.
    let remote_launcher_lineage: goat2_contracts::LaunchLineage = serde_json::from_value(json!({
        "kind": "launch",
        "threadId": "remote-launcher",
        "environmentId": "peer-1",
        "environmentLabel": null,
        "threadTitle": null
    }))
    .unwrap();
    for i in 0..3 {
        let id = format!("loc-child-{i:04}");
        host.store
            .create(
                &ThreadId::from(id.clone()),
                ThreadCreated {
                    title: id,
                    project_id: Some("other".into()),
                    launched_by: Some(remote_launcher_lineage.clone()),
                    ..created()
                },
            )
            .unwrap();
    }

    let mut ws = connect(&url).await;
    let mut req = initial_request();
    req["projectPage"]["launchChildren"] = json!(true);
    req["projectPage"]["crossMachineLaunchChildren"] = json!(true);
    let first = subscribe(&mut ws, None, req).await;
    let first_pages = metadata(&first)["pages"].as_array().unwrap();
    let local_p = first_pages
        .iter()
        .find(|p| p.get("projectId") == Some(&json!("p")) && p.get("nodeId").is_none())
        .expect("local p page");
    let remote_rp = first_pages
        .iter()
        .find(|p| {
            p.get("projectId") == Some(&json!("rp")) && p.get("nodeId") == Some(&json!("peer-1"))
        })
        .expect("remote rp page");
    assert_eq!(local_p["totalCount"], 15);
    assert_eq!(local_p["remaining"], 5);
    assert_eq!(remote_rp["totalCount"], 15);
    assert_eq!(remote_rp["remaining"], 5);

    // Next on local project `p` must NOT re-emit `local-launcher` and must keep exact counts.
    let next_local = terminal_read(
        &mut ws,
        "next-local-p",
        json!({"kind":"next","projectId":"p","before":local_p["before"]}),
    )
    .await;
    let next_local_ids = ids(&next_local);
    assert_eq!(next_local_ids.len(), 5);
    assert!(!next_local_ids.contains(&"local-launcher".to_owned()));
    assert_eq!(next_local.last().unwrap().0["pages"][0]["totalCount"], 15);
    assert_eq!(next_local.last().unwrap().0["pages"][0]["remaining"], 0);

    // Next on remote `peer-1` project `rp` must NOT re-emit `remote-launcher` and must keep exact counts.
    let next_remote = terminal_read(
        &mut ws,
        "next-remote-rp",
        json!({"kind":"next","nodeId":"peer-1","projectId":"rp","before":remote_rp["before"]}),
    )
    .await;
    let next_remote_ids = ids(&next_remote);
    assert_eq!(next_remote_ids.len(), 5);
    assert!(!next_remote_ids.contains(&"remote-launcher".to_owned()));
    assert_eq!(next_remote.last().unwrap().0["pages"][0]["totalCount"], 15);
    assert_eq!(next_remote.last().unwrap().0["pages"][0]["remaining"], 0);
}

/// `foldExternalJobs`: quiet job threads are neither sent nor counted, one that needs a person is, and a client that
/// does not ask sees what it saw before. What a peer says of its own jobs hides nothing here.
#[tokio::test]
async fn quiet_external_job_threads_leave_the_pages_of_a_client_that_asks() {
    let (_dir, host, url) = push_host().await;
    let hub = RemoteCards::new(NonZeroUsize::new(1000).unwrap());
    let job = goat2_contracts::ExternalJobId::new("job_ours");
    let ours = job.clone();
    hub.set_card_labels(Arc::new(move |_, card| {
        card.external_job_id = (card.id.as_str() < "p-0020").then(|| ours.clone());
    }));
    *host.remote.lock().unwrap() = Some(hub.clone());
    let mut cards = peer_roots(32);
    for card in &mut cards {
        card.external_job_id = Some(goat2_contracts::ExternalJobId::new("job_theirs"));
    }
    let mut feed = hub.attach(machine("remote")).unwrap();
    sync(&mut feed, &cards);

    let mut plain = connect(&url).await;
    let all = subscribe(&mut plain, None, initial_request()).await;
    assert_eq!(metadata(&all)["pages"][0]["totalCount"], 32);

    // Alone, and with the descendant pages the web client asks for.
    for (step, descendants) in [(1, false), (2, true)] {
        let mut ws = connect(&url).await;
        let mut request = initial_request();
        request["projectPage"]["foldExternalJobs"] = json!(true);
        if descendants {
            request["projectPage"]["foldDescendants"] = json!(true);
        }
        let first = subscribe(&mut ws, None, request).await;
        let page = &metadata(&first)["pages"][0];
        assert_eq!((&page["totalCount"], &page["remaining"]), (&json!(12), &json!(2)));
        // The one job thread sent is the one that already waits, from the step before.
        let jobs: Vec<String> = ids(&first)
            .into_iter()
            .filter(|id| id != "t" && id.as_str() < "p-0020")
            .collect();
        let waits: Vec<String> = (1..step).map(|i| format!("p-{i:04}")).collect();
        assert_eq!(jobs, waits);
        let next = terminal_read(
            &mut ws,
            "next",
            json!({"kind":"next","nodeId":"remote","projectId":"p","before":page["before"],"foldExternalJobs":true}),
        )
        .await;
        assert_eq!(ids(&next).len(), 2);
        assert_eq!(next.last().unwrap().0["pages"][0]["remaining"], 0);

        // A hidden job thread that needs the person comes at once, under its job.
        let mut waiting = cards[step].clone();
        waiting.card_seq = 100 + step as u64;
        waiting.open_asks = 1;
        feed.apply(|p| (p.changed(waiting), ()));
        let shown = read(&mut ws).await;
        let card = &shown["card"];
        assert_eq!(card["id"], format!("p-{step:04}"), "{shown}");
        assert_eq!(card["externalJobId"], "job_ours");
    }
}

/// `foldExternalJobs`, `foldDescendants` and `archivedPages` in one request, as the web client sends them: a quiet job
/// thread is in no page, an archived one is only in the archived count, job or not.
#[tokio::test]
async fn job_descendant_and_archived_pages_work_in_one_subscription() {
    let (_dir, host, url) = push_host().await;
    let hub = RemoteCards::new(NonZeroUsize::new(1000).unwrap());
    let ours = goat2_contracts::ExternalJobId::new("job_ours");
    hub.set_card_labels(Arc::new(move |_, card| {
        card.external_job_id = (card.id.as_str() < "p-0004").then(|| ours.clone());
    }));
    *host.remote.lock().unwrap() = Some(hub.clone());
    let mut cards = peer_roots(8);
    // One archived thread of the job, one of no job.
    for i in [0, 7] {
        cards[i].archived_at = Some("2026-12-24T00:00:00Z".into());
    }
    let mut feed = hub.attach(machine("remote")).unwrap();
    sync(&mut feed, &cards);
    let mut ws = connect(&url).await;
    let mut request = initial_request();
    for field in ["foldExternalJobs", "foldDescendants", "archivedPages"] {
        request["projectPage"][field] = json!(true);
    }
    let first = subscribe(&mut ws, None, request).await;
    let mut sent = ids(&first);
    sent.retain(|id| id != "t");
    sent.sort();
    assert_eq!(sent, ["p-0004", "p-0005", "p-0006"]);
    let archived: Vec<&Value> = metadata(&first)["pages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|page| page["archived"] == true && page["nodeId"] == "remote")
        .collect();
    assert_eq!(archived.len(), 1, "{archived:?}");
    assert_eq!(archived[0]["totalCount"], 2);

    let mut waiting = cards[1].clone();
    waiting.card_seq = 100;
    waiting.open_asks = 1;
    feed.apply(|p| (p.changed(waiting), ()));
    let shown = read(&mut ws).await;
    assert_eq!(shown["card"]["id"], "p-0001", "{shown}");
    assert_eq!(shown["card"]["externalJobId"], "job_ours");
}

mod archived {
    include!("project_pages_archived_tests.rs");
}
