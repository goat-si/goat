//! `subscribe_thread.foldSettledTurns` over the real WebSocket replay (Perf-R3): absent or `false`
//! sends the same bytes as before, `true` folds the settled turns before the latest and
//! `read_page` brings every omitted line back.

use super::*;
use std::collections::BTreeMap;

fn item(run: &str, id: &str, body: Value) -> LogEvent {
    let mut value = json!({
        "id": id, "threadId": "t", "runId": run, "providerThreadId": null,
        "providerTurnId": null, "nativeItemRef": null, "parentItemId": null, "ordinal": 0,
        "status": "completed", "title": null, "startedAt": null, "completedAt": null,
        "updatedAt": "2026-12-11T10:00:00Z",
    });
    value
        .as_object_mut()
        .unwrap()
        .extend(body.as_object().unwrap().clone());
    LogEvent::ItemCompleted(Box::new(goat2_contracts::ItemCompleted {
        run_id: run.into(),
        item: serde_json::from_value(value).unwrap(),
        engine_locator: None,
        blob: None,
        full_item: None,
    }))
}

fn append_turn(store: &LaneAStore, n: usize) {
    let id = ThreadId::from("t");
    let run = format!("run_{n}");
    let mut events = vec![LogEvent::RunStarted(goat2_contracts::RunStarted {
        run_id: run.as_str().into(),
        input_ids: vec![],
        generation: 1,
        engine_ref: None,
    })];
    for step in 0..4 {
        events.push(item(&run, &format!("{run}_r{step}"), json!({"type": "reasoning", "text": "Checking the next file. ".repeat(12), "streaming": false})));
        events.push(item(&run, &format!("{run}_c{step}"), json!({"type": "command_execution", "input": format!("rg -n 'fn replay' crates/goat2-host-ws/src --step {step}"), "exitCode": 0})));
        events.push(item(&run, &format!("{run}_m{step}"), json!({"type": "assistant_message", "messageId": format!("{run}_m{step}"), "text": "I found the call site; reading it next.", "streaming": false})));
    }
    events.push(item(
        &run,
        &format!("{run}_f"),
        json!({"type": "file_change", "fileName": "src/lib.rs", "additions": 4, "deletions": 1}),
    ));
    events.push(item(&run, &format!("{run}_a"), json!({"type": "assistant_message", "messageId": format!("{run}_a"), "text": "The replay now folds settled turns. ".repeat(10), "streaming": false})));
    events.push(LogEvent::RunFinished(goat2_contracts::RunFinished {
        stopped_by: None,
        run_id: run.as_str().into(),
        outcome: goat2_contracts::RunOutcome::Completed,
        reason: None,
        token_usage: None,
        model_unavailable: None,
    }));
    store.append(&id, events).unwrap();
}

/// Frames up to and including `thread_caught_up`, as sent (raw text) and parsed.
async fn replay_frames(ws: &mut Socket, subscribe: Value) -> Vec<(String, Value)> {
    write(ws, subscribe).await;
    let mut frames = Vec::new();
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let text = msg.to_text().unwrap().to_owned();
        let value: Value = serde_json::from_str(&text).unwrap();
        if test_ping::answered_ping(ws, &value).await {
            continue;
        }
        let done = value["type"] == "thread_caught_up";
        frames.push((text, value));
        if done {
            return frames;
        }
    }
}

fn wire_bytes(frames: &[(String, Value)]) -> usize {
    frames.iter().map(|(text, _)| text.len()).sum()
}

fn lines_by_seq(frames: &[(String, Value)]) -> BTreeMap<u64, Value> {
    frames
        .iter()
        .filter(|(_, v)| v["type"] == "thread_event")
        .map(|(_, v)| (v["line"]["seq"].as_u64().unwrap(), v["line"].clone()))
        .collect()
}

#[tokio::test]
async fn fold_settled_turns_is_opt_in_lossless_and_keeps_the_latest_turn_whole() {
    let (_dir, host, url) = setup().await;
    for n in 1..=4 {
        append_turn(&host.store, n);
    }
    let subscribe = json!({"type": "subscribe_thread", "subId": "s", "threadId": "t"});

    let mut plain_ws = connect(&url).await;
    let plain = replay_frames(&mut plain_ws, subscribe.clone()).await;
    let mut off_ws = connect(&url).await;
    let mut off = subscribe.clone();
    off["foldSettledTurns"] = json!(false);
    let off = replay_frames(&mut off_ws, off).await;
    let texts =
        |frames: &[(String, Value)]| frames.iter().map(|(t, _)| t.clone()).collect::<Vec<_>>();
    assert_eq!(
        texts(&plain),
        texts(&off),
        "false sends the same bytes as absent"
    );
    assert!(plain.last().unwrap().1.get("foldedTurns").is_none());

    let mut ws = connect(&url).await;
    let mut on = subscribe.clone();
    on["foldSettledTurns"] = json!(true);
    let folded = replay_frames(&mut ws, on).await;
    let caught_up = &folded.last().unwrap().1;
    let digests = caught_up["foldedTurns"].as_array().unwrap().clone();
    assert_eq!(digests.len(), 3, "{caught_up}");
    assert_eq!(caught_up["cursor"], plain.last().unwrap().1["cursor"]);

    let all = lines_by_seq(&plain);
    let mut merged = lines_by_seq(&folded);
    // The latest turn (run_4) is sent whole, every line of it.
    for (seq, line) in &all {
        if line["runId"] == "run_4" || line["item"]["runId"] == "run_4" {
            assert_eq!(merged.get(seq), Some(line), "latest turn line {seq}");
        }
    }
    for (turn, digest) in digests.iter().enumerate() {
        assert_eq!(digest["turnIndex"], turn);
        assert_eq!(digest["runId"], format!("run_{}", turn + 1));
        assert_eq!(
            digest["omittedItems"], 12,
            "4 reasoning + 4 commands + 4 commentary"
        );
        let (from, to) = (
            digest["fromSeq"].as_u64().unwrap(),
            digest["toSeq"].as_u64().unwrap(),
        );
        write(
            &mut ws,
            json!({"type": "read_page", "reqId": format!("p{turn}"), "threadId": "t", "before": to + 1, "limit": to - from + 1}),
        )
        .await;
        // Live frames of the subscription (the fake host's running item) may come first.
        let page = loop {
            let frame = read(&mut ws).await;
            if frame["type"] == "page" {
                break frame;
            }
            assert_ne!(frame["type"], "error", "{frame}");
        };
        assert_eq!(page["reqId"], format!("p{turn}"));
        for line in page["lines"].as_array().unwrap() {
            merged.insert(line["seq"].as_u64().unwrap(), line.clone());
        }
    }
    assert_eq!(
        merged, all,
        "kept lines plus the expanded ranges are the unfolded replay"
    );

    let (plain_bytes, folded_bytes) = (wire_bytes(&plain), wire_bytes(&folded));
    eprintln!("fold ws: plain {plain_bytes} B, folded {folded_bytes} B");
    assert!(
        folded_bytes * 2 < plain_bytes,
        "{folded_bytes} vs {plain_bytes}"
    );
}

/// One settled turn of about 210 KB, almost all reasoning and command lines.
fn append_heavy_turn(store: &LaneAStore, n: usize) {
    let id = ThreadId::from("t");
    let run = format!("heavy_{n}");
    let mut events = vec![LogEvent::RunStarted(goat2_contracts::RunStarted {
        run_id: run.as_str().into(),
        input_ids: vec![],
        generation: 1,
        engine_ref: None,
    })];
    for step in 0..6 {
        events.push(item(&run, &format!("{run}_r{step}"), json!({"type": "reasoning", "text": format!("step {step} ").repeat(5_000), "streaming": false})));
        events.push(item(
            &run,
            &format!("{run}_c{step}"),
            json!({"type": "command_execution", "input": "cargo test --workspace", "exitCode": 0}),
        ));
    }
    events.push(item(&run, &format!("{run}_a"), json!({"type": "assistant_message", "messageId": format!("{run}_a"), "text": "Turn done: the tests pass and the plan is updated. ".repeat(4), "streaming": false})));
    events.push(LogEvent::RunFinished(goat2_contracts::RunFinished {
        stopped_by: None,
        run_id: run.as_str().into(),
        outcome: goat2_contracts::RunOutcome::Completed,
        reason: None,
        token_usage: None,
        model_unavailable: None,
    }));
    store.append(&id, events).unwrap();
}

/// A folded fresh replay pays its byte budget only for the lines it sends: the older turns' tool
/// work it leaves out no longer crowds the latest turns out of a desktop cold open, while the
/// unfolded replay keeps its budget exactly as before and the sent bytes stay within budget.
#[test]
fn folded_fresh_replay_charges_only_the_lines_it_sends_against_the_budget() {
    let dir = tempfile::tempdir().unwrap();
    let store = LaneAStore::open(dir.path()).unwrap().0;
    let id = ThreadId::from("t");
    store.create(&id, created()).unwrap();
    for n in 1..=10 {
        append_heavy_turn(&store, n);
    }
    let last = store.last_seq(&id).unwrap();
    let turns = |lines: &[(LogLine, usize)]| {
        lines
            .iter()
            .filter(|(line, _)| matches!(line.event, LogEvent::RunStarted(_)))
            .count()
    };
    let budget = super::super::TailBudget::default();
    assert!(
        budget.max_bytes < 10 * 200_000,
        "the log must exceed the budget"
    );

    // Unfolded: the budget cuts the older turns, as before.
    let plain = super::super::replay::replay(&store, &id, None, None, None, budget).unwrap();
    let plain_turns = turns(&plain.lines);
    assert!(plain_turns < 10, "{plain_turns} turns unfolded");

    // Folded: every turn up to max_turns fits, because the left-out lines cost nothing.
    let folded_budget = budget.with_fold_settled(Some(true));
    let folded =
        super::super::replay::replay(&store, &id, None, None, None, folded_budget).unwrap();
    assert_eq!(turns(&folded.lines), 10, "all ten turns open folded");
    assert_eq!(
        folded.folded.len(),
        9,
        "nine settled turns before the latest fold"
    );
    for digest in &folded.folded {
        assert_eq!(digest.omitted_items, 12, "{digest:?}");
    }
    assert_eq!(folded.last, last);
    // What goes out for the turns before the latest stays within the budget.
    let latest_start = folded
        .lines
        .iter()
        .rposition(|(line, _)| matches!(line.event, LogEvent::RunStarted(_)))
        .unwrap();
    // The checkpoint right before the latest turn opens the always-whole latest part, as in an
    // unfolded replay; every line older than it counts against the budget.
    let boundary = latest_start - 1;
    assert!(matches!(
        folded.lines[boundary].0.event,
        LogEvent::Checkpoint(_)
    ));
    let older_sent: usize = folded.lines[..boundary]
        .iter()
        .map(|(_, bytes)| bytes)
        .sum();
    assert!(
        older_sent <= budget.max_bytes,
        "{older_sent} bytes sent for older turns"
    );
}

fn bot_created() -> ThreadCreated {
    let mut c = created();
    c.kind = ThreadKind::Bot;
    c.bot_id = Some("main".into());
    c
}

fn input_accepted(input_id: &str, from: Value, text: &str, cr_id: &str) -> LogEvent {
    LogEvent::InputAccepted(
        serde_json::from_value(json!({
            "inputId": input_id,
            "from": from,
            "mode": "followup",
            "text": text,
            "clientRequestId": cr_id,
        }))
        .unwrap(),
    )
}

fn append_visible_bot_turn(
    store: &LaneAStore,
    id: &ThreadId,
    run: &str,
    user_text: &str,
    reply_text: &str,
) {
    let input_id = format!("in_{run}");
    let events = vec![
        input_accepted(
            &input_id,
            json!({"kind": "user"}),
            user_text,
            &format!("cr_{run}"),
        ),
        LogEvent::RunStarted(goat2_contracts::RunStarted {
            run_id: run.into(),
            input_ids: vec![input_id.as_str().into()],
            generation: 1,
            engine_ref: None,
        }),
        item(
            run,
            &format!("{run}_u"),
            json!({"type": "user_message", "messageId": format!("msg_{run}_u"), "text": user_text, "createdBy": "user", "creationSource": "web", "inputIntent": "turn_start", "attachments": []}),
        ),
        item(
            run,
            &format!("{run}_a"),
            json!({"type": "assistant_message", "messageId": format!("msg_{run}_a"), "text": reply_text, "streaming": false, "phase": "final_answer"}),
        ),
        LogEvent::RunFinished(goat2_contracts::RunFinished {
            stopped_by: None,
            run_id: run.into(),
            outcome: goat2_contracts::RunOutcome::Completed,
            reason: None,
            token_usage: None,
            model_unavailable: None,
        }),
    ];
    store.append(id, events).unwrap();
}

fn append_hidden_bot_audit_turn(store: &LaneAStore, id: &ThreadId, run: &str, tool_steps: usize) {
    let input_id = format!("in_{run}");
    let mut events = vec![
        input_accepted(
            &input_id,
            json!({"kind": "system"}),
            "[GOAT watchdog: BACKUP_AUDIT] verify internal state",
            &format!("sys_{run}"),
        ),
        LogEvent::RunStarted(goat2_contracts::RunStarted {
            run_id: run.into(),
            input_ids: vec![input_id.as_str().into()],
            generation: 1,
            engine_ref: None,
        }),
        item(
            run,
            &format!("{run}_u"),
            json!({"type": "user_message", "messageId": format!("msg_{run}_u"), "text": "[GOAT watchdog: BACKUP_AUDIT] verify internal state", "createdBy": "system", "creationSource": "server", "inputIntent": "turn_start", "attachments": []}),
        ),
    ];
    for step in 0..tool_steps {
        events.push(item(
            run,
            &format!("{run}_r{step}"),
            json!({"type": "reasoning", "text": format!("Internal audit step {step} checking backup log."), "streaming": false}),
        ));
        events.push(item(
            run,
            &format!("{run}_c{step}"),
            json!({"type": "command_execution", "input": format!("audit-check --step {step}"), "exitCode": 0}),
        ));
    }
    events.push(item(
        run,
        &format!("{run}_a"),
        json!({"type": "assistant_message", "messageId": format!("msg_{run}_a"), "text": "NO_REPLY", "streaming": false}),
    ));
    events.push(LogEvent::RunFinished(goat2_contracts::RunFinished {
        stopped_by: None,
        run_id: run.into(),
        outcome: goat2_contracts::RunOutcome::Completed,
        reason: None,
        token_usage: None,
        model_unavailable: None,
    }));
    store.append(id, events).unwrap();
}

#[test]
fn bot_chat_fresh_replay_includes_visible_messages_behind_15_hidden_watchdog_and_tool_runs() {
    let dir = tempfile::tempdir().unwrap();
    let store = LaneAStore::open(dir.path()).unwrap().0;
    let id = ThreadId::from("t");
    store.create(&id, bot_created()).unwrap();
    append_visible_bot_turn(
        &store,
        &id,
        "run_visible_1916",
        "19:16 보고 내용 확인해줘",
        "19:16 보고 내용: 백업과 감사 준비가 완료되었습니다.",
    );
    // 15 hidden audit/watchdog turns totaling >600 raw log lines after the visible 19:16 report.
    for n in 1..=15 {
        append_hidden_bot_audit_turn(&store, &id, &format!("run_hidden_{n}"), 20);
    }

    let budget = super::super::TailBudget::default().with_fold_settled(Some(true));
    let replayed = super::super::replay::replay(&store, &id, None, None, None, budget).unwrap();
    let has_1916 = replayed.lines.iter().any(|(line, _)| {
        matches!(
            &line.event,
            LogEvent::ItemCompleted(c)
                if matches!(
                    &c.item.body,
                    goat2_contracts::TurnItemBody::AssistantMessage { text, .. }
                        if text.contains("19:16 보고 내용")
                )
        )
    });
    assert!(
        has_1916,
        "Bot chat fresh replay must include the visible 19:16 reply behind 15 hidden audit runs (got {} lines starting at seq {:?})",
        replayed.lines.len(),
        replayed.lines.first().map(|(l, _)| l.seq)
    );
    assert!(
        replayed.lines.len() <= 1_200,
        "Kept lines ({}) must stay below client live-window trim cap",
        replayed.lines.len()
    );
    assert!(
        replayed.folded.len() <= 50,
        "Folded digests ({}) must stay within schema cap (50)",
        replayed.folded.len()
    );
}

#[test]
fn bot_chat_fresh_replay_folds_giant_settled_hidden_latest_turn_and_keeps_visible_message() {
    let dir = tempfile::tempdir().unwrap();
    let store = LaneAStore::open(dir.path()).unwrap().0;
    let id = ThreadId::from("t");
    store.create(&id, bot_created()).unwrap();
    append_visible_bot_turn(
        &store,
        &id,
        "run_visible_1916",
        "19:16 보고 내용 확인해줘",
        "19:16 보고 내용: 백업과 감사 준비가 완료되었습니다.",
    );
    // Single giant settled hidden audit turn of 600+ tool/reasoning lines right after the visible turn.
    append_hidden_bot_audit_turn(&store, &id, "run_giant_audit", 320);

    let budget = super::super::TailBudget::default().with_fold_settled(Some(true));
    let replayed = super::super::replay::replay(&store, &id, None, None, None, budget).unwrap();
    let has_1916 = replayed.lines.iter().any(|(line, _)| {
        matches!(
            &line.event,
            LogEvent::ItemCompleted(c)
                if matches!(
                    &c.item.body,
                    goat2_contracts::TurnItemBody::AssistantMessage { text, .. }
                        if text.contains("19:16 보고 내용")
                )
        )
    });
    assert!(has_1916, "Visible 19:16 reply must stay in replay");
    assert!(
        replayed.lines.len() <= 200,
        "Giant settled hidden latest bot turn must be folded (got {} lines)",
        replayed.lines.len()
    );
    assert!(
        replayed
            .folded
            .iter()
            .any(|d| d.run_id.as_str() == "run_giant_audit"),
        "Giant settled hidden latest bot turn should emit a FoldedTurnDigest so Thread View can still expand it"
    );
}
