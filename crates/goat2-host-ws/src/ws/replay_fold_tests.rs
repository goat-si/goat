use super::*;
use goat2_contracts::{
    ItemCompleted, LogEvent, LogLine, RunFinished, RunOutcome, RunStarted, TurnItem,
};
use serde_json::{Value, json};

const T0: &str = "2026-12-11T10:00:00Z";

fn line(seq: u64, at: &str, event: LogEvent) -> (LogLine, usize) {
    let line = LogLine::new(seq, at, event);
    let bytes = serde_json::to_vec(&line).unwrap().len() + 1;
    (line, bytes)
}

fn item(run: &str, id: &str, body: Value) -> LogEvent {
    let mut value = json!({
        "id": id, "threadId": "t", "runId": run, "providerThreadId": null,
        "providerTurnId": null, "nativeItemRef": null, "parentItemId": null, "ordinal": 0,
        "status": "completed", "title": null, "startedAt": null, "completedAt": null,
        "updatedAt": T0,
    });
    value
        .as_object_mut()
        .unwrap()
        .extend(body.as_object().unwrap().clone());
    let item: TurnItem = serde_json::from_value(value).unwrap();
    LogEvent::ItemCompleted(Box::new(ItemCompleted {
        run_id: run.into(),
        item,
        engine_locator: None,
        blob: None,
        full_item: None,
    }))
}

fn answer(text: &str) -> Value {
    json!({"type": "assistant_message", "messageId": "m", "text": text, "streaming": false})
}

fn started(run: &str) -> LogEvent {
    LogEvent::RunStarted(RunStarted {
        run_id: run.into(),
        input_ids: vec![],
        generation: 1,
        engine_ref: None,
    })
}

fn finished(run: &str) -> LogEvent {
    LogEvent::RunFinished(RunFinished {
        stopped_by: None,
        run_id: run.into(),
        outcome: RunOutcome::Completed,
        reason: None,
        token_usage: None,
        model_unavailable: None,
    })
}

fn checkpoint() -> LogEvent {
    let fixture: LogLine = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/log_line/checkpoint.json"
    ))
    .unwrap();
    fixture.event
}

/// Lines of one settled turn from `seq`: start, reasoning, a command, commentary, a file
/// change, an approval, the answer, finish and checkpoint.
fn settled_turn(seq: &mut u64, run: &str, answer_text: &str) -> Vec<(LogLine, usize)> {
    let events = vec![
        started(run),
        item(
            run,
            "r",
            json!({"type": "reasoning", "text": "thinking ".repeat(40), "streaming": false}),
        ),
        item(
            run,
            "c",
            json!({"type": "command_execution", "input": "cargo test -p x", "exitCode": 0}),
        ),
        item(run, "m1", answer("Now I will run the suite.")),
        item(
            run,
            "d",
            json!({"type": "dynamic_tool", "toolName": "goat_call", "input": {"q": 1}}),
        ),
        item(
            run,
            "f",
            json!({"type": "file_change", "fileName": "src/lib.rs", "additions": 3}),
        ),
        item(
            run,
            "a",
            json!({"type": "approval_request", "requestId": "req", "requestKind": "command"}),
        ),
        item(run, "m2", answer(answer_text)),
    ];
    let mut out: Vec<_> = events
        .into_iter()
        .map(|event| {
            *seq += 1;
            line(*seq, "2026-12-11T10:00:01Z", event)
        })
        .collect();
    out[0].0.at = T0.into();
    *seq += 1;
    out.push(line(*seq, "2026-12-11T10:00:42.500Z", finished(run)));
    *seq += 1;
    out.push(line(*seq, "2026-12-11T10:00:42.500Z", checkpoint()));
    out
}

fn types(lines: &[(LogLine, usize)]) -> Vec<String> {
    lines
        .iter()
        .map(|(line, _)| match &line.event {
            LogEvent::ItemCompleted(c) => format!("item:{}", c.item.id),
            other => other.type_tag().to_owned(),
        })
        .collect()
}

#[test]
fn the_latest_turn_and_a_single_turn_are_never_folded() {
    let mut seq = 0;
    let one = settled_turn(&mut seq, "run_1", &"Long answer. ".repeat(40));
    let (kept, digests) = fold_settled_turns(one.clone());
    assert_eq!(kept, one);
    assert!(digests.is_empty());

    let mut two = one.clone();
    let latest = settled_turn(&mut seq, "run_2", &"Long answer. ".repeat(40));
    two.extend(latest.clone());
    let (kept, digests) = fold_settled_turns(two);
    assert_eq!(digests.len(), 1);
    assert_eq!(digests[0].run_id.as_str(), "run_1");
    assert!(kept.ends_with(&latest), "the latest turn goes out whole");
}

#[test]
fn a_settled_turn_keeps_its_frame_pauses_changes_and_answer() {
    let mut seq = 0;
    let mut lines = settled_turn(&mut seq, "run_1", &"Here is what changed. ".repeat(20));
    lines.extend(settled_turn(&mut seq, "run_2", "ok"));
    let original = lines.clone();
    let (kept, digests) = fold_settled_turns(lines);
    assert_eq!(
        types(&kept[..6]),
        [
            "run.started",
            "item:f",
            "item:a",
            "item:m2",
            "run.finished",
            "checkpoint"
        ]
    );
    let digest = &digests[0];
    assert_eq!(
        (digest.turn_index, digest.from_seq, digest.to_seq),
        (0, 2, 5)
    );
    assert_eq!(digest.omitted_items, 4);
    let omitted: u64 = original[1..5].iter().map(|(_, b)| *b as u64).sum();
    assert_eq!(digest.omitted_bytes, omitted);
    assert_eq!(digest.duration_ms, Some(42_500));
}

#[test]
fn a_thin_answer_keeps_the_substantive_message_before_it() {
    let mut seq = 0;
    let mut lines = settled_turn(&mut seq, "run_1", "Done.");
    // The commentary before "Done." is itself thin, so nothing earlier is kept: make it long.
    let LogEvent::ItemCompleted(c) = &mut lines[3].0.event else {
        unreachable!()
    };
    c.item = serde_json::from_value({
        let mut v = serde_json::to_value(&c.item).unwrap();
        v["text"] = json!("A full report. ".repeat(30));
        v
    })
    .unwrap();
    lines.extend(settled_turn(&mut seq, "run_2", "ok"));
    let (kept, digests) = fold_settled_turns(lines);
    let kept_types = types(&kept);
    assert!(kept_types.contains(&"item:m1".to_owned()), "{kept_types:?}");
    assert!(kept_types.contains(&"item:m2".to_owned()));
    assert_eq!(digests[0].omitted_items, 3);

    assert!(is_thin("Done."));
    assert!(!is_thin("Done:\n- fixed a\n- fixed b"));
    assert!(!is_thin("1. first"));
    assert!(!is_thin("| a | b |"));
    assert!(!is_thin("```\ncode\n```"));
    assert!(!is_thin(&"x".repeat(THIN_ANSWER_CHARS)));
}

#[test]
fn unsettled_turns_and_other_runs_items_stay() {
    let mut seq = 0;
    // run_1 finished but its checkpoint never came; run_2 never finished: neither folds.
    let mut lines = settled_turn(&mut seq, "run_1", "ok");
    lines.pop();
    lines.extend(settled_turn(&mut seq, "run_2", "ok"));
    lines.retain(|(line, _)| !matches!(&line.event, LogEvent::RunFinished(f) if f.run_id.as_str() == "run_2"));
    lines.extend(settled_turn(&mut seq, "run_3", "ok"));
    let (kept, digests) = fold_settled_turns(lines.clone());
    assert_eq!(kept, lines);
    assert!(digests.is_empty());

    // A late item of run_0 inside run_1's turn, and an async delivery of run_1, are kept.
    let mut seq = 0;
    let mut lines = settled_turn(&mut seq, "run_1", "ok");
    lines.insert(
        2,
        line(
            100,
            T0,
            item(
                "run_0",
                "late",
                json!({"type": "reasoning", "text": "x", "streaming": false}),
            ),
        ),
    );
    lines.insert(3, line(101, T0, item("run_1", "async", json!({"type": "assistant_message", "messageId": "m", "text": "fyi", "streaming": false, "delivery": "async"}))));
    lines.extend(settled_turn(&mut seq, "run_2", "ok"));
    let (kept, _) = fold_settled_turns(lines);
    let kept_types = types(&kept);
    assert!(kept_types.contains(&"item:late".to_owned()));
    assert!(kept_types.contains(&"item:async".to_owned()));
}

#[test]
fn kept_lines_plus_each_digest_range_rebuild_the_replay() {
    let mut seq = 0;
    let mut lines = Vec::new();
    for n in 1..=5 {
        lines.extend(settled_turn(&mut seq, &format!("run_{n}"), "ok"));
    }
    let original = lines.clone();
    let (kept, digests) = fold_settled_turns(lines);
    assert_eq!(digests.len(), 4);
    let mut rebuilt: std::collections::BTreeMap<u64, LogLine> =
        kept.into_iter().map(|(l, _)| (l.seq, l)).collect();
    for digest in &digests {
        for (line, _) in &original {
            if (digest.from_seq..=digest.to_seq).contains(&line.seq) {
                rebuilt.insert(line.seq, line.clone());
            }
        }
    }
    let rebuilt: Vec<LogLine> = rebuilt.into_values().collect();
    let original: Vec<LogLine> = original.into_iter().map(|(l, _)| l).collect();
    assert_eq!(rebuilt, original);
}

fn phased(text: &str, phase: &str) -> Value {
    json!({"type": "assistant_message", "messageId": "m", "text": text, "streaming": false, "phase": phase})
}

/// A log event from its wire JSON (the `type` tag and fields of a log line).
fn event(body: Value) -> LogEvent {
    let mut value = json!({"v": 1, "seq": 1, "at": T0});
    value
        .as_object_mut()
        .unwrap()
        .extend(body.as_object().unwrap().clone());
    serde_json::from_value::<LogLine>(value).unwrap().event
}

/// #6296: a settled turn where the agent wrote a draft as commentary, then asked about it with
/// request.ask (a question with choices). The question opens, then resolves with `outcome`; a
/// short final reply ends the turn.
fn asked_turn(seq: &mut u64, run: &str, outcome: &str) -> Vec<(LogLine, usize)> {
    let question = json!({
        "type": "user_input_request",
        "requestId": "req-ask",
        "questions": [{
            "id": "review", "header": "Draft", "question": "Does this draft work?",
            "options": [
                {"label": "Looks good", "description": "Send it as written"},
                {"label": "I have edits", "description": "Change it first"}
            ]
        }]
    });
    let resolved = if outcome == "answered" {
        json!({"type": "request.resolved", "requestId": "req-ask", "outcome": outcome, "answers": {"review": "I have edits"}})
    } else {
        json!({"type": "request.resolved", "requestId": "req-ask", "outcome": outcome})
    };
    let events = vec![
        started(run),
        item(run, "look", phased("Reading the ticket.", "commentary")),
        item(
            run,
            "ticket",
            json!({"type": "command_execution", "input": "goat ticket show 42", "exitCode": 0}),
        ),
        item(
            run,
            "draft",
            phased(
                "Draft reply: thanks for the report, the export fix ships Monday.",
                "commentary",
            ),
        ),
        item(run, "item_req-ask", question),
        event(
            json!({"type": "request.opened", "requestId": "req-ask", "runId": null, "itemId": "item_req-ask", "kind": "question", "origin": "agent", "summary": "Does this draft work?"}),
        ),
        event(resolved),
        item(
            run,
            "final",
            phased("Tell me what to change.", "final_answer"),
        ),
        finished(run),
        checkpoint(),
    ];
    events
        .into_iter()
        .map(|event| {
            *seq += 1;
            line(*seq, T0, event)
        })
        .collect()
}

#[test]
fn an_answered_question_keeps_the_draft_before_it_in_a_folded_turn() {
    let mut seq = 0;
    let mut lines = asked_turn(&mut seq, "run_1", "answered");
    lines.extend(settled_turn(&mut seq, "run_2", &"Long answer. ".repeat(40)));
    let (kept, digests) = fold_settled_turns(lines);
    let kept = types(&kept);
    assert_eq!(digests[0].run_id.as_str(), "run_1");
    assert!(
        kept.contains(&"item:draft".to_owned()),
        "the draft stays: {kept:?}"
    );
    assert!(kept.contains(&"item:item_req-ask".to_owned()));
    assert!(
        !kept.contains(&"item:look".to_owned()),
        "earlier commentary still folds"
    );
    assert!(
        !kept.contains(&"item:ticket".to_owned()),
        "the tool still folds"
    );
}

#[test]
fn an_open_question_keeps_the_draft_before_it_in_a_folded_turn() {
    let mut seq = 0;
    let mut lines: Vec<_> = asked_turn(&mut seq, "run_1", "answered")
        .into_iter()
        .filter(|(line, _)| !matches!(line.event, LogEvent::RequestResolved(_)))
        .collect();
    lines.extend(settled_turn(&mut seq, "run_2", &"Long answer. ".repeat(40)));
    let kept = types(&fold_settled_turns(lines).0);
    assert!(
        kept.contains(&"item:draft".to_owned()),
        "the draft stays: {kept:?}"
    );
}

#[test]
fn a_question_closed_without_an_answer_folds_the_draft() {
    for outcome in ["cancel", "expired", "withdrawn"] {
        let mut seq = 0;
        let mut lines = asked_turn(&mut seq, "run_1", outcome);
        lines.extend(settled_turn(&mut seq, "run_2", &"Long answer. ".repeat(40)));
        let kept = types(&fold_settled_turns(lines).0);
        assert!(
            !kept.contains(&"item:draft".to_owned()),
            "{outcome}: {kept:?}"
        );
    }
}

/// A steered run: a short reply the engine marked final before the steer, a substantive unphased
/// reply (an older engine's) before a tool, explicit commentary, thin narration and the final answer.
fn steered_turn(seq: &mut u64, run: &str) -> Vec<(LogLine, usize)> {
    let events = vec![
        started(run),
        item(
            run,
            "pre",
            phased("Answer before the steer", "final_answer"),
        ),
        item(
            run,
            "s-cmd",
            json!({"type": "command_execution", "input": "ls", "exitCode": 0}),
        ),
        item(
            run,
            "report",
            answer("Findings:\n- the cache is stale\n- the lock is held"),
        ),
        item(
            run,
            "s-tool",
            json!({"type": "dynamic_tool", "toolName": "goat_call", "input": {"q": 1}}),
        ),
        item(
            run,
            "comm",
            phased(&"Still looking at the logs. ".repeat(20), "commentary"),
        ),
        item(run, "narr", answer("Checking files.")),
        item(
            run,
            "final",
            phased("Here is the result after the steer.", "final_answer"),
        ),
        finished(run),
        checkpoint(),
    ];
    events
        .into_iter()
        .map(|event| {
            *seq += 1;
            line(*seq, T0, event)
        })
        .collect()
}

#[test]
fn every_final_answer_and_unphased_substantive_reply_of_a_folded_turn_stays() {
    let mut seq = 0;
    let mut lines = steered_turn(&mut seq, "run_1");
    lines.extend(settled_turn(&mut seq, "run_2", "ok"));
    let (kept, digests) = fold_settled_turns(lines);
    let kept_types = types(&kept);
    for id in ["item:pre", "item:report", "item:final"] {
        assert!(
            kept_types.contains(&id.to_owned()),
            "{id} folded: {kept_types:?}"
        );
    }
    for id in ["item:s-cmd", "item:s-tool", "item:comm", "item:narr"] {
        assert!(
            !kept_types.contains(&id.to_owned()),
            "{id} kept: {kept_types:?}"
        );
    }
    assert_eq!(digests[0].run_id.as_str(), "run_1");
    assert_eq!(digests[0].omitted_items, 4);
}

#[test]
fn explicit_commentary_stays_only_as_the_turns_last_message() {
    let mut seq = 0;
    let mut lines = steered_turn(&mut seq, "run_1");
    // Without the final answer the thin narration is the turn's last message and stays; the long
    // explicit commentary before it still folds (the thin-answer rule never keeps commentary).
    lines.retain(|(line, _)| !matches!(&line.event, LogEvent::ItemCompleted(c) if c.item.id.as_str() == "final"));
    lines.extend(settled_turn(&mut seq, "run_2", "ok"));
    let (kept, _) = fold_settled_turns(lines);
    let kept_types = types(&kept);
    assert!(
        kept_types.contains(&"item:narr".to_owned()),
        "{kept_types:?}"
    );
    assert!(
        !kept_types.contains(&"item:comm".to_owned()),
        "{kept_types:?}"
    );
    assert!(
        kept_types.contains(&"item:pre".to_owned()),
        "{kept_types:?}"
    );
}

#[test]
fn a_last_message_of_files_alone_keeps_the_words_before_it() {
    let mut seq = 0;
    let mut files = phased("", "final_answer");
    files["attachments"] = json!([{
        "type": "file", "id": "att_1", "name": "report.docx",
        "mimeType": "application/octet-stream", "sizeBytes": 3,
    }]);
    let mut lines: Vec<(LogLine, usize)> = [
        started("run_1"),
        item("run_1", "look", phased("Looking.", "commentary")),
        item(
            "run_1",
            "words",
            phased("The report is ready.", "commentary"),
        ),
        item("run_1", "files", files),
        finished("run_1"),
        checkpoint(),
    ]
    .into_iter()
    .map(|event| {
        seq += 1;
        line(seq, T0, event)
    })
    .collect();
    lines.extend(settled_turn(&mut seq, "run_2", "ok"));
    let kept = types(&fold_settled_turns(lines).0);
    for (id, stays) in [("look", false), ("words", true), ("files", true)] {
        assert_eq!(
            kept.contains(&format!("item:{id}")),
            stays,
            "{id}: {kept:?}"
        );
    }
}

#[test]
fn a_trailing_commentary_folds_when_the_turn_already_kept_an_answer() {
    let mut seq = 0;
    let mut lines: Vec<(LogLine, usize)> = [
        started("run_1"),
        item(
            "run_1",
            "final",
            phased("## Result\nThe lock is released.", "final_answer"),
        ),
        item(
            "run_1",
            "tail",
            phased("Cleaning up the scratch files.", "commentary"),
        ),
        finished("run_1"),
        checkpoint(),
        // A turn whose only message is commentary still keeps it.
        started("run_2"),
        item(
            "run_2",
            "only",
            phased("Looked around; nothing to change.", "commentary"),
        ),
        finished("run_2"),
        checkpoint(),
    ]
    .into_iter()
    .map(|event| {
        seq += 1;
        line(seq, T0, event)
    })
    .collect();
    lines.extend(settled_turn(&mut seq, "run_3", "ok"));
    let (kept, _) = fold_settled_turns(lines);
    let kept_types = types(&kept);
    assert!(
        kept_types.contains(&"item:final".to_owned()),
        "{kept_types:?}"
    );
    assert!(
        !kept_types.contains(&"item:tail".to_owned()),
        "{kept_types:?}"
    );
    assert!(
        kept_types.contains(&"item:only".to_owned()),
        "{kept_types:?}"
    );
}

/// The budget bookkeeping of a folded scan (newest line first): a settled turn's intermediate items
/// cost nothing once its own `run.started` is met; items of another run in that window, items before
/// the run finished with a checkpoint, and items whose turn start is never met still pay.
#[test]
fn fold_charge_frees_only_lines_the_fold_leaves_out() {
    let reasoning = || {
        item(
            "a",
            "r",
            json!({"type": "reasoning", "text": "x", "streaming": false}),
        )
    };
    let other = || {
        item(
            "b",
            "o",
            json!({"type": "reasoning", "text": "y", "streaming": false}),
        )
    };
    let msg = || item("a", "m", answer("The answer."));
    let line = |event: LogEvent| LogLine::new(1, T0, event);

    // Newest first: checkpoint, finish, two foldable items, another run's item, the answer, start.
    let mut charge = FoldCharge::default();
    assert_eq!(charge.charge(&line(checkpoint()), 10), 10);
    assert_eq!(charge.charge(&line(finished("a")), 10), 10);
    assert_eq!(charge.charge(&line(reasoning()), 100), 0);
    assert_eq!(charge.charge(&line(reasoning()), 100), 0);
    assert_eq!(
        charge.charge(&line(other()), 50),
        50,
        "run b never finished here"
    );
    assert_eq!(
        charge.charge(&line(msg()), 7),
        7,
        "answers are always charged"
    );
    assert_eq!(charge.pending_bytes(), 200);
    assert_eq!(
        charge.charge(&line(started("a")), 10),
        10,
        "run a's items are left out"
    );
    assert_eq!(charge.pending_bytes(), 0);

    // A window that starts with another run pays its owed bytes at that start.
    let mut charge = FoldCharge::after_checkpoint();
    assert_eq!(charge.charge(&line(finished("a")), 10), 10);
    assert_eq!(charge.charge(&line(reasoning()), 100), 0);
    assert_eq!(charge.charge(&line(started("c")), 10), 110);

    // No checkpoint after the finish: not settled, charged at once.
    let mut charge = FoldCharge::default();
    assert_eq!(charge.charge(&line(finished("a")), 10), 10);
    assert_eq!(charge.charge(&line(reasoning()), 100), 100);
    assert_eq!(charge.pending_bytes(), 0);
}

#[test]
fn only_an_accepted_steer_between_the_draft_and_the_question_folds_the_draft() {
    for (outcome, draft_stays) in [("declined", true), ("refused", true), ("accepted", false)] {
        let mut seq = 0;
        let mut lines = asked_turn(&mut seq, "run_1", "answered");
        let question = lines
            .iter()
            .position(|(line, _)| matches!(&line.event, LogEvent::ItemCompleted(c) if c.item.id.as_str() == "item_req-ask"))
            .unwrap();
        let steer = event(
            json!({"type": "input.delivered", "inputId": "steer-1", "runId": "run_1", "as": "steer", "outcome": outcome}),
        );
        lines.insert(question, line(lines[question].0.seq, T0, steer));
        lines.extend(settled_turn(&mut seq, "run_2", &"Long answer. ".repeat(40)));
        let kept = types(&fold_settled_turns(lines).0);
        assert_eq!(
            kept.contains(&"item:draft".to_owned()),
            draft_stays,
            "{outcome}: {kept:?}"
        );
    }
}

/// An engine question whose item request id differs from the host request that names the item.
fn engine_question_turn(
    seq: &mut u64,
    run: &str,
    item_request: &str,
    host_request: &str,
    outcome: &str,
) -> Vec<(LogLine, usize)> {
    let events = vec![
        started(run),
        item(
            run,
            "ticket",
            json!({"type": "command_execution", "input": "ls", "exitCode": 0}),
        ),
        item(
            run,
            &format!("draft-{run}"),
            phased("Draft for this run.", "commentary"),
        ),
        item(
            run,
            "q",
            json!({"type": "user_input_request", "requestId": item_request, "questions": [{
                "id": "review", "header": "Draft", "question": "Does this draft work?",
                "options": [{"label": "Yes", "description": "Send it"}, {"label": "No", "description": "Change it"}]
            }]}),
        ),
        event(
            json!({"type": "request.opened", "requestId": host_request, "runId": run, "itemId": "q", "kind": "question", "summary": "Does this draft work?"}),
        ),
        event(json!({"type": "request.resolved", "requestId": host_request, "outcome": outcome})),
        item(run, "final", phased("Done.", "final_answer")),
        finished(run),
        checkpoint(),
    ];
    events
        .into_iter()
        .map(|event| {
            *seq += 1;
            line(*seq, T0, event)
        })
        .collect()
}

#[test]
fn a_reused_item_id_in_a_later_run_does_not_take_over_an_earlier_answer() {
    let mut seq = 0;
    let mut lines = engine_question_turn(&mut seq, "run_1", "native-1", "host-1", "answered");
    lines.extend(engine_question_turn(
        &mut seq, "run_2", "native-2", "host-2", "cancel",
    ));
    lines.extend(settled_turn(&mut seq, "run_3", &"Long answer. ".repeat(40)));
    let kept = types(&fold_settled_turns(lines).0);
    assert!(kept.contains(&"item:draft-run_1".to_owned()), "{kept:?}");
    assert!(!kept.contains(&"item:draft-run_2".to_owned()), "{kept:?}");
}

#[test]
fn silent_bot_ending_keeps_the_previous_short_reply_on_reopen() {
    use goat2_contracts::ThreadKind;
    for (kind, last, keep_first) in [
        (ThreadKind::Bot, "`NO_REPLY`", true),
        (ThreadKind::Bot, "HEARTBEAT_OK", true),
        (ThreadKind::Bot, "No response.", true),
        (ThreadKind::Bot, "Try NO_REPLY", false),
        (ThreadKind::User, "`NO_REPLY`", false),
    ] {
        let mut seq = 0;
        let mut lines = settled_turn(&mut seq, "first", last);
        if last == "HEARTBEAT_OK" {
            lines[4].0.event = item(
                "first",
                "directive",
                answer("::browser-complete{title=\"Done\"}"),
            );
        }
        let LogEvent::Checkpoint(checkpoint) = &mut lines.last_mut().unwrap().0.event else {
            unreachable!()
        };
        checkpoint.card.kind = kind;
        seq += 1;
        lines.push(line(seq, T0, started("next")));
        let kept = types(&fold_settled_turns(lines).0);
        assert_eq!(kept.iter().any(|ty| ty == "item:m1"), keep_first, "{last}");
    }
}
