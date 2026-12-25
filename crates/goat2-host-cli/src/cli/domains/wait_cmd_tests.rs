use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    Epoch, ItemId, LogLine, MessageId, RequestId, RequestKind, RequestOpened, RequestResponseMode,
    ResetReason, RunFinished, RunId, RunOutcome, RunStarted, ThreadCursor, ThreadId, TurnItem,
    TurnItemBody, TurnItemStatus,
};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

use super::*;
use crate::cli::args;

fn make_line(seq: u64, event: LogEvent) -> LogLine {
    LogLine {
        v: 1,
        seq,
        at: "2026-12-13T05:00:00Z".to_owned(),
        event,
    }
}

fn make_request(
    id: &str,
    kind: RequestKind,
    summary: &str,
    response_mode: Option<RequestResponseMode>,
) -> RequestOpened {
    RequestOpened {
        response_mode,
        restart_questions: None,
        resumed_after_restart: None,
        opened_at: None,
        computer_use_app: None,
        request_id: RequestId(id.to_owned()),
        run_id: Some(RunId("run-1".to_owned())),
        item_id: None,
        kind,
        summary: summary.to_owned(),
        context: None,
        options: None,
        recommended: None,
        item: None,
        origin: None,
        expires_at: None,
        secret: None,
        handoff: None,
        code_cell_approval: None,
    }
}

fn make_answer_line(seq: u64, text: &str) -> LogLine {
    make_line(
        seq,
        LogEvent::ItemCompleted(Box::new(goat2_contracts::ItemCompleted {
            run_id: RunId("run-1".to_owned()),
            item: TurnItem {
                id: ItemId(format!("item-{seq}")),
                thread_id: ThreadId("thr-live".to_owned()),
                run_id: Some(RunId("run-1".to_owned())),
                provider_thread_id: None,
                provider_turn_id: None,
                native_item_ref: None,
                parent_item_id: None,
                ordinal: seq as u32,
                status: TurnItemStatus::Completed,
                title: None,
                started_at: Some("2026-12-13T05:00:00Z".to_owned()),
                completed_at: Some("2026-12-13T05:00:01Z".to_owned()),
                updated_at: "2026-12-13T05:00:01Z".to_owned(),
                body: TurnItemBody::AssistantMessage {
                    phase: None,
                    delivery: None,
                    message_id: MessageId(format!("msg-{seq}")),
                    text: text.to_owned(),
                    attachments: None,
                    streaming: false,
                },
            },
            engine_locator: None,
            blob: None,
            full_item: None,
        })),
    )
}

#[test]
fn parses_wait_and_thread_wait_aliases_and_validates_flags() {
    let a = args::parse([
        "wait",
        "thr-1",
        "--timeout",
        "30",
        "--after-seq=4",
        "--stream",
    ])
    .expect("parse wait");
    assert_eq!(
        a.command,
        CliCommand::ThreadWait(ThreadWaitArgs {
            thread_id: "thr-1".to_owned(),
            timeout_secs: Some(30),
            after_seq: Some(4),
            stream: true,
        })
    );

    let b = args::parse(["--json", "thread", "wait", "thr-2"]).expect("parse thread wait");
    assert!(b.json);
    assert_eq!(
        b.command,
        CliCommand::ThreadWait(ThreadWaitArgs {
            thread_id: "thr-2".to_owned(),
            timeout_secs: None,
            after_seq: None,
            stream: false,
        })
    );

    assert!(args::parse(["wait", "thr-1", "--timeout", "0"]).is_err());
    assert!(args::parse(["wait"]).is_err());
}

#[test]
fn blocking_request_filter_excludes_usage_limit_and_async_mode() {
    assert!(is_blocking_human_request(&make_request(
        "r1",
        RequestKind::Approval,
        "Approve?",
        None
    )));
    assert!(is_blocking_human_request(&make_request(
        "r2",
        RequestKind::Handoff,
        "Sign in",
        Some(RequestResponseMode::Message)
    )));
    assert!(!is_blocking_human_request(&make_request(
        "r3",
        RequestKind::UsageLimit,
        "Rate limited",
        None
    )));
    assert!(!is_blocking_human_request(&make_request(
        "r4",
        RequestKind::Question,
        "Non-blocking ask",
        Some(RequestResponseMode::Async)
    )));
}

async fn spawn_mock_ws(
    frames_fn: impl FnOnce(String) -> Vec<HostFrame> + Send + 'static,
) -> (String, tokio::task::JoinHandle<Vec<ClientFrame>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let handle = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let mut ws = tokio_tungstenite::accept_async(stream)
            .await
            .expect("ws accept");
        let mut received = Vec::new();
        let first = ws.next().await.expect("first frame").expect("ok");
        let Message::Text(text) = first else {
            panic!("expected text subscribe frame");
        };
        let client_frame: ClientFrame = serde_json::from_str(&text).expect("parse subscribe");
        let sub_id = match &client_frame {
            ClientFrame::SubscribeThread { sub_id, .. } => sub_id.clone(),
            other => panic!("unexpected frame: {other:?}"),
        };
        received.push(client_frame);

        for host_frame in frames_fn(sub_id) {
            let encoded = serde_json::to_string(&host_frame).expect("encode host frame");
            ws.send(Message::text(encoded)).await.expect("send frame");
        }

        // Drain remaining client frames (Pong, Unsubscribe) until client closes or timeout.
        while let Ok(Some(Ok(msg))) =
            tokio::time::timeout(Duration::from_millis(300), ws.next()).await
        {
            match msg {
                Message::Text(text) => {
                    if let Ok(frame) = serde_json::from_str::<ClientFrame>(&text) {
                        received.push(frame);
                    }
                }
                Message::Close(_) => break,
                _ => {}
            }
        }
        received
    });
    (format!("ws://{addr}/ws"), handle)
}

#[tokio::test]
async fn live_ws_wait_handles_replay_live_finish_streaming_and_secret_scrubbing() {
    let secret = "goat_cli_supersecret_token_99999";
    let (ws_url, server) = spawn_mock_ws(move |sub_id| {
        vec![
            HostFrame::Ping {
                at: "2026-12-13T05:00:00Z".to_owned(),
            },
            HostFrame::ThreadEventBatch {
                machine: None,
                sub_id: sub_id.clone(),
                thread_id: ThreadId("thr-live".to_owned()),
                lines: vec![make_line(
                    5,
                    LogEvent::RunStarted(RunStarted {
                        run_id: RunId("run-1".to_owned()),
                        input_ids: vec![],
                        generation: 1,
                        engine_ref: None,
                    }),
                )],
            },
            HostFrame::ThreadCaughtUp {
                machine: None,
                sub_id: sub_id.clone(),
                thread_id: ThreadId("thr-live".to_owned()),
                cursor: ThreadCursor {
                    epoch: Epoch("e1".to_owned()),
                    seq: 5,
                },
                inherited_history: None,
                native_agents: vec![],
                native_agents_truncated: 0,
                native_agents_from: None,
                last_settled_turn_id: None,
                replay_rule: 1,
                card: None,
                fold: None,
                folded_turns: vec![],
                replay_gap: None,
            },
            HostFrame::ThreadEvent {
                machine: None,
                sub_id: sub_id.clone(),
                thread_id: ThreadId("thr-live".to_owned()),
                line: Box::new(make_answer_line(6, &format!("Done with token {secret}"))),
            },
            HostFrame::ThreadEvent {
                machine: None,
                sub_id,
                thread_id: ThreadId("thr-live".to_owned()),
                line: Box::new(make_line(
                    7,
                    LogEvent::RunFinished(RunFinished {
                        run_id: RunId("run-1".to_owned()),
                        outcome: RunOutcome::Completed,
                        stopped_by: None,
                        reason: None,
                        token_usage: None,
                        model_unavailable: None,
                    }),
                )),
            },
        ]
    })
    .await;

    let mut client = HostClient::connect_ws_url(&ws_url, secret)
        .await
        .expect("connect");
    let wait_args = ThreadWaitArgs {
        thread_id: "thr-live".to_owned(),
        timeout_secs: Some(5),
        after_seq: Some(5),
        stream: true,
    };
    let mut buf: Vec<u8> = Vec::new();
    let out = execute_with_client_and_writer(&mut client, &wait_args, true, &mut buf).await;
    assert_eq!(out.exit_code, 0);
    let streamed = String::from_utf8(buf).expect("utf8");
    // Token must be scrubbed from both streamed events and final summary.
    assert!(
        !streamed.contains(secret),
        "secret leaked in stream: {streamed}"
    );
    assert!(streamed.contains("\"seq\":6"));
    assert!(streamed.contains("\"seq\":7"));
    assert!(streamed.contains("\"settled\":true"));

    let received = server.await.expect("server join");
    assert!(matches!(received[0], ClientFrame::SubscribeThread { .. }));
    assert!(
        received
            .iter()
            .any(|f| matches!(f, ClientFrame::Pong { .. }))
    );
    assert!(
        received
            .iter()
            .any(|f| matches!(f, ClientFrame::Unsubscribe { .. })),
        "expected clean Unsubscribe frame, got: {received:?}"
    );
}

#[tokio::test]
async fn stream_mode_emits_terminal_wait_error_and_scrubs_host_token() {
    let secret = "goat_cli_err_token_77777";
    let (ws_url, _server) = spawn_mock_ws(move |sub_id| {
        vec![HostFrame::Error {
            req_id: None,
            sub_id: Some(sub_id),
            code: format!("err_{secret}"),
            message: format!("failed using {secret}"),
        }]
    })
    .await;

    let mut client = HostClient::connect_ws_url(&ws_url, secret)
        .await
        .expect("connect");
    let wait_args = ThreadWaitArgs {
        thread_id: "thr-err".to_owned(),
        timeout_secs: Some(5),
        after_seq: None,
        stream: true,
    };
    let mut buf: Vec<u8> = Vec::new();
    let out = execute_with_client_and_writer(&mut client, &wait_args, false, &mut buf).await;
    assert_eq!(out.exit_code, crate::cli::EXIT_ERROR);
    let streamed = String::from_utf8(buf).expect("utf8");
    assert!(
        streamed.contains("\"type\":\"wait_error\""),
        "missing wait_error: {streamed}"
    );
    assert!(
        !streamed.contains(secret),
        "secret leaked in stream: {streamed}"
    );
    assert!(
        !out.stderr.contains(secret),
        "secret leaked in stderr: {}",
        out.stderr
    );
}

#[tokio::test]
async fn live_ws_wait_returns_exit_2_on_blocking_approval_and_exit_1_on_missing_thread() {
    let (ws_url, _server) = spawn_mock_ws(|sub_id| {
        vec![
            HostFrame::ThreadEvent {
                machine: None,
                sub_id: sub_id.clone(),
                thread_id: ThreadId("thr-ask".to_owned()),
                line: Box::new(make_line(
                    1,
                    LogEvent::RequestOpened(make_request(
                        "req-42",
                        RequestKind::Approval,
                        "Approve deploy",
                        None,
                    )),
                )),
            },
            HostFrame::ThreadCaughtUp {
                machine: None,
                sub_id,
                thread_id: ThreadId("thr-ask".to_owned()),
                cursor: ThreadCursor {
                    epoch: Epoch("e1".to_owned()),
                    seq: 1,
                },
                inherited_history: None,
                native_agents: vec![],
                native_agents_truncated: 0,
                native_agents_from: None,
                last_settled_turn_id: None,
                replay_rule: 1,
                card: None,
                fold: None,
                folded_turns: vec![],
                replay_gap: None,
            },
        ]
    })
    .await;

    let mut client = HostClient::connect_ws_url(&ws_url, "tok")
        .await
        .expect("connect");
    let wait_args = ThreadWaitArgs {
        thread_id: "thr-ask".to_owned(),
        timeout_secs: Some(5),
        after_seq: None,
        stream: false,
    };
    let mut buf = Vec::new();
    let out = execute_with_client_and_writer(&mut client, &wait_args, true, &mut buf).await;
    assert_eq!(out.exit_code, crate::cli::EXIT_NEEDS_APPROVAL);
    assert!(out.stdout.contains("\"needs_approval\""));
    assert!(out.stdout.contains("req-42"));

    // ThreadMissing reset -> immediate thread_not_found (exit 1).
    let (missing_url, _server2) = spawn_mock_ws(|sub_id| {
        vec![HostFrame::ThreadReset {
            machine: None,
            sub_id,
            thread_id: ThreadId("thr-missing".to_owned()),
            reason: ResetReason::ThreadMissing,
            epoch: Epoch("e1".to_owned()),
        }]
    })
    .await;
    let mut client2 = HostClient::connect_ws_url(&missing_url, "tok")
        .await
        .expect("connect2");
    let missing_args = ThreadWaitArgs {
        thread_id: "thr-missing".to_owned(),
        timeout_secs: Some(5),
        after_seq: None,
        stream: false,
    };
    let out2 = execute_with_client_and_writer(&mut client2, &missing_args, true, &mut buf).await;
    assert_eq!(out2.exit_code, crate::cli::EXIT_ERROR);
    assert!(out2.stderr.contains("thread_not_found") || out2.stdout.contains("thread_not_found"));
}

#[tokio::test]
async fn live_ws_wait_after_seq_waits_for_finish_strictly_greater_than_after_seq() {
    let (ws_url, _server) = spawn_mock_ws(|sub_id| {
        vec![
            HostFrame::ThreadEvent {
                machine: None,
                sub_id: sub_id.clone(),
                thread_id: ThreadId("thr-race".to_owned()),
                line: Box::new(make_line(
                    10,
                    LogEvent::RunFinished(RunFinished {
                        run_id: RunId("run-old".to_owned()),
                        outcome: RunOutcome::Completed,
                        stopped_by: None,
                        reason: None,
                        token_usage: None,
                        model_unavailable: None,
                    }),
                )),
            },
            HostFrame::ThreadCaughtUp {
                machine: None,
                sub_id: sub_id.clone(),
                thread_id: ThreadId("thr-race".to_owned()),
                cursor: ThreadCursor {
                    epoch: Epoch("e1".to_owned()),
                    seq: 10,
                },
                inherited_history: None,
                native_agents: vec![],
                native_agents_truncated: 0,
                native_agents_from: None,
                last_settled_turn_id: None,
                replay_rule: 1,
                card: None,
                fold: None,
                folded_turns: vec![],
                replay_gap: None,
            },
            // Live new run starts & finishes at seq 12 (> after_seq 10).
            HostFrame::ThreadEvent {
                machine: None,
                sub_id: sub_id.clone(),
                thread_id: ThreadId("thr-race".to_owned()),
                line: Box::new(make_line(
                    11,
                    LogEvent::RunStarted(RunStarted {
                        run_id: RunId("run-new".to_owned()),
                        input_ids: vec![],
                        generation: 2,
                        engine_ref: None,
                    }),
                )),
            },
            HostFrame::ThreadEvent {
                machine: None,
                sub_id,
                thread_id: ThreadId("thr-race".to_owned()),
                line: Box::new(make_line(
                    12,
                    LogEvent::RunFinished(RunFinished {
                        run_id: RunId("run-new".to_owned()),
                        outcome: RunOutcome::Completed,
                        stopped_by: None,
                        reason: None,
                        token_usage: None,
                        model_unavailable: None,
                    }),
                )),
            },
        ]
    })
    .await;

    let mut client = HostClient::connect_ws_url(&ws_url, "tok")
        .await
        .expect("connect");
    let wait_args = ThreadWaitArgs {
        thread_id: "thr-race".to_owned(),
        timeout_secs: Some(5),
        after_seq: Some(10),
        stream: false,
    };
    let mut buf = Vec::new();
    let out = execute_with_client_and_writer(&mut client, &wait_args, true, &mut buf).await;
    assert_eq!(out.exit_code, 0);
    assert!(out.stdout.contains("\"runId\":\"run-new\""));
    assert!(out.stdout.contains("\"lastSeq\":12"));
}
