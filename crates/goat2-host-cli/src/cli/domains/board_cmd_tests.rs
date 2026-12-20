use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    BoardEpoch, BoardEvent, BoardEventId, BoardEventKind, BoardId, BoardMemberId,
    BoardMemberStatus, BoardPrincipal, BoardProvenance, BoardStallClass, BoardStallStatus,
    BoardStatusMember, BoardStatusResult, BoardSubscription, BoardSummary, BoardUpdate,
    BoardWakeResult, BoardWsAction, BoardWsActionResult, ClientFrame, CommandValue, HostFrame,
    ThreadId,
};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

use super::*;
use crate::cli::args;

fn sample_status(high_water: u64, stalled: bool) -> BoardStatusResult {
    BoardStatusResult {
        board_id: BoardId::new("brd_thr_owner"),
        summary: BoardSummary {
            board_id: BoardId::new("brd_thr_owner"),
            owner_thread_id: ThreadId::new("thr_owner"),
            epoch: BoardEpoch::new("ep_1"),
            high_water,
            retained_from_seq: 1,
            active_member_count: 2,
            plan_revision: 0,
            channels_revision: 0,
            last_event_at: Some("2026-12-20T00:00:00Z".into()),
            tombstoned: false,
            read_only: false,
        },
        roster: vec![
            BoardStatusMember {
                member_id: BoardMemberId::new("bmb_owner"),
                thread_key: ThreadId::new("thr_owner"),
                is_owner: true,
                alias: Some("owner".into()),
                host_name: Some("lidge".into()),
                state: BoardMemberStatus::Waiting,
                muted: false,
                read_seq: 80,
                last_post_seq: Some(79),
                unread_count: high_water.saturating_sub(80),
                active: true,
            },
            BoardStatusMember {
                member_id: BoardMemberId::new("bmb_w1"),
                thread_key: ThreadId::new("thr_w1"),
                is_owner: false,
                alias: Some("worker-1".into()),
                host_name: Some("lidge".into()),
                state: BoardMemberStatus::Done,
                muted: true,
                read_seq: high_water,
                last_post_seq: Some(high_water),
                unread_count: 0,
                active: true,
            },
        ],
        stall: BoardStallStatus {
            stalled,
            class: stalled.then_some(BoardStallClass::UnaddressedResult),
            target_member_id: stalled.then(|| BoardMemberId::new("bmb_owner")),
            target_alias: stalled.then(|| "owner".into()),
            event_seq: stalled.then_some(high_water),
            event_id: stalled.then(|| BoardEventId::new(format!("bev_{high_water}"))),
            reason: stalled
                .then(|| format!("unaddressed done #{high_water} posted after owner read_seq 80")),
            alerts_sent: u32::from(stalled),
            dormant: false,
        },
    }
}

#[test]
fn parses_board_status_watch_wake_flags() {
    let st = args::parse([
        "--json",
        "board",
        "status",
        "brd_thr_1",
        "--machine",
        "node-a",
    ])
    .expect("parse board status");
    assert!(st.json);
    assert_eq!(
        st.command,
        CliCommand::Board(BoardCommand::Status {
            board_id: "brd_thr_1".into(),
            machine: Some("node-a".into()),
        })
    );

    let wt = args::parse([
        "board",
        "watch",
        "brd_thr_1",
        "--after-seq=10",
        "--timeout",
        "5",
        "--json",
    ])
    .expect("parse board watch");
    assert!(wt.json);
    assert_eq!(
        wt.command,
        CliCommand::Board(BoardCommand::Watch {
            board_id: "brd_thr_1".into(),
            machine: None,
            after_seq: Some(10),
            timeout_secs: Some(5),
        })
    );

    let wk = args::parse([
        "board",
        "wake",
        "brd_thr_1",
        "--member",
        "@owner",
        "--urgent",
    ])
    .expect("parse board wake");
    assert_eq!(
        wk.command,
        CliCommand::Board(BoardCommand::Wake {
            board_id: "brd_thr_1".into(),
            member: Some("@owner".into()),
            urgent: true,
            machine: None,
        })
    );

    assert!(args::parse(["board", "status", "not_a_board"]).is_err());
    assert!(args::parse(["board", "watch", "brd_1", "--timeout", "0"]).is_err());
    assert!(args::parse(["board"]).is_err());
}

#[tokio::test]
async fn board_status_and_wake_roundtrip_over_ws_contract() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");

    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let mut ws = tokio_tungstenite::accept_async(stream)
            .await
            .expect("ws accept");
        while let Some(Ok(Message::Text(raw))) = ws.next().await {
            let frame: ClientFrame = serde_json::from_str(&raw).expect("decode client frame");
            if let ClientFrame::BoardAction { req_id, action, .. } = frame {
                let res = match action {
                    BoardWsAction::Status { .. } => BoardWsActionResult::Status {
                        result: Box::new(sample_status(82, true)),
                    },
                    BoardWsAction::Wake { input } => BoardWsActionResult::Wake {
                        result: Box::new(BoardWakeResult {
                            board_id: input.board_id,
                            member_id: BoardMemberId::new("bmb_owner"),
                            thread_key: ThreadId::new("thr_owner"),
                            urgent: input.urgent,
                            delivered: true,
                            request_id: "board-wake:brd_thr_owner:op:1:bmb_owner".into(),
                            input_id: Some("inp_99".into()),
                        }),
                    },
                    other => panic!("unexpected board action: {other:?}"),
                };
                let reply = HostFrame::command_ok(
                    req_id,
                    CommandValue {
                        board_action: Some(Box::new(res)),
                        ..CommandValue::default()
                    },
                );
                ws.send(Message::text(serde_json::to_string(&reply).unwrap()))
                    .await
                    .unwrap();
            }
        }
    });

    let mut client = HostClient::connect_ws_url(&format!("ws://{addr}/ws"), "test-token")
        .await
        .expect("connect");

    let status_out = execute_status_with_client(&mut client, "brd_thr_owner", None).await;
    let CliOutcome::Applied(status_val) = status_out else {
        panic!("expected Applied status, got {status_out:?}");
    };
    assert_eq!(status_val["stall"]["stalled"], true);
    assert_eq!(status_val["stall"]["eventSeq"], 82);
    assert_eq!(status_val["roster"][0]["unreadCount"], 2);
    let human = render_status_human_value(&status_val).expect("render human");
    assert!(human.contains("STALLED [unaddressed_result]"));
    assert!(human.contains("#82"));

    let wake_out =
        execute_wake_with_client(&mut client, "brd_thr_owner", Some("@owner"), true, None).await;
    let CliOutcome::Applied(wake_val) = wake_out else {
        panic!("expected Applied wake, got {wake_out:?}");
    };
    assert_eq!(wake_val["delivered"], true);
    assert_eq!(wake_val["urgent"], true);
    let wake_human = render_wake_human_value(&wake_val).expect("render wake");
    assert!(wake_human.contains("Woke bmb_owner"));

    client.send_close().await;
    server.abort();
}

#[tokio::test]
async fn board_watch_streams_initial_status_live_event_and_refreshed_status_ndjson() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");

    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let mut ws = tokio_tungstenite::accept_async(stream)
            .await
            .expect("ws accept");
        let mut status_calls = 0u64;
        while let Some(Ok(Message::Text(raw))) = ws.next().await {
            let frame: ClientFrame = serde_json::from_str(&raw).expect("decode client frame");
            match frame {
                ClientFrame::BoardAction {
                    req_id,
                    action: BoardWsAction::Status { .. },
                    ..
                } => {
                    status_calls += 1;
                    let hw = if status_calls == 1 { 82 } else { 83 };
                    let reply = HostFrame::command_ok(
                        req_id,
                        CommandValue {
                            board_action: Some(Box::new(BoardWsActionResult::Status {
                                result: Box::new(sample_status(hw, hw == 82)),
                            })),
                            ..CommandValue::default()
                        },
                    );
                    ws.send(Message::text(serde_json::to_string(&reply).unwrap()))
                        .await
                        .unwrap();
                }
                ClientFrame::SubscribeBoard {
                    req_id, board_id, ..
                } => {
                    let reply = HostFrame::command_ok(
                        req_id,
                        CommandValue {
                            board_subscription: Some(Box::new(BoardSubscription {
                                board_id: board_id.clone(),
                                summary: Some(sample_status(82, true).summary),
                                after_seq: 82,
                            })),
                            ..CommandValue::default()
                        },
                    );
                    ws.send(Message::text(serde_json::to_string(&reply).unwrap()))
                        .await
                        .unwrap();
                    let event = BoardEvent {
                        board_id: board_id.clone(),
                        epoch: BoardEpoch::new("ep_1"),
                        seq: 83,
                        event_id: BoardEventId::new("bev_83"),
                        author: BoardPrincipal::Member {
                            member_id: BoardMemberId::new("bmb_w1"),
                        },
                        kind: BoardEventKind::Done,
                        text: "finished".into(),
                        to: Vec::new(),
                        broadcast: false,
                        reply_to: None,
                        root_event_id: BoardEventId::new("bev_83"),
                        hop: 0,
                        membership_generation: 1,
                        urgent: false,
                        attachment_ids: Vec::new(),
                        provenance: BoardProvenance::Trusted,
                        created_at: "2026-12-20T00:01:00Z".into(),
                        client_request_id: Some("r83".into()),
                        system: None,
                        channel: None,
                        outcome_id: None,
                    };
                    let update = HostFrame::BoardUpdate {
                        machine: None,
                        board_id,
                        update: BoardUpdate::Event {
                            event: Box::new(event),
                        },
                    };
                    ws.send(Message::text(serde_json::to_string(&update).unwrap()))
                        .await
                        .unwrap();
                }
                ClientFrame::UnsubscribeBoard { .. } => break,
                _ => {}
            }
        }
    });

    let mut client = HostClient::connect_ws_url(&format!("ws://{addr}/ws"), "test-token")
        .await
        .expect("connect");
    let mut buf = Vec::new();
    let out = execute_watch_with_client_and_writer(
        &mut client,
        "brd_thr_owner",
        None,
        None,
        Some(1),
        true,
        &mut buf,
    )
    .await;
    assert_eq!(out.exit_code, EXIT_OK);
    let text = String::from_utf8(buf).expect("utf8");
    let lines: Vec<Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).expect("ndjson line"))
        .collect();
    assert!(
        lines.len() >= 4,
        "expected status, update, refreshed status, watch_done: {lines:#?}"
    );
    assert_eq!(lines[0]["type"], "status");
    assert_eq!(lines[0]["stall"]["stalled"], true);
    assert_eq!(lines[1]["type"], "board_update");
    assert_eq!(lines[1]["update"]["event"]["seq"], 83);
    assert_eq!(lines[2]["type"], "status");
    assert_eq!(lines[2]["summary"]["highWater"], 83);
    assert_eq!(lines.last().unwrap()["type"], "watch_done");

    client.send_close().await;
    let _ = server.await;
}

#[tokio::test]
async fn board_watch_never_drops_burst_updates_while_status_refresh_is_in_flight() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");

    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let mut ws = tokio_tungstenite::accept_async(stream)
            .await
            .expect("ws accept");
        let mut status_calls = 0u64;
        while let Some(Ok(Message::Text(raw))) = ws.next().await {
            let frame: ClientFrame = serde_json::from_str(&raw).expect("decode client frame");
            match frame {
                ClientFrame::BoardAction {
                    req_id,
                    action: BoardWsAction::Status { .. },
                    ..
                } => {
                    status_calls += 1;
                    let hw = if status_calls == 1 { 82 } else { 85 };
                    let reply = HostFrame::command_ok(
                        req_id,
                        CommandValue {
                            board_action: Some(Box::new(BoardWsActionResult::Status {
                                result: Box::new(sample_status(hw, false)),
                            })),
                            ..CommandValue::default()
                        },
                    );
                    ws.send(Message::text(serde_json::to_string(&reply).unwrap()))
                        .await
                        .unwrap();
                }
                ClientFrame::SubscribeBoard {
                    req_id, board_id, ..
                } => {
                    let reply = HostFrame::command_ok(
                        req_id,
                        CommandValue {
                            board_subscription: Some(Box::new(BoardSubscription {
                                board_id: board_id.clone(),
                                summary: Some(sample_status(82, true).summary),
                                after_seq: 82,
                            })),
                            ..CommandValue::default()
                        },
                    );
                    ws.send(Message::text(serde_json::to_string(&reply).unwrap()))
                        .await
                        .unwrap();
                    // Send a burst of 3 events back-to-back before reading any status refresh!
                    for seq in 83..=85 {
                        let event = BoardEvent {
                            board_id: board_id.clone(),
                            epoch: BoardEpoch::new("ep_1"),
                            seq,
                            event_id: BoardEventId::new(format!("bev_{seq}")),
                            author: BoardPrincipal::Member {
                                member_id: BoardMemberId::new("bmb_w1"),
                            },
                            kind: BoardEventKind::Progress,
                            text: format!("burst-{seq}"),
                            to: Vec::new(),
                            broadcast: false,
                            reply_to: None,
                            root_event_id: BoardEventId::new(format!("bev_{seq}")),
                            hop: 0,
                            membership_generation: 1,
                            urgent: false,
                            attachment_ids: Vec::new(),
                            provenance: BoardProvenance::Trusted,
                            created_at: "2026-12-20T00:01:00Z".into(),
                            client_request_id: Some(format!("r{seq}")),
                            system: None,
                            channel: None,
                            outcome_id: None,
                        };
                        let update = HostFrame::BoardUpdate {
                            machine: None,
                            board_id: board_id.clone(),
                            update: BoardUpdate::Event {
                                event: Box::new(event),
                            },
                        };
                        ws.send(Message::text(serde_json::to_string(&update).unwrap()))
                            .await
                            .unwrap();
                    }
                }
                ClientFrame::UnsubscribeBoard { .. } => break,
                _ => {}
            }
        }
    });

    let mut client = HostClient::connect_ws_url(&format!("ws://{addr}/ws"), "test-token")
        .await
        .expect("connect");
    let mut buf = Vec::new();
    let out = execute_watch_with_client_and_writer(
        &mut client,
        "brd_thr_owner",
        None,
        None,
        Some(1),
        true,
        &mut buf,
    )
    .await;
    assert_eq!(out.exit_code, EXIT_OK);
    let text = String::from_utf8(buf).expect("utf8");
    let lines: Vec<Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).expect("ndjson line"))
        .collect();
    let seqs: Vec<u64> = lines
        .iter()
        .filter(|l| l["type"] == "board_update")
        .filter_map(|l| l["update"]["event"]["seq"].as_u64())
        .collect();
    assert_eq!(
        seqs,
        vec![83, 84, 85],
        "every burst event must be emitted in order: {lines:#?}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l["type"] == "status" && l["summary"]["highWater"] == 85),
        "coalesced refreshed status must be emitted: {lines:#?}"
    );

    client.send_close().await;
    let _ = server.await;
}
