use goat2_contracts::{ClientFrame, HostFrame, codegen};
use serde_json::{Value, json};

fn client_schema() -> &'static jsonschema::Validator {
    static SCHEMA: std::sync::LazyLock<jsonschema::Validator> = std::sync::LazyLock::new(|| {
        jsonschema::validator_for(&codegen::schema_value::<ClientFrame>()).unwrap()
    });
    &SCHEMA
}

fn valid_host(value: &Value) -> bool {
    static SCHEMA: std::sync::LazyLock<jsonschema::Validator> = std::sync::LazyLock::new(|| {
        jsonschema::validator_for(&codegen::schema_value::<HostFrame>()).unwrap()
    });
    SCHEMA.is_valid(value)
}

fn machine() -> Value {
    json!({"nodeId": "device-b", "name": "Mac B"})
}

#[test]
fn publish_repository_frame_is_closed_and_bounded() {
    let frame = json!({"type":"publish_repository", "expectedAccount":"owner", "reqId":"r", "clientRequestId":"c", "cwd":"/repo", "provider":"github", "repository":"owner/repo", "visibility":"private", "remoteName":"origin", "protocol":"ssh", "threadId":"thr-1", "machine":machine()});
    let parsed: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), frame);
    assert!(client_schema().is_valid(&frame));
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
        assert!(!client_schema().is_valid(&invalid), "schema accepted {key}");
    }
}

fn check_machine(mut local: Value, machine: &Value) {
    let schema = client_schema();
    assert!(schema.is_valid(&local), "{local}");
    let parsed: ClientFrame = serde_json::from_value(local.clone()).unwrap();
    assert!(
        serde_json::to_value(parsed)
            .unwrap()
            .get("machine")
            .is_none(),
        "{local}"
    );

    local["machine"] = machine.clone();
    let mut remote = local;
    assert!(schema.is_valid(&remote), "{remote}");
    let parsed: ClientFrame = serde_json::from_value(remote.clone()).unwrap();
    let encoded = serde_json::to_value(parsed).unwrap();
    assert_eq!(encoded["machine"], *machine, "{remote}");
    if let Some(thread) = remote.get("threadId") {
        assert_eq!(&encoded["threadId"], thread, "{remote}");
    }
    assert!(schema.is_valid(&encoded), "{encoded}");

    remote["machine"]["extra"] = json!(1);
    assert!(!schema.is_valid(&remote), "{remote}");
    assert!(
        serde_json::from_value::<ClientFrame>(remote.clone()).is_err(),
        "{remote}"
    );
    remote["machine"] = Value::Null;
    assert!(
        serde_json::from_value::<ClientFrame>(remote.clone()).is_err(),
        "{remote}"
    );
}

#[test]
fn panel_client_frames_roundtrip_optional_thread_id_and_machine() {
    let pr = json!({"host":"github.com", "repository":"org/repo", "number":42});
    for mut frame in [
        json!({"type":"workspace_list_entries", "reqId":"r1", "clientRequestId":"c1", "cwd":"/repo", "directoryPath":""}),
        json!({"type":"workspace_read_file", "reqId":"r2", "clientRequestId":"c2", "cwd":"/repo", "relativePath":"src/main.rs"}),
        json!({"type":"workspace_write_file", "reqId":"r3", "clientRequestId":"c3", "cwd":"/repo", "relativePath":"src/main.rs", "contents":"fn main() {}\n"}),
        json!({"type":"workspace_git_status", "reqId":"r4", "clientRequestId":"c4", "cwd":"/repo"}),
        json!({"type":"workspace_search_entries", "reqId":"r5", "clientRequestId":"c5", "input":{"cwd":"/repo", "query":"main", "limit":20}}),
        json!({"type":"workspace_search_contents", "reqId":"r6", "clientRequestId":"c6",
            "input":{"cwd":"/repo", "query":"fn", "limit":20, "caseSensitive":false, "wholeWord":false, "useRegex":false}}),
        json!({"type":"subscribe_workspace", "subId":"sub-ws", "cwd":"/repo", "directories":[""]}),
        json!({"type":"terminal_open", "reqId":"r7", "clientRequestId":"c7", "cwd":"/repo", "cols":80, "rows":24}),
        json!({"type":"terminal_open_tui", "reqId":"r8", "clientRequestId":"c8", "cols":80, "rows":24}),
        json!({"type":"terminal_list", "reqId":"r9", "clientRequestId":"c9"}),
        json!({"type":"terminal_close", "reqId":"r10", "clientRequestId":"c10", "terminalId":"t1"}),
        json!({"type":"terminal_clear", "reqId":"r11", "clientRequestId":"c11", "terminalId":"t1"}),
        json!({"type":"terminal_restart", "reqId":"r12", "clientRequestId":"c12", "terminalId":"t1", "cols":80, "rows":24}),
        json!({"type":"subscribe_terminal", "subId":"sub-t", "terminalId":"t1", "cols":80, "rows":24}),
        json!({"type":"terminal_input", "terminalId":"t1", "data":"ls\n"}),
        json!({"type":"terminal_resize", "terminalId":"t1", "cols":100, "rows":30}),
        json!({"type":"vcs_diff", "reqId":"r13", "scope":"working"}),
        json!({"type":"vcs_patch", "reqId":"r14", "from":"HEAD", "to":"WORKING", "paths":["README.md"]}),
        json!({"type":"vcs_diff_file_contents", "reqId":"r14b",
            "from":"1111111111111111111111111111111111111111", "to":"2222222222222222222222222222222222222222",
            "oldPath":"README.md", "newPath":"README.md", "changeType":"change"}),
        json!({"type":"list_refs", "reqId":"r15", "clientRequestId":"c15", "cwd":"/repo"}),
        json!({"type":"git_status", "reqId":"r16", "clientRequestId":"c16", "cwd":"/repo"}),
        json!({"type":"git_run_action", "reqId":"r17", "clientRequestId":"c17", "cwd":"/repo", "action":"commit", "commitMessage":"msg"}),
        json!({"type":"git_create_branch", "reqId":"r18", "clientRequestId":"c18", "cwd":"/repo", "branch":"feat/x"}),
        json!({"type":"git_checkout_branch", "reqId":"r19", "clientRequestId":"c19", "cwd":"/repo", "branch":"main"}),
        json!({"type":"git_init", "reqId":"r-init", "clientRequestId":"c-init", "cwd":"/repo"}),
        json!({"type":"git_delete_branch", "reqId":"r20", "clientRequestId":"c20", "cwd":"/repo", "branch":"feat/x"}),
        json!({"type":"forge_providers", "reqId":"r21", "clientRequestId":"c21", "cwd":"/repo"}),
        json!({"type":"pull_request_list", "reqId":"r22", "clientRequestId":"c22", "cwd":"/repo", "state":"open", "involvement":"all", "limit":20}),
        json!({"type":"pull_request_get", "reqId":"r23", "clientRequestId":"c23", "cwd":"/repo", "pullRequest":pr}),
        json!({"type":"thread_pull_request", "reqId":"r24", "clientRequestId":"c24"}),
        json!({"type":"link_thread_pull_request", "reqId":"r25", "clientRequestId":"c25", "pullRequest":pr}),
        json!({"type":"unlink_thread_pull_request", "reqId":"r26", "clientRequestId":"c26", "pullRequest":pr}),
        json!({"type":"subscribe_pull_request", "subId":"sub-pr", "cwd":"/repo", "pullRequest":pr}),
        json!({"type":"subscribe_vcs_status", "subId":"sub-vcs", "cwd":"/repo", "includePr":false, "includeBranchChanges":true}),
        json!({"type":"subscribe_vcs_branch", "subId":"sub-branch", "cwd":"/repo"}),
        json!({"type":"vcs_refresh_upstream", "reqId":"r27", "clientRequestId":"c27", "cwd":"/repo", "includeBranchChanges":true}),
    ] {
        frame["threadId"] = json!("thr-1");
        check_machine(frame, &machine());
    }
}

#[test]
fn settings_and_provider_client_frames_roundtrip_optional_machine() {
    let machine = json!({"nodeId":"device-b", "name":"Mac Studio"});
    for frame in [
        json!({"type":"reset_bot_memory", "reqId":"reset", "clientRequestId":"reset-key", "botId":"goat",
            "expectedPoolOwner":{"nodeId":"device-b", "clusterId":"pool", "generation":"2", "rosterRevision":"3"}}),
        json!({"type":"subscribe_settings", "subId":"sub-s1"}),
        json!({"type":"subscribe_providers", "subId":"sub-p1"}),
        json!({"type":"update_settings", "reqId":"r1", "clientRequestId":"c1", "computerUseEnabled":false}),
        json!({"type":"set_provider_instance", "reqId":"r2", "clientRequestId":"c2", "instanceId":"codex",
            "driver":"codex", "enabled":true, "config":{"binaryPath":"/opt/homebrew/bin/codex"}}),
        json!({"type":"delete_provider_instance", "reqId":"r3", "clientRequestId":"c3", "instanceId":"codex-work"}),
        json!({"type":"refresh_providers", "reqId":"r4", "clientRequestId":"c4", "instanceId":"codex", "refreshModels":true}),
    ] {
        check_machine(frame, &machine);
    }

    // Closed refresh_providers still rejects unknown top-level fields.
    let bad_refresh = json!({
        "type": "refresh_providers",
        "reqId": "r5",
        "clientRequestId": "c5",
        "machine": machine,
        "unknownField": true
    });
    assert!(!client_schema().is_valid(&bad_refresh));
    assert!(serde_json::from_value::<ClientFrame>(bad_refresh).is_err());
}

#[test]
fn settings_and_providers_host_frames_echo_optional_machine() {
    let machine = json!({"nodeId":"device-b", "name":"Mac Studio"});
    for mut frame in [
        json!({"type":"settings", "subId":"sub-s1", "settings":goat2_contracts::HostSettings::default(), "externalMcpInjectionEnabled":true}),
        json!({"type":"providers", "subId":"sub-p1", "providers":[]}),
    ] {
        assert!(valid_host(&frame), "{frame}");
        let local: HostFrame = serde_json::from_value(frame.clone()).unwrap();
        assert!(
            serde_json::to_value(local)
                .unwrap()
                .get("machine")
                .is_none()
        );
        frame["machine"] = machine.clone();
        assert!(valid_host(&frame), "{frame}");
        let remote: HostFrame = serde_json::from_value(frame.clone()).unwrap();
        assert_eq!(serde_json::to_value(remote).unwrap()["machine"], machine);
        frame["machine"] = Value::Null;
        assert!(serde_json::from_value::<HostFrame>(frame).is_err());
    }
}

#[test]
fn remote_capabilities_roundtrip_and_omit_false() {
    let base: Value =
        serde_json::from_str(include_str!("fixtures/host_frame/host_status.json")).unwrap();
    assert!(valid_host(&base));
    let old: HostFrame = serde_json::from_value(base.clone()).unwrap();
    let encoded = serde_json::to_value(old).unwrap();
    for key in ["remotePanels", "vcsLiveStatus", "remoteSettings"] {
        assert!(encoded.get(key).is_none(), "{encoded}");
    }
    for flags in [
        json!({"remotePanels":true,"vcsLiveStatus":true}),
        json!({"remoteSettings":true}),
    ] {
        let mut frame = base.clone();
        let flags = flags.as_object().unwrap();
        frame.as_object_mut().unwrap().extend(flags.clone());
        assert!(valid_host(&frame), "{frame}");
        let parsed: HostFrame = serde_json::from_value(frame).unwrap();
        let encoded = serde_json::to_value(parsed).unwrap();
        assert!(valid_host(&encoded), "{encoded}");
        for key in flags.keys() {
            assert_eq!(encoded[key], true, "{encoded}");
        }
    }
}

#[test]
fn vcs_live_host_frames_roundtrip_with_optional_machine() {
    let status_frame = json!({
        "type": "vcs_status_changed",
        "machine": machine(),
        "subId": "sub-vcs",
        "cwd": "/repo",
        "revision": 3,
        "updateKind": "local",
        "status": {
            "isRepo": true,
            "hasPrimaryRemote": true,
            "isDefaultRef": true,
            "refName": "main",
            "hasUpstream": true,
            "aheadCount": 0,
            "behindCount": 1,
            "aheadOfDefaultCount": 0,
            "hasWorkingTreeChanges": true,
            "workingTree": {
                "files": [{"path": "src/a.txt", "insertions": 1, "deletions": 1}],
                "insertions": 1,
                "deletions": 1
            },
            "pr": null
        }
    });
    assert!(valid_host(&status_frame));
    let parsed_status: HostFrame = serde_json::from_value(status_frame.clone()).unwrap();
    let encoded_status = serde_json::to_value(&parsed_status).unwrap();
    assert_eq!(encoded_status["revision"], 3);
    assert_eq!(encoded_status["updateKind"], "local");
    assert_eq!(encoded_status["machine"], machine());
    assert!(valid_host(&encoded_status));

    let branch_frame = json!({
        "type": "vcs_branch_changed",
        "machine": machine(),
        "subId": "sub-branch",
        "cwd": "/repo",
        "refName": "feat/live",
        "isRepo": true
    });
    assert!(valid_host(&branch_frame));
    let parsed_branch: HostFrame = serde_json::from_value(branch_frame.clone()).unwrap();
    let encoded_branch = serde_json::to_value(&parsed_branch).unwrap();
    assert_eq!(encoded_branch["refName"], "feat/live");
    assert_eq!(encoded_branch["isRepo"], true);
    assert!(valid_host(&encoded_branch));

    let detached_branch = json!({
        "type": "vcs_branch_changed",
        "subId": "sub-branch",
        "cwd": "/repo",
        "refName": null,
        "isRepo": true
    });
    assert!(valid_host(&detached_branch));
    let parsed_detached: HostFrame = serde_json::from_value(detached_branch).unwrap();
    let encoded_detached = serde_json::to_value(&parsed_detached).unwrap();
    assert_eq!(encoded_detached["refName"], Value::Null);
    assert!(encoded_detached.get("machine").is_none());
}
