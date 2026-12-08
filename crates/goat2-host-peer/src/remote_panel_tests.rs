// Tests of the closed peer panel-frame deserializer (moved from goat2-host ws/remote_panel/tests.rs).
use serde::Deserialize;
use serde_json::json;

use super::*;

#[derive(Debug, Deserialize)]
struct PanelEnvelope {
    #[serde(deserialize_with = "deserialize_ui_thread_panel")]
    frame: Box<ClientFrame>,
}

#[test]
fn issue_read_requires_a_thread_and_cannot_target_a_third_host() {
    for kind in ["issue_get", "issue_comments"] {
        let mut frame = json!({"type":kind,"reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"thr-1","issue":{"host":"github.com","repository":"a/b","number":7}});
        if kind == "issue_comments" {
            frame["page"] = 2.into();
        }
        let parsed: PanelEnvelope =
            serde_json::from_value(json!({"frame": frame.clone()})).unwrap();
        assert_eq!(
            panel_thread_id(&parsed.frame).map(ThreadId::as_str),
            Some("thr-1")
        );
        let mut no_thread = frame.clone();
        no_thread.as_object_mut().unwrap().remove("threadId");
        assert!(serde_json::from_value::<PanelEnvelope>(json!({"frame":no_thread})).is_err());
        let mut third_host = frame;
        third_host["machine"] = json!({"nodeId":"other","name":"other"});
        assert!(serde_json::from_value::<PanelEnvelope>(json!({"frame":third_host})).is_err());
    }
}

#[test]
fn issue_search_requires_a_thread_and_cannot_target_a_third_host() {
    let frame = json!({"type":"issue_search","reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"thr-1","input":{"state":"open","query":"cache","labels":[],"assignedToMe":false,"page":1}});
    let parsed: PanelEnvelope = serde_json::from_value(json!({"frame": frame.clone()})).unwrap();
    assert_eq!(
        panel_thread_id(&parsed.frame).map(ThreadId::as_str),
        Some("thr-1")
    );
    let mut no_thread = frame.clone();
    no_thread.as_object_mut().unwrap().remove("threadId");
    assert!(serde_json::from_value::<PanelEnvelope>(json!({"frame":no_thread})).is_err());
    let mut third_host = frame;
    third_host["machine"] = json!({"nodeId":"other","name":"other"});
    assert!(serde_json::from_value::<PanelEnvelope>(json!({"frame":third_host})).is_err());
}

#[test]
fn issue_write_requires_a_thread_and_cannot_target_a_third_host() {
    let frame = json!({"type":"issue_write","reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"thr-1","issue":{"host":"github.com","repository":"a/b","number":7},"expectedAccountId":"viewer-1","input":{"kind":"comment","body":"hello"}});
    let parsed: PanelEnvelope = serde_json::from_value(json!({"frame": frame.clone()})).unwrap();
    assert_eq!(
        panel_thread_id(&parsed.frame).map(ThreadId::as_str),
        Some("thr-1")
    );
    let mut no_thread = frame.clone();
    no_thread.as_object_mut().unwrap().remove("threadId");
    assert!(serde_json::from_value::<PanelEnvelope>(json!({"frame":no_thread})).is_err());
    let mut third_host = frame;
    third_host["machine"] = json!({"nodeId":"other","name":"other"});
    assert!(serde_json::from_value::<PanelEnvelope>(json!({"frame":third_host})).is_err());
}

#[test]
fn assignee_frames_require_a_thread_and_cannot_target_a_third_host() {
    for (kind, input) in [
        ("pull_request_assignee_candidates", json!({"query":"alice"})),
        ("pull_request_milestone_candidates", json!({})),
        ("pull_request_set_milestone", json!({"milestone":null})),
        (
            "pull_request_set_assignees",
            json!({"assignees":["alice"],"assigned":true}),
        ),
    ] {
        let frame = json!({"type":kind,"reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"thr-1","pullRequest":{"host":"github.com","repository":"a/b","number":1},"input":input});
        let parsed: PanelEnvelope = serde_json::from_value(json!({"frame":frame.clone()})).unwrap();
        assert_eq!(
            panel_thread_id(&parsed.frame).map(ThreadId::as_str),
            Some("thr-1")
        );
        let mut no_thread = frame.clone();
        no_thread.as_object_mut().unwrap().remove("threadId");
        assert!(serde_json::from_value::<PanelEnvelope>(json!({"frame":no_thread})).is_err());
        let mut third_host = frame;
        third_host["machine"] = json!({"nodeId":"other","name":"other"});
        assert!(serde_json::from_value::<PanelEnvelope>(json!({"frame":third_host})).is_err());
    }
}

#[test]
fn workspace_change_cannot_arrive_through_the_old_panel_surface() {
    let frame = json!({"type":"change_thread_workspace","reqId":"r","clientRequestId":"c","threadId":"t","workspaceStrategy":{"type":"root"}});
    assert!(serde_json::from_value::<PanelEnvelope>(json!({"frame":frame.clone()})).is_err());
    let command: ClientFrame = serde_json::from_value(frame).unwrap();
    assert!(panel_thread_id(&command).is_none());
    assert!(panel_machine(&command).is_none());
}

#[test]
fn commits_are_thread_scoped_peer_reads() {
    let frame = json!({"type":"vcs_commits","reqId":"r","threadId":"thr-1"});
    let parsed: PanelEnvelope = serde_json::from_value(json!({"frame": frame})).unwrap();
    assert_eq!(
        panel_thread_id(&parsed.frame).map(ThreadId::as_str),
        Some("thr-1")
    );
    assert!(panel_machine(&parsed.frame).is_none());
    let third_host = json!({"type":"vcs_commits","reqId":"r","threadId":"thr-1", "machine": {"nodeId": "other", "name": "other"}});
    assert!(serde_json::from_value::<PanelEnvelope>(json!({"frame": third_host})).is_err());
    let no_thread = json!({"type":"vcs_commits","reqId":"r"});
    assert!(serde_json::from_value::<PanelEnvelope>(json!({"frame": no_thread})).is_err());
}

#[test]
fn deserialize_ui_thread_panel_accepts_valid_thread_scoped_frames() {
    let valid_frames = [
        json!({
            "type": "workspace_read_file",
            "reqId": "r1",
            "clientRequestId": "c1",
            "cwd": "/repo",
            "relativePath": "README.md",
            "threadId": "thr-1"
        }),
        json!({
            "type": "workspace_write_file",
            "reqId": "r2",
            "clientRequestId": "c2",
            "cwd": "/repo",
            "relativePath": "README.md",
            "contents": "hello",
            "threadId": "thr-1"
        }),
        json!({
            "type": "git_status",
            "reqId": "r3",
            "clientRequestId": "c3",
            "cwd": "/repo",
            "threadId": "thr-1"
        }),
        json!({
            "type": "terminal_restart",
            "reqId": "r4",
            "clientRequestId": "c4",
            "terminalId": "term-1",
            "cols": 80,
            "rows": 24,
            "threadId": "thr-1"
        }),
        json!({
            "type": "terminal_input",
            "terminalId": "term-1",
            "data": "ls\n",
            "threadId": "thr-1"
        }),
        json!({
            "type": "terminal_resize",
            "terminalId": "term-1",
            "cols": 100,
            "rows": 30,
            "threadId": "thr-1"
        }),
        json!({
            "type": "vcs_diff",
            "reqId": "r5",
            "threadId": "thr-1",
            "scope": "working"
        }),
        json!({
            "type": "vcs_diff_file_contents",
            "reqId": "r6",
            "threadId": "thr-1",
            "from": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "to": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            "oldPath": "src/a.ts",
            "newPath": "src/a.ts",
            "changeType": "change"
        }),
        json!({
            "type": "watch_thread_pull_request",
            "reqId": "r7",
            "clientRequestId": "c7",
            "threadId": "thr-1",
            "pullRequest": {
                "host": "github.com",
                "repository": "owner/repo",
                "number": 42
            },
            "watching": true,
            "url": "https://github.com/owner/repo/pull/42"
        }),
    ];
    for frame in valid_frames {
        let parsed: PanelEnvelope = serde_json::from_value(json!({ "frame": frame }))
            .expect("valid thread-scoped panel frame must deserialize");
        assert_eq!(
            panel_thread_id(&parsed.frame).map(ThreadId::as_str),
            Some("thr-1")
        );
        assert!(panel_machine(&parsed.frame).is_none());
    }
}

#[test]
fn pr_reads_are_accepted_as_thread_scoped_peer_frames() {
    for kind in [
        "pull_request_timeline",
        "pull_request_diff",
        "pull_request_diff_file_contents",
        "pull_request_linked_threads",
    ] {
        let mut frame = json!({"type":kind,"reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"thr-1","pullRequest":{"host":"github.com","repository":"a/b","number":1}});
        if kind == "pull_request_diff_file_contents" {
            frame["changeType"] = "change".into();
            frame["oldPath"] = "a".into();
            frame["newPath"] = "a".into();
        }
        let parsed: PanelEnvelope = serde_json::from_value(json!({"frame": frame})).unwrap();
        assert_eq!(
            panel_thread_id(&parsed.frame).map(ThreadId::as_str),
            Some("thr-1")
        );
    }
}

#[test]
fn deserialize_ui_thread_panel_rejects_unknown_and_disallowed_frame_types() {
    let disallowed = [
        json!({ "type": "unknown_panel_op", "reqId": "r", "threadId": "thr-1" }),
        json!({
            "type": "send_input",
            "reqId": "r",
            "clientRequestId": "c",
            "threadId": "thr-1",
            "text": "hi"
        }),
        json!({
            "type": "delete_thread",
            "reqId": "r",
            "clientRequestId": "c",
            "threadId": "thr-1"
        }),
        json!({
            "type": "subscribe_terminal",
            "subId": "s",
            "terminalId": "t1",
            "cols": 80,
            "rows": 24,
            "threadId": "thr-1"
        }),
        json!({
            "type": "workspace_asset_url",
            "reqId": "r",
            "clientRequestId": "c",
            "cwd": "/repo",
            "relativePath": "a.png",
            "threadId": "thr-1"
        }),
        json!("not-an-object"),
        json!({ "reqId": "r", "threadId": "thr-1" }),
    ];
    for frame in disallowed {
        let err = serde_json::from_value::<PanelEnvelope>(json!({ "frame": frame }))
            .expect_err("disallowed frame must be rejected");
        let msg = err.to_string();
        assert!(
            msg.contains("unsupported UI panel frame")
                || msg.contains("expected UI panel frame")
                || msg.contains("missing UI panel frame type"),
            "unexpected error for {frame}: {msg}"
        );
    }
}

#[test]
fn deserialize_ui_thread_panel_rejects_machine_field() {
    for machine_val in [
        json!({ "nodeId": "device-c", "name": "Mac C" }),
        Value::Null,
    ] {
        let frame = json!({
            "type": "workspace_read_file",
            "reqId": "r1",
            "clientRequestId": "c1",
            "cwd": "/repo",
            "relativePath": "README.md",
            "threadId": "thr-1",
            "machine": machine_val
        });
        let err = serde_json::from_value::<PanelEnvelope>(json!({ "frame": frame }))
            .expect_err("machine field must be rejected to prevent two-hop forwarding");
        assert!(
            err.to_string().contains("must not carry machine"),
            "unexpected error: {err}"
        );
    }
}

#[test]
fn deserialize_ui_thread_panel_rejects_missing_thread_id() {
    let missing_thread = [
        json!({
            "type": "workspace_read_file",
            "reqId": "r1",
            "clientRequestId": "c1",
            "cwd": "/repo",
            "relativePath": "README.md"
        }),
        json!({
            "type": "workspace_write_file",
            "reqId": "r2",
            "clientRequestId": "c2",
            "cwd": "/repo",
            "relativePath": "README.md",
            "contents": "hello"
        }),
        json!({
            "type": "git_status",
            "reqId": "r3",
            "clientRequestId": "c3",
            "cwd": "/repo"
        }),
        json!({
            "type": "git_run_action",
            "reqId": "r4",
            "clientRequestId": "c4",
            "cwd": "/repo",
            "action": "commit",
            "commitMessage": "msg",
            "cwdOnlyIntent": "project"
        }),
        json!({
            "type": "terminal_close",
            "reqId": "r5",
            "clientRequestId": "c5",
            "terminalId": "term-1"
        }),
        json!({
            "type": "terminal_input",
            "terminalId": "term-1",
            "data": "ls\n"
        }),
        json!({
            "type": "list_refs",
            "reqId": "r6",
            "clientRequestId": "c6",
            "cwd": "/repo"
        }),
        json!({
            "type": "forge_providers",
            "reqId": "r7",
            "clientRequestId": "c7"
        }),
    ];
    for frame in missing_thread {
        let err = serde_json::from_value::<PanelEnvelope>(json!({ "frame": frame }))
            .expect_err("peer panel frame without threadId must be rejected");
        let msg = err.to_string();
        assert!(
            msg.contains("requires threadId") || msg.contains("invalid client frame"),
            "unexpected error for {frame}: {msg}"
        );
    }
}

#[test]
fn pr_write_is_accepted_as_thread_scoped_peer_frame() {
    let frame = json!({"type":"pull_request_comment","reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"thr-1","pullRequest":{"host":"github.com","repository":"a/b","number":1},"input":{"body":"hello"}});
    let parsed: PanelEnvelope = serde_json::from_value(json!({"frame":frame})).unwrap();
    assert_eq!(
        panel_thread_id(&parsed.frame).map(ThreadId::as_str),
        Some("thr-1")
    );
}
