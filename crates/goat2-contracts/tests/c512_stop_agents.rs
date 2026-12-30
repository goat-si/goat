//! C5-12 stop_agents: a closed frame naming app-owned child threads and provider-native subagents,
//! each fenced by the run the client saw, answered with one open-status result per target.

use goat2_contracts::{ClientFrame, CommandValue, HostFrame, StopAgentStatus, StopAgentTarget};
use serde_json::{Value, json};

const SENTINEL: &str = "SENTINEL-c512-do-not-echo";

fn frame(targets: Value) -> Value {
    json!({"type":"stop_agents","reqId":"r","clientRequestId":"c","threadId":"parent","targets":targets})
}
fn thread_target() -> Value {
    json!({"kind":"thread","threadId":"child","expectedRunId":"run-c"})
}
fn native_target() -> Value {
    json!({"kind":"native","driver":"claudeAgent","subagentId":"task-1","expectedRunId":"run-p"})
}
fn without(mut v: Value, key: &str) -> Value {
    v.as_object_mut().unwrap().remove(key);
    v
}
fn with(mut v: Value, key: &str, value: Value) -> Value {
    v[key] = value;
    v
}
fn client_schema() -> jsonschema::Validator {
    jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<ClientFrame>()).unwrap()
}
fn host_schema() -> jsonschema::Validator {
    jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<HostFrame>()).unwrap()
}

#[test]
fn stop_agents_round_trips_both_target_kinds() {
    let registry = json!({"kind":"native","driver":{"acpRegistry":{"agentId":"kimi"}},"subagentId":"x","expectedRunId":"r"});
    let input = frame(json!([thread_target(), native_target(), registry]));
    let parsed: ClientFrame = serde_json::from_value(input.clone()).unwrap();
    let ClientFrame::StopAgents {
        thread_id, targets, ..
    } = &parsed
    else {
        panic!("{parsed:?}");
    };
    assert_eq!(thread_id.as_str(), "parent");
    assert!(
        matches!(&targets[0], StopAgentTarget::Thread { thread_id, expected_run_id }
        if thread_id.as_str() == "child" && expected_run_id.as_str() == "run-c")
    );
    assert!(
        matches!(&targets[1], StopAgentTarget::Native { subagent_id, expected_run_id, .. }
        if subagent_id == "task-1" && expected_run_id.as_str() == "run-p")
    );
    assert_eq!(parsed.client_request_id(), Some("c"));
    assert_eq!(serde_json::to_value(&parsed).unwrap(), input);
    assert!(client_schema().is_valid(&input));
}

#[test]
fn stop_agents_is_closed_and_never_echoes_rejected_input() {
    let schema = client_schema();
    let cases = [
        (
            "thread target without expectedRunId",
            frame(json!([without(thread_target(), "expectedRunId")])),
        ),
        (
            "native target without expectedRunId",
            frame(json!([without(native_target(), "expectedRunId")])),
        ),
        (
            "null expectedRunId",
            frame(json!([with(thread_target(), "expectedRunId", Value::Null)])),
        ),
        (
            "unknown kind",
            frame(json!([with(thread_target(), "kind", json!(SENTINEL))])),
        ),
        (
            "missing kind",
            frame(json!([without(thread_target(), "kind")])),
        ),
        (
            "extra field in a thread target",
            frame(json!([with(
                thread_target(),
                "subagentId",
                json!(SENTINEL)
            )])),
        ),
        (
            "extra field in a native target",
            frame(json!([with(native_target(), "note", json!(SENTINEL))])),
        ),
        (
            "unknown driver",
            frame(json!([with(native_target(), "driver", json!(SENTINEL))])),
        ),
        (
            "empty subagentId",
            frame(json!([with(native_target(), "subagentId", json!(""))])),
        ),
        (
            "257-unit subagentId",
            frame(json!([with(
                native_target(),
                "subagentId",
                json!("a".repeat(257))
            )])),
        ),
        ("missing targets", without(frame(json!([])), "targets")),
        ("empty targets", frame(json!([]))),
        (
            "missing threadId",
            without(frame(json!([thread_target()])), "threadId"),
        ),
        (
            "extra frame field",
            with(frame(json!([thread_target()])), "extra", json!(SENTINEL)),
        ),
    ];
    for (label, bad) in cases {
        let err = serde_json::from_value::<ClientFrame>(bad.clone())
            .unwrap_err()
            .to_string();
        assert_eq!(err, "invalid client frame", "{label}");
        assert!(!schema.is_valid(&bad), "schema accepted {label}");
    }
}

#[test]
fn targets_and_subagent_ids_have_the_agreed_bounds() {
    let schema = client_schema();
    for n in [1, 256, 257] {
        let targets = (0..n)
            .map(|i| with(native_target(), "subagentId", json!(format!("task-{i}"))))
            .collect();
        let input = frame(Value::Array(targets));
        assert_eq!(schema.is_valid(&input), n <= 256, "{n}");
        if n <= 256 {
            assert!(serde_json::from_value::<ClientFrame>(input).is_ok(), "{n}");
        } else {
            assert_eq!(
                serde_json::from_value::<ClientFrame>(input)
                    .unwrap_err()
                    .to_string(),
                "invalid client frame"
            );
        }
    }
    // NativeAgentSummary.subagentId's rule: 1..=256 UTF-16 units (serde is authoritative; the
    // schema counts code points).
    for (id, ok) in [
        ("a".repeat(256), true),
        ("\u{1F600}".repeat(128), true),
        ("\u{1F600}".repeat(129), false),
    ] {
        let input = frame(json!([with(native_target(), "subagentId", json!(id))]));
        assert_eq!(serde_json::from_value::<ClientFrame>(input).is_ok(), ok);
    }
}

#[test]
fn stop_agents_results_are_absent_only_with_an_open_status() {
    let value = json!({"type":"command_result","reqId":"r","ok":true,"value":{"stopAgents":[
        {"target":thread_target(),"status":"stopped","runId":"run-c"},
        {"target":native_target(),"status":"stopping","runId":"run-p"},
        {"target":thread_target(),"status":"not_running"},
        {"target":native_target(),"status":"unsupported"},
        {"target":thread_target(),"status":"failed"},
        {"target":thread_target(),"status":"withdrawn_by_a_newer_host"},
    ]}});
    let parsed: HostFrame = serde_json::from_value(value.clone()).unwrap();
    let HostFrame::CommandResult {
        value: Some(command),
        ..
    } = &parsed
    else {
        panic!("{parsed:?}");
    };
    let statuses: Vec<_> = command
        .stop_agents
        .as_ref()
        .unwrap()
        .iter()
        .map(|r| r.status.clone())
        .collect();
    assert_eq!(
        statuses,
        [
            StopAgentStatus::Stopped,
            StopAgentStatus::Stopping,
            StopAgentStatus::NotRunning,
            StopAgentStatus::Unsupported,
            StopAgentStatus::Failed,
            StopAgentStatus::Unknown("withdrawn_by_a_newer_host".into()),
        ]
    );
    assert_eq!(serde_json::to_value(&parsed).unwrap(), value);
    assert!(host_schema().is_valid(&value));
    assert!(
        serde_json::to_value(CommandValue::default())
            .unwrap()
            .get("stopAgents")
            .is_none()
    );

    let mut null_run = value.clone();
    null_run["value"]["stopAgents"][2]["runId"] = Value::Null;
    let mut null_list = value.clone();
    null_list["value"]["stopAgents"] = Value::Null;
    let mut no_target = value;
    no_target["value"]["stopAgents"][0] = json!({"status":"stopped"});
    for (label, bad) in [
        ("null runId", null_run),
        ("null stopAgents", null_list),
        ("missing target", no_target),
    ] {
        assert!(
            serde_json::from_value::<HostFrame>(bad.clone()).is_err(),
            "serde accepted {label}"
        );
        assert!(!host_schema().is_valid(&bad), "schema accepted {label}");
    }
}

// Review P3: one request may name an agent once. A repeat (same child thread, or same driver and
// subagentId), even with another expectedRunId, refuses the frame with the fixed error.
#[test]
fn a_target_named_twice_refuses_the_frame() {
    let other_run = with(thread_target(), "expectedRunId", json!("run-other"));
    let renamed_native = with(native_target(), "expectedRunId", json!("run-other"));
    let other_driver = with(native_target(), "driver", json!("codex"));
    for (targets, ok) in [
        (json!([thread_target(), thread_target()]), false),
        (json!([thread_target(), other_run]), false),
        (json!([native_target(), renamed_native]), false),
        (json!([native_target(), other_driver]), true),
        (json!([thread_target(), native_target()]), true),
    ] {
        let decoded = serde_json::from_value::<ClientFrame>(frame(targets.clone()));
        assert_eq!(decoded.is_ok(), ok, "{targets}");
        if let Err(e) = decoded {
            assert_eq!(e.to_string(), "invalid client frame");
        }
    }
}
