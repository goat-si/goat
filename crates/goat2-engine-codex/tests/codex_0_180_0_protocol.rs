//! What the Codex `0.180.0` app-server added since `0.179.0`, checked against the pinned schema and then
//! read by the driver. Every addition is an optional field or a request GOAT does not send: the server
//! sends the same notifications and requests as before.

mod support;

use goat2_contracts::{ThreadId, TurnItemBody};
use goat2_engine_codex::items::{ItemContext, completed_item, started_item};
use goat2_engine_codex::protocol::server::{Notification, ThreadItem, parse_notification};
use serde_json::{Value, json};
use support::schema::SchemaBook;

fn context(thread_id: &ThreadId) -> ItemContext<'_> {
    ItemContext {
        thread_id,
        codex_thread_id: "codex-thr",
        turn_id: "turn_1",
        ordinal: 1,
        started_at_ms: Some(1_700_000_000_000),
        completed_at_ms: 1_700_000_001_000,
        root: Some("/workspace"),
    }
}

fn completed(item: Value) -> Value {
    json!({
        "method": "item/completed",
        "params": {
            "threadId": "codex-thr",
            "turnId": "turn_1",
            "completedAtMs": 1_700_000_001_000i64,
            "item": item
        }
    })
}

fn item_of(frame: &Value) -> ThreadItem {
    match parse_notification("item/completed", frame["params"].clone()) {
        Notification::ItemCompleted(n) => n.item,
        other => panic!("expected ItemCompleted, got {other:?}"),
    }
}

#[test]
fn the_pinned_schema_is_0_180_0() {
    assert_eq!(goat2_engine_codex::CODEX_SCHEMA_VERSION, "0.180.0");
    assert!(support::schema::bundle_path().is_file());
}

#[test]
fn a_message_with_its_file_environment_is_the_same_message() {
    let mut book = SchemaBook::load();
    let thread = ThreadId::new("thr");
    for environment in [
        json!({"environmentId": "env_1", "workspaceRoots": ["/workspace"], "cwd": "/workspace/app"}),
        json!({"environmentId": "env_1", "workspaceRoots": []}),
        Value::Null,
    ] {
        let frame = completed(json!({
            "type": "agentMessage",
            "id": "msg_1",
            "text": "See src/lib.rs",
            "phase": "final_answer",
            "fileEnvironment": environment
        }));
        book.validate("ServerNotification", &frame).unwrap();
        let shown = completed_item(&item_of(&frame), &context(&thread)).expect("a message row");
        assert!(matches!(
            shown.body,
            TurnItemBody::AssistantMessage { ref text, .. } if text == "See src/lib.rs"
        ));
    }
}

/// These are prompts and results another sender handed to the turn: they have an id and no row.
#[test]
fn a_classified_function_call_output_is_known_and_has_no_row() {
    let mut book = SchemaBook::load();
    let thread = ThreadId::new("thr");
    for kind in ["toolResult", "delegation", "automation"] {
        let frame = completed(json!({
            "type": "functionCallOutput",
            "id": "out_1",
            "name": "automation",
            "namespace": null,
            "output": "Check the build",
            "kind": kind,
            "isSteer": true
        }));
        book.validate("ServerNotification", &frame).unwrap();
        let item = item_of(&frame);
        assert_eq!(item.id(), Some("out_1"), "{kind}");
        assert_eq!(started_item(&item, &context(&thread)), None);
        assert_eq!(completed_item(&item, &context(&thread)), None);
    }
}

/// A kind or field a later Codex adds does not lose the item.
#[test]
fn a_later_kind_or_field_is_skipped() {
    let frame = completed(json!({
        "type": "functionCallOutput",
        "id": "out_2",
        "name": "later",
        "output": [{"type": "inputText", "text": "x"}],
        "kind": "somethingLater",
        "laterField": {"a": 1}
    }));
    assert_eq!(item_of(&frame).id(), Some("out_2"));
}
