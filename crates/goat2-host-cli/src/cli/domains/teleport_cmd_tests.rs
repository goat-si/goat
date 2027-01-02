use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

use super::*;
use crate::cli::EXIT_ERROR;
use crate::cli::args::{self, CliCommand};

enum ServerReply {
    Command(Value),
    Fleet(Value),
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
                .expect("ws")
                .into_text()
                .expect("text");
            let frame: Value = serde_json::from_str(&text).expect("json");
            received.push(frame.clone());
            match reply {
                ServerReply::Command(mut resp) => {
                    resp["reqId"] = frame["reqId"].clone();
                    ws.send(Message::text(resp.to_string()))
                        .await
                        .expect("send");
                }
                ServerReply::Fleet(mut resp) => {
                    resp["subId"] = frame["subId"].clone();
                    ws.send(Message::text(resp.to_string()))
                        .await
                        .expect("send");
                    let _ = ws.next().await;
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

fn empty_queue(thread_id: &str) -> ServerReply {
    ServerReply::Command(json!({
        "type": "command_result",
        "ok": true,
        "value": { "queueState": { "threadId": thread_id, "queueRevision": 1, "held": false, "queuedInputs": [] } }
    }))
}

fn offload_reply_to(
    thread_id: &str,
    target: &str,
    phase: &str,
    new_id: Option<&str>,
    msg: Option<&str>,
) -> ServerReply {
    let mut obj = json!({ "threadId": thread_id, "targetNodeId": target, "phase": phase });
    if let Some(id) = new_id {
        obj["newThreadId"] = json!(id);
    }
    if let Some(m) = msg {
        obj["message"] = json!(m);
    }
    ServerReply::Command(json!({
        "type": "command_result",
        "ok": true,
        "value": { "threadOffload": obj }
    }))
}

fn offload_reply(
    thread_id: &str,
    phase: &str,
    new_id: Option<&str>,
    msg: Option<&str>,
) -> ServerReply {
    offload_reply_to(thread_id, "node-b", phase, new_id, msg)
}

#[test]
fn parses_thread_teleport_modes_and_thread_move_flags() {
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
    assert!(matches!(
        args::parse(["thread", "teleport", "thr-1", "--resume"])
            .expect("resume")
            .command,
        CliCommand::ThreadTeleport(ThreadTeleportArgs {
            action: ThreadTeleportAction::Resume { .. },
            ..
        })
    ));
    assert!(matches!(
        args::parse(["thread", "teleport", "thr-1", "--reopen", "owner took back"])
            .expect("reopen")
            .command,
        CliCommand::ThreadTeleport(ThreadTeleportArgs {
            action: ThreadTeleportAction::Reopen { .. },
            ..
        })
    ));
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
async fn cli_teleport_refuses_unconfirmed_queued_and_target_mismatch_fail_closed() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let out = execute_teleport_output(
        tmp.path(),
        &ThreadTeleportArgs {
            thread_id: "thr-1".to_owned(),
            action: ThreadTeleportAction::Execute {
                target_node_id: "node-b".to_owned(),
                source_node_id: Some("node-a".to_owned()),
                continue_with: Some("continue work".to_owned()),
                grace_shutdown_secs: 30,
                confirm: false,
            },
        },
        true,
    )
    .await;
    assert_eq!(out.exit_code, EXIT_ERROR);
    let parsed: Value = serde_json::from_str(&out.stdout).expect("json");
    assert_eq!(parsed["code"], "teleport_unconfirmed");

    // Unpaused queued messages block teleport before offload.
    let (mut client, served) = mock_host(vec![ServerReply::Command(json!({
        "type": "command_result",
        "ok": true,
        "value": {
            "queueState": {
                "threadId": "thr-q", "queueRevision": 2, "held": false,
                "queuedInputs": [{
                    "inputId": "in-1", "text": "queued prompt",
                    "mode": "followup", "source": goat2_contracts::InputSource::User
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
        Duration::ZERO,
    )
    .await
    .expect_err("queued must block");
    assert!(matches!(err, CliOutcome::Error { ref code, .. } if code == "queued_messages_pending"));
    assert_eq!(served.await.expect("server").len(), 1);

    // Host joining an open move targeting another machine is refused with target_mismatch.
    let (mut c_mis, _) = mock_host(vec![
        empty_queue("thr-mis"),
        offload_reply_to("thr-mis", "node-other", "checking", None, None),
    ])
    .await;
    let err = execute_teleport_with_client(
        tmp.path(),
        &mut c_mis,
        "thr-mis",
        "node-b",
        Some("node-a"),
        None,
        30,
        true,
        1_700_000_000_005,
        Duration::ZERO,
    )
    .await
    .expect_err("target mismatch must be refused");
    assert!(matches!(err, CliOutcome::Error { ref code, .. } if code == "target_mismatch"));
}

#[tokio::test]
async fn cli_teleport_polls_checking_to_moved_resolves_local_node_and_delivers_continue_with() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let (mut client, served) = mock_host(vec![
        empty_queue("thr-ok"),
        ServerReply::Fleet(json!({
            "type": "fleet",
            "snapshot": {
                "machines": [{
                    "status": { "machine": { "nodeId": "node-real-local", "name": "Local" }, "state": "online" }
                }]
            }
        })),
        offload_reply("thr-ok", "checking", None, None),
        offload_reply("thr-ok", "stopping", None, None),
        offload_reply("thr-ok", "transferring", None, None),
        offload_reply("thr-ok", "moved", Some("thr-dst-42"), None),
        ServerReply::Command(json!({
            "type": "command_result",
            "ok": true,
            "value": { "threadId": "thr-dst-42" }
        })),
    ])
    .await;

    let res = execute_teleport_with_client(
        tmp.path(),
        &mut client,
        "thr-ok",
        "node-b",
        None,
        Some("Finish verification and report back."),
        30,
        true,
        1_700_000_000_020,
        Duration::ZERO,
    )
    .await
    .expect("teleport completes");
    assert!(matches!(
        res,
        TeleportCliResult::Completed {
            continue_with_delivered: true,
            continue_with_error: None,
            ..
        }
    ));

    let frames = served.await.expect("server");
    assert_eq!(frames[1]["type"], "subscribe_fleet");
    let key = frames[2]["clientRequestId"].clone();
    for f in &frames[2..=5] {
        assert_eq!(f["type"], "offload_thread");
        assert_eq!(f["sourceNodeId"], "node-real-local");
        assert_eq!(f["clientRequestId"], key);
    }
    assert_eq!(frames[6]["type"], "send_input");
    assert_eq!(frames[6]["threadId"], "thr-dst-42");
    assert!(
        frames[6]["text"]
            .as_str()
            .expect("text")
            .contains("Finish verification and report back.")
    );
}

fn write_host_move(
    data_dir: &Path,
    thread_id: &str,
    request_id: &str,
    phase: &str,
    new_id: Option<&str>,
) {
    let path = TeleportLedger::open(data_dir).host_offload_move_path(thread_id);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    let mut obj = json!({
        "id": "mv-1", "requests": [request_id], "threadId": thread_id,
        "target": { "nodeId": "node-b", "name": "B" }, "phase": phase
    });
    if let Some(id) = new_id {
        obj["newThreadId"] = json!(id);
    }
    std::fs::write(path, obj.to_string()).expect("write move.json");
}

#[tokio::test]
async fn cli_teleport_reconcile_absent_never_starts_move_refuses_if_moved_and_resumes_safely() {
    let tmp = tempfile::tempdir().expect("tempdir");
    // 1. CLI drops before host ever records move.json -> --reconcile-absent sends ZERO frames and clears guard!
    let (mut c_never, _) =
        mock_host(vec![empty_queue("thr-never"), ServerReply::DropConnection]).await;
    execute_teleport_with_client(
        tmp.path(),
        &mut c_never,
        "thr-never",
        "node-b",
        Some("node-a"),
        None,
        30,
        true,
        1_700_000_000_001,
        Duration::ZERO,
    )
    .await
    .expect("unknown");
    let (mut c_absent_ok, absent_frames) = mock_host(vec![]).await;
    let cleared = execute_reconcile_absent_with_client(
        tmp.path(),
        &mut c_absent_ok,
        "thr-never",
        "host never recorded move",
        1_700_000_000_002,
    )
    .await
    .expect("clears when move.json absent");
    assert_eq!(cleared["hostMoveAbandoned"], false);
    assert!(absent_frames.await.expect("frames").is_empty());
    assert!(preflight_teleport_local(tmp.path(), "thr-never", true, None).is_ok());

    // 2. Drop after dispatch; host later saves Moved in move.json -> --reconcile-absent sends ZERO frames,
    //    refuses with split_brain_guard_active, promotes to Completed, and --resume delivers --continue-with!
    let (mut client, served) = mock_host(vec![
        empty_queue("thr-drop"),
        offload_reply("thr-drop", "checking", None, None),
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
        Duration::ZERO,
    )
    .await
    .expect("unknown drop returns reconciliation state");
    assert!(matches!(
        result,
        TeleportCliResult::ReconciliationRequired { ref record }
            if record.phase == TeleportPhase::UnknownOutcomeReconciliationRequired
                && record.source_archived
                && record.auto_resume_prohibited
    ));
    let dispatch_id = served.await.expect("server")[1]["clientRequestId"]
        .as_str()
        .expect("req id")
        .to_owned();
    assert_eq!(
        execute_status(tmp.path(), "thr-drop", true).exit_code,
        EXIT_NEEDS_APPROVAL
    );

    write_host_move(
        tmp.path(),
        "thr-drop",
        &dispatch_id,
        "moved",
        Some("thr-dst-live"),
    );
    let (mut c_moved, moved_frames) = mock_host(vec![]).await;
    let refused_absent = execute_reconcile_absent_with_client(
        tmp.path(),
        &mut c_moved,
        "thr-drop",
        "thought it was absent",
        1_700_000_000_015,
    )
    .await
    .expect_err("reconcile-absent must refuse when host move.json is Moved");
    assert!(
        matches!(refused_absent, CliOutcome::Error { ref code, .. } if code == "split_brain_guard_active")
    );
    assert!(moved_frames.await.expect("zero frames").is_empty());
    let saved_moved = TeleportLedger::open(tmp.path())
        .load("thr-drop")
        .expect("load")
        .expect("saved");
    assert_eq!(saved_moved.phase, TeleportPhase::Completed);
    assert_eq!(
        saved_moved.destination_thread_id.as_deref(),
        Some("thr-dst-live")
    );
    assert!(saved_moved.has_pending_continue_with());

    // --resume on Completed with undelivered --continue-with resends ONLY SendInput.
    let (mut c_note, note_frames) = mock_host(vec![ServerReply::Command(
        json!({ "type": "command_result", "ok": true, "value": { "threadId": "thr-dst-live" } }),
    )])
    .await;
    let delivered = execute_resume_with_client(
        tmp.path(),
        &mut c_note,
        "thr-drop",
        30,
        1_700_000_000_018,
        Duration::ZERO,
    )
    .await
    .expect("resume delivers pending continue-with");
    assert!(matches!(
        delivered,
        TeleportCliResult::Completed {
            continue_with_delivered: true,
            ..
        }
    ));
    let nframes = note_frames.await.expect("note frames");
    assert_eq!(nframes.len(), 1);
    assert_eq!(nframes[0]["type"], "send_input");
    assert!(
        !TeleportLedger::open(tmp.path())
            .load("thr-drop")
            .expect("load")
            .expect("saved")
            .has_pending_continue_with()
    );

    // 3. Open Starting move on disk -> --reconcile-absent sends ONLY abandon=true (never abandon=None).
    let (mut c_drop2, drop2_frames) = mock_host(vec![
        empty_queue("thr-drop-2"),
        offload_reply(
            "thr-drop-2",
            "starting",
            None,
            Some("may already be running"),
        ),
    ])
    .await;
    let res2 = execute_teleport_with_client(
        tmp.path(),
        &mut c_drop2,
        "thr-drop-2",
        "node-b",
        Some("node-a"),
        Some("finish"),
        30,
        true,
        1_700_000_000_020,
        Duration::ZERO,
    )
    .await
    .expect("starting with message -> unknown");
    assert!(matches!(
        res2,
        TeleportCliResult::ReconciliationRequired { .. }
    ));
    let drop2_req = drop2_frames.await.expect("frames")[1]["clientRequestId"]
        .as_str()
        .expect("id")
        .to_owned();
    write_host_move(tmp.path(), "thr-drop-2", &drop2_req, "starting", None);

    let (mut c_ab, ab_frames) =
        mock_host(vec![offload_reply("thr-drop-2", "abandoned", None, None)]).await;
    let rec = execute_reconcile_absent_with_client(
        tmp.path(),
        &mut c_ab,
        "thr-drop-2",
        "verified absent on node-b",
        1_700_000_000_030,
    )
    .await
    .expect("reconcile absent succeeds after host abandon");
    assert_eq!(rec["hostMoveAbandoned"], true);
    let sent = ab_frames.await.expect("abandon frames");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["abandon"], true);
    assert!(preflight_teleport_local(tmp.path(), "thr-drop-2", true, None).is_ok());

    // 4. --resume polls with saved dispatchRequestId and delivers saved --continue-with on Moved.
    let (mut c_drop3, _) =
        mock_host(vec![empty_queue("thr-res"), ServerReply::DropConnection]).await;
    execute_teleport_with_client(
        tmp.path(),
        &mut c_drop3,
        "thr-res",
        "node-b",
        Some("node-a"),
        Some("resume note"),
        30,
        true,
        1_700_000_000_040,
        Duration::ZERO,
    )
    .await
    .expect("unknown");
    let (mut c_res, res_frames) = mock_host(vec![
        offload_reply("thr-res", "moved", Some("thr-dst-res"), None),
        ServerReply::Command(
            json!({ "type": "command_result", "ok": true, "value": { "threadId": "thr-dst-res" } }),
        ),
    ])
    .await;
    let resumed = execute_resume_with_client(
        tmp.path(),
        &mut c_res,
        "thr-res",
        30,
        1_700_000_000_050,
        Duration::ZERO,
    )
    .await
    .expect("resume completes");
    assert!(matches!(
        resumed,
        TeleportCliResult::Completed {
            continue_with_delivered: true,
            ..
        }
    ));
    assert_eq!(res_frames.await.expect("res")[1]["type"], "send_input");

    // 5. Cross-project thread move sends set_thread_project.
    let (mut mv_client, mv_served) = mock_host(vec![ServerReply::Command(json!({
        "type": "command_result", "ok": true, "value": { "threadId": "thr-move-9" }
    }))])
    .await;
    let moved = execute_move_with_client(
        &mut mv_client,
        &ThreadMoveArgs {
            thread_id: "thr-move-9".to_owned(),
            project_id: Some("proj-beta".to_owned()),
            machine_node_id: None,
        },
    )
    .await
    .expect("move succeeds");
    assert_eq!(moved["projectId"], "proj-beta");
    assert_eq!(
        mv_served.await.expect("mv")[0]["type"],
        "set_thread_project"
    );
}
