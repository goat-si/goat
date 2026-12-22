//! Claude Code 2.1.355 protocol parity: thinking titles, schema failures, search and wakeup summaries,
//! wakeups outside a loop, and models reported without a thinking switch.

use super::tool_redaction_tests::{test_inner, test_inner_with_events};
use super::*;

const TOKEN: &str = "goat-secret-tok-56";

fn turn() -> Option<Turn> {
    Some(Turn::new("turn-56".into(), None, None, None))
}

fn stream(event: Value) -> Value {
    json!({"type": "stream_event", "event": event})
}

fn assistant(content: Value) -> Value {
    json!({"type": "assistant", "message": {"id": "msg-1", "content": content}})
}

/// Runs one tool call to its result and returns the finished row's summary.
fn tool_summary(name: &str, input: Value, result: Value, is_error: bool) -> Option<String> {
    let (inner, mut events) = test_inner_with_events(TOKEN, &[]);
    let mut state = inner.state.lock().unwrap();
    state.turn = turn();
    let call = json!([{"type": "tool_use", "id": "toolu-1", "name": name, "input": input}]);
    inner.on_assistant(&mut state, &assistant(call));
    inner.on_user(&mut state, &tool_result("toolu-1", result, is_error));
    drop(state);
    let mut found = None;
    while let Ok(event) = events.try_recv() {
        if let EngineEvent::ItemCompleted { item, .. } = event
            && let TurnItemBody::DynamicTool { tool_summary, .. } = item.body
        {
            found = Some(tool_summary);
        }
    }
    found.expect("a finished tool row")
}

fn tool_result(id: &str, structured: Value, is_error: bool) -> Value {
    json!({
        "type": "user",
        "message": {"role": "user", "content": [{
            "type": "tool_result", "tool_use_id": id, "content": "done", "is_error": is_error
        }]},
        "tool_use_result": structured
    })
}

#[test]
fn thinking_titles_stream_and_complete_without_losing_title_only_blocks() {
    let (inner, mut events) = test_inner_with_events(TOKEN, &[]);
    let mut state = inner.state.lock().unwrap();
    state.turn = turn();
    for event in [
        json!({"type": "message_start", "message": {"id": "msg-1"}}),
        json!({"type": "content_block_start", "index": 0,
            "content_block": {"type": "thinking", "thinking": "", "title": "Reading the parser"}}),
        json!({"type": "content_block_delta", "index": 0,
            "delta": {"type": "thinking_delta", "thinking": "", "title": "Reading the parser"}}),
        json!({"type": "content_block_delta", "index": 1,
            "delta": {"type": "thinking_delta", "thinking_title": "Checking tests",
                "thinking": "They cover v4."}}),
        json!({"type": "content_block_delta", "index": 2,
            "delta": {"type": "thinking_delta", "thinking": "No title."}}),
    ] {
        inner.on_stream_event(&mut state, &stream(event));
    }
    let blocks = json!([
        {"type": "thinking", "thinking": "", "title": "Reading the parser"},
        {"type": "thinking", "thinking": "They cover v4.", "thinking_title": "Checking tests"},
        {"type": "thinking", "thinking": "No title."},
        {"type": "thinking", "thinking": "  "}
    ]);
    inner.on_assistant(&mut state, &assistant(blocks));
    drop(state);
    let (mut live, mut done) = (Vec::new(), Vec::new());
    while let Ok(event) = events.try_recv() {
        match event {
            EngineEvent::ContentDelta { item_id, text, .. } => {
                live.push((item_id.to_string(), text));
            }
            EngineEvent::ItemCompleted { item, .. } => match item.body {
                TurnItemBody::Reasoning { text, .. } => done.push((item.id.to_string(), text)),
                other => panic!("{other:?}"),
            },
            _ => {}
        }
    }
    let row = |id: &str, text: &str| (id.to_owned(), text.to_owned());
    assert_eq!(
        live,
        [
            row("msg-1:0", "Reading the parser\n\n"),
            row("msg-1:1", "Checking tests\n\nThey cover v4."),
            row("msg-1:2", "No title."),
        ]
    );
    assert_eq!(
        done,
        [
            row("msg-1:0", "Reading the parser"),
            row("msg-1:1", "Checking tests\n\nThey cover v4."),
            row("msg-1:2", "No title."),
        ]
    );
}

#[test]
fn a_schema_failure_fails_the_turn_with_its_own_message() {
    let message = "Claude stopped: the response could not satisfy the required output schema.";
    for result in [
        json!({"subtype": "success", "is_error": false,
            "terminal_reason": "schema_enforcement_failed"}),
        json!({"subtype": "error_during_execution", "is_error": true,
            "terminal_reason": "schema_enforcement_failed"}),
        json!({"subtype": "error_during_execution", "is_error": true, "errors":
            ["[ede_diagnostic] cancelled retry"], "terminal_reason": "schema_enforcement_failed"}),
    ] {
        assert_eq!(
            result_outcome(&result, false, false, false),
            TurnOutcome::Failed {
                reason: message.into()
            },
            "{result}"
        );
    }
    // Claude's own detail still wins, and a person's interrupt is still an interrupt.
    let detailed = json!({"subtype": "error_during_execution", "is_error": true,
        "errors": ["enum value \"cancelled\" expected"],
        "terminal_reason": "schema_enforcement_failed"});
    assert_eq!(
        result_outcome(&detailed, false, false, false),
        TurnOutcome::Failed {
            reason: "enum value \"cancelled\" expected".into()
        }
    );
    assert_eq!(
        result_outcome(&detailed, true, false, false),
        TurnOutcome::Interrupted
    );
}

#[test]
fn a_search_that_stopped_early_says_why() {
    let raw = format!(
        "\u{1b}[31mStopped\u{1b}[0m after\r\n\t20s {TOKEN} sk-proj-ABCDEFGHIJKLMNOP1234 {}",
        "x".repeat(400)
    );
    for (name, key) in [("Grep", "stoppedByMessage"), ("Glob", "stopped_by_message")] {
        let summary =
            tool_summary(name, json!({"pattern": "a"}), json!({key: raw}), false).expect("summary");
        assert!(summary.starts_with("Stopped after 20s "), "{summary}");
        assert!(!summary.contains(TOKEN), "{summary}");
        assert!(!summary.contains("ABCDEFGHIJKLMNOP1234"), "{summary}");
        assert_eq!(summary.chars().count(), 200, "{summary}");
    }
    let stopped = json!({"stoppedByMessage": "Timed out"});
    assert_eq!(tool_summary("LS", json!({}), stopped, false), None);
    let blank = json!({"stoppedByMessage": " \u{7} ", "numFiles": 2});
    assert_eq!(tool_summary("Glob", json!({}), blank, false), None);
}

#[test]
fn a_wakeup_outside_a_loop_is_named_on_its_row() {
    let expected = Some("Scheduled wakeup (outside active loop)".to_owned());
    let input = json!({"delaySeconds": 60, "reason": "check"});
    for key in ["outsideLoop", "outside_loop"] {
        let summary = tool_summary("ScheduleWakeup", input.clone(), json!({key: true}), false);
        assert_eq!(summary, expected);
    }
    for (result, is_error) in [
        (json!({"outsideLoop": false}), false),
        (json!({}), false),
        (json!({"outsideLoop": true}), true),
    ] {
        let summary = tool_summary("ScheduleWakeup", input.clone(), result, is_error);
        assert_eq!(summary, None);
    }
    assert_eq!(
        items::classify_tool("ScheduleWakeup"),
        (
            items::ToolItemType::DynamicTool,
            goat2_contracts::ProviderRequestKind::Command
        )
    );
}

/// The task frames and the call's result of one wakeup, in the given order; returns whether the
/// session still counts as busy.
fn busy_after_wakeup(task_type: &str, result: Value, frame_first: bool, roster: bool) -> bool {
    let inner = test_inner(TOKEN, &[]);
    {
        let mut state = inner.state.lock().unwrap();
        state.turn = turn();
        let call = json!([{"type": "tool_use", "id": "toolu-w", "name": "ScheduleWakeup",
            "input": {"reason": "check"}}]);
        inner.on_assistant(&mut state, &assistant(call));
        let started = json!({"type": "system", "subtype": "task_started", "task_id": "task-w",
            "tool_use_id": "toolu-w", "task_type": task_type});
        let finished = tool_result("toolu-w", result, false);
        if frame_first {
            inner.on_system(&mut state, &started);
            inner.on_user(&mut state, &finished);
        } else {
            inner.on_user(&mut state, &finished);
            inner.on_system(&mut state, &started);
        }
        if roster {
            let changed = json!({"type": "system", "subtype": "background_tasks_changed",
                "tasks": [{"task_id": "task-w", "task_type": task_type}]});
            inner.on_system(&mut state, &changed);
        }
    }
    inner.has_pending_background_work()
}

#[test]
fn a_wakeup_outside_a_loop_strands_no_loop_task_and_keeps_its_timer() {
    let past = util::now_ms() - 600_000;
    let future = util::now_ms() + 600_000;
    for frame_first in [true, false] {
        for roster in [true, false] {
            let busy = |task_type: &str, result: Value| {
                busy_after_wakeup(task_type, result, frame_first, roster)
            };
            let outside = json!({"outsideLoop": true});
            assert!(!busy("loop", outside.clone()), "no known time");
            let due = json!({"outsideLoop": true, "scheduledFor": past});
            assert!(!busy("loop", due), "its time has passed");
            let pending = json!({"outsideLoop": true, "scheduledFor": future});
            assert!(busy("loop", pending), "the timer still has to fire");
            assert!(busy("loop", json!({"outsideLoop": false})), "a real loop");
            assert!(busy("cron", outside), "cron jobs always count");
        }
    }
}

fn selection(model: &str) -> goat2_contracts::ModelSelection {
    goat2_contracts::ModelSelection {
        instance_id: ProviderInstanceId::new("claudeAgent"),
        model: model.into(),
        options: Some(vec![goat2_contracts::ProviderOptionSelection {
            id: "thinking".into(),
            value: goat2_contracts::ProviderOptionSelectionValue::Flag(false),
        }]),
    }
}

#[test]
fn a_model_reported_without_a_thinking_switch_always_thinks_on_that_instance() {
    let reported = crate::models::parse_reported_models(&json!({"models": [
        {"value": "Gateway/Fast[1m]", "supportsThinkingOff": false},
        {"value": "opus", "resolvedModel": "us.anthropic.claude-opus-6-0-v1:0",
            "supportsThinkingOff": false},
        {"value": "gateway/switch", "supportsThinkingOff": true},
        {"value": "gateway/silent"}
    ]}));
    let models = ClaudeModelRoutes::default();
    models.lock().unwrap().insert(
        "claudeAgent".into(),
        ProbedModels {
            routes: BTreeMap::new(),
            mandatory_thinking: crate::models::mandatory_thinking_models(&reported),
        },
    );
    let compiled = |model: &str, instance: &str| {
        let mut compiled = CompiledModel::compile(&selection(model));
        apply_instance_model_route(&models, instance, &mut compiled);
        (compiled.mandatory_thinking, compiled.settings.len())
    };
    for model in ["gateway/fast", "claude-opus-6-0", "claude-opus-6-0[1m]"] {
        assert_eq!(compiled(model, "claudeAgent"), (true, 0), "{model}");
        assert_eq!(compiled(model, "other"), (false, 1), "{model}");
    }
    for model in ["gateway/switch", "gateway/silent"] {
        assert_eq!(compiled(model, "claudeAgent"), (false, 1), "{model}");
    }
}

#[test]
fn a_process_started_with_thinking_off_is_reopened_for_a_model_that_always_thinks() {
    let switchable = CompiledModel::compile(&selection("claude-haiku-4-5"));
    let always = CompiledModel::compile(&selection("claude-opus-5-6"));
    let mut inner = test_inner(TOKEN, &[]);
    assert!(!inner.thinking_limits_differ(&switchable, &always));
    inner.launch.launch_args = vec!["--thinking".into(), "disabled".into()];
    assert!(inner.thinking_limits_differ(&switchable, &always));
    assert!(inner.thinking_limits_differ(&always, &switchable));
    assert!(!inner.thinking_limits_differ(&always, &always));
    inner.bot_api_confined = true;
    assert!(
        !inner.thinking_limits_differ(&switchable, &always),
        "a confined launch ignores launch arguments"
    );
}
