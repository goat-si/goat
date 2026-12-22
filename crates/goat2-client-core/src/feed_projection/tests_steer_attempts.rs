//! Attempts cut off by a steer (TS-23).

use serde_json::{Value, json};

use super::{ProjectedSteerCutAttempt, project_steer_cut_attempts};

fn project(lines: &Value) -> Vec<ProjectedSteerCutAttempt> {
    let lines: Vec<_> = lines
        .as_array()
        .expect("array")
        .iter()
        .filter_map(Value::as_object)
        .collect();
    project_steer_cut_attempts(&lines)
}

fn item(seq: u64, id: &str, kind: &str, extra: Value) -> Value {
    let mut item =
        json!({"id": id, "type": kind, "status": "completed", "startedAt": format!("start-{id}")});
    for (key, value) in extra.as_object().expect("object") {
        item[key] = value.clone();
    }
    json!({"seq": seq, "at": format!("at-{seq}"), "type": "item.completed", "runId": "r1", "item": item})
}

/// r1 works, a message arrives with this mode, r1 ends this way, and r2 takes the message.
fn log(mode: &str, finished: Value, items: Vec<Value>) -> Value {
    let mut end = json!({"seq": 90, "at": "at-90", "type": "run.finished", "runId": "r1"});
    for (key, value) in finished.as_object().expect("object") {
        end[key] = value.clone();
    }
    let mut lines = vec![
        json!({"seq": 1, "type": "input.accepted", "inputId": "in1", "mode": "followup"}),
        json!({"seq": 2, "type": "run.started", "runId": "r1", "inputIds": ["in1"]}),
        json!({"seq": 80, "type": "input.accepted", "inputId": "in2", "mode": mode}),
        end,
        json!({"seq": 91, "type": "run.started", "runId": "r2", "inputIds": ["in2"]}),
        json!({"seq": 92, "type": "item.completed", "runId": "r2",
               "item": {"id": "later", "type": "command_execution", "status": "completed"}}),
    ];
    lines.extend(items);
    Value::Array(lines)
}

fn redirected() -> Value {
    json!({"outcome": "interrupted"})
}

fn work() -> Vec<Value> {
    vec![
        item(3, "think", "reasoning", json!({})),
        item(4, "cmd", "command_execution", json!({})),
    ]
}

#[test]
fn an_interrupting_message_folds_the_run_it_stopped() {
    let found = project(&log("interrupt", redirected(), work()));
    assert_eq!(
        found,
        [ProjectedSteerCutAttempt {
            attempt_id: "attempt:r1".into(),
            run_id: "r1".into(),
            steer_input_id: "in2".into(),
            superseded_by_run_id: Some("r2".into()),
            anchor_item_id: "think".into(),
            hidden_item_ids: vec!["think".into(), "cmd".into()],
            created_at: Some("start-think".into()),
            cut_at: Some("at-90".into()),
        }]
    );
}

#[test]
fn a_run_that_was_not_cut_off_by_a_message_is_not_folded() {
    let cases = [
        ("steer", json!({"outcome": "completed"})),
        ("steer", redirected()),
        ("followup", redirected()),
        ("interrupt", json!({"outcome": "completed"})),
        ("interrupt", json!({"outcome": "failed"})),
        (
            "interrupt",
            json!({"outcome": "interrupted", "stoppedBy": "person"}),
        ),
    ];
    for (mode, finished) in cases {
        let lines = log(mode, finished.clone(), work());
        assert_eq!(project(&lines), [], "{mode} {finished}");
    }
}

#[test]
fn a_message_sent_while_nothing_ran_cuts_nothing_off() {
    let lines = json!([
        {"seq": 1, "type": "input.accepted", "inputId": "in1", "mode": "interrupt"},
        {"seq": 2, "type": "run.started", "runId": "r1", "inputIds": ["in1"]},
        item(3, "cmd", "command_execution", json!({})),
        {"seq": 4, "type": "run.finished", "runId": "r1", "outcome": "interrupted"},
    ]);
    assert_eq!(project(&lines), []);
}

#[test]
fn a_readable_answer_or_an_error_keeps_the_attempt_open() {
    let long = "word ".repeat(80);
    for kept in [
        item(
            5,
            "a",
            "assistant_message",
            json!({"text": "Yes.", "phase": "final_answer"}),
        ),
        item(5, "a", "assistant_message", json!({"text": long})),
        item(5, "a", "assistant_message", json!({"text": "- one\n- two"})),
        item(5, "a", "error", json!({"status": "failed"})),
    ] {
        let mut items = work();
        items.push(kept.clone());
        assert_eq!(
            project(&log("interrupt", redirected(), items)),
            [],
            "{kept}"
        );
    }
    for folded in [
        item(
            5,
            "a",
            "assistant_message",
            json!({"text": "Checking files."}),
        ),
        item(
            5,
            "a",
            "assistant_message",
            json!({"text": long, "phase": "commentary"}),
        ),
    ] {
        let mut items = work();
        items.push(folded);
        let found = project(&log("interrupt", redirected(), items));
        assert_eq!(found[0].hidden_item_ids, ["think", "cmd", "a"]);
    }
}

#[test]
fn cards_people_still_need_stay_outside_the_fold() {
    let mut items = vec![
        item(3, "u", "user_message", json!({})),
        item(4, "h", "handoff", json!({})),
        item(5, "t", "thread_created", json!({})),
        item(6, "n", "system_notice", json!({})),
        item(7, "live", "subagent", json!({"status": "running"})),
        item(
            8,
            "html",
            "dynamic_tool",
            json!({"outputMeta": {"htmlRender": {"attachmentId": "x"}}}),
        ),
        item(
            9,
            "app",
            "dynamic_tool",
            json!({"outputMeta": {"goatMcpApp": {"server": "x"}}}),
        ),
    ];
    let shown = [
        ("goat.goat_message_show", json!(null)),
        ("mcp__goat__goat_message_show", json!(null)),
        ("goat.goat_call", json!({"path": "message.show"})),
    ];
    for (seq, (tool, input)) in (20..).zip(shown) {
        let call = json!({"toolName": tool, "input": input});
        items.push(item(seq, tool, "dynamic_tool", call));
    }
    assert_eq!(project(&log("interrupt", redirected(), items.clone())), []);
    items.push(item(10, "done", "subagent", json!({})));
    items.push(item(
        11,
        "tool",
        "dynamic_tool",
        json!({"outputMeta": null}),
    ));
    let unsent = json!({"toolName": "goat.goat_message_show", "status": "failed"});
    items.push(item(12, "unsent", "dynamic_tool", unsent));
    let found = project(&log("interrupt", redirected(), items));
    assert_eq!(found[0].anchor_item_id, "done");
    assert_eq!(found[0].hidden_item_ids, ["done", "tool", "unsent"]);
}

#[test]
fn lines_may_repeat_come_in_any_order_or_start_at_a_checkpoint() {
    let mut lines = log("interrupt", redirected(), work());
    let expected = project(&lines);
    let list = lines.as_array_mut().expect("array");
    list.reverse();
    list.extend(list.clone());
    list.push(json!("not a line"));
    assert_eq!(project(&lines), expected);

    let compact = json!([
        {"seq": 85, "type": "checkpoint", "fold": {
            "activeRunId": "r1", "activeRunInputIds": ["in1"],
            "queuedInputs": [{"inputId": "in2", "mode": "interrupt"}]
        }},
        item(86, "cmd", "command_execution", json!({"startedAt": null})),
        {"seq": 90, "at": "at-90", "type": "run.finished", "runId": "r1", "outcome": "interrupted"},
    ]);
    let found = project(&compact);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].superseded_by_run_id, None);
    assert_eq!(found[0].created_at.as_deref(), Some("at-86"));
}
