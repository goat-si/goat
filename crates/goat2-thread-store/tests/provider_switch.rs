//! G16 (C5-24): provider.switched moves a started thread to another provider instance; the fold
//! follows the move, clears the engine ref and keeps the move pending until its handoff item
//! settles. The store refuses a move it could not fold safely.
mod common;
use common::*;
use goat2_thread_store::StoreError;
use goat2_thread_store::contract::*;
use serde_json::json;

fn switched(id: &str, to: &str) -> LogEvent {
    serde_json::from_value(json!({"type": "provider.switched",
        "contextHandoffId": id, "providerInstanceId": to,
        "modelSelection": {"instanceId": to, "model": "claude-opus"},
        "fromProviderInstanceId": "codex", "fromModelSelection": {"instanceId": "codex", "model": "gpt-test"},
        "strategy": "full_thread_summary"}))
    .unwrap()
}

fn handoff(run: &str, item_id: &str, id: &str, status: &str) -> LogEvent {
    item(
        run,
        item_id,
        json!({"type": "handoff", "contextHandoffId": id, "fromProviderInstanceIds": ["codex"],
            "toProviderInstanceId": "claude", "strategy": "full_thread_summary", "handoffStatus": status}),
    )
}

fn refused(store: &goat2_thread_store::Store, t: &ThreadId, events: Vec<LogEvent>, needle: &str) {
    let err = store.append(t, events).unwrap_err();
    assert!(
        matches!(&err, StoreError::InvalidEvent(s) if s.contains(needle)),
        "{needle}: {err:?}"
    );
}

/// A started thread with one finished run, on codex.
fn started_thread(store: &goat2_thread_store::Store) -> ThreadId {
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("t", "/w"))
        .unwrap();
    store.append(&t, full_run("r1", "i1", "x")).unwrap();
    t
}

#[test]
fn a_move_follows_the_card_clears_the_engine_ref_and_waits_for_its_handoff() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = started_thread(&store);
    store
        .append(&t, vec![input("q", "queued for the new engine")])
        .unwrap();
    let card = store
        .append(&t, vec![switched("h1", "claude")])
        .unwrap()
        .card;
    assert_eq!(
        card.engine.provider_instance_id,
        ProviderInstanceId::new("claude")
    );
    assert_eq!(card.engine.model_selection.model, "claude-opus");
    assert!(card.engine_ref.is_none());
    assert_eq!(
        card.handoff_pending
            .as_ref()
            .map(|h| h.context_handoff_id.as_str()),
        Some("h1")
    );
    let fold = store.fold(&t).unwrap().unwrap();
    let pending = fold.pending_handoff.clone().unwrap();
    assert_eq!(
        pending.from_provider_instance_id,
        ProviderInstanceId::new("codex")
    );
    assert_eq!(
        pending.to_provider_instance_id,
        ProviderInstanceId::new("claude")
    );
    assert_eq!(
        fold.queued_inputs.len(),
        1,
        "queued inputs stay for the new engine"
    );
    // The first run on the new instance: a handoff item with another id settles nothing; the
    // matching one does, and a failed handoff keeps the move.
    store
        .append(&t, vec![started("r2", &["q"]), accepted("r2")])
        .unwrap();
    refused(
        &store,
        &t,
        vec![handoff("r2", "hx", "h1", "pending")],
        "still pending",
    );
    store
        .append(&t, vec![handoff("r2", "hy", "other", "ready")])
        .unwrap();
    assert!(store.fold(&t).unwrap().unwrap().pending_handoff.is_some());
    let card = store
        .append(&t, vec![handoff("r2", "hz", "h1", "failed")])
        .unwrap()
        .card;
    assert!(card.handoff_pending.is_none());
    assert_eq!(
        card.engine.provider_instance_id,
        ProviderInstanceId::new("claude")
    );
    assert!(store.fold(&t).unwrap().unwrap().pending_handoff.is_none());
    let (rcard, rfold) = replay(dir.path(), "t");
    assert!(same_card(&rcard, &store.card(&t).unwrap().unwrap()));
    assert_eq!(rfold, store.fold(&t).unwrap().unwrap());
}

#[test]
fn a_pending_handoff_survives_a_restart_and_a_rebuild() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (store, _) = open(dir.path());
        let t = started_thread(&store);
        store.append(&t, vec![switched("h1", "claude")]).unwrap();
    }
    let (store, _) = open(dir.path());
    let card = store.card(&tid("t")).unwrap().unwrap();
    assert_eq!(
        card.handoff_pending
            .map(|h| h.context_handoff_id.to_string()),
        Some("h1".into())
    );
    let listed = store.cards_after(None);
    assert!(
        listed
            .cards
            .iter()
            .any(|c| c.id == tid("t") && c.handoff_pending.is_some())
    );
    drop(store);
    std::fs::remove_file(dir.path().join("cards.sqlite")).unwrap();
    std::fs::remove_file(dir.path().join("threads/t/card.json")).unwrap();
    let (store, _) = open(dir.path());
    let fold = store.fold(&tid("t")).unwrap().unwrap();
    assert_eq!(
        fold.pending_handoff.unwrap().context_handoff_id.to_string(),
        "h1"
    );
    assert_eq!(
        store
            .card(&tid("t"))
            .unwrap()
            .unwrap()
            .engine
            .provider_instance_id,
        ProviderInstanceId::new("claude")
    );
}

#[test]
fn a_move_is_refused_unless_the_thread_started_and_nothing_is_in_flight() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    // Not started: G9's thread.changed is the path.
    let fresh = tid("fresh");
    store
        .create_thread(Some(fresh.clone()), created("f", "/w"))
        .unwrap();
    refused(
        &store,
        &fresh,
        vec![switched("h", "claude")],
        "has not started",
    );
    let t = started_thread(&store);
    refused(
        &store,
        &t,
        vec![switched("h", "codex")],
        "already on that instance",
    );
    let mut wrong_model = switched("h", "claude");
    if let LogEvent::ProviderSwitched(e) = &mut wrong_model {
        e.model_selection.instance_id = ProviderInstanceId::new("grok");
    }
    refused(&store, &t, vec![wrong_model], "must name the new instance");
    let mut wrong_from = switched("h", "claude");
    if let LogEvent::ProviderSwitched(e) = &mut wrong_from {
        e.from_model_selection.model = "other".into();
    }
    refused(&store, &t, vec![wrong_from], "from does not match");
    // A run in flight.
    store
        .append(&t, vec![input("i2", "y"), started("r2", &["i2"])])
        .unwrap();
    refused(&store, &t, vec![switched("h", "claude")], "a run is active");
    // A run that may not have reached the engine leaves its inputs held for resend.
    store
        .append(&t, vec![finished("r2", RunOutcome::KnownUnknown)])
        .unwrap();
    refused(&store, &t, vec![switched("h", "claude")], "held for resend");
    store
        .append(&t, vec![resolved("resend:r2", RequestOutcome::Dropped)])
        .unwrap();
    // An input admitted to start a run.
    store.append(&t, vec![starting("i3", "z")]).unwrap();
    refused(&store, &t, vec![switched("h", "claude")], "starting a run");
    store.append(&t, vec![withdrawn("i3")]).unwrap();
    // An engine request raised outside a run (review cc-02 P2) blocks the move until it is
    // resolved; an agent's ask and a usage limit do not.
    store
        .append(&t, vec![request("eng", None, RequestKind::Approval)])
        .unwrap();
    refused(
        &store,
        &t,
        vec![switched("h", "claude")],
        "an engine request is open",
    );
    store
        .append(&t, vec![resolved("eng", RequestOutcome::Cancel)])
        .unwrap();
    let LogEvent::RequestOpened(mut ask) = request("agent-ask", None, RequestKind::Question) else {
        unreachable!()
    };
    ask.origin = Some(RequestOrigin::Agent);
    store
        .append(&t, vec![LogEvent::RequestOpened(ask)])
        .unwrap();
    store
        .append(&t, vec![request("limit", None, RequestKind::UsageLimit)])
        .unwrap();
    // Nothing in flight: the move is taken, and an unknown strategy never is.
    let mut unknown = switched("h", "claude");
    if let LogEvent::ProviderSwitched(e) = &mut unknown {
        e.strategy = serde_json::from_value(json!("from_a_newer_build")).unwrap();
    }
    refused(&store, &t, vec![unknown], "strategy");
    store.append(&t, vec![switched("h", "claude")]).unwrap();
}

/// C5-24 review P1: provider.switched is written as a v 2 line, so a reader without this fold stops
/// at it. This store folds it and the run after it on the new instance; a switch at v 1 is corrupt,
/// and any other line above v 1 still stops the reader as a newer build's.
#[test]
fn the_v2_switch_line_is_folded_with_the_run_after_it() {
    let dir = tempfile::tempdir().unwrap();
    let t = {
        let (store, _) = open(dir.path());
        let t = started_thread(&store);
        store.append(&t, vec![switched("h1", "claude")]).unwrap();
        t
    };
    let raw = log_text(dir.path(), "t");
    let switch_line = raw
        .lines()
        .find(|l| l.contains("\"type\":\"provider.switched\""))
        .unwrap();
    assert!(switch_line.starts_with("{\"v\":2,"), "{switch_line}");
    assert!(
        raw.lines()
            .filter(|l| !l.contains("provider.switched"))
            .skip(1)
            .all(|l| l.starts_with("{\"v\":1,"))
    );
    let next = serde_json::from_str::<LogLine>(raw.lines().last().unwrap())
        .unwrap()
        .seq
        + 1;
    append_raw(
        dir.path(),
        "t",
        format!(
            "{{\"v\":1,\"seq\":{next},\"at\":\"2026-11-28T10:00:01Z\",\"type\":\"run.started\",\"runId\":\"r2\",\"inputIds\":[],\"generation\":1,\"engineRef\":{{\"driver\":\"claudeAgent\",\"id\":\"claude-session\"}}}}\n"
        )
        .as_bytes(),
    );
    std::fs::remove_file(dir.path().join("cards.sqlite")).unwrap();
    std::fs::remove_file(dir.path().join("threads/t/card.json")).unwrap();
    let (store, _) = open(dir.path());
    let card = store.card(&t).unwrap().unwrap();
    assert_eq!(
        card.engine.provider_instance_id,
        ProviderInstanceId::new("claude")
    );
    assert_eq!(card.engine_ref.unwrap().id, "claude-session");
    // r2 was folded (then settled at this start, as any run left active is).
    assert_eq!(store.fold(&t).unwrap().unwrap().counters.runs, 2);
    assert!(card.handoff_pending.is_some());
    drop(store);

    // A provider.switched at v 1 was never written by any build: corrupt.
    let bad = tempfile::tempdir().unwrap();
    {
        let (store, _) = open(bad.path());
        started_thread(&store);
    }
    let seq = serde_json::from_str::<LogLine>(log_text(bad.path(), "t").lines().last().unwrap())
        .unwrap()
        .seq
        + 1;
    append_raw(
        bad.path(),
        "t",
        switch_line
            .replacen("{\"v\":2,", "{\"v\":1,", 1)
            .replacen(
                &format!(
                    "\"seq\":{}",
                    serde_json::from_str::<LogLine>(switch_line).unwrap().seq
                ),
                &format!("\"seq\":{seq}"),
                1,
            )
            .add_newline()
            .as_bytes(),
    );
    std::fs::remove_file(bad.path().join("cards.sqlite")).unwrap();
    let (store, report) = open(bad.path());
    assert!(
        !report.unindexed.is_empty() || store.card(&tid("t")).unwrap().is_none(),
        "{report:?}"
    );
    drop(store);

    // Another type at v 2 (a newer build's) still stops the reader.
    let newer = tempfile::tempdir().unwrap();
    {
        let (store, _) = open(newer.path());
        started_thread(&store);
    }
    let seq = serde_json::from_str::<LogLine>(log_text(newer.path(), "t").lines().last().unwrap())
        .unwrap()
        .seq
        + 1;
    append_raw(
        newer.path(),
        "t",
        format!("{{\"v\":2,\"seq\":{seq},\"at\":\"2026-11-28T10:00:01Z\",\"type\":\"thread.changed\",\"title\":\"x\"}}\n").as_bytes(),
    );
    let (store, _) = open(newer.path());
    assert!(matches!(
        store.read(&tid("t"), None),
        Err(StoreError::UnsupportedEvent { v: 2, .. })
    ));
}

trait AddNewline {
    fn add_newline(self) -> String;
}
impl AddNewline for String {
    fn add_newline(self) -> String {
        self + "\n"
    }
}

/// C5-24 delta P1: compaction can move the switch into a sealed segment, so the hot log starts at
/// the checkpoint after it. That checkpoint holds the pending handoff and is written as v 2, so a
/// reader without the fold stops there too; this store reopens and rebuilds with it still pending.
#[test]
fn a_checkpoint_holding_a_pending_handoff_is_v2_and_survives_compaction() {
    let dir = tempfile::tempdir().unwrap();
    let opts = || goat2_thread_store::StoreOptions {
        compact_bytes: 8 * 1024,
        ..Default::default()
    };
    let t = tid("t");
    {
        let (store, _) = goat2_thread_store::Store::open(dir.path(), opts()).unwrap();
        started_thread(&store);
        store.append(&t, vec![switched("h1", "claude")]).unwrap();
        // A run on the new instance finishes before its handoff item: the checkpoint after its
        // run.finished holds the pending handoff, and the log is now over the threshold.
        let big = "y".repeat(10_000);
        store
            .append(
                &t,
                vec![
                    input("i2", &big),
                    started("r2", &["i2"]),
                    accepted("r2"),
                    finished("r2", RunOutcome::Completed),
                ],
            )
            .unwrap();
        assert!(store.fold(&t).unwrap().unwrap().pending_handoff.is_some());
    }
    let segments: Vec<String> = std::fs::read_dir(dir.path().join("threads/t"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.ends_with(".jsonl.zst"))
        .collect();
    assert!(!segments.is_empty(), "the log was compacted");
    let hot = log_text(dir.path(), "t");
    let first = hot.lines().nth(1).unwrap();
    assert!(first.contains("\"type\":\"checkpoint\""), "{first}");
    assert!(
        first.starts_with("{\"v\":2,"),
        "the cut checkpoint is v 2: {}",
        &first[..40]
    );
    assert!(
        !hot.contains("\"type\":\"provider.switched\""),
        "the switch is in the segment"
    );
    // (a) a plain reopen, and (b) an index rebuild without card.json, which folds from the v 2
    // checkpoint the hot log starts with.
    for rebuild in [false, true] {
        if rebuild {
            std::fs::remove_file(dir.path().join("cards.sqlite")).unwrap();
            std::fs::remove_file(dir.path().join("threads/t/card.json")).unwrap();
        }
        let (store, report) = goat2_thread_store::Store::open(dir.path(), opts()).unwrap();
        assert!(
            report.corrupt.is_empty() && report.unsupported.is_empty(),
            "{report:?}"
        );
        let fold = store.fold(&t).unwrap().unwrap();
        assert_eq!(
            fold.pending_handoff
                .map(|p| p.context_handoff_id.to_string()),
            Some("h1".into()),
            "rebuild {rebuild}"
        );
        let card = store.card(&t).unwrap().unwrap();
        assert!(card.handoff_pending.is_some(), "rebuild {rebuild}");
        assert_eq!(
            card.engine.provider_instance_id,
            ProviderInstanceId::new("claude")
        );
    }
}

/// C5-24 delta 2 P1: while a handoff is pending, card.json and the index row's doc are written as
/// card file v 2 (an older store does not trust them and rebuilds from the log, meeting the v 2
/// line). This store writes and reads them at v 2 (a clean reopen reads no log), and they go back to
/// v 1 once the handoff settles.
#[test]
fn card_files_holding_a_pending_handoff_are_v2_and_still_used() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    let doc_v = |dir: &std::path::Path| -> (u64, u64) {
        let file: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join("threads/t/card.json")).unwrap())
                .unwrap();
        let conn = rusqlite::Connection::open(dir.join("cards.sqlite")).unwrap();
        let doc: String = conn
            .query_row("SELECT doc FROM cards WHERE id = ?1", ["t"], |row| {
                row.get(0)
            })
            .unwrap();
        let row: serde_json::Value = serde_json::from_str(&doc).unwrap();
        (file["v"].as_u64().unwrap(), row["v"].as_u64().unwrap())
    };
    {
        let (store, _) = open(dir.path());
        started_thread(&store);
        assert_eq!(doc_v(dir.path()), (1, 1));
        store.append(&t, vec![switched("h1", "claude")]).unwrap();
        store.flush().unwrap();
    }
    assert_eq!(doc_v(dir.path()), (2, 2));
    {
        let (store, report) = open(dir.path());
        assert_eq!(report.logs_opened, 0, "the v 2 row is used, not rebuilt");
        assert!(store.card(&t).unwrap().unwrap().handoff_pending.is_some());
        let fold = store.fold(&t).unwrap().unwrap();
        assert!(fold.pending_handoff.is_some());
        // Without the index, the v 2 card.json is used for the rebuild (no refold).
        drop(store);
        std::fs::remove_file(dir.path().join("cards.sqlite")).unwrap();
        let (store, report) = open(dir.path());
        assert!(report.refolded.is_empty(), "{report:?}");
        assert!(store.fold(&t).unwrap().unwrap().pending_handoff.is_some());
        // Settle the handoff in the first run on the new instance: back to v 1.
        store
            .append(
                &t,
                vec![
                    input("i2", "z"),
                    started("r2", &["i2"]),
                    accepted("r2"),
                    handoff("r2", "hz", "h1", "ready"),
                    finished("r2", RunOutcome::Completed),
                ],
            )
            .unwrap();
        store.flush().unwrap();
    }
    assert_eq!(doc_v(dir.path()), (1, 1));
}

/// E2's H1 review: a native fork starts with an engine ref but no input. thread.changed already
/// treats it as started (G9 refuses the instance change), so provider.switched must take it, or
/// neither event could move it.
#[test]
fn a_native_fork_with_an_engine_ref_and_no_input_can_move() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("fork");
    let mut fork = created("fork", "/w");
    fork.engine_ref = Some(EngineRef {
        driver: EngineDriver::Codex,
        id: "native-session".into(),
    });
    store.create_thread(Some(t.clone()), fork).unwrap();
    assert!(store.card(&t).unwrap().unwrap().engine_ref.is_some());
    // The pre-start path refuses it ...
    let change = LogEvent::ThreadChanged(Box::new(ThreadChanged {
        provider_instance_id: Some(ProviderInstanceId::new("claude")),
        model_selection: Some(ModelSelection {
            instance_id: ProviderInstanceId::new("claude"),
            model: "claude-opus".into(),
            options: None,
        }),
        ..Default::default()
    }));
    refused(&store, &t, vec![change], "before the thread's first input");
    // ... and the move takes it.
    let card = store
        .append(&t, vec![switched("h1", "claude")])
        .unwrap()
        .card;
    assert_eq!(
        card.engine.provider_instance_id,
        ProviderInstanceId::new("claude")
    );
    assert!(card.engine_ref.is_none());
    assert!(card.handoff_pending.is_some());
}

#[test]
fn bot_threads_allow_consecutive_unused_switches_preserving_origin_handoff() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("bot-thread");
    let mut bot_created = created("bot", "/w");
    bot_created.kind = ThreadKind::Bot;
    store.create_thread(Some(t.clone()), bot_created).unwrap();
    store.append(&t, full_run("r1", "i1", "hi")).unwrap();

    // A -> B (codex -> claude)
    let card = store
        .append(&t, vec![switched("h1", "claude")])
        .unwrap()
        .card;
    assert_eq!(
        card.engine.provider_instance_id,
        ProviderInstanceId::new("claude")
    );
    assert!(card.engine_ref.is_none());

    // B -> C (claude -> antigravity) before any turn ran on B: allowed for bots.
    let to_c: LogEvent = serde_json::from_value(json!({
        "type": "provider.switched",
        "contextHandoffId": "h2",
        "providerInstanceId": "antigravity",
        "modelSelection": {"instanceId": "antigravity", "model": "gemini-3-pro"},
        "fromProviderInstanceId": "claude",
        "fromModelSelection": {"instanceId": "claude", "model": "claude-opus"},
        "strategy": "full_thread_summary"
    }))
    .unwrap();
    let card = store.append(&t, vec![to_c]).unwrap().card;
    assert_eq!(
        card.engine.provider_instance_id,
        ProviderInstanceId::new("antigravity")
    );
    assert_eq!(card.engine.model_selection.model, "gemini-3-pro");
    assert!(card.engine_ref.is_none());
    assert_eq!(
        card.handoff_pending
            .as_ref()
            .map(|h| h.context_handoff_id.as_str()),
        Some("h2")
    );
    let fold = store.fold(&t).unwrap().unwrap();
    let pending = fold.pending_handoff.as_ref().unwrap();
    assert_eq!(
        pending.from_provider_instance_id,
        ProviderInstanceId::new("codex"),
        "origin provider stays codex (the provider that actually ran)"
    );
    assert_eq!(pending.from_model_selection.model, "gpt-test");
    assert_eq!(
        pending.to_provider_instance_id,
        ProviderInstanceId::new("antigravity")
    );

    // C -> A (antigravity -> codex) before any turn ran on C: also allowed and replays cleanly.
    let back_to_a: LogEvent = serde_json::from_value(json!({
        "type": "provider.switched",
        "contextHandoffId": "h3",
        "providerInstanceId": "codex",
        "modelSelection": {"instanceId": "codex", "model": "gpt-6.1-terra"},
        "fromProviderInstanceId": "antigravity",
        "fromModelSelection": {"instanceId": "antigravity", "model": "gemini-3-pro"},
        "strategy": "full_thread_summary"
    }))
    .unwrap();
    let card = store.append(&t, vec![back_to_a]).unwrap().card;
    assert_eq!(
        card.engine.provider_instance_id,
        ProviderInstanceId::new("codex")
    );
    assert!(card.engine_ref.is_none());
    let (rcard, rfold) = replay(dir.path(), "bot-thread");
    assert!(same_card(&rcard, &card));
    assert_eq!(rfold, store.fold(&t).unwrap().unwrap());
    assert_eq!(
        rfold.pending_handoff.unwrap().context_handoff_id.as_str(),
        "h3"
    );
}

fn switched_from(id: &str, from: &str, from_model: &str, to: &str, to_model: &str) -> LogEvent {
    serde_json::from_value(json!({"type": "provider.switched",
        "contextHandoffId": id, "providerInstanceId": to,
        "modelSelection": {"instanceId": to, "model": to_model},
        "fromProviderInstanceId": from, "fromModelSelection": {"instanceId": from, "model": from_model},
        "strategy": "full_thread_summary"}))
    .unwrap()
}

/// Consecutive switches (A -> B -> C and A -> B -> A) before a turn runs supersede the pending
/// handoff cleanly while preserving the original source provider from A.
#[test]
fn consecutive_switches_supersede_pending_handoff_and_preserve_origin() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = started_thread(&store);

    // A (codex) -> B (claude) -> C (grok) before sending a turn.
    store.append(&t, vec![switched("h1", "claude")]).unwrap();
    let card = store
        .append(
            &t,
            vec![switched_from(
                "h2",
                "claude",
                "claude-opus",
                "grok",
                "grok-4",
            )],
        )
        .unwrap()
        .card;
    assert_eq!(
        card.engine.provider_instance_id,
        ProviderInstanceId::new("grok")
    );
    assert_eq!(card.engine.model_selection.model, "grok-4");
    assert!(card.engine_ref.is_none());
    assert_eq!(
        card.handoff_pending
            .as_ref()
            .map(|h| h.context_handoff_id.as_str()),
        Some("h2")
    );
    let fold = store.fold(&t).unwrap().unwrap();
    let pending = fold.pending_handoff.as_ref().unwrap();
    assert_eq!(
        pending.from_provider_instance_id,
        ProviderInstanceId::new("codex")
    );
    assert_eq!(pending.from_model_selection.model, "gpt-test");
    assert_eq!(
        pending.to_provider_instance_id,
        ProviderInstanceId::new("grok")
    );

    // Switch back C (grok) -> A (codex) before sending a turn.
    let card = store
        .append(
            &t,
            vec![switched_from("h3", "grok", "grok-4", "codex", "gpt-test")],
        )
        .unwrap()
        .card;
    assert_eq!(
        card.engine.provider_instance_id,
        ProviderInstanceId::new("codex")
    );
    assert!(card.engine_ref.is_none());
    assert_eq!(
        card.handoff_pending
            .as_ref()
            .map(|h| h.context_handoff_id.as_str()),
        Some("h3")
    );
    let fold = store.fold(&t).unwrap().unwrap();
    let pending = fold.pending_handoff.as_ref().unwrap();
    assert_eq!(
        pending.from_provider_instance_id,
        ProviderInstanceId::new("codex")
    );
    assert_eq!(
        pending.to_provider_instance_id,
        ProviderInstanceId::new("codex")
    );

    // An outdated h1/h2 handoff item does not settle h3; h3 settles it cleanly.
    store
        .append(
            &t,
            vec![input("i2", "go"), started("r2", &["i2"]), accepted("r2")],
        )
        .unwrap();
    store
        .append(&t, vec![handoff("r2", "old-item", "h1", "ready")])
        .unwrap();
    assert!(store.fold(&t).unwrap().unwrap().pending_handoff.is_some());
    store
        .append(&t, vec![handoff("r2", "cur-item", "h3", "ready")])
        .unwrap();
    assert!(store.fold(&t).unwrap().unwrap().pending_handoff.is_none());

    let (rcard, rfold) = replay(dir.path(), "t");
    assert!(same_card(&rcard, &store.card(&t).unwrap().unwrap()));
    assert_eq!(rfold, store.fold(&t).unwrap().unwrap());
}
