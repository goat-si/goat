use super::*;

#[tokio::test]
async fn auth_commands_bad_frame_and_page() {
    let (_dir, _host, url) = setup().await;
    let err = tokio_tungstenite::connect_async(format!("{url}?token=bad"))
        .await
        .unwrap_err();
    assert!(matches!(err,tokio_tungstenite::tungstenite::Error::Http(ref r) if r.status()==401));
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"stop_thread","reqId":"1","clientRequestId":"one","threadId":"t"}),
    )
    .await;
    assert_eq!(
        read(&mut ws).await,
        json!({"type":"command_result","reqId":"1","ok":true,"value":{"threadId":"t"}})
    );
    write(
        &mut ws,
        json!({"type":"resume_queue","reqId":"2","clientRequestId":"two","threadId":"t"}),
    )
    .await;
    let refused = read(&mut ws).await;
    assert_eq!(refused["error"]["code"], "permission_denied");
    assert_eq!(refused["error"]["reason"], "not_allowed");
    write(&mut ws, json!({"type":"garbage"})).await;
    assert_eq!(read(&mut ws).await["code"], "bad_frame");
    // A malformed frame's error never quotes its input: serde would echo a credentials value.
    let secret = "SECRET_SENTINEL_ws";
    for frame in [
        json!({"type":"provider_auth_respond","reqId":"s","clientRequestId":"s","instanceId":"codex",
            "flowId":"f","interactionId":"i","response":{"type":"credentials","values":secret}}),
        json!({"type":"provider_auth_respond","reqId":"s","clientRequestId":"s","instanceId":"codex",
            "flowId":"f","interactionId":"i","response":{"type":"terminal","data":secret,"size":secret}}),
        json!({"type":"send_input","reqId":"s","clientRequestId":"s","threadId":"t","text":secret,"mode":secret}),
    ] {
        write(&mut ws, frame).await;
        let reply = read(&mut ws).await;
        assert_eq!(reply["code"], "bad_frame");
        assert!(!reply.to_string().contains(secret), "{reply}");
    }
    ws.send(ClientMessage::Text(
        format!("{{\"values\":\"{secret}").into(),
    ))
    .await
    .unwrap();
    let reply = read(&mut ws).await;
    assert_eq!(reply["code"], "bad_frame");
    assert!(!reply.to_string().contains(secret), "{reply}");
    write(
        &mut ws,
        json!({"type":"read_page","reqId":"3","threadId":"t","before":10,"limit":1}),
    )
    .await;
    let page = read(&mut ws).await;
    assert_eq!(page["type"], "page");
    assert_eq!(page["lines"].as_array().unwrap().len(), 1);
    assert_eq!(page["hasMore"], false);
}
#[tokio::test]
async fn oversized_request_id_gets_small_non_echoing_error() {
    let (_dir, _host, url) = setup().await;
    let mut ws = connect(&url).await;
    let id = "x".repeat(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES - 128);
    write(
        &mut ws,
        json!({"type":"update_settings","reqId":id,"clientRequestId":"c"}),
    )
    .await;
    let reply = read(&mut ws).await;
    assert_eq!(reply["code"], "bad_frame");
    assert!(reply.get("reqId").is_none());
    assert!(reply.to_string().len() < 256);
}
#[tokio::test]
async fn search_threads_answers_from_the_index_outside_the_command_path() {
    let (dir, host, url) = setup().await;
    let mut ws = connect(&url).await;
    // No index on this host: not_available.
    write(
        &mut ws,
        json!({"type":"search_threads","reqId":"s1","clientRequestId":"k1","query":"test"}),
    )
    .await;
    let reply = read(&mut ws).await;
    assert_eq!(
        (
            reply["reqId"].as_str(),
            reply["ok"].as_bool(),
            reply["error"]["reason"].as_str()
        ),
        (Some("s1"), Some(false), Some("not_available")),
        "{reply}"
    );
    let index = crate::search::SearchIndex::open(dir.path()).unwrap();
    index.rebuild(&*host.store).unwrap();
    *host.search.lock().unwrap() = Some(index);
    write(
        &mut ws,
        json!({"type":"search_threads","reqId":"s2","clientRequestId":"k1","query":" test ","limit":10}),
    )
    .await;
    let reply = read(&mut ws).await;
    assert_eq!(
        (
            reply["type"].as_str(),
            reply["reqId"].as_str(),
            reply["ok"].as_bool()
        ),
        (Some("command_result"), Some("s2"), Some(true)),
        "{reply}"
    );
    let found = &reply["value"]["searchThreads"];
    assert_eq!(found["matches"][0]["threadId"], "t", "{reply}");
    assert_eq!(found["matches"][0]["source"], "title", "{reply}");
    assert_eq!(found["matches"][0]["snippet"], "test", "{reply}");
    assert_eq!(
        (
            found["total"].as_u64(),
            found["hasMore"].as_bool(),
            found["indexComplete"].as_bool()
        ),
        (Some(1), Some(false), Some(true)),
        "{reply}"
    );
    assert!(found["nextOffset"].is_null(), "{reply}");
    // Another query under its own key (the real host reserves keys, tests/search_threads.rs).
    write(
        &mut ws,
        json!({"type":"search_threads","reqId":"s3","clientRequestId":"k2","query":"nothing like it"}),
    )
    .await;
    let reply = read(&mut ws).await;
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["value"]["searchThreads"]["total"], 0, "{reply}");
    // v1 query bounds (2..=200 UTF-16 units once trimmed), limit 1..=50 and null options are
    // the frame's own (serde): a bad frame, never a search.
    for frame in [
        json!({"type":"search_threads","reqId":"b1","clientRequestId":"k","query":" a "}),
        json!({"type":"search_threads","reqId":"b2","clientRequestId":"k","query":"x".repeat(201)}),
        json!({"type":"search_threads","reqId":"b3","clientRequestId":"k","query":"test","limit":51}),
        json!({"type":"search_threads","reqId":"b4","clientRequestId":"k","query":"test","limit":0}),
        json!({"type":"search_threads","reqId":"b5","clientRequestId":"k","query":"test","limit":null}),
    ] {
        write(&mut ws, frame.clone()).await;
        let reply = read(&mut ws).await;
        assert_eq!(reply["type"], "error", "{frame} -> {reply}");
    }
}
#[tokio::test]
async fn list_refs_answers_the_folders_refs_or_is_repo_false() {
    let (dir, _host, url) = setup().await;
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &[
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@goat.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-q",
            "-m",
            "one",
        ],
        &["branch", "dev"],
    ] {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env("GIT_CONFIG_GLOBAL", repo.join(".no-global"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("GIT_DIR")
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }
    let mut ws = connect(&url).await;
    let cwd = repo.to_string_lossy().into_owned();
    write(
        &mut ws,
        json!({"type":"list_refs","reqId":"l1","clientRequestId":"k1","cwd":cwd}),
    )
    .await;
    let reply = read(&mut ws).await;
    assert_eq!(
        (
            reply["type"].as_str(),
            reply["reqId"].as_str(),
            reply["ok"].as_bool()
        ),
        (Some("command_result"), Some("l1"), Some(true)),
        "{reply}"
    );
    let list = &reply["value"]["listRefs"];
    assert_eq!(list["isRepo"], true);
    assert_eq!(list["hasPrimaryRemote"], false);
    assert_eq!(list["isAtRepositoryRoot"], true);
    let names: Vec<_> = list["refs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["main", "dev"]);
    assert_eq!(list["refs"][0]["current"], true);
    assert_eq!(
        (list["totalCount"].as_u64(), list["nextCursor"].is_null()),
        (Some(2), true)
    );
    // Same clientRequestId, different arguments: a read is answered afresh, never replayed or refused.
    write(&mut ws, json!({"type":"list_refs","reqId":"l2","clientRequestId":"k1","cwd":cwd,"limit":1,"refKind":"local"})).await;
    let page = read(&mut ws).await;
    assert_eq!(
        page["value"]["listRefs"]["refs"].as_array().unwrap().len(),
        1,
        "{page}"
    );
    assert_eq!(page["value"]["listRefs"]["nextCursor"], 1);
    let plain = dir.path().join("missing").to_string_lossy().into_owned();
    write(
        &mut ws,
        json!({"type":"list_refs","reqId":"l3","clientRequestId":"k3","cwd":plain}),
    )
    .await;
    assert_eq!(
        read(&mut ws).await,
        json!({"type":"command_result","reqId":"l3","ok":true,"value":{"listRefs":{"refs":[],"isRepo":false,"hasPrimaryRemote":false,"nextCursor":null,"totalCount":0}}})
    );
    write(
        &mut ws,
        json!({"type":"list_refs","reqId":"l4","clientRequestId":"k4","cwd":"relative/repo"}),
    )
    .await;
    let refused = read(&mut ws).await;
    assert_eq!(
        (refused["ok"].as_bool(), refused["error"]["reason"].as_str()),
        (Some(false), Some("invalid_request")),
        "{refused}"
    );
    write(
        &mut ws,
        json!({"type":"list_refs","reqId":"l5","clientRequestId":"k5","cwd":cwd,"limit":0}),
    )
    .await;
    let bad = read(&mut ws).await;
    assert_eq!(
        (bad["code"].as_str(), bad["message"].as_str()),
        (Some("bad_frame"), Some("not a valid list_refs frame")),
        "{bad}"
    );
}
#[tokio::test]
async fn cards_initial_live_and_epoch_reset() {
    let (_dir, host, url) = setup().await;
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_cards","subId":"c","after":{"epoch":"old","cardSeq":0}}),
    )
    .await;
    assert_eq!(read(&mut ws).await["reason"], "epoch_changed");
    assert_eq!(read(&mut ws).await["type"], "card_changed");
    assert_eq!(read(&mut ws).await["type"], "cards_caught_up");
    let result = host
        .store
        .append(
            &ThreadId::from("t"),
            vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                title: Some("next".into()),
                ..Default::default()
            }))],
        )
        .unwrap();
    host.cards
        .send(CardUpdate::Changed(Arc::new(result.card)))
        .unwrap();
    assert_eq!(read(&mut ws).await["card"]["title"], "next");
    let bot = BotProfile {
        bot_id: "b".into(),
        name: "bot".into(),
        purpose: "test".into(),
        face: goat2_contracts::BotFace {
            shape: "round".into(),
            color: "blue".into(),
            goat: false,
        },
        role: goat2_contracts::BotRole::Member,
        session_thread_id: "t".into(),
        default_model_selection: test_selection(),
        instructions: None,
        archived_at: None,
    };
    host.cards
        .send(CardUpdate::BotChanged(Arc::new(bot)))
        .unwrap();
    assert_eq!(read(&mut ws).await["bot"]["botId"], "b");
    host.cards
        .send(CardUpdate::BotRemoved { bot_id: "b".into() })
        .unwrap();
    assert_eq!(read(&mut ws).await["botId"], "b");
    let card_seq = host.store.cards_after(None).cursor.card_seq + 1;
    host.store.delete(&ThreadId::from("t")).unwrap();
    host.cards
        .send(CardUpdate::Removed {
            thread_id: "t".into(),
            card_seq,
        })
        .unwrap();
    assert_eq!(read(&mut ws).await["type"], "card_removed");
    // Reconnecting with a cursor from before the deletion resets instead of a delta.
    let mut again = connect(&url).await;
    write(
        &mut again,
        json!({"type":"subscribe_cards","subId":"c2","after":{"epoch":host.store.index_epoch(),"cardSeq":1}}),
    )
    .await;
    let reset = read(&mut again).await;
    assert_eq!(reset["type"], "cards_reset");
    // The store's reason for a cursor older than a deletion (lane A DESIGN.md cursor table).
    assert_eq!(reset["reason"], "thread_missing");
}
/// The host's card relay missed cards across a deletion (core::card_forward): a live
/// subscription answers its client's cursor again, as after an overflow. That cursor is from
/// before the deletion, so the store answers cards_reset with its reason and every card; a
/// second relay reset, with nothing missed past the new cursor, sends no cards_reset.
#[tokio::test]
async fn a_relay_reset_answers_the_client_cursor_again() {
    let (_dir, host, url) = setup().await;
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
    assert_eq!(read(&mut ws).await["type"], "card_changed");
    assert_eq!(read(&mut ws).await["type"], "cards_caught_up");
    // Changes the relay missed: no live frame reaches the subscription for them.
    host.store
        .create(&ThreadId::from("gone"), created())
        .unwrap();
    host.store.delete(&ThreadId::from("gone")).unwrap();
    host.cards
        .send(CardUpdate::Reset(ResetReason::ThreadMissing))
        .unwrap();
    let reset = read(&mut ws).await;
    assert_eq!(
        (reset["type"].as_str(), reset["reason"].as_str()),
        (Some("cards_reset"), Some("thread_missing")),
        "{reset}"
    );
    assert_eq!(read(&mut ws).await["card"]["id"], "t");
    let caught_up = read(&mut ws).await;
    assert_eq!(caught_up["type"], "cards_caught_up");
    assert_eq!(card_cursor(&caught_up), host.store.cards_after(None).cursor);
    host.cards
        .send(CardUpdate::Reset(ResetReason::ThreadMissing))
        .unwrap();
    let again = read(&mut ws).await;
    assert_eq!(again["type"], "cards_caught_up", "{again}");
    assert_eq!(card_cursor(&again), host.store.cards_after(None).cursor);
}
/// A live card the store answer already covered arrives after it (the card relay runs behind
/// the store): a thread the answer showed deleted is not brought back after cards_caught_up.
#[tokio::test]
async fn a_late_card_of_a_thread_the_answer_showed_deleted_is_not_sent() {
    let (_dir, host, url) = setup().await;
    let gone = host
        .store
        .create(&ThreadId::from("gone"), created())
        .unwrap();
    host.store.delete(&ThreadId::from("gone")).unwrap();
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
    assert_eq!(read(&mut ws).await["card"]["id"], "t");
    assert_eq!(read(&mut ws).await["type"], "cards_caught_up");
    // The relay hands on the deleted thread's last card only now, then a real change.
    host.cards
        .send(CardUpdate::Changed(Arc::new(gone.card)))
        .unwrap();
    let next = host
        .store
        .append(
            &ThreadId::from("t"),
            vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                title: Some("next".into()),
                ..Default::default()
            }))],
        )
        .unwrap();
    host.cards
        .send(CardUpdate::Changed(Arc::new(next.card)))
        .unwrap();
    let v = read(&mut ws).await;
    assert_eq!(
        (v["type"].as_str(), v["card"]["id"].as_str()),
        (Some("card_changed"), Some("t")),
        "{v}"
    );
}

/// P5-S: background work held back from start-up (the search backfill) starts only once the
/// socket writer has written a cards subscription's first frames (every card, then
/// `cards_caught_up`); queueing them is not enough.
#[tokio::test]
async fn cards_caught_up_is_signalled_after_the_first_cards_frames() {
    use std::sync::atomic::Ordering::SeqCst;
    let (_dir, host, url) = setup().await;
    let mut ws = connect(&url).await;
    assert_eq!(host.caught_up.load(SeqCst), 0);
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
    assert_eq!(read(&mut ws).await["type"], "card_changed");
    assert_eq!(read(&mut ws).await["type"], "cards_caught_up");
    tokio::time::timeout(Duration::from_secs(2), host.caught_up_signal.notified())
        .await
        .expect("signalled once the frames were written");
    assert_eq!(host.caught_up.load(SeqCst), 1);
}

/// Lane D, Part 1 demo criterion 2: cards are published after the store append, outside any
/// lock, so thread X's card can reach a subscription after thread Y's newer one. X's card
/// still goes out; only an older card of the same thread is dropped.
#[tokio::test]
async fn a_card_published_after_another_threads_newer_card_still_goes_out() {
    let (_dir, host, url) = setup().await;
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
    let first = read(&mut ws).await;
    assert_eq!(first["type"], "card_changed");
    let base: ThreadCard = serde_json::from_value(first["card"].clone()).unwrap();
    assert_eq!(read(&mut ws).await["type"], "cards_caught_up");
    let card = |id: &str, seq: u64, title: &str| {
        let mut c = base.clone();
        c.id = ThreadId::from(id);
        c.card_seq = seq;
        c.title = title.into();
        CardUpdate::Changed(Arc::new(c))
    };
    // Y's card 60 overtakes X's card 50.
    host.cards.send(card("y", 60, "y queued")).unwrap();
    host.cards.send(card("x", 50, "x queued")).unwrap();
    let got = read(&mut ws).await;
    assert_eq!(
        (got["card"]["id"].clone(), got["card"]["cardSeq"].clone()),
        (json!("y"), json!(60))
    );
    let got = read(&mut ws).await;
    assert_eq!(got["card"]["title"], "x queued", "{got}");
    // An older card of the same thread is still dropped.
    host.cards.send(card("x", 45, "x stale")).unwrap();
    host.cards.send(card("x", 51, "x running")).unwrap();
    assert_eq!(read(&mut ws).await["card"]["title"], "x running");
    // A removal follows the same per-thread rule.
    host.cards
        .send(CardUpdate::Removed {
            thread_id: "y".into(),
            card_seq: 61,
        })
        .unwrap();
    host.cards.send(card("y", 59, "y stale")).unwrap();
    host.cards.send(card("x", 52, "x done")).unwrap();
    assert_eq!(read(&mut ws).await["type"], "card_removed");
    assert_eq!(read(&mut ws).await["card"]["title"], "x done");
}

#[test]
fn cards_seen_judges_each_thread_by_its_own_last_card() {
    let x = ThreadId::from("x");
    let y = ThreadId::from("y");
    let mut seen = CardsSeen::from_cursor(10);
    assert!(!seen.fresh(&x, 9), "in the client's cache at its cursor");
    assert!(seen.fresh(&y, 60));
    assert!(
        seen.fresh(&x, 50),
        "another thread's newer card does not hide it"
    );
    assert!(!seen.fresh(&x, 50));
    assert!(!seen.fresh(&x, 45));
}

#[tokio::test]
async fn bearer_header_authorizes_upgrade() {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let (_dir, _host, url) = setup().await;
    let mut request = url.into_client_request().unwrap();
    request
        .headers_mut()
        .insert("Authorization", "Bearer secret".parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::connect_async(request).await.unwrap();
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
    assert_eq!(read(&mut ws).await["type"], "card_changed");
}
