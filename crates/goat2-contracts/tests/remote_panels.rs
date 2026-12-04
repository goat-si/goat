use goat2_contracts::{ClientFrame, HostFrame, codegen};
use serde_json::{Value, json};

fn schema<T: schemars::JsonSchema>(value: &Value) -> bool {
    jsonschema::validator_for(&codegen::schema_value::<T>())
        .unwrap()
        .is_valid(value)
}

fn machine() -> Value {
    json!({"nodeId": "device-b", "name": "Mac B"})
}

#[test]
fn publish_repository_frame_is_closed_and_bounded() {
    let frame = json!({"type":"publish_repository", "expectedAccount":"owner", "reqId":"r", "clientRequestId":"c", "cwd":"/repo", "provider":"github", "repository":"owner/repo", "visibility":"private", "remoteName":"origin", "protocol":"ssh", "threadId":"thr-1", "machine":machine()});
    let parsed: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), frame);
    assert!(schema::<ClientFrame>(&frame));
    for (key, value) in [
        ("provider", json!("")),
        ("repository", json!("x".repeat(257))),
        ("expectedAccount", json!("")),
        ("expectedAccount", json!("x".repeat(101))),
        ("remoteName", json!("")),
        ("visibility", json!("internal")),
        ("protocol", json!("ftp")),
        ("confirmReconciliation", json!(null)),
        ("confirmReconciliation", json!(true)),
        ("unexpected", json!(true)),
    ] {
        let mut invalid = frame.clone();
        invalid[key] = value;
        assert!(
            serde_json::from_value::<ClientFrame>(invalid.clone()).is_err(),
            "accepted {key}"
        );
        assert!(!schema::<ClientFrame>(&invalid), "schema accepted {key}");
    }
}

#[test]
fn panel_client_frames_roundtrip_optional_thread_id_and_machine() {
    let cases: Vec<Value> = vec![
        json!({
            "type": "workspace_list_entries",
            "reqId": "r1",
            "clientRequestId": "c1",
            "cwd": "/repo",
            "directoryPath": "",
            "threadId": "thr-1",
            "machine": machine()
        }),
        json!({
            "type": "workspace_read_file",
            "reqId": "r2",
            "clientRequestId": "c2",
            "cwd": "/repo",
            "relativePath": "src/main.rs",
            "threadId": "thr-1",
            "machine": machine()
        }),
        json!({
            "type": "workspace_write_file",
            "reqId": "r3",
            "clientRequestId": "c3",
            "cwd": "/repo",
            "relativePath": "src/main.rs",
            "contents": "fn main() {}\n",
            "threadId": "thr-1",
            "machine": machine()
        }),
        json!({
            "type": "workspace_git_status",
            "reqId": "r4",
            "clientRequestId": "c4",
            "cwd": "/repo",
            "threadId": "thr-1",
            "machine": machine()
        }),
        json!({
            "type": "workspace_search_entries",
            "reqId": "r5",
            "clientRequestId": "c5",
            "input": {"cwd": "/repo", "query": "main", "limit": 20},
            "threadId": "thr-1",
            "machine": machine()
        }),
        json!({
            "type": "workspace_search_contents",
            "reqId": "r6",
            "clientRequestId": "c6",
            "input": {"cwd": "/repo", "query": "fn", "limit": 20, "caseSensitive": false, "wholeWord": false, "useRegex": false},
            "threadId": "thr-1",
            "machine": machine()
        }),
        json!({
            "type": "subscribe_workspace",
            "subId": "sub-ws",
            "cwd": "/repo",
            "directories": [""],
            "threadId": "thr-1",
            "machine": machine()
        }),
        json!({
            "type": "terminal_open",
            "reqId": "r7",
            "clientRequestId": "c7",
            "threadId": "thr-1",
            "cwd": "/repo",
            "cols": 80,
            "rows": 24,
            "machine": machine()
        }),
        json!({
            "type": "terminal_open_tui",
            "reqId": "r8",
            "clientRequestId": "c8",
            "threadId": "thr-1",
            "cols": 80,
            "rows": 24,
            "machine": machine()
        }),
        json!({
            "type": "terminal_list",
            "reqId": "r9",
            "clientRequestId": "c9",
            "threadId": "thr-1",
            "machine": machine()
        }),
        json!({
            "type": "terminal_close",
            "reqId": "r10",
            "clientRequestId": "c10",
            "terminalId": "t1",
            "threadId": "thr-1",
            "machine": machine()
        }),
        json!({
            "type": "terminal_clear",
            "reqId": "r11",
            "clientRequestId": "c11",
            "terminalId": "t1",
            "threadId": "thr-1",
            "machine": machine()
        }),
        json!({
            "type": "terminal_restart",
            "reqId": "r12",
            "clientRequestId": "c12",
            "terminalId": "t1",
            "cols": 80,
            "rows": 24,
            "threadId": "thr-1",
            "machine": machine()
        }),
        json!({
            "type": "subscribe_terminal",
            "subId": "sub-t",
            "terminalId": "t1",
            "cols": 80,
            "rows": 24,
            "threadId": "thr-1",
            "machine": machine()
        }),
        json!({
            "type": "terminal_input",
            "terminalId": "t1",
            "data": "ls\n",
            "threadId": "thr-1",
            "machine": machine()
        }),
        json!({
            "type": "terminal_resize",
            "terminalId": "t1",
            "cols": 100,
            "rows": 30,
            "threadId": "thr-1",
            "machine": machine()
        }),
        json!({
            "type": "vcs_diff",
            "reqId": "r13",
            "threadId": "thr-1",
            "scope": "working",
            "machine": machine()
        }),
        json!({
            "type": "vcs_patch",
            "reqId": "r14",
            "threadId": "thr-1",
            "from": "HEAD",
            "to": "WORKING",
            "paths": ["README.md"],
            "machine": machine()
        }),
        json!({
            "type": "vcs_diff_file_contents",
            "reqId": "r14b",
            "threadId": "thr-1",
            "from": "1111111111111111111111111111111111111111",
            "to": "2222222222222222222222222222222222222222",
            "oldPath": "README.md",
            "newPath": "README.md",
            "changeType": "change",
            "machine": machine()
        }),
        json!({
            "type": "list_refs",
            "reqId": "r15",
            "clientRequestId": "c15",
            "cwd": "/repo",
            "threadId": "thr-1",
            "machine": machine()
        }),
        json!({
            "type": "git_status",
            "reqId": "r16",
            "clientRequestId": "c16",
            "cwd": "/repo",
            "threadId": "thr-1",
            "machine": machine()
        }),
        json!({
            "type": "git_run_action",
            "reqId": "r17",
            "clientRequestId": "c17",
            "cwd": "/repo",
            "action": "commit",
            "commitMessage": "msg",
            "threadId": "thr-1",
            "machine": machine()
        }),
        json!({
            "type": "git_create_branch",
            "reqId": "r18",
            "clientRequestId": "c18",
            "cwd": "/repo",
            "branch": "feat/x",
            "threadId": "thr-1",
            "machine": machine()
        }),
        json!({
            "type": "git_checkout_branch",
            "reqId": "r19",
            "clientRequestId": "c19",
            "cwd": "/repo",
            "branch": "main",
            "threadId": "thr-1",
            "machine": machine()
        }),
        json!({"type":"git_init", "reqId":"r-init", "clientRequestId":"c-init", "cwd":"/repo", "threadId":"thr-1", "machine":machine()}),
        json!({
            "type": "git_delete_branch",
            "reqId": "r20",
            "clientRequestId": "c20",
            "cwd": "/repo",
            "branch": "feat/x",
            "threadId": "thr-1",
            "machine": machine()
        }),
        json!({
            "type": "forge_providers",
            "reqId": "r21",
            "clientRequestId": "c21",
            "cwd": "/repo",
            "threadId": "thr-1",
            "machine": machine()
        }),
        json!({
            "type": "pull_request_list",
            "reqId": "r22",
            "clientRequestId": "c22",
            "cwd": "/repo",
            "state": "open",
            "involvement": "all",
            "limit": 20,
            "threadId": "thr-1",
            "machine": machine()
        }),
        json!({
            "type": "pull_request_get",
            "reqId": "r23",
            "clientRequestId": "c23",
            "cwd": "/repo",
            "pullRequest": {"host": "github.com", "repository": "org/repo", "number": 42},
            "threadId": "thr-1",
            "machine": machine()
        }),
        json!({
            "type": "thread_pull_request",
            "reqId": "r24",
            "clientRequestId": "c24",
            "threadId": "thr-1",
            "machine": machine()
        }),
        json!({
            "type": "link_thread_pull_request",
            "reqId": "r25",
            "clientRequestId": "c25",
            "threadId": "thr-1",
            "pullRequest": {"host": "github.com", "repository": "org/repo", "number": 42},
            "machine": machine()
        }),
        json!({
            "type": "unlink_thread_pull_request",
            "reqId": "r26",
            "clientRequestId": "c26",
            "threadId": "thr-1",
            "pullRequest": {"host": "github.com", "repository": "org/repo", "number": 42},
            "machine": machine()
        }),
        json!({
            "type": "subscribe_pull_request",
            "subId": "sub-pr",
            "cwd": "/repo",
            "pullRequest": {"host": "github.com", "repository": "org/repo", "number": 42},
            "threadId": "thr-1",
            "machine": machine()
        }),
    ];

    for raw in cases {
        assert!(schema::<ClientFrame>(&raw), "schema rejected {raw}");
        let parsed: ClientFrame =
            serde_json::from_value(raw.clone()).unwrap_or_else(|e| panic!("{raw}: {e}"));
        let encoded = serde_json::to_value(&parsed).unwrap();
        assert_eq!(encoded["threadId"], "thr-1", "{encoded}");
        assert_eq!(encoded["machine"], machine(), "{encoded}");
        assert!(
            schema::<ClientFrame>(&encoded),
            "re-encoded schema failed {encoded}"
        );

        // Closed machine ref rejects unknown fields.
        let mut bad_machine = raw.clone();
        bad_machine["machine"] = json!({"nodeId": "device-b", "name": "Mac B", "extra": 1});
        assert!(
            !schema::<ClientFrame>(&bad_machine),
            "schema should reject unknown field in machine: {bad_machine}"
        );
        assert!(
            serde_json::from_value::<ClientFrame>(bad_machine).is_err(),
            "serde should reject unknown field in machine"
        );

        // Null machine is refused (absent-only optional).
        let mut null_machine = raw.clone();
        null_machine["machine"] = Value::Null;
        assert!(
            serde_json::from_value::<ClientFrame>(null_machine).is_err(),
            "serde should reject null machine"
        );

        // Legacy frame without machine stays valid.
        let mut without_machine = raw;
        without_machine.as_object_mut().unwrap().remove("machine");
        assert!(
            schema::<ClientFrame>(&without_machine),
            "schema rejected frame without machine: {without_machine}"
        );
        let parsed_local: ClientFrame = serde_json::from_value(without_machine).unwrap();
        let encoded_local = serde_json::to_value(&parsed_local).unwrap();
        assert!(encoded_local.get("machine").is_none(), "{encoded_local}");
    }
}

#[test]
fn host_status_remote_panels_flag_roundtrips_and_omits_false() {
    let base = json!({
        "type": "host_status",
        "subId": "hs",
        "pressure": {
            "level": "normal",
            "since": "2026-12-03T00:00:00Z",
            "reasons": [],
            "loadPerCore": null,
            "eventLoopDelayMs": null
        },
        "disk": {
            "level": "normal",
            "since": "2026-12-03T00:00:00Z",
            "availableBytes": 100_000_000_000u64,
            "totalBytes": 500_000_000_000u64
        },
        "admission": {
            "running": 0,
            "waiting": 0,
            "waitingThreadIds": [],
            "maxRuns": null
        }
    });

    // Absent defaults to false and omits on re-serialization.
    assert!(schema::<HostFrame>(&base));
    let frame_false: HostFrame = serde_json::from_value(base.clone()).unwrap();
    let encoded_false = serde_json::to_value(&frame_false).unwrap();
    assert!(
        encoded_false.get("remotePanels").is_none(),
        "{encoded_false}"
    );

    // Present true roundtrips and validates against HostFrame schema.
    let mut with_true = base;
    with_true["remotePanels"] = json!(true);
    assert!(schema::<HostFrame>(&with_true));
    let frame_true: HostFrame = serde_json::from_value(with_true).unwrap();
    let encoded_true = serde_json::to_value(&frame_true).unwrap();
    assert_eq!(encoded_true["remotePanels"], true, "{encoded_true}");
    assert!(schema::<HostFrame>(&encoded_true));
}
