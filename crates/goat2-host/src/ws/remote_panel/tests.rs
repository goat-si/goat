use serde::Deserialize;
use serde_json::json;

use super::*;

#[derive(Debug, Deserialize)]
struct PanelEnvelope {
    #[serde(deserialize_with = "deserialize_ui_thread_panel")]
    frame: Box<ClientFrame>,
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
fn pull_request_stream_survives_transient_poll_errors_and_stops_on_permanent_rejections() {
    use super::stream::{StreamKind, is_terminal_stream_error};

    for transient in [
        "rate_limited",
        "timeout",
        "busy",
        "not_available",
        "internal",
        "payload_too_large",
    ] {
        assert!(
            !is_terminal_stream_error(StreamKind::PullRequest, Some(transient)),
            "PR stream should stay open across transient error {transient}"
        );
    }
    for permanent in ["thread_not_found", "not_allowed", "bad_frame"] {
        assert!(
            is_terminal_stream_error(StreamKind::PullRequest, Some(permanent)),
            "PR stream should close on permanent validation error {permanent}"
        );
    }
    assert!(!is_terminal_stream_error(
        StreamKind::Terminal,
        Some("payload_too_large")
    ));
    assert!(is_terminal_stream_error(
        StreamKind::Terminal,
        Some("not_allowed")
    ));
}
