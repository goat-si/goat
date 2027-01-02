use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

use super::*;
use crate::cli::EXIT_ERROR;
use crate::cli::args::{self, CliCommand};

enum ServerReply {
    Json(Value),
    DropConnection,
}

async fn mock_host(replies: Vec<ServerReply>) -> (HostClient, tokio::task::JoinHandle<Vec<Value>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let url = format!("ws://{}/ws", listener.local_addr().expect("addr"));
    let task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let mut ws = tokio_tungstenite::accept_async(stream)
            .await
            .expect("accept ws");
        let mut received = Vec::new();
        for reply in replies {
            let text = ws
                .next()
                .await
                .expect("frame")
                .expect("ws ok")
                .into_text()
                .expect("text");
            let frame: Value = serde_json::from_str(&text).expect("json");
            let req_id = frame["reqId"].clone();
            received.push(frame);
            match reply {
                ServerReply::Json(mut resp) => {
                    resp["reqId"] = req_id;
                    ws.send(Message::text(resp.to_string()))
                        .await
                        .expect("send");
                }
                ServerReply::DropConnection => {
                    let _ = ws.close(None).await;
                    break;
                }
            }
        }
        received
    });
    let client = HostClient::connect_ws_url(&url, "tok")
        .await
        .expect("connect");
    (client, task)
}

#[test]
fn parses_thread_teleport_and_thread_move_flags() {
    let parsed = args::parse([
        "thread",
        "teleport",
        "thr-1",
        "--to",
        "node-b",
        "--source",
        "node-a",
        "--continue-with",
        "finish tests",
        "--grace-secs",
        "30",
        "--confirm",
    ])
    .expect("parse teleport");
    assert_eq!(
        parsed.command,
        CliCommand::ThreadTeleport(ThreadTeleportArgs {
            thread_id: "thr-1".to_owned(),
            action: ThreadTeleportAction::Execute {
                target_node_id: "node-b".to_owned(),
                source_node_id: Some("node-a".to_owned()),
                continue_with: Some("finish tests".to_owned()),
                grace_shutdown_secs: 30,
                confirm: true,
            },
        })
    );

    let moved =
        args::parse(["thread", "move", "thr-1", "--project", "proj-2"]).expect("parse move");
    assert_eq!(
        moved.command,
        CliCommand::ThreadMove(ThreadMoveArgs {
            thread_id: "thr-1".to_owned(),
            project_id: Some("proj-2".to_owned()),
            machine_node_id: None,
        })
    );
}

#[tokio::test]
async fn cli_teleport_refuses_unconfirmed_fail_closed_before_connecting() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let args = ThreadTeleportArgs {
        thread_id: "thr-1".to_owned(),
        action: ThreadTeleportAction::Execute {
            target_node_id: "node-b".to_owned(),
            source_node_id: Some("node-a".to_owned()),
            continue_with: Some("continue work".to_owned()),
            grace_shutdown_secs: 30,
            confirm: false,
        },
    };
    let out = execute_teleport_output(tmp.path(), &args, true).await;
    assert_eq!(out.exit_code, EXIT_ERROR);
    let parsed: Value = serde_json::from_str(&out.stdout).expect("json output");
    assert_eq!(parsed["status"], "error");
    assert_eq!(parsed["code"], "teleport_unconfirmed");
}

#[tokio::test]
async fn cli_teleport_blocks_when_unpaused_queued_messages_exist() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let (mut client, served) = mock_host(vec![ServerReply::Json(json!({
        "type": "command_result",
        "ok": true,
        "value": {
            "queueState": {
                "threadId": "thr-q",
                "queueRevision": 2,
                "held": false,
                "queuedInputs": [{
                    "inputId": "in-1",
                    "text": "queued prompt",
                    "mode": "followup",
                    "source": goat2_contracts::InputSource::User
                }]
            }
        }
    }))])
    .await;

    let err = execute_teleport_with_client(
        tmp.path(),
        &mut client,
        "thr-q",
        "node-b",
        Some("node-a"),
        Some("resume"),
        30,
        true,
        1_700_000_000_000,
    )
    .await
    .expect_err("queued message must block teleport");
    assert!(matches!(
        err,
        CliOutcome::Error { ref code, .. } if code == "queued_messages_pending"
    ));

    let frames = served.await.expect("server");
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0]["type"], "list_queued");
}

#[tokio::test]
async fn cli_teleport_unknown_outcome_records_split_brain_guard_and_never_restarts_source() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let (mut client, served) = mock_host(vec![
        ServerReply::Json(json!({
            "type": "command_result",
            "ok": true,
            "value": {
                "queueState": {
                    "threadId": "thr-drop",
                    "queueRevision": 1,
                    "held": false,
                    "queuedInputs": []
                }
            }
        })),
        ServerReply::DropConnection,
    ])
    .await;

    let result = execute_teleport_with_client(
        tmp.path(),
        &mut client,
        "thr-drop",
        "node-b",
        Some("node-a"),
        Some("run deploy checklist"),
        30,
        true,
        1_700_000_000_010,
    )
    .await
    .expect("unknown drop must return reconciliation state");
    let TeleportCliResult::ReconciliationRequired { record } = result else {
        panic!("expected ReconciliationRequired");
    };
    assert_eq!(
        record.phase,
        TeleportPhase::UnknownOutcomeReconciliationRequired
    );
    assert!(record.source_archived);
    assert!(record.auto_resume_prohibited);

    let frames = served.await.expect("server");
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0]["type"], "list_queued");
    assert_eq!(frames[1]["type"], "offload_thread");
    assert!(frames[1].get("abandon").is_none());

    // Subsequent teleport attempt on the same thread is blocked by the durable split-brain guard.
    let blocked = preflight_teleport_local(tmp.path(), "thr-drop", true, None)
        .expect_err("split-brain guard must block second attempt");
    assert!(matches!(
        blocked,
        CliOutcome::Error { ref code, .. } if code == "split_brain_guard_active"
    ));

    // `--status` surfaces reconciliation state with exit code 2.
    let status_out = execute_status(tmp.path(), "thr-drop", true);
    assert_eq!(status_out.exit_code, EXIT_NEEDS_APPROVAL);
    let status_json: Value = serde_json::from_str(&status_out.stdout).expect("json");
    assert_eq!(status_json["status"], "reconciliation_required");
    assert_eq!(status_json["record"]["autoResumeProhibited"], true);
}

#[tokio::test]
async fn cli_teleport_success_delivers_continue_with_note_and_thread_move_sends_set_project() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let (mut client, served) = mock_host(vec![
        ServerReply::Json(json!({
            "type": "command_result",
            "ok": true,
            "value": {
                "queueState": {
                    "threadId": "thr-ok",
                    "queueRevision": 1,
                    "held": false,
                    "queuedInputs": []
                }
            }
        })),
        ServerReply::Json(json!({
            "type": "command_result",
            "ok": true,
            "value": {
                "threadOffload": {
                    "threadId": "thr-ok",
                    "targetNodeId": "node-b",
                    "phase": "moved",
                    "newThreadId": "thr-dst-42"
                }
            }
        })),
        ServerReply::Json(json!({
            "type": "command_result",
            "ok": true,
            "value": {
                "threadId": "thr-dst-42"
            }
        })),
    ])
    .await;

    let res = execute_teleport_with_client(
        tmp.path(),
        &mut client,
        "thr-ok",
        "node-b",
        Some("node-a"),
        Some("Finish verification and report back."),
        30,
        true,
        1_700_000_000_020,
    )
    .await
    .expect("teleport completes");
    assert!(matches!(
        res,
        TeleportCliResult::Completed {
            continue_with_delivered: true,
            ..
        }
    ));
    let frames = served.await.expect("server");
    assert_eq!(frames.len(), 3);
    assert_eq!(frames[2]["type"], "send_input");
    assert_eq!(frames[2]["threadId"], "thr-dst-42");
    assert!(
        frames[2]["text"]
            .as_str()
            .expect("text")
            .contains("Finish verification and report back.")
    );

    // Cross-project thread move over HostClient.
    let (mut move_client, move_served) = mock_host(vec![ServerReply::Json(json!({
        "type": "command_result",
        "ok": true,
        "value": { "threadId": "thr-move-9" }
    }))])
    .await;
    let moved = execute_move_with_client(
        &mut move_client,
        &ThreadMoveArgs {
            thread_id: "thr-move-9".to_owned(),
            project_id: Some("proj-beta".to_owned()),
            machine_node_id: None,
        },
    )
    .await
    .expect("move succeeds");
    assert_eq!(moved["threadId"], "thr-move-9");
    assert_eq!(moved["projectId"], "proj-beta");
    assert_eq!(moved["historyPreserved"], true);
    let move_frames = move_served.await.expect("move server");
    assert_eq!(move_frames.len(), 1);
    assert_eq!(move_frames[0]["type"], "set_thread_project");
    assert_eq!(move_frames[0]["projectId"], "proj-beta");
}
