//! Routines on another computer (#7636): the scheduled task frames a window may send with `machine`, and those that may not.

use goat2_contracts::ClientFrame;
use serde_json::{Value, json};

fn routine_frames() -> Vec<(&'static str, Value)> {
    let schedule = json!({"type": "interval", "everyMs": 3_600_000});
    vec![
        ("list_scheduled_tasks", json!({})),
        (
            "create_scheduled_task",
            json!({"prompt": "Check CI", "schedule": schedule}),
        ),
        (
            "update_scheduled_task",
            json!({"scheduledTaskId": "s1", "enabled": false}),
        ),
        ("delete_scheduled_task", json!({"scheduledTaskId": "s1"})),
        ("run_scheduled_task", json!({"scheduledTaskId": "s1"})),
        ("test_gate_script", json!({"scheduledTaskId": "s1"})),
        ("list_webhook_deliveries", json!({"scheduledTaskId": "s1"})),
        ("test_webhook_task", json!({"scheduledTaskId": "s1"})),
        (
            "replay_webhook_delivery",
            json!({"scheduledTaskId": "s1", "deliveryId": "d1"}),
        ),
    ]
}

fn frame(kind: &str, fields: &Value, machine: Option<Value>) -> Value {
    let mut frame = json!({"type": kind, "reqId": "r", "clientRequestId": "c"});
    for (key, value) in fields.as_object().unwrap() {
        frame[key] = value.clone();
    }
    if let Some(machine) = machine {
        frame["machine"] = machine;
    }
    frame
}

#[test]
fn routine_frames_name_another_computer_and_stay_the_same_without_one() {
    let mut refused = Vec::new();
    for (kind, fields) in routine_frames() {
        let own = frame(kind, &fields, None);
        let parsed: ClientFrame = serde_json::from_value(own.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), own, "{kind}");

        let there = frame(
            kind,
            &fields,
            Some(json!({"nodeId": "dev-b", "name": "Computer B"})),
        );
        match serde_json::from_value::<ClientFrame>(there.clone()) {
            Ok(parsed) => assert_eq!(serde_json::to_value(parsed).unwrap(), there, "{kind}"),
            Err(error) => refused.push(format!("{kind}: {error}")),
        }
    }
    assert!(refused.is_empty(), "{refused:#?}");
}

#[test]
fn a_routine_frame_refuses_a_malformed_computer() {
    for (kind, fields) in routine_frames() {
        for machine in [
            json!(null),
            json!("dev-b"),
            json!({"nodeId": "dev-b", "name": "B", "token": "x"}),
        ] {
            let bad = frame(kind, &fields, Some(machine.clone()));
            assert!(
                serde_json::from_value::<ClientFrame>(bad).is_err(),
                "{kind} {machine}"
            );
        }
    }
}

/// These answer with a new webhook secret or URL token, so they name no other computer.
#[test]
fn webhook_secret_rotations_name_no_other_computer() {
    for kind in [
        "rotate_scheduled_task_webhook_token",
        "rotate_webhook_token",
    ] {
        let there = frame(
            kind,
            &json!({"scheduledTaskId": "s1"}),
            Some(json!({"nodeId": "dev-b", "name": "Computer B"})),
        );
        assert!(
            serde_json::from_value::<ClientFrame>(there).is_err(),
            "{kind}"
        );
    }
}
