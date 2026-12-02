use super::*;

#[tokio::test]
async fn agent_cursor_replays_after_caught_up_then_streams_coalesced_until_the_end() {
    use crate::cursor::{CursorHideReason, ScreenTargetKind, ScreenTargetRef};
    let (_dir, host, url) = setup().await;
    let phases = host.cursor.phases();
    let target = ScreenTargetRef {
        thread_id: ThreadId::from("t"),
        id: "tab".into(),
        kind: ScreenTargetKind::Tab,
        environment_id: "env".into(),
        run_id: "run".into(),
        turn_id: "turn".into(),
        generation: 1,
    };
    let point = |fx| goat2_contracts::AgentCursorPoint { fx, fy: 0.5 };
    let _call = phases.track(&target, 1.into());
    phases.pointed(&target, point(0.25), false);
    tokio::time::sleep(Duration::from_millis(100)).await; // the held move goes out
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    loop {
        if read(&mut ws).await["type"] == "thread_caught_up" {
            break;
        }
    }
    assert_eq!(read(&mut ws).await["text"], "hello");
    // The replay: the live target's latest snapshot, with its point.
    let replay = read(&mut ws).await;
    assert_eq!(replay["type"], "agent_cursor");
    assert_eq!(
        (replay["subId"].as_str(), replay["threadId"].as_str()),
        (Some("s"), Some("t"))
    );
    assert_eq!(replay["snapshot"]["phase"], "moving");
    assert_eq!(replay["snapshot"]["point"]["fx"], 0.25);
    // Live: a burst of moves arrives coalesced, the last point last.
    for i in 0..10 {
        phases.pointed(&target, point(0.5 + i as f64 / 100.0), false);
    }
    let mut last = read(&mut ws).await;
    while last["snapshot"]["point"]["fx"] != 0.59 {
        last = read(&mut ws).await;
    }
    assert_eq!(last["type"], "agent_cursor");
    // A thread reset replays the thread; the live cursor comes back in that burst.
    let epoch = host.store.thread_epoch(&ThreadId::from("t")).unwrap();
    host.lines
        .send(ThreadLive::Reset {
            epoch,
            reason: ResetReason::TooFarBehind,
        })
        .unwrap();
    assert_eq!(read(&mut ws).await["type"], "thread_reset");
    loop {
        if read(&mut ws).await["type"] == "thread_caught_up" {
            break;
        }
    }
    assert_eq!(read(&mut ws).await["text"], "hello");
    let again_after_reset = read(&mut ws).await;
    assert_eq!(again_after_reset["type"], "agent_cursor");
    assert_eq!(again_after_reset["snapshot"]["point"]["fx"], 0.59);
    // The end: a final hidden snapshot, so a reconnect draws nothing stale.
    phases.ended(&target, CursorHideReason::Ended);
    let end = read(&mut ws).await;
    assert_eq!(end["snapshot"]["phase"], "hidden");
    let mut again = connect(&url).await;
    write(
        &mut again,
        json!({"type":"subscribe_thread","subId":"s2","threadId":"t"}),
    )
    .await;
    loop {
        if read(&mut again).await["type"] == "thread_caught_up" {
            break;
        }
    }
    assert_eq!(read(&mut again).await["text"], "hello");
    assert!(
        tokio::time::timeout(Duration::from_millis(150), again.next())
            .await
            .is_err(),
        "no stale cursor replayed"
    );
}
#[tokio::test]
async fn thread_replay_cursors_stream_resync_and_page() {
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("t");
    let epoch = host.store.thread_epoch(&id).unwrap();
    for _ in 0..3 {
        host.store
            .append(&id, vec![LogEvent::ThreadChanged(Box::default())])
            .unwrap();
    }
    let mut ws = connect(&url).await;
    write(&mut ws,json!({"type":"subscribe_thread","subId":"s","threadId":"t","after":{"epoch":epoch,"seq":2}})).await;
    assert_eq!(read(&mut ws).await["line"]["seq"], 3);
    assert_eq!(read(&mut ws).await["line"]["seq"], 4);
    assert_eq!(read(&mut ws).await["type"], "thread_caught_up");
    assert_eq!(read(&mut ws).await["text"], "hello");
    host.lines
        .send(ThreadLive::Text {
            stream: 1,
            item_id: ItemId::from("item"),
            stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
            offset: 5,
            text: "!".into(),
        })
        .unwrap();
    assert_eq!(read(&mut ws).await["offset"], 5);
    write(
        &mut ws,
        json!({"type":"resync_item","subId":"s","itemId":"item"}),
    )
    .await;
    assert_eq!(read(&mut ws).await["text"], "hello!");
    write(
        &mut ws,
        json!({"type":"read_page","reqId":"p","threadId":"t","before":5,"limit":2}),
    )
    .await;
    assert_eq!(read(&mut ws).await["hasMore"], true);
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"missing","threadId":"missing"}),
    )
    .await;
    assert_eq!(read(&mut ws).await["reason"], "thread_missing");
    for (sub, cursor, reason) in [
        ("old", json!({"epoch":"old","seq":1}), "epoch_changed"),
        ("invalid", json!({"epoch":epoch,"seq":99}), "invalid_cursor"),
    ] {
        write(
            &mut ws,
            json!({"type":"subscribe_thread","subId":sub,"threadId":"t","after":cursor}),
        )
        .await;
        assert_eq!(read(&mut ws).await["reason"], reason);
        for _ in 0..4 {
            assert_eq!(read(&mut ws).await["type"], "thread_event");
        }
        assert_eq!(read(&mut ws).await["type"], "thread_caught_up");
        let _ = read(&mut ws).await;
    }
    write(&mut ws,json!({"type":"subscribe_thread","subId":"equal","threadId":"t","after":{"epoch":epoch,"seq":4}})).await;
    assert_eq!(read(&mut ws).await["type"], "thread_caught_up");
    let _ = read(&mut ws).await;
}
#[tokio::test]
async fn too_far_behind_resets() {
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("t");
    let epoch = host.store.thread_epoch(&id).unwrap();
    host.store
        .append(
            &id,
            (0..129)
                .map(|_| LogEvent::ThreadChanged(Box::default()))
                .collect(),
        )
        .unwrap();
    let mut ws = connect(&url).await;
    write(&mut ws,json!({"type":"subscribe_thread","subId":"s","threadId":"t","after":{"epoch":epoch,"seq":1}})).await;
    assert_eq!(read(&mut ws).await["reason"], "too_far_behind");
}
/// A store whose first read after `trigger` appends `then` right after reading: a run finishing (and its
/// checkpoint landing) in the middle of a resume replay.
pub(super) struct Racing {
    pub(super) inner: Arc<LaneAStore>,
    pub(super) trigger: u64,
    pub(super) then: std::sync::Mutex<Option<Vec<LogEvent>>>,
    /// Epochs to answer first, in order (a recreate seen between reads), then the real one.
    pub(super) epochs: std::sync::Mutex<Vec<Epoch>>,
    /// What the next read_page answers instead of the store, once (a page the real store
    /// cannot hold: one line over the host frame cap).
    pub(super) page: std::sync::Mutex<Option<(Vec<LogLine>, bool)>>,
}

impl crate::store::ThreadStore for Racing {
    fn index_epoch(&self) -> Epoch {
        self.inner.index_epoch()
    }
    fn create(
        &self,
        id: &ThreadId,
        c: ThreadCreated,
    ) -> crate::store::StoreResult<crate::store::Appended> {
        self.inner.create(id, c)
    }
    fn append(
        &self,
        id: &ThreadId,
        e: Vec<LogEvent>,
    ) -> crate::store::StoreResult<crate::store::Appended> {
        self.inner.append(id, e)
    }
    fn card(&self, id: &ThreadId) -> Option<goat2_contracts::ThreadCard> {
        self.inner.card(id)
    }
    fn fold(&self, id: &ThreadId) -> Option<goat2_contracts::Fold> {
        self.inner.fold(id)
    }
    fn cards(&self) -> Vec<goat2_contracts::ThreadCard> {
        self.inner.cards()
    }
    fn cards_after(&self, a: Option<&goat2_contracts::CardCursor>) -> crate::store::CardsAfter {
        self.inner.cards_after(a)
    }
    fn subscribe_cards(
        &self,
        a: Option<&goat2_contracts::CardCursor>,
    ) -> (
        crate::store::CardsAfter,
        std::sync::mpsc::Receiver<crate::store::StoreCardUpdate>,
    ) {
        self.inner.subscribe_cards(a)
    }
    fn delete(&self, id: &ThreadId) -> crate::store::StoreResult<()> {
        self.inner.delete(id)
    }
    fn thread_epoch(&self, id: &ThreadId) -> Option<Epoch> {
        let mut queued = self.epochs.lock().unwrap();
        if queued.is_empty() {
            self.inner.thread_epoch(id)
        } else {
            Some(queued.remove(0))
        }
    }
    fn last_seq(&self, id: &ThreadId) -> Option<u64> {
        self.inner.last_seq(id)
    }
    fn read_after(&self, id: &ThreadId, after: u64) -> crate::store::StoreResult<Vec<LogLine>> {
        let lines = self.inner.read_after(id, after)?;
        if after == self.trigger
            && let Some(events) = self.then.lock().unwrap().take()
        {
            self.inner.append(id, events)?;
        }
        Ok(lines)
    }
    fn read_page(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> crate::store::StoreResult<(Vec<LogLine>, bool)> {
        if let Some(page) = self.page.lock().unwrap().take() {
            return Ok(page);
        }
        self.inner.read_page(id, before, limit)
    }
    fn read_blob(
        &self,
        id: &ThreadId,
        b: &goat2_contracts::BlobRef,
    ) -> crate::store::StoreResult<Vec<u8>> {
        self.inner.read_blob(id, b)
    }
    fn latest_checkpoint_seq(&self, id: &ThreadId) -> crate::store::StoreResult<Option<u64>> {
        self.inner.latest_checkpoint_seq(id)
    }
    fn latest_run_started(
        &self,
        id: &ThreadId,
    ) -> crate::store::StoreResult<Option<goat2_contracts::RunId>> {
        self.inner.latest_run_started(id)
    }
    fn flush(&self) -> crate::store::StoreResult<()> {
        self.inner.flush()
    }
}

/// Review P2: a run that finishes during a resume replay writes a checkpoint past the
/// replay's end; the history still folds from a checkpoint inside the replay's range.
#[test]
fn a_run_finishing_during_a_resume_keeps_the_native_history() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
    let id = ThreadId::from("t");
    store.create(&id, created()).unwrap();
    let ev = |v: serde_json::Value| serde_json::from_value::<LogEvent>(v).unwrap();
    let agent = |run: &str, sub: &str| {
        ev(json!({"type": "item.completed", "runId": run, "item": {
            "id": format!("item-{sub}"), "threadId": "t", "runId": run, "providerThreadId": null,
            "providerTurnId": "turn-1", "nativeItemRef": null, "parentItemId": null,
            "ordinal": 1, "status": "completed", "title": null,
            "startedAt": null, "completedAt": "2026-11-30T00:00:00Z",
            "updatedAt": "2026-11-30T00:00:00Z",
            "type": "subagent", "subagentId": sub, "origin": "provider_native",
            "driver": "codex", "providerInstanceId": "codex", "childThreadId": null,
            "prompt": "p", "result": null,
        }, "engineLocator": {"turnId": "turn-1", "itemId": format!("item-{sub}")}}))
    };
    let run = |n: &str, input: &str| {
        vec![
            ev(
                json!({"type": "input.accepted", "inputId": input, "from": {"kind": "user"}, "mode": "followup",
                "text": "x", "attachments": [], "clientRequestId": format!("cr-{input}"), "startsRun": false}),
            ),
            ev(
                json!({"type": "run.started", "runId": n, "inputIds": [input], "generation": 1,
                "engineRef": {"driver": "codex", "id": "codex-thread-1"}}),
            ),
        ]
    };
    let mut events = run("r1", "i1");
    events.push(agent("r1", "earlier"));
    events.push(ev(
        json!({"type": "run.finished", "runId": "r1", "outcome": "completed"}),
    ));
    events.extend(run("r2", "i2"));
    events.push(agent("r2", "running"));
    store.append(&id, events).unwrap();
    let cursor = ThreadCursor {
        epoch: store.thread_epoch(&id).unwrap(),
        seq: store.last_seq(&id).unwrap(),
    };
    let racing = Racing {
        inner: store.clone(),
        trigger: cursor.seq,
        then: std::sync::Mutex::new(Some(vec![ev(
            json!({"type": "run.finished", "runId": "r2", "outcome": "completed"}),
        )])),
        epochs: std::sync::Mutex::new(Vec::new()),
        page: std::sync::Mutex::new(None),
    };
    let replay = super::replay(&racing, &id, Some(cursor), None).unwrap();
    let mut subs: Vec<String> = replay
        .native
        .agents
        .iter()
        .map(|a| a.subagent_id.clone())
        .collect();
    subs.sort();
    assert_eq!(subs, ["earlier", "running"]);
    assert_eq!(replay.native.from, Some(1));
}

/// Review P3: an epoch that moved between the reads (a recreate under the same id) makes
/// the replay read again, so it answers one thread's state, never a mix.
#[test]
fn an_epoch_moving_during_the_replay_reads_again() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
    let id = ThreadId::from("t");
    store.create(&id, created()).unwrap();
    let real = store.thread_epoch(&id).unwrap();
    let racing = Racing {
        inner: store.clone(),
        trigger: u64::MAX,
        then: std::sync::Mutex::new(None),
        // The first read sees an old epoch; the check after it sees the real one.
        epochs: std::sync::Mutex::new(vec![Epoch::new("old")]),
        page: std::sync::Mutex::new(None),
    };
    let replay = super::replay(&racing, &id, None, None).unwrap();
    assert_eq!(
        replay.epoch, real,
        "read again with the thread's current epoch"
    );
}

/// G28: reopening a finished thread shows its latest turns. The run-end checkpoint and late
/// items after it are not enough: the fresh replay starts at the checkpoint before the latest
/// ten turns' inputs (queued ones too), taking turns before the latest only within 1 MiB
/// (v1 TimelineHistoryControl.tsx:4-20, threadHistoryPaging.ts:16-21 @ 916b5ccc1b2).
#[tokio::test]
async fn a_reopened_finished_thread_replays_its_latest_turns() {
    let (_dir, host, url) = setup().await;
    let ev = |v: serde_json::Value| serde_json::from_value::<LogEvent>(v).unwrap();
    let input = |id: &str| {
        ev(
            json!({"type": "input.accepted", "inputId": id, "from": {"kind": "user"},
            "mode": "followup", "text": format!("question {id}"), "attachments": [],
            "clientRequestId": format!("cr-{id}"), "startsRun": false}),
        )
    };
    let started = |run: &str, inputs: &[&str]| {
        ev(
            json!({"type": "run.started", "runId": run, "inputIds": inputs, "generation": 1,
            "engineRef": {"driver": "codex", "id": "codex-thread-1"}}),
        )
    };
    let finished =
        |run: &str| ev(json!({"type": "run.finished", "runId": run, "outcome": "completed"}));
    let item = |run: &str, item_id: &str| {
        ev(json!({"type": "item.completed", "runId": run, "item": {
            "id": item_id, "threadId": "t", "runId": run, "providerThreadId": null,
            "providerTurnId": "turn-1", "nativeItemRef": null, "parentItemId": null,
            "ordinal": 1, "status": "completed", "title": null,
            "startedAt": null, "completedAt": "2026-11-30T00:00:00Z",
            "updatedAt": "2026-11-30T00:00:00Z",
            "type": "subagent", "subagentId": item_id, "origin": "provider_native",
            "driver": "codex", "providerInstanceId": "codex", "childThreadId": null,
            "prompt": "task", "result": null,
        }, "engineLocator": {"turnId": "turn-1", "itemId": item_id}}))
    };
    // The replayed lines of a fresh subscribe, up to thread_caught_up.
    let fresh = |thread: &'static str| {
        let url = url.clone();
        async move {
            let mut ws = connect(&url).await;
            write(
                &mut ws,
                json!({"type":"subscribe_thread","subId":"s","threadId":thread}),
            )
            .await;
            let mut lines = Vec::new();
            loop {
                let v = read(&mut ws).await;
                match v["type"].as_str() {
                    Some("thread_event") => lines.push(v["line"].clone()),
                    Some("thread_caught_up") => break lines,
                    _ => {}
                }
            }
        }
    };
    let kinds = |lines: &[serde_json::Value]| {
        lines
            .iter()
            .map(|l| {
                let k = l["type"].as_str().unwrap().to_owned();
                match l["inputId"].as_str().or(l["runId"].as_str()) {
                    Some(of) if k != "checkpoint" => format!("{k}:{of}"),
                    _ => k,
                }
            })
            .collect::<Vec<_>>()
    };
    let turn = |thread: &ThreadId, n: usize, items: Vec<LogEvent>| {
        let (i, r) = (format!("i{n}"), format!("r{n}"));
        let mut events = vec![input(&i), started(&r, &[i.as_str()])];
        events.extend(items);
        events.push(finished(&r));
        host.store.append(thread, events).unwrap();
    };
    let first_input = |shown: &[String]| {
        shown
            .iter()
            .find(|k| k.starts_with("input.accepted:"))
            .cloned()
            .unwrap_or_default()
    };
    // Short history: two turns open whole, from the log's start.
    let simple = ThreadId::from("t");
    for n in 1..=2 {
        turn(&simple, n, vec![item(&format!("r{n}"), &format!("a{n}"))]);
    }
    let shown = kinds(&fresh("t").await);
    assert_eq!(
        shown.first().map(String::as_str),
        Some("thread.created"),
        "{shown:?}"
    );
    assert_eq!(first_input(&shown), "input.accepted:i1");
    // Eleven turns and late items of the last after its checkpoint: the replay opens with
    // the latest ten (v1's 10 turns), from the checkpoint before the second, then the late
    // items.
    let long = ThreadId::from("l");
    host.store.create(&long, created()).unwrap();
    for n in 1..=11 {
        turn(&long, n, vec![item(&format!("r{n}"), &format!("a{n}"))]);
    }
    host.store
        .append(&long, vec![item("r11", "late-1"), item("r11", "late-2")])
        .unwrap();
    let shown = kinds(&fresh("l").await);
    assert_eq!(
        shown[..3].to_vec(),
        vec!["checkpoint", "input.accepted:i2", "run.started:r2"],
        "{shown:?}"
    );
    assert!(
        !shown.contains(&"input.accepted:i1".to_owned()),
        "{shown:?}"
    );
    assert_eq!(
        shown[shown.len() - 3..].to_vec(),
        vec!["checkpoint", "item.completed:r11", "item.completed:r11"],
        "the late items after the last checkpoint"
    );
    // The oldest of the ten took an input queued during the run before it: the replay
    // reaches back to the checkpoint before that input, so its question shows.
    let queued = ThreadId::from("q");
    host.store.create(&queued, created()).unwrap();
    turn(&queued, 0, vec![]);
    host.store
        .append(
            &queued,
            vec![
                input("i1"),
                started("r1", &["i1"]),
                input("i2"),
                finished("r1"),
            ],
        )
        .unwrap();
    host.store
        .append(&queued, vec![started("r2", &["i2"]), finished("r2")])
        .unwrap();
    for n in 3..=11 {
        turn(&queued, n, vec![]);
    }
    let shown = kinds(&fresh("q").await);
    assert_eq!(
        shown.first().map(String::as_str),
        Some("checkpoint"),
        "{shown:?}"
    );
    assert_eq!(first_input(&shown), "input.accepted:i1");
    assert!(shown.contains(&"input.accepted:i2".to_owned()), "{shown:?}");
    assert!(
        !shown.contains(&"input.accepted:i0".to_owned()),
        "{shown:?}"
    );
    // Older turns only while they fit 1 MiB (v1 threadHistoryPaging.ts:21): two turns of
    // ~600 KB each before a small latest one open with the latest and one of them.
    let big = ThreadId::from("b");
    host.store.create(&big, created()).unwrap();
    let heavy = |run: &str| {
        (0..15)
            .map(|k| {
                ev(json!({"type": "item.completed", "runId": run, "item": {
                    "id": format!("{run}-{k}"), "threadId": "b", "runId": run,
                    "providerThreadId": null, "providerTurnId": "turn-1",
                    "nativeItemRef": null, "parentItemId": null, "ordinal": k,
                    "status": "completed", "title": null, "startedAt": null,
                    "completedAt": "2026-11-30T00:00:00Z",
                    "updatedAt": "2026-11-30T00:00:00Z",
                    "type": "subagent", "subagentId": format!("{run}-{k}"),
                    "origin": "provider_native", "driver": "codex",
                    "providerInstanceId": "codex", "childThreadId": null,
                    "prompt": "w".repeat(40 * 1024), "result": null,
                }, "engineLocator": {"turnId": "turn-1", "itemId": format!("{run}-{k}")}}))
            })
            .collect::<Vec<_>>()
    };
    turn(&big, 1, heavy("r1"));
    turn(&big, 2, heavy("r2"));
    turn(&big, 3, vec![]);
    let shown = kinds(&fresh("b").await);
    assert_eq!(
        shown.first().map(String::as_str),
        Some("checkpoint"),
        "{shown:?}"
    );
    assert_eq!(first_input(&shown), "input.accepted:i2");
}

/// The native agent history rides on thread_caught_up from the fold the snapshot stands for:
/// an agent finished before the latest checkpoint (whose line the replay does not resend)
/// is still listed, on a fresh subscribe and on a resume from a cursor (lane C C5-8).
#[tokio::test]
async fn thread_caught_up_carries_native_agents_from_before_the_checkpoint() {
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("t");
    let ev = |v: serde_json::Value| serde_json::from_value::<LogEvent>(v).unwrap();
    let item = |run: &str, item_id: &str, sub: &str| {
        ev(json!({"type": "item.completed", "runId": run, "item": {
            "id": item_id, "threadId": "t", "runId": run, "providerThreadId": null,
            "providerTurnId": "turn-1", "nativeItemRef": null, "parentItemId": null,
            "ordinal": 1, "status": "completed", "title": format!("title {sub}"),
            "startedAt": null, "completedAt": "2026-11-30T00:00:00Z",
            "updatedAt": "2026-11-30T00:00:00Z",
            "type": "subagent", "subagentId": sub, "origin": "provider_native",
            "driver": "codex", "providerInstanceId": "codex", "childThreadId": null,
            "prompt": format!("task {sub}"), "result": null,
        }, "engineLocator": {"turnId": "turn-1", "itemId": item_id}}))
    };
    let run = |n: &str, input: &str| {
        vec![
            ev(
                json!({"type": "input.accepted", "inputId": input, "from": {"kind": "user"}, "mode": "followup",
                "text": "x", "attachments": [], "clientRequestId": format!("cr-{input}"), "startsRun": false}),
            ),
            ev(
                json!({"type": "run.started", "runId": n, "inputIds": [input], "generation": 1,
                "engineRef": {"driver": "codex", "id": "codex-thread-1"}}),
            ),
        ]
    };
    // No checkpoint yet (one run in progress): the fold starts at thread.created.
    let mut only = run("r0", "i0");
    only.push(item("r0", "a0", "first-run"));
    host.store.append(&id, only).unwrap();
    let mut early = connect(&url).await;
    write(
        &mut early,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    let none_yet = loop {
        let v = read(&mut early).await;
        if v["type"] == "thread_caught_up" {
            break v;
        }
    };
    assert_eq!(
        (
            none_yet["nativeAgents"][0]["subagentId"].clone(),
            none_yet["nativeAgentsFrom"].clone()
        ),
        (json!("first-run"), json!(1))
    );
    host.store
        .append(
            &id,
            vec![ev(
                json!({"type": "run.finished", "runId": "r0", "outcome": "completed"}),
            )],
        )
        .unwrap();
    let mut first = run("r1", "i1");
    first.push(item("r1", "a1", "before-checkpoint"));
    first.push(ev(
        json!({"type": "run.finished", "runId": "r1", "outcome": "completed"}),
    ));
    host.store.append(&id, first).unwrap();
    // Ten more finished turns, so a fresh replay (the latest ten turns, G28) starts past r1's
    // checkpoint and does not resend the agent finished before it.
    for n in 0..10 {
        let (r, i) = (format!("f{n}"), format!("fi{n}"));
        let mut filler = run(&r, &i);
        filler.push(ev(
            json!({"type": "run.finished", "runId": r, "outcome": "completed"}),
        ));
        host.store.append(&id, filler).unwrap();
    }
    let mut second = run("r2", "i2");
    second.push(item("r2", "a2", "after-checkpoint"));
    host.store.append(&id, second).unwrap();
    let caught_up = |v: &serde_json::Value| {
        let mut subs: Vec<String> = v["nativeAgents"]
            .as_array()
            .unwrap_or(&Vec::new())
            .iter()
            .map(|a| a["subagentId"].as_str().unwrap().to_owned())
            .collect();
        subs.sort();
        (subs, v["nativeAgentsFrom"].clone())
    };
    let expected = (
        vec![
            "after-checkpoint".to_owned(),
            "before-checkpoint".to_owned(),
            "first-run".to_owned(),
        ],
        json!(1),
    );
    // Fresh subscribe: the replay starts at the checkpoint (seq of r1's finish + 1).
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    let mut seqs = Vec::new();
    let done = loop {
        let v = read(&mut ws).await;
        if v["type"] == "thread_caught_up" {
            break v;
        }
        if let Some(seq) = v["line"]["seq"].as_u64() {
            seqs.push(seq);
        }
    };
    assert!(
        seqs.first().is_some_and(|s| *s > 1),
        "replayed from the checkpoint: {seqs:?}"
    );
    assert_eq!(caught_up(&done), expected);
    // Resume from that cursor: nothing to replay, same history.
    let cursor = done["cursor"].clone();
    let mut again = connect(&url).await;
    write(
        &mut again,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t","after":cursor}),
    )
    .await;
    let resumed = loop {
        let v = read(&mut again).await;
        if v["type"] == "thread_caught_up" {
            break v;
        }
    };
    assert_eq!(caught_up(&resumed), expected);
}
