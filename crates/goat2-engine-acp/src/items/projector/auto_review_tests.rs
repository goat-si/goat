use super::*;
use crate::agents::antigravity::Antigravity;
use crate::agents::antigravity_protocol::normalize_session_update;
use crate::flavor::LaunchCommand;
use crate::registry::RegistryAgentFlavor;

fn projector(driver: &str) -> TurnProjector {
    TurnProjector::new(ThreadId::new("thread"), driver, "session", "turn", 0)
}

fn antigravity() -> TurnProjector {
    projector("antigravity").with_flavor(Arc::new(Antigravity::default()), vec![])
}

fn call(decision: Value) -> Value {
    json!({
        "sessionUpdate": "tool_call", "toolCallId": "call", "status": "pending",
        "kind": "execute", "title": "ls", "rawInput": {"command": "ls"},
        "_meta": {"antigravity": {"autoReview": {
            "decision": decision, "trigger": {"detail": "private-trigger"}, "mode": "private-mode"
        }}}
    })
}

#[test]
fn auto_review_projects_only_the_decision_at_start_and_completion() {
    for (raw, label) in [
        ("auto_approve", "approved"),
        ("escalate", "escalated"),
        ("escalated", "escalated"),
        ("auto_deny", "denied"),
        ("auto_reject", "denied"),
    ] {
        let mut p = antigravity();
        let mut events = vec![];
        let params =
            normalize_session_update(json!({"sessionId": "session", "update": call(json!(raw))}));
        p.apply(&params["update"], &mut events);
        p.apply(
            &json!({
                "sessionUpdate": "tool_call_update", "toolCallId": "call",
                "status": "completed", "_meta": {"other": "private-update"}
            }),
            &mut events,
        );
        let [
            EngineEvent::ItemStarted { item: start, .. },
            EngineEvent::ItemCompleted {
                item: end,
                locator: None,
                ..
            },
        ] = events.as_slice()
        else {
            panic!("expected one start and completion")
        };
        assert_eq!((&start.id, start.ordinal), (&end.id, end.ordinal));
        for item in [start, end] {
            let wire = serde_json::to_value(item).unwrap();
            assert_eq!(
                wire["nativeItemRef"],
                json!({
                    "driver": "antigravity", "strength": "weak", "nativeId": "call",
                    "autoReview": label
                })
            );
            assert!(!wire.to_string().contains("private-"));
        }
    }
}

#[test]
fn auto_review_uses_the_latest_tool_state_and_skips_non_tools() {
    let mut p = antigravity();
    let mut events = vec![];
    let mut update = call(json!("escalate"));
    p.apply(&update, &mut events);
    update["sessionUpdate"] = json!("tool_call_update");
    update["status"] = json!("completed");
    update["_meta"]["antigravity"]["autoReview"]["decision"] = json!("auto_reject");
    p.apply(&update, &mut events);
    update["sessionUpdate"] = json!("notice");
    p.apply(&update, &mut events);
    let [
        EngineEvent::ItemStarted { item: start, .. },
        EngineEvent::ItemCompleted { item: end, .. },
        EngineEvent::ItemCompleted { item: notice, .. },
    ] = events.as_slice()
    else {
        panic!("expected a started tool, finished tool and notice")
    };
    let native = |item: &TurnItem| serde_json::to_value(&item.native_item_ref).unwrap();
    assert_eq!(native(start)["autoReview"], "escalated");
    assert_eq!(native(end)["autoReview"], "denied");
    assert!(native(notice).get("autoReview").is_none());
}

#[test]
fn auto_review_on_a_terminal_first_update_keeps_the_tool_ordinal() {
    let mut p = antigravity();
    let mut events = vec![];
    let mut update = call(json!("auto_deny"));
    update["status"] = json!("failed");
    p.apply(&update, &mut events);
    let [
        EngineEvent::ItemCompleted {
            item,
            locator: None,
            ..
        },
    ] = events.as_slice()
    else {
        panic!("expected only the terminal item")
    };
    assert_eq!(item.ordinal, 0);
    assert_eq!(p.next_ordinal(), 1);
    let wire = serde_json::to_value(item).unwrap();
    assert_eq!(wire["nativeItemRef"]["autoReview"], "denied");
}

#[test]
fn auto_review_ignores_untrusted_drivers_and_unrecognized_metadata() {
    let registry = RegistryAgentFlavor::new(
        "antigravity",
        LaunchCommand::new("agent", Vec::<String>::new()),
        false,
    );
    let valid = call(json!("auto_approve"));
    let mut absent = valid.clone();
    absent.as_object_mut().unwrap().remove("_meta");
    absent["rawInput"]["_meta"] = valid["_meta"].clone();
    for (mut p, update) in [
        (projector("antigravity"), valid.clone()),
        (
            projector("antigravity").with_flavor(Arc::new(registry), vec![]),
            valid,
        ),
        (antigravity(), absent),
        (antigravity(), call(json!("approved"))),
        (antigravity(), call(json!({"decision": "auto_approve"}))),
        (antigravity(), call(json!("auto_approve private-text"))),
    ] {
        let mut events = vec![];
        p.apply(&update, &mut events);
        p.finish(TurnItemStatus::Completed, &mut events);
        assert_eq!(events.len(), 2);
        for event in events {
            let item = match event {
                EngineEvent::ItemStarted { item, .. } | EngineEvent::ItemCompleted { item, .. } => {
                    item
                }
                _ => panic!("expected a tool item"),
            };
            let wire = serde_json::to_value(item).unwrap();
            assert!(wire["nativeItemRef"].get("autoReview").is_none());
        }
    }
}
