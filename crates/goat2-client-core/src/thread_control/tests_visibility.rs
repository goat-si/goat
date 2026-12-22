//! Wave 22-R R1: which activity a thread shows under the person's tool-call setting (G18).

use super::*;
use serde_json::{Value, json};

const MODES: [ToolCallVisibility; 4] = [
    ToolCallVisibility::ShowAll,
    ToolCallVisibility::HideSuccessful,
    ToolCallVisibility::HideAll,
    ToolCallVisibility::Zen,
];

/// Whether the item shows under Show all, Hide successful, Hide all and Zen.
fn shown(item: &Value) -> [bool; 4] {
    MODES.map(|mode| {
        tool_visibility_json(&item.to_string(), mode)
            .expect("item")
            .visible
    })
}

fn item(kind: &str, status: &str, extra: Value) -> Value {
    let mut item = json!({"id": "x", "type": kind, "status": status});
    if let (Some(item), Some(extra)) = (item.as_object_mut(), extra.as_object()) {
        item.extend(extra.clone());
    }
    item
}

#[test]
fn every_kind_of_tool_call_follows_the_setting() {
    for kind in [
        "command_execution",
        "file_change",
        "file_search",
        "web_search",
        "dynamic_tool",
        "screen_cell",
    ] {
        assert_eq!(
            shown(&item(kind, "completed", json!({}))),
            [true, false, false, false],
            "{kind}"
        );
        for status in ["failed", "running", "cancelled", "interrupted", "declined"] {
            let running_cell = kind == "screen_cell" && status == "running";
            assert_eq!(
                shown(&item(kind, status, json!({}))),
                [true, true, false, running_cell],
                "{kind} {status}"
            );
        }
    }
}

#[test]
fn a_completed_call_that_failed_stays_under_hide_successful() {
    let failed = [true, true, false, false];
    let passed = [true, false, false, false];
    let command = |extra| shown(&item("command_execution", "completed", extra));
    assert_eq!(command(json!({"exitCode": 2})), failed);
    assert_eq!(command(json!({"outputIndicatesFailure": true})), failed);
    assert_eq!(
        command(json!({"output": "sh: nope: command not found"})),
        failed
    );
    // The exit code outranks the text, and a failure named only in the command is no failure.
    assert_eq!(
        command(json!({"exitCode": 0, "outputIndicatesFailure": true, "output": "ENOENT"})),
        passed
    );
    assert_eq!(
        command(json!({"input": "rg \"command not found\""})),
        passed
    );
    let late = format!("{} command not found", "x".repeat(32_768));
    assert_eq!(command(json!({"output": late})), passed);

    let tool = |name: &str, output: Value| {
        shown(&item(
            "dynamic_tool",
            "completed",
            json!({"toolName": name, "output": output}),
        ))
    };
    let error = json!({"isError": true, "content": [{"type": "text", "text": "no"}]});
    for name in [
        "goat_call",
        "mcp__goat__thread_read",
        "goat.delegate_task",
        "goat-thr_1_task_status",
        "delegate_task",
    ] {
        assert_eq!(tool(name, error.clone()), failed, "{name}");
    }
    assert_eq!(tool("mcp__other__thing", error), passed);
    assert_eq!(
        tool(
            "goat_call",
            json!("{\"content\":[{\"text\":\"{\\\"error\\\":{\\\"code\\\":\\\"x\\\"}}\"}]}")
        ),
        failed
    );
    assert_eq!(
        tool("goat_call", json!({"_tag": "ThreadNotFoundError"})),
        failed
    );
    assert_eq!(
        tool("goat_call", json!({"status": "ok", "error": null})),
        passed
    );
    assert_eq!(
        shown(&item(
            "dynamic_tool",
            "completed",
            json!({"toolName": "goat_call", "outputOmitted": true, "outputMeta": {"isError": true}})
        )),
        failed
    );
    assert_eq!(
        shown(&item(
            "screen_cell",
            "completed",
            json!({"cellStatus": "deadline"})
        )),
        failed
    );
}

#[test]
fn approvals_and_questions_that_need_the_person_always_show() {
    let always = [true; 4];
    for kind in ["approval_request", "user_input_request"] {
        for status in ["pending", "running", "waiting"] {
            assert_eq!(
                shown(&item(kind, status, json!({}))),
                always,
                "{kind} {status}"
            );
        }
    }
    let answered = json!({"questionAnswer": {"answers": {"q": "a"}}});
    assert_eq!(
        shown(&item("user_input_request", "completed", answered)),
        always
    );
    // As on web and React Native, Zen drops an approval once it is settled.
    let settled = item("approval_request", "completed", json!({}));
    assert_eq!(shown(&settled), [true, true, true, false]);
    let open = tool_visibility_json(
        &item("approval_request", "pending", json!({})).to_string(),
        ToolCallVisibility::Zen,
    )
    .expect("item");
    assert_eq!(open.reason, ToolVisibilityReason::OpenRequest);
}

#[test]
fn zen_keeps_what_explains_the_turn() {
    for (kind, status, extra, zen) in [
        ("compaction", "completed", json!({}), true),
        ("handoff", "completed", json!({}), true),
        ("notification", "completed", json!({}), true),
        ("proposed_plan", "completed", json!({}), true),
        ("thread_created", "completed", json!({}), true),
        ("fork", "completed", json!({}), true),
        ("human_handoff", "completed", json!({}), true),
        ("secret_request", "completed", json!({}), true),
        (
            "system_notice",
            "completed",
            json!({"severity": "warning"}),
            true,
        ),
        ("system_notice", "completed", json!({}), true),
        (
            "system_notice",
            "completed",
            json!({"severity": "info"}),
            false,
        ),
        ("error", "failed", json!({}), true),
        ("error", "running", json!({}), true),
        ("error", "completed", json!({}), false),
        ("workspace_preparation", "failed", json!({}), true),
        ("reasoning", "completed", json!({}), false),
        ("subagent", "running", json!({}), false),
        ("todo_list", "completed", json!({}), false),
        ("checkpoint", "completed", json!({}), false),
    ] {
        assert_eq!(
            shown(&item(kind, status, extra)),
            [true, true, true, zen],
            "{kind} {status}"
        );
    }
    let running_cell = item(
        "dynamic_tool",
        "running",
        json!({"toolName": "goat_screen_run", "input": {"action": "click"}}),
    );
    assert_eq!(shown(&running_cell), [true, true, false, true]);
}

#[test]
fn messages_are_not_this_rules_to_hide() {
    for kind in ["user_message", "assistant_message"] {
        assert_eq!(
            shown(&item(kind, "completed", json!({}))),
            [true; 4],
            "{kind}"
        );
    }
}

#[test]
fn a_list_of_items_keeps_its_order_and_reports_bad_input() {
    let items = json!([
        item("command_execution", "completed", json!({"id": "a"})),
        item("approval_request", "pending", json!({"id": "b"})),
        item("command_execution", "failed", json!({"id": "c"})),
        "junk"
    ]);
    let hidden = |mode| {
        tool_visibilities_json(&items.to_string(), mode)
            .expect("items")
            .iter()
            .map(|decision| decision.visible)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        hidden(ToolCallVisibility::HideSuccessful),
        [false, true, true, true]
    );
    assert_eq!(
        hidden(ToolCallVisibility::HideAll),
        [false, true, false, true]
    );
    assert!(tool_visibilities_json("{}", ToolCallVisibility::Zen).is_err());
    assert!(tool_visibility_json("[]", ToolCallVisibility::Zen).is_err());
}

#[test]
fn an_unknown_setting_shows_everything() {
    for (raw, mode) in [
        ("showAll", ToolCallVisibility::ShowAll),
        ("hideSuccessful", ToolCallVisibility::HideSuccessful),
        ("hideAll", ToolCallVisibility::HideAll),
        ("zen", ToolCallVisibility::Zen),
        ("later", ToolCallVisibility::ShowAll),
    ] {
        assert_eq!(ToolCallVisibility::from_setting(raw), mode, "{raw}");
    }
    assert_eq!(
        ToolCallVisibility::HideSuccessful.setting(),
        "hideSuccessful"
    );
}

#[test]
fn failure_text_needs_the_same_words_as_the_other_clients() {
    for (text, failed) in [
        ("cat: x: No such file or directory", true),
        ("Cannot find path 'C:\\x' because it does not exist.", true),
        ("The term 'foo' is not recognized", true),
        ("Process exited with exit code 2", true),
        ("exit code: 12", true),
        ("exit code 0", false),
        ("exit code: 0", false),
        ("exit code 1st", false),
        ("next exit", false),
        ("page not found", false),
    ] {
        assert_eq!(output_text_indicates_failure(text), failed, "{text}");
    }
}
