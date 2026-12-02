use super::*;

/// PRD perf.md #14 invariant 6: a cards client the queue cap cut off resumes from its cursor
/// (the last cards_caught_up it was sent): no cards_reset, only the cards changed since that
/// cursor, bot_removed for a bot it may still show, then a new cards_caught_up.
#[tokio::test]
async fn a_slow_cards_client_resumes_from_its_cursor_without_a_reset() {
    let (_dir, host, url) = setup_with_options(WsOptions {
        queue_cap_bytes: 64 * 1024,
        ..WsOptions::default()
    })
    .await;
    for i in 0..5 {
        host.store
            .create(&ThreadId::new(format!("a{i}")), created())
            .unwrap();
    }
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
    let cursor = card_cursor(&read_until(&mut ws, |v| v["type"] == "cards_caught_up").await);
    // The client stops reading while about 8 MB of bot changes go by (the fake host lists no
    // bots, so this bot is gone when the client is answered again).
    let big = "b".repeat(4096);
    for i in 0..2000u64 {
        let bot = test_bot("flood", Some(big.clone()));
        host.cards
            .send(CardUpdate::BotChanged(Arc::new(bot)))
            .unwrap();
        if i % 16 == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
    // Two cards change while it is cut off.
    for id in ["t", "a1"] {
        let card = retitle(&host, id, "changed");
        host.cards
            .send(CardUpdate::Changed(Arc::new(card)))
            .unwrap();
    }
    let end = host.store.cards_after(None).cursor;
    let mut frames = Vec::new();
    let resumed = loop {
        let v = read(&mut ws).await;
        if v["type"] == "cards_caught_up" && card_cursor(&v).card_seq == end.card_seq {
            break card_cursor(&v);
        }
        frames.push(v);
    };
    assert_eq!(resumed.epoch, cursor.epoch);
    assert!(
        frames.iter().all(|v| v["type"] != "cards_reset"),
        "no cards_reset for an overflow"
    );
    let mut changed: Vec<(String, u64)> = frames
        .iter()
        .filter(|v| v["type"] == "card_changed")
        .map(|v| {
            let card: goat2_contracts::ThreadCard =
                serde_json::from_value(v["card"].clone()).unwrap();
            (card.id.to_string(), card.card_seq)
        })
        .collect();
    changed.sort();
    changed.dedup_by(|a, b| a.0 == b.0);
    assert_eq!(
        changed
            .iter()
            .map(|(id, _)| id.as_str())
            .collect::<Vec<_>>(),
        ["a1", "t"],
        "only the cards changed since the cursor; untouched cards stay out"
    );
    assert!(changed.iter().all(|(_, seq)| *seq > cursor.card_seq));
    assert!(
        frames
            .iter()
            .any(|v| v["type"] == "bot_removed" && v["botId"] == "flood"),
        "a bot the client may still show and the host no longer has is removed"
    );
}

/// Owner ruling (goat2-design c301485, PRD perf.md #6 "큐 초과 판정"): a cards client the
/// queue cap cut off catches up in place from its last cursor. 10,000 cards; the client reads
/// through cards_caught_up and stops reading; 5% of the cards (500, spread over the set, 100
/// of them changed 26 times) change, enough to overflow the cap; then it reads again. No
/// cards_reset; after the live frames that went out before the drop, one catch-up batch of
/// exactly the 500 changed cards, each once at its latest cardSeq and title; then
/// cards_caught_up at the store's cursor. (An epoch change still answers cards_reset:
/// cards_initial_live_and_epoch_reset, through the same cards_answer.)
#[tokio::test]
async fn an_overflowed_cards_client_catches_up_with_exactly_the_changed_cards() {
    // Each store keeps up to 128 append handles open (StoreOptions::max_open_logs) besides its
    // sqlite files: this store's parallel fixture writers next to the parallel ws:: suite's
    // stores ran past a 256 soft limit (ssh and login shells on macOS) with EMFILE. The test
    // raises it like a host start does.
    crate::server::require_open_files(4096);
    // The fixture store skips fsync (10,000 synced creates take minutes on macOS).
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(LaneAStore::open_unsynced(dir.path()).unwrap().0);
    let (dir, host, url) = setup_on(
        dir,
        store,
        WsOptions {
            queue_cap_bytes: 64 * 1024,
            ..WsOptions::default()
        },
    )
    .await;
    // setup created "t"; 9,999 more make 10,000 cards, created from FIXTURE_WORKERS threads
    // (each create is a few file writes; one at a time took 30-110 s on a loaded Mac, 8
    // threads 20 s on a Mac Studio at load 10).
    const FIXTURE_WORKERS: usize = 16;
    let ids: Vec<String> = std::iter::once("t".to_owned())
        .chain((1..10_000).map(|i| format!("c{i:05}")))
        .collect();
    std::thread::scope(|scope| {
        for part in ids[1..].chunks(ids.len().div_ceil(FIXTURE_WORKERS)) {
            let store = &host.store;
            scope.spawn(move || {
                for id in part {
                    store.create(&ThreadId::new(id.clone()), created()).unwrap();
                }
            });
        }
    });
    let mut ws = connect_slow_reader(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
    // Each read phase has one deadline for all its frames: the host builds the 10,000-card
    // answer before its first frame goes out, and the catch-up waits for the client to read
    // megabytes down. Alone each phase takes a few seconds; inside the parallel ws:: suite on a
    // loaded Mac the whole test took over 60 s, so a fixed 2 s or 10 s per frame could fire.
    const PHASE: Duration = Duration::from_secs(120);
    let first_by = tokio::time::Instant::now() + PHASE;
    let mut first = 0usize;
    let cursor = loop {
        let v = read_by(&mut ws, first_by, || {
            format!("no cards_caught_up within {PHASE:?}: {first} of 10,000 cards read")
        })
        .await;
        match v["type"].as_str() {
            Some("card_changed") => first += 1,
            Some("cards_caught_up") => break card_cursor(&v),
            _ => {}
        }
    };
    assert_eq!(first, 10_000);
    // Every 20th card changes (500), every 100th 25 times more (100 cards, 26 changes each):
    // 3,000 changes with a full-length title, about 2.2 MB of card frames while the client
    // does not read. The cap is 64 KB; the socket buffers (the host's 256 KB send buffer, the
    // client's 4 KB) took about 800 KB more on macOS before the first drop. The first change
    // goes to a card changed once, so the catch-up batch starts with its cardSeq.
    // A round changes each of its cards once, so its appends run on FIXTURE_WORKERS threads
    // (3,000 appends one at a time took 9-14 s); its cards then go to the feed in cardSeq
    // order, as the store published them, a millisecond's pause every 8 so the subscription
    // keeps up with the feed. The client reads nothing until every round is done.
    let changed: Vec<&String> = ids.iter().skip(1).step_by(20).collect();
    assert_eq!(changed.len(), 500);
    let pad = "x".repeat(180);
    let mut sent: Vec<(String, u64)> = Vec::new();
    let mut latest: HashMap<String, (u64, String)> = HashMap::new();
    for round in 0..26 {
        let in_round: Vec<&String> = changed
            .iter()
            .enumerate()
            .filter(|(n, _)| round == 0 || n % 5 == 4)
            .map(|(_, id)| *id)
            .collect();
        let change = |id: &str| {
            let title = format!("{id} change {round} {pad}");
            let card = retitle_in(&host.store, id, &title);
            (title, card)
        };
        // The very first change goes alone, so it holds the lowest cardSeq and goes out first:
        // changed[0] changes only in round 0.
        let (alone, parallel) = in_round.split_at(usize::from(round == 0));
        let mut cards: Vec<(String, goat2_contracts::ThreadCard)> =
            alone.iter().map(|id| change(id)).collect();
        std::thread::scope(|scope| {
            let workers: Vec<_> = parallel
                .chunks(parallel.len().div_ceil(FIXTURE_WORKERS))
                .map(|part| {
                    let change = &change;
                    scope.spawn(move || part.iter().map(|id| change(id)).collect::<Vec<_>>())
                })
                .collect();
            for worker in workers {
                cards.extend(worker.join().unwrap());
            }
        });
        cards.sort_by_key(|(_, card)| card.card_seq);
        if round == 0 {
            assert_eq!(cards[0].1.id.as_str(), changed[0].as_str());
        }
        for (title, card) in cards {
            sent.push((card.id.to_string(), card.card_seq));
            latest.insert(card.id.to_string(), (card.card_seq, title));
            host.cards
                .send(CardUpdate::Changed(Arc::new(card)))
                .unwrap();
            if sent.len().is_multiple_of(8) {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }
    }
    assert_eq!((sent.len(), latest.len()), (3_000, 500));
    let end = host.store.cards_after(None).cursor;
    let mut frames: Vec<(String, u64, String)> = Vec::new();
    let resumed_by = tokio::time::Instant::now() + PHASE;
    let resumed = loop {
        let v = read_by(&mut ws, resumed_by, || {
            format!(
                "no cards_caught_up within {PHASE:?} after {} card frames (last {:?})",
                frames.len(),
                frames.last().map(|(id, seq, _)| (id, seq))
            )
        })
        .await;
        assert_ne!(v["type"], "cards_reset", "{}", v["reason"]);
        match v["type"].as_str() {
            Some("card_changed") => {
                let card: goat2_contracts::ThreadCard =
                    serde_json::from_value(v["card"].clone()).unwrap();
                frames.push((card.id.to_string(), card.card_seq, card.title));
            }
            Some("cards_caught_up") => break card_cursor(&v),
            _ => {}
        }
    };
    assert_eq!(resumed, end, "cards_caught_up at the store's cursor");
    assert_eq!(resumed.epoch, cursor.epoch);
    // The batch starts at the last frame of the first change's card: the live frames before
    // the drop carried it first (if any went out), the batch carries it again.
    let start = frames
        .iter()
        .rposition(|(_, seq, _)| *seq == sent[0].1)
        .expect("the first changed card in the catch-up batch");
    let (live, batch) = frames.split_at(start);
    assert!(
        live.len() < sent.len(),
        "the cap overflowed: {} of {} changes went out live",
        live.len(),
        sent.len()
    );
    assert_eq!(
        live.iter()
            .map(|(id, seq, _)| (id.clone(), *seq))
            .collect::<Vec<_>>(),
        sent[..live.len()],
        "live frames before the drop are the changes in order"
    );
    let mut batch_ids: Vec<&str> = batch.iter().map(|(id, _, _)| id.as_str()).collect();
    batch_ids.sort_unstable();
    batch_ids.dedup();
    assert_eq!(
        (batch.len(), batch_ids.len()),
        (500, 500),
        "the catch-up batch holds each changed card once"
    );
    for (id, seq, title) in batch {
        let (want_seq, want_title) = latest
            .get(id)
            .unwrap_or_else(|| panic!("unchanged card {id} in the catch-up batch"));
        assert_eq!(
            (seq, title),
            (want_seq, want_title),
            "{id} at its latest state"
        );
    }
    // The thread folders go from FIXTURE_WORKERS threads too (the temp dir's own removal, one at a time,
    // took 12-30 s on a loaded Mac).
    let threads = dir.path().join("threads");
    std::thread::scope(|scope| {
        for part in ids.chunks(ids.len().div_ceil(FIXTURE_WORKERS)) {
            let threads = &threads;
            scope.spawn(move || {
                for id in part {
                    std::fs::remove_dir_all(threads.join(id)).unwrap();
                }
            });
        }
    });
    drop(dir);
}

/// A client cut off from the host reconnects with its cursor: only the cards changed since
/// then, no cards_reset. Its cursor came from a cold subscribe right after a deletion, so
/// the cursor must cover that deletion (the store keeps no tombstones and resets any cursor
/// from before one).
#[tokio::test]
async fn a_cards_client_that_reconnects_with_its_cursor_gets_only_the_changes_since() {
    let (_dir, host, url) = setup().await;
    for i in 0..3 {
        host.store
            .create(&ThreadId::new(format!("a{i}")), created())
            .unwrap();
    }
    host.store
        .create(&ThreadId::from("gone"), created())
        .unwrap();
    host.store.delete(&ThreadId::from("gone")).unwrap();
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
    let cursor = card_cursor(&read_until(&mut ws, |v| v["type"] == "cards_caught_up").await);
    drop(ws);
    let card = retitle(&host, "a1", "changed");
    let mut again = connect(&url).await;
    write(
        &mut again,
        json!({"type":"subscribe_cards","subId":"c2","after":cursor}),
    )
    .await;
    let changed = read(&mut again).await;
    assert_eq!(
        (changed["type"].as_str(), changed["card"]["id"].as_str()),
        (Some("card_changed"), Some("a1")),
        "{}",
        changed["type"]
    );
    let resumed = card_cursor(&read(&mut again).await);
    assert_eq!(resumed, host.store.cards_after(None).cursor);
    assert_eq!(resumed.card_seq, card.card_seq);
}
