//! Raw frame ingress (P12-9): which host frames the phone's reader keeps in Rust, which go on to JavaScript, and that
//! what Rust keeps equals what `ingest_batch` builds from the same frames.

mod support;

use goat2_client_core::{Change, LogEvent, StreamKind, StreamScope, ThreadKey};
use goat2_client_ffi::{
    ClientCoreEngine, ClientCoreError, EngineConfig, IngestFrame, MAX_ROUTES, NEVER_TAKEN_TYPES,
    RawIngestAction, RawIngestDecision, WindowRequest,
};
use serde_json::{Value, json};
use std::sync::Arc;
use support::{ManualClock, Recorder, append, cursor, log, scope, within_deadline};

use RawIngestAction::{Consumed, ConsumedAndPassthrough, Passthrough};

fn engine() -> (Arc<ClientCoreEngine>, ManualClock) {
    let clock = ManualClock::default();
    let engine =
        ClientCoreEngine::with_clock(EngineConfig::default(), Box::new(clock.clone())).unwrap();
    (Arc::new(engine), clock)
}

/// An engine routing subscription `sub-1` to thread `t`, with its change drainer subscribed.
fn routed() -> (Arc<ClientCoreEngine>, ManualClock) {
    let (engine, clock) = engine();
    assert!(
        engine
            .route_subscription("sub-1".into(), scope("t"))
            .unwrap()
    );
    engine.subscribe(Arc::new(Recorder::default())).unwrap();
    (engine, clock)
}

fn ingest(engine: &ClientCoreEngine, frame: &Value) -> RawIngestDecision {
    engine.classify_and_ingest_raw(frame.to_string()).unwrap()
}

fn action(engine: &ClientCoreEngine, frame: &Value) -> RawIngestAction {
    ingest(engine, frame).action
}

fn text_append(sub: &str, thread: &str, item: &str, offset: u64, text: &str) -> Value {
    json!({ "type": "text_append", "subId": sub, "threadId": thread, "itemId": item, "offset": offset, "text": text })
}

fn line(sub: &str, thread: &str, line: Value) -> Value {
    json!({ "type": "thread_event", "subId": sub, "threadId": thread, "line": line })
}

fn run_started(seq: u64, run: &str) -> Value {
    json!({ "v": 1, "seq": seq, "at": "2026-12-12T00:00:00Z", "type": "run.started", "runId": run, "inputIds": [],
        "generation": 1, "engineRef": null })
}

fn item_completed(seq: u64, run: &str, item: Value) -> Value {
    json!({ "v": 1, "seq": seq, "at": "2026-12-12T00:00:00Z", "type": "item.completed", "runId": run, "item": item,
        "engineLocator": null })
}

fn run_finished(seq: u64, run: &str) -> Value {
    json!({ "v": 1, "seq": seq, "at": "2026-12-12T00:00:00Z", "type": "run.finished", "runId": run,
        "outcome": "completed" })
}

fn drained(engine: &ClientCoreEngine) -> Vec<Change> {
    let mut changes = Vec::new();
    loop {
        let batch = engine.drain_changes(1 << 20).unwrap();
        changes.extend(batch.changes);
        if !batch.has_more {
            return changes;
        }
    }
}

fn texts(engine: &ClientCoreEngine, scope: StreamScope) -> Vec<(String, u64, String)> {
    engine
        .snapshot_window(
            scope,
            WindowRequest {
                source_thread: None,
                after: None,
                byte_budget: 1 << 20,
            },
        )
        .unwrap()
        .entries
        .into_iter()
        .map(|entry| match entry {
            goat2_client_ffi::WindowEntry::Text { snapshot } => {
                (snapshot.item.item_id, snapshot.base_utf16, snapshot.text)
            }
            goat2_client_ffi::WindowEntry::ToolOutput { snapshot } => (
                format!("out:{}", snapshot.item.item_id),
                snapshot.base,
                snapshot.text,
            ),
        })
        .collect()
}

#[test]
fn without_a_route_every_frame_passes_undecoded() {
    let (engine, _) = engine();
    assert_eq!(
        action(&engine, &text_append("sub-1", "t", "a", 0, "hi")),
        Passthrough
    );
    // Not even parsed: a broken frame is JavaScript's to report.
    assert_eq!(
        engine
            .classify_and_ingest_raw("{not json".into())
            .unwrap()
            .action,
        Passthrough
    );
    let stats = engine.stats().unwrap();
    assert_eq!(
        (
            stats.scopes,
            stats.routes,
            stats.raw_rejected,
            stats.raw_consumed
        ),
        (0, 0, 0, 0)
    );
}

#[test]
fn a_routed_text_append_is_consumed_and_applied() {
    let (engine, _) = routed();
    assert_eq!(
        action(&engine, &line("sub-1", "t", run_started(1, "r1"))),
        ConsumedAndPassthrough
    );
    let first = ingest(&engine, &text_append("sub-1", "t", "a", 0, "안녕"));
    assert_eq!(
        first,
        RawIngestDecision {
            action: Consumed,
            resync_needed: None
        }
    );
    assert_eq!(
        action(&engine, &text_append("sub-1", "t", "a", 2, "하세요 😀")),
        Consumed
    );
    assert_eq!(
        texts(&engine, scope("t")),
        vec![("a".to_owned(), 0, "안녕하세요 😀".to_owned())]
    );
    let appended: Vec<String> = drained(&engine)
        .into_iter()
        .filter_map(|change| match change {
            Change::TextAppended { text, .. } | Change::TextReplaced { text, .. } => Some(text),
            _ => None,
        })
        .collect();
    assert_eq!(appended.concat(), "안녕하세요 😀");
    assert_eq!(engine.stats().unwrap().raw_consumed, 2);
}

#[test]
fn handshake_and_control_frames_are_never_intercepted() {
    let (engine, _) = routed();
    // Shaped like a routed text_append in every field but the type: only the type decides.
    let mut types: Vec<&str> = NEVER_TAKEN_TYPES.to_vec();
    types.extend(["transport_negotiate", "transport_ack"]);
    for kind in types {
        let mut frame = text_append("sub-1", "t", "a", 0, "x");
        frame["type"] = json!(kind);
        assert_eq!(
            action(&engine, &frame),
            Passthrough,
            "{kind} was intercepted"
        );
    }
    let hello = json!({ "type": "phone_hello", "environmentId": "env-1", "label": "Mac", "phoneId": "p1",
        "hello": { "protocolVersion": 1, "minProtocolVersion": 1, "capabilities": [], "hostVersion": "v" } });
    assert_eq!(action(&engine, &hello), Passthrough);
    let grant = json!({ "type": "transport_negotiated", "reqId": "transport-1", "granted": ["schema-binary/1"] });
    assert_eq!(action(&engine, &grant), Passthrough);
    let grant_alias =
        json!({ "type": "transport_grant", "subId": "sub-1", "granted": ["schema-binary/1"] });
    assert_eq!(action(&engine, &grant_alias), Passthrough);
    let stats = engine.stats().unwrap();
    assert_eq!(
        (
            stats.revision,
            stats.pending_changes,
            stats.raw_consumed,
            stats.raw_rejected
        ),
        (0, 0, 0, 0)
    );
    assert!(texts(&engine, scope("t")).is_empty());
}

#[test]
fn other_frame_types_pass_even_on_a_routed_subscription() {
    let (engine, _) = routed();
    for frame in [
        json!({ "type": "item_started", "subId": "sub-1", "threadId": "t", "item": { "id": "a" } }),
        json!({ "type": "thread_usage", "subId": "sub-1", "threadId": "t", "usage": {}, "updatedAt": "x" }),
        json!({ "type": "prompt_suggestion", "subId": "sub-1", "threadId": "t", "suggestion": null }),
        json!({ "type": "agent_cursor", "subId": "sub-1", "threadId": "t", "snapshot": {} }),
        json!({ "type": "page", "reqId": "r", "threadId": "t", "lines": [], "hasMore": false }),
        json!({ "type": "terminal_output", "subId": "sub-1", "terminalId": "x", "cursor": {}, "data": "ls" }),
        json!({ "type": "text_append", "reqId": "r", "threadId": "t", "itemId": "a", "offset": 0, "text": "x" }),
    ] {
        assert_eq!(action(&engine, &frame), Passthrough, "{frame}");
    }
    assert_eq!(engine.stats().unwrap().raw_consumed, 0);
}

#[test]
fn frames_rust_does_not_take_reach_javascript() {
    let (engine, _) = routed();
    // Another subscription, another thread on the routed subscription, a forwarded frame from another machine.
    assert_eq!(
        action(&engine, &text_append("sub-2", "t", "a", 0, "x")),
        Passthrough
    );
    assert_eq!(
        action(&engine, &text_append("sub-1", "other", "a", 0, "x")),
        Passthrough
    );
    let mut forwarded = text_append("sub-1", "t", "a", 0, "x");
    forwarded["machine"] = json!({ "nodeId": "node-b", "name": "B" });
    assert_eq!(action(&engine, &forwarded), Passthrough);
    assert!(texts(&engine, scope("t")).is_empty());

    // A remote thread's scope takes frames forwarded from its machine and nothing else.
    let remote = StreamScope::Thread {
        key: ThreadKey {
            account_generation: 1,
            environment_id: "env-local".into(),
            machine_id: Some("node-b".into()),
            thread_id: "rt".into(),
        },
    };
    engine
        .route_subscription("sub-r".into(), remote.clone())
        .unwrap();
    let mut from_b = text_append("sub-r", "rt", "a", 0, "from b");
    assert_eq!(
        action(&engine, &from_b),
        Passthrough,
        "no machine: the connected host's frame"
    );
    from_b["machine"] = json!({ "nodeId": "node-c", "name": "C" });
    assert_eq!(action(&engine, &from_b), Passthrough, "another machine");
    from_b["machine"] = json!({ "nodeId": "node-b", "name": "B" });
    assert_eq!(action(&engine, &from_b), Consumed);
    assert_eq!(
        texts(&engine, remote),
        vec![("a".to_owned(), 0, "from b".to_owned())]
    );
}

#[test]
fn a_consumed_gap_returns_the_resync_frame_to_send() {
    let (engine, _) = routed();
    assert_eq!(
        action(&engine, &text_append("sub-1", "t", "a\"b", 0, "first")),
        Consumed
    );
    let decision = ingest(&engine, &text_append("sub-1", "t", "a\"b", 50, "late"));
    assert_eq!(
        decision.action, Consumed,
        "JavaScript never sees it, so Rust asks for the item"
    );
    let resync = decision.resync_needed.expect("a resync request");
    assert_eq!(
        (
            resync.sub_id.as_str(),
            resync.thread_id.as_str(),
            resync.item_id.as_str()
        ),
        ("sub-1", "t", "a\"b")
    );
    let frame: Value = serde_json::from_str(&resync.frame).unwrap();
    assert_eq!(
        frame,
        json!({ "type": "resync_item", "subId": "sub-1", "itemId": "a\"b" })
    );
    assert!(
        drained(&engine)
            .iter()
            .any(|change| matches!(change, Change::ResyncNeeded { .. }))
    );
    // The host's answer restarts the item; Rust takes it too.
    let mut answer = text_append("sub-1", "t", "a\"b", 0, "whole text");
    answer["replace"] = json!(true);
    assert_eq!(
        ingest(&engine, &answer),
        RawIngestDecision {
            action: Consumed,
            resync_needed: None
        }
    );
}

#[test]
fn structural_lines_apply_in_rust_and_still_reach_javascript() {
    let (engine, _) = routed();
    assert_eq!(
        action(&engine, &line("sub-1", "t", run_started(1, "r1"))),
        ConsumedAndPassthrough
    );
    assert_eq!(
        action(&engine, &text_append("sub-1", "t", "msg", 0, "hello")),
        Consumed
    );
    let mut output = text_append("sub-1", "t", "cmd", 0, "$ ls\n");
    output["streamKind"] = json!("command_output");
    assert_eq!(action(&engine, &output), Consumed);
    let mut output2 = text_append("sub-1", "t", "cmd2", 0, "building\n");
    output2["streamKind"] = json!("command_output");
    assert_eq!(action(&engine, &output2), Consumed);
    drained(&engine);

    // item.completed: the reply's live text clears; a command whose output is on the line (a string) drops its live
    // output, one without it keeps the output, finished.
    let batch = json!({ "type": "thread_event_batch", "subId": "sub-1", "threadId": "t", "lines": [
        item_completed(2, "r1", json!({ "id": "msg", "type": "assistant_message", "text": "hello" })),
        item_completed(3, "r1", json!({ "id": "cmd", "type": "command_execution", "output": "$ ls\n" })),
        item_completed(4, "r1", json!({ "id": "cmd2", "type": "command_execution", "output": null })),
    ]});
    assert_eq!(action(&engine, &batch), ConsumedAndPassthrough);
    let changes = drained(&engine);
    let cleared: Vec<&str> = changes
        .iter()
        .filter_map(|change| match change {
            Change::ItemCleared { item, .. } => Some(item.item_id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(cleared, vec!["msg", "cmd"]);
    assert!(changes.iter().any(|change| matches!(change,
        Change::ToolOutputFinished { item, finished_run_id, .. } if item.item_id == "cmd2" && finished_run_id == "r1")));

    // A blob on the line also counts as persisted output.
    let mut output3 = text_append("sub-1", "t", "cmd3", 0, "x");
    output3["streamKind"] = json!("command_output");
    assert_eq!(action(&engine, &output3), Consumed);
    let mut completed = item_completed(
        5,
        "r1",
        json!({ "id": "cmd3", "type": "command_execution" }),
    );
    completed["blob"] = json!({ "sha256": "0", "bytes": 1 });
    assert_eq!(
        action(&engine, &line("sub-1", "t", completed)),
        ConsumedAndPassthrough
    );
    assert!(drained(&engine).iter().any(|change| matches!(change,
        Change::ItemCleared { item, .. } if item.item_id == "cmd3")));
    // A null blob is no blob (threadSync's `line.blob != null`): the output is finished, not dropped.
    let mut output4 = text_append("sub-1", "t", "cmd4", 0, "y");
    output4["streamKind"] = json!("command_output");
    assert_eq!(action(&engine, &output4), Consumed);
    let mut null_blob = item_completed(
        5,
        "r1",
        json!({ "id": "cmd4", "type": "command_execution" }),
    );
    null_blob["blob"] = Value::Null;
    assert_eq!(
        action(&engine, &line("sub-1", "t", null_blob)),
        ConsumedAndPassthrough
    );
    assert!(drained(&engine).iter().any(|change| matches!(change,
        Change::ToolOutputFinished { item, .. } if item.item_id == "cmd4")));

    // run.finished clears every live stream of the newest run; any other line type only advances the window.
    assert_eq!(
        action(&engine, &text_append("sub-1", "t", "late", 0, "tail")),
        Consumed
    );
    let other = json!({ "v": 1, "seq": 6, "at": "x", "type": "input.accepted", "inputId": "i", "item": { "no": "id" } });
    assert_eq!(
        action(&engine, &line("sub-1", "t", other)),
        ConsumedAndPassthrough
    );
    assert_eq!(
        action(&engine, &line("sub-1", "t", run_finished(7, "r1"))),
        ConsumedAndPassthrough
    );
    assert!(drained(&engine).iter().any(|change| matches!(change,
        Change::ItemCleared { item, .. } if item.item_id == "late")));
    assert_eq!(engine.stats().unwrap().raw_rejected, 0);
}

#[test]
fn a_thread_reset_drops_the_thread_once() {
    let (engine, _) = routed();
    let caught_up = |epoch: &str, seq: u64| json!({ "type": "thread_caught_up", "subId": "sub-1", "threadId": "t", "cursor": { "epoch": epoch, "seq": seq } });
    let reset = |reason: &str, epoch: &str| json!({ "type": "thread_reset", "subId": "sub-1", "threadId": "t", "reason": reason, "epoch": epoch });
    let source_resets = |changes: &[Change]| {
        changes
            .iter()
            .filter(|change| matches!(change, Change::SourceReset { .. }))
            .count()
    };
    assert_eq!(action(&engine, &caught_up("e1", 3)), ConsumedAndPassthrough);
    assert_eq!(
        action(&engine, &text_append("sub-1", "t", "a", 0, "old epoch")),
        Consumed
    );
    drained(&engine);

    assert_eq!(
        action(&engine, &reset("epoch_changed", "e2")),
        ConsumedAndPassthrough
    );
    assert_eq!(source_resets(&drained(&engine)), 1);
    assert!(texts(&engine, scope("t")).is_empty());

    assert_eq!(
        action(&engine, &text_append("sub-1", "t", "b", 0, "new epoch")),
        Consumed
    );
    assert_eq!(
        action(&engine, &reset("too_far_behind", "e2")),
        ConsumedAndPassthrough
    );
    assert_eq!(
        source_resets(&drained(&engine)),
        1,
        "a reset in the same epoch drops the thread once too"
    );
    assert!(texts(&engine, scope("t")).is_empty());

    assert_eq!(action(&engine, &caught_up("e2", 9)), ConsumedAndPassthrough);
    assert_eq!(
        source_resets(&drained(&engine)),
        0,
        "the replay's cursor keeps the epoch"
    );
    let other_thread = json!({ "type": "thread_reset", "subId": "sub-1", "threadId": "x", "reason": "epoch_changed", "epoch": "e3" });
    assert_eq!(action(&engine, &other_thread), Passthrough);
}

#[test]
fn malformed_routed_frames_pass_and_are_counted() {
    let (engine, _) = routed();
    let mut no_text = text_append("sub-1", "t", "a", 0, "x");
    no_text.as_object_mut().unwrap().remove("text");
    let mut string_offset = text_append("sub-1", "t", "a", 0, "x");
    string_offset["offset"] = json!("0");
    let mut bad_kind = text_append("sub-1", "t", "a", 0, "x");
    bad_kind["streamKind"] = json!(7);
    let no_seq = line(
        "sub-1",
        "t",
        json!({ "type": "run.started", "runId": "r1" }),
    );
    let no_run = line("sub-1", "t", json!({ "seq": 1, "type": "run.started" }));
    let bad_batch = json!({ "type": "thread_event_batch", "subId": "sub-1", "threadId": "t",
        "lines": [run_started(1, "r1"), { "type": "item.completed", "seq": 2, "runId": "r1", "item": {} }] });
    for frame in [
        &no_text,
        &string_offset,
        &bad_kind,
        &no_seq,
        &no_run,
        &bad_batch,
    ] {
        assert_eq!(action(&engine, frame), Passthrough, "{frame}");
    }
    assert_eq!(engine.stats().unwrap().raw_rejected, 6);
    // Nothing of a rejected batch applied: its good first line too.
    assert_eq!(engine.stats().unwrap().pending_changes, 0);
    // Not JSON, not an object, no type: JavaScript reports those as it does today; nothing to count here.
    for raw in [
        "{oops",
        "[1,2]",
        "\"text\"",
        "{\"subId\":\"sub-1\"}",
        "{\"type\":7}",
    ] {
        assert_eq!(
            engine.classify_and_ingest_raw(raw.into()).unwrap().action,
            Passthrough,
            "{raw}"
        );
    }
    assert_eq!(engine.stats().unwrap().raw_rejected, 6);
}

#[test]
fn only_consumed_frames_count_as_transport_activity() {
    let (engine, clock) = routed();
    let recorder = Arc::new(Recorder::default());
    engine.subscribe_activity(recorder.clone()).unwrap();
    action(&engine, &line("sub-1", "t", run_started(1, "r1")));
    action(&engine, &text_append("sub-2", "t", "a", 0, "not ours"));
    action(&engine, &json!({ "type": "ping", "at": "x" }));
    assert!(
        recorder.beats().is_empty(),
        "JavaScript sees those frames and touches its own watchdog"
    );

    clock.set(10);
    action(&engine, &text_append("sub-1", "t", "a", 0, "héllo"));
    assert_eq!(recorder.beats().len(), 1, "leading edge");
    assert_eq!(
        (recorder.beats()[0].frames, recorder.beats()[0].bytes),
        (1, "héllo".len() as u64)
    );
    for i in 0..50u64 {
        clock.set(20 + i);
        action(&engine, &text_append("sub-1", "t", "a", 5 + i, "x"));
    }
    assert_eq!(recorder.beats().len(), 1, "coalesced within the interval");
    clock.set(1_100);
    action(&engine, &text_append("sub-1", "t", "a", 55, "y"));
    let beats = recorder.beats();
    assert_eq!(beats.len(), 2);
    assert_eq!((beats[1].frames, beats[1].total_frames), (51, 52));
}

#[test]
fn routes_open_and_release_their_scopes() {
    let (engine, _) = engine();
    assert!(engine.route_subscription("a".into(), scope("t")).unwrap());
    assert!(
        !engine.route_subscription("a".into(), scope("t")).unwrap(),
        "same route again"
    );
    assert!(engine.route_subscription("b".into(), scope("t")).unwrap());
    assert_eq!(
        (
            engine.stats().unwrap().scopes,
            engine.stats().unwrap().routes
        ),
        (1, 2)
    );
    assert!(engine.unroute_subscription("a".into()).unwrap());
    assert!(!engine.unroute_subscription("a".into()).unwrap());
    assert_eq!(engine.stats().unwrap().scopes, 1, "b still routes to it");
    drained(&engine);
    assert!(engine.unroute_subscription("b".into()).unwrap());
    assert_eq!(
        engine.stats().unwrap().scopes,
        0,
        "the last route takes the scope it opened"
    );
    assert!(
        drained(&engine)
            .iter()
            .any(|change| matches!(change, Change::ScopeRemoved { .. }))
    );

    // A scope opened by the caller stays when its routes go.
    engine.open_scope(scope("held")).unwrap();
    engine
        .route_subscription("h".into(), scope("held"))
        .unwrap();
    engine.unroute_subscription("h".into()).unwrap();
    assert_eq!(engine.stats().unwrap().scopes, 1);

    // Moving a route releases the scope the old one opened.
    engine.route_subscription("m".into(), scope("x")).unwrap();
    assert!(engine.route_subscription("m".into(), scope("y")).unwrap());
    assert_eq!(engine.scopes().unwrap(), vec![scope("held"), scope("y")]);

    // Removing a scope, or an account switch, drops its routes: later frames pass.
    engine.remove_scope(scope("y")).unwrap();
    assert_eq!(engine.stats().unwrap().routes, 0);
    assert_eq!(
        action(&engine, &text_append("m", "y", "a", 0, "x")),
        Passthrough
    );
    engine.route_subscription("g".into(), scope("t")).unwrap();
    assert_eq!(engine.retain_account_generation(2).unwrap(), 2);
    assert_eq!(engine.stats().unwrap().routes, 0);
    assert_eq!(
        action(&engine, &text_append("g", "t", "a", 0, "x")),
        Passthrough
    );
}

#[test]
fn routes_are_bounded() {
    let (engine, _) = engine();
    for i in 0..MAX_ROUTES {
        engine
            .route_subscription(format!("s{i}"), scope("t"))
            .unwrap();
    }
    assert_eq!(
        engine.route_subscription("one more".into(), scope("t")),
        Err(ClientCoreError::TooManyRoutes {
            max: u64::from(MAX_ROUTES)
        })
    );
    assert!(
        !engine.route_subscription("s0".into(), scope("t")).unwrap(),
        "a held route may be set again"
    );
}

#[test]
fn escaped_text_decodes_like_json_parse() {
    let (engine, _) = routed();
    // Escapes as a host may send them: a quote, a newline, an escaped é and an escaped surrogate pair.
    let raw = r#"{"type":"text_append","subId":"sub-1","threadId":"t","itemId":"a","offset":0,"text":"say \"hi\"\n\u00e9 \ud83d\ude00"}"#;
    assert_eq!(
        engine.classify_and_ingest_raw(raw.into()).unwrap().action,
        Consumed
    );
    // Offsets count UTF-16 units: 'say "hi"\n' 9 + 'é ' 2 + the pair 2 = 13.
    assert_eq!(
        action(&engine, &text_append("sub-1", "t", "a", 13, "!")),
        Consumed
    );
    assert_eq!(
        texts(&engine, scope("t")),
        vec![("a".to_owned(), 0, "say \"hi\"\né 😀!".to_owned())]
    );
}

/// The same stream fed as raw frames to one engine and as `IngestFrame`s to another ends in the same state, with
/// the same changes.
#[test]
fn raw_ingress_matches_ingest_batch() {
    let (raw_engine, _) = routed();
    let (typed, _) = engine();
    typed.open_scope(scope("t")).unwrap();
    let mut raw_frames = vec![
        json!({ "type": "thread_caught_up", "subId": "sub-1", "threadId": "t", "cursor": { "epoch": "e1", "seq": 1 } }),
        line("sub-1", "t", run_started(2, "r1")),
    ];
    let mut typed_frames = vec![
        cursor("t", "e1", 1),
        log(
            "t",
            LogEvent::RunStarted {
                seq: 2,
                run_id: "r1".into(),
            },
        ),
    ];
    let words = ["안녕", " 😀", "abc", "\n", "é", "🙂🙂", " ", "end"];
    let mut offsets = std::collections::BTreeMap::<String, u64>::new();
    // A completed item's id is not streamed again: the slot's next generation gets a new id.
    let mut generation = [0u32; 7];
    for step in 0..400u64 {
        let slot = (step % 7) as usize;
        let item = format!("i{slot}-{}", generation[slot]);
        let word = words[(step as usize * 5) % words.len()];
        let offset = offsets.get(&item).copied().unwrap_or(0);
        // On a held item, every 37th frame repeats an old offset and every 53rd skips ahead: no-ops and resyncs on
        // both sides. An item's first frame starts it.
        let sent = if offset == 0 {
            0
        } else if step % 37 == 0 {
            offset - 1
        } else if step % 53 == 0 {
            offset + 3
        } else {
            offset
        };
        raw_frames.push(text_append("sub-1", "t", &item, sent, word));
        typed_frames.push(append("t", &item, sent, word));
        if sent == offset {
            offsets.insert(item.clone(), offset + word.encode_utf16().count() as u64);
        }
        if step % 97 == 96 {
            let seq = 3 + step;
            let done = item_completed(
                seq,
                "r1",
                json!({ "id": item, "type": "assistant_message" }),
            );
            raw_frames.push(line("sub-1", "t", done));
            typed_frames.push(log(
                "t",
                LogEvent::ItemCompleted {
                    seq,
                    run_id: "r1".into(),
                    item_id: item.clone(),
                    output_persisted: false,
                },
            ));
            offsets.remove(&item);
            generation[slot] += 1;
        }
    }
    let mut output = text_append("sub-1", "t", "cmd", 0, "out");
    output["streamKind"] = json!("command_output");
    raw_frames.push(output);
    typed_frames.push(IngestFrame::TextAppend {
        frame: goat2_client_core::TextAppendInput {
            source_thread: "t".into(),
            item_id: "cmd".into(),
            offset: 0,
            text: "out".into(),
            replace: false,
            stream_kind: Some(StreamKind::CommandOutput),
        },
    });
    for frame in &raw_frames {
        assert_ne!(action(&raw_engine, frame), Passthrough, "{frame}");
    }
    for chunk in typed_frames.chunks(64) {
        typed.ingest_batch(scope("t"), chunk.to_vec()).unwrap();
    }
    assert_eq!(texts(&raw_engine, scope("t")), texts(&typed, scope("t")));
    assert_eq!(drained(&raw_engine), drained(&typed));
}

#[test]
fn raw_ingress_runs_beside_unrouting_and_draining_without_deadlock() {
    let (engine, _) = routed();
    within_deadline(move || {
        let reader = {
            let engine = engine.clone();
            std::thread::spawn(move || {
                for i in 0..2_000u64 {
                    let decision = engine
                        .classify_and_ingest_raw(text_append("sub-1", "t", "a", i, "x").to_string())
                        .unwrap();
                    assert_ne!(decision.action, ConsumedAndPassthrough);
                }
            })
        };
        for i in 0..200 {
            if i % 2 == 0 {
                engine.unroute_subscription("sub-1".into()).unwrap();
            } else {
                engine
                    .route_subscription("sub-1".into(), scope("t"))
                    .unwrap();
            }
            engine.drain_changes(4096).unwrap();
        }
        reader.join().unwrap();
    });
}

/// A routed subscription with no change drainer: nothing draws what Rust would keep, so every frame goes to JavaScript
/// and the engine stays untouched; the drainer subscribing turns the route on.
#[test]
fn nothing_is_taken_without_the_change_drainer() {
    let (engine, _) = engine();
    engine
        .route_subscription("sub-1".into(), scope("t"))
        .unwrap();
    let heartbeat = Arc::new(Recorder::default());
    engine.subscribe_activity(heartbeat.clone()).unwrap();
    assert_eq!(
        action(&engine, &line("sub-1", "t", run_started(1, "r1"))),
        Passthrough
    );
    assert_eq!(
        action(&engine, &text_append("sub-1", "t", "a", 0, "hi")),
        Passthrough
    );
    let stats = engine.stats().unwrap();
    assert_eq!((stats.revision, stats.raw_consumed), (0, 0));
    assert!(heartbeat.beats().is_empty());

    let drainer = engine.subscribe(Arc::new(Recorder::default())).unwrap();
    assert_eq!(
        action(&engine, &text_append("sub-1", "t", "b", 0, "hi")),
        Consumed
    );
    engine.unsubscribe(drainer).unwrap();
    assert_eq!(
        action(&engine, &text_append("sub-1", "t", "b", 2, "!")),
        Passthrough
    );
}

/// An item that was streaming when its subscription was routed stays JavaScript's until it ends: Rust neither takes
/// nor resyncs it, so JavaScript's prefix and the host's later frames (a replace included) stay in one store.
#[test]
fn an_item_that_started_before_the_route_stays_with_javascript() {
    let (engine, _) = routed();
    assert_eq!(
        action(&engine, &line("sub-1", "t", run_started(1, "r1"))),
        ConsumedAndPassthrough
    );
    // "old" streamed before the route: its first frame here is mid-stream.
    let first = ingest(&engine, &text_append("sub-1", "t", "old", 12, "more"));
    assert_eq!(
        first,
        RawIngestDecision::passthrough(),
        "not taken and no resync asked"
    );
    assert_eq!(
        action(&engine, &text_append("sub-1", "t", "old", 16, " text")),
        Passthrough
    );
    let mut answer = text_append("sub-1", "t", "old", 0, "the host's whole text");
    answer["replace"] = json!(true);
    assert_eq!(
        action(&engine, &answer),
        Passthrough,
        "JavaScript's own resync answer stays JavaScript's"
    );
    assert_eq!(
        action(&engine, &text_append("sub-1", "t", "old", 0, "restart")),
        Passthrough
    );
    let mut old_output = text_append("sub-1", "t", "cmd", 30, "tail");
    old_output["streamKind"] = json!("command_output");
    assert_eq!(action(&engine, &old_output), Passthrough);
    // A stream that starts after the route is Rust's.
    assert_eq!(
        action(&engine, &text_append("sub-1", "t", "new", 0, "fresh")),
        Consumed
    );
    assert_eq!(
        action(&engine, &text_append("sub-1", "t", "new", 5, " more")),
        Consumed
    );
    assert_eq!(
        texts(&engine, scope("t")),
        vec![("new".to_owned(), 0, "fresh more".to_owned())]
    );
    assert_eq!(engine.stats().unwrap().js_items, 2);

    // The item ends: its id is free again.
    let done = item_completed(
        2,
        "r1",
        json!({ "id": "old", "type": "assistant_message", "text": "x" }),
    );
    assert_eq!(
        action(&engine, &line("sub-1", "t", done)),
        ConsumedAndPassthrough
    );
    assert_eq!(engine.stats().unwrap().js_items, 1);
    // The run ends: every item of the thread is free.
    assert_eq!(
        action(&engine, &line("sub-1", "t", run_finished(3, "r1"))),
        ConsumedAndPassthrough
    );
    assert_eq!(engine.stats().unwrap().js_items, 0);
    assert_eq!(
        action(&engine, &line("sub-1", "t", run_started(4, "r2"))),
        ConsumedAndPassthrough
    );
    assert_eq!(
        action(&engine, &text_append("sub-1", "t", "cmd", 0, "r2 output")),
        Consumed
    );

    // A reset frees the thread's items; so does the route going away.
    assert_eq!(
        action(&engine, &text_append("sub-1", "t", "mid", 3, "x")),
        Passthrough
    );
    assert_eq!(engine.stats().unwrap().js_items, 1);
    let reset = json!({ "type": "thread_reset", "subId": "sub-1", "threadId": "t", "reason": "invalid_cursor", "epoch": "e1" });
    assert_eq!(action(&engine, &reset), ConsumedAndPassthrough);
    assert_eq!(engine.stats().unwrap().js_items, 0);
    assert_eq!(
        action(&engine, &text_append("sub-1", "t", "mid", 3, "x")),
        Passthrough
    );
    assert_eq!(engine.stats().unwrap().js_items, 1);
    engine.unroute_subscription("sub-1".into()).unwrap();
    assert_eq!(
        engine.stats().unwrap().js_items,
        0,
        "the route opened the scope, so its items went with it"
    );
}

/// A late `run.finished`, or an older run's `item.completed`, leaves JavaScript's live text in place, so the item stays
/// JavaScript's: even a replace right after it passes on.
#[test]
fn ownership_ends_only_where_javascript_drops_the_text() {
    let (engine, _) = routed();
    assert_eq!(
        action(&engine, &line("sub-1", "t", run_started(1, "r1"))),
        ConsumedAndPassthrough
    );
    assert_eq!(
        action(&engine, &line("sub-1", "t", run_started(2, "r2"))),
        ConsumedAndPassthrough
    );
    assert_eq!(
        action(&engine, &text_append("sub-1", "t", "old", 12, "more")),
        Passthrough
    );
    let mut replace = text_append("sub-1", "t", "old", 0, "whole");
    replace["replace"] = json!(true);

    assert_eq!(
        action(&engine, &line("sub-1", "t", run_finished(3, "r1"))),
        ConsumedAndPassthrough
    );
    assert_eq!(
        engine.stats().unwrap().js_items,
        1,
        "a late finish keeps it"
    );
    assert_eq!(action(&engine, &replace), Passthrough);
    let older = item_completed(4, "r1", json!({ "id": "old", "type": "assistant_message" }));
    assert_eq!(
        action(&engine, &line("sub-1", "t", older)),
        ConsumedAndPassthrough
    );
    assert_eq!(
        engine.stats().unwrap().js_items,
        1,
        "an older run's completion keeps it"
    );
    assert_eq!(action(&engine, &replace), Passthrough);

    let current = item_completed(5, "r2", json!({ "id": "old", "type": "assistant_message" }));
    assert_eq!(
        action(&engine, &line("sub-1", "t", current)),
        ConsumedAndPassthrough
    );
    assert_eq!(
        engine.stats().unwrap().js_items,
        0,
        "the newest run's completion ends it"
    );
}

/// With the ownership set full Rust takes no new item, so none can be split; items it holds keep streaming.
#[test]
fn a_full_ownership_set_takes_no_new_item() {
    let (engine, _) = routed();
    assert_eq!(
        action(&engine, &text_append("sub-1", "t", "held", 0, "a")),
        Consumed
    );
    for i in 0..goat2_ffi_max_js_items() {
        assert_eq!(
            action(
                &engine,
                &text_append("sub-1", "t", &format!("js{i}"), 3, "x")
            ),
            Passthrough
        );
    }
    assert_eq!(
        engine.stats().unwrap().js_items,
        goat2_ffi_max_js_items() as u64
    );
    assert_eq!(
        action(&engine, &text_append("sub-1", "t", "late", 0, "new")),
        Passthrough
    );
    assert_eq!(
        action(&engine, &text_append("sub-1", "t", "held", 1, "b")),
        Consumed
    );
}

fn goat2_ffi_max_js_items() -> usize {
    goat2_client_ffi::MAX_JS_ITEMS
}
