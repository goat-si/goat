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
