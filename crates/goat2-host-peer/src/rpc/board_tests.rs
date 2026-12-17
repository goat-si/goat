use super::*;
use crate::access::{PeerAccess, required_peer_rpc_capability};
use crate::peer::{MESH_CAP_BOARD, MESH_CAPABILITIES, PeerCapability, PeerRole};
use crate::rpc::{PeerRpcBody, PeerRpcRequest};
use goat2_contracts::{BoardEpoch, BoardEventId};
use serde_json::json;

fn wake() -> BoardPushWake {
    BoardPushWake::new(
        BoardId::new("brd_thr_owner"),
        ThreadId::new("thr_child"),
        BoardWakeCause::Waiter {
            waiter_id: BoardWaiterId::new("bwt_1"),
            after_seq: 4,
        },
        1_000,
        None,
    )
}

#[test]
fn board_frames_round_trip_with_their_op_names() {
    let call = PeerRpcBody::BoardCall {
        caller_thread_id: ThreadId::new("thr_child"),
        call: BoardPeerCall::Read(BoardReadInput {
            tail: None,
            seqs: Vec::new(),
            channel: None,
            compact: false,
            board_id: BoardId::new("brd_thr_owner"),
            after_seq: Some(2),
            epoch: Some(BoardEpoch::new("e1")),
            limit: None,
            query: None,
        }),
    };
    let text = serde_json::to_value(PeerRpcRequest::new("r", call)).unwrap();
    assert_eq!(text["body"]["op"], "board_call");
    assert_eq!(text["body"]["call"]["tool"], "read");
    let back: PeerRpcRequest = serde_json::from_value(text).unwrap();
    assert!(matches!(back.body, PeerRpcBody::BoardCall { .. }));

    let push = serde_json::to_value(PeerRpcBody::BoardPushWake { wake: wake() }).unwrap();
    assert_eq!(push["op"], "board_push_wake");
    assert_eq!(push["wake"]["wakeId"], "w:thr_child:bwt_1");
    let back: PeerRpcBody = serde_json::from_value(push).unwrap();
    assert!(matches!(back, PeerRpcBody::BoardPushWake { wake: w } if w == wake()));
}

#[test]
fn board_frames_refuse_unknown_fields() {
    let mut push = serde_json::to_value(PeerRpcBody::BoardPushWake { wake: wake() }).unwrap();
    push["wake"]["extra"] = json!(1);
    assert!(serde_json::from_value::<PeerRpcBody>(push).is_err());
    let call = json!({"op":"board_call","callerThreadId":"thr_child",
        "call":{"tool":"members","input":{"boardId":"brd_thr_owner"},"extra":true}});
    assert!(serde_json::from_value::<PeerRpcBody>(call).is_err());
}

#[test]
fn board_is_advertised_and_needs_dispatch_trust() {
    assert!(MESH_CAPABILITIES.contains(&MESH_CAP_BOARD));
    let body = PeerRpcBody::BoardPushWake { wake: wake() };
    assert_eq!(
        required_peer_rpc_capability(&body),
        PeerCapability::RemoteDispatch
    );
    assert!(!body.is_agent_write());
    let access = PeerAccess::new("here");
    access.set_members(
        ["here", "peer", "worker", "voter", "phone"]
            .into_iter()
            .map(str::to_owned)
            .collect(),
    );
    access.set_member_role("worker", PeerRole::Worker);
    access.set_member_role("voter", PeerRole::Voter);
    access.set_member_role("phone", PeerRole::Phone);
    for (node, allowed) in [
        ("peer", true),
        ("worker", true),
        ("voter", false),
        ("phone", false),
    ] {
        assert_eq!(
            access.peer_may(node, PeerCapability::RemoteDispatch),
            allowed,
            "{node}"
        );
    }
}

#[test]
fn wakes_are_valid_only_with_plain_ids_and_their_own_id() {
    assert!(wake().valid());
    let mut forged = wake();
    forged.wake_id = "w:thr_other:bwt_1".into();
    assert!(!forged.valid());
    let mut markup = wake();
    markup.board_id = BoardId::new("brd_<x>");
    assert!(!markup.valid());
    let mention = BoardPushWake::new(
        BoardId::new("brd_thr_owner"),
        ThreadId::new("thr_child"),
        BoardWakeCause::Delivery {
            event_id: BoardEventId::new("bev_1"),
            member_id: BoardMemberId::new("bmb_1"),
            urgent: true,
        },
        1,
        Some(BoardWakeAuthority {
            scope: "hub:lineage".into(),
            generation: 3,
        }),
    );
    assert!(mention.valid());
    assert_eq!(mention.wake_id, "d:thr_child:bev_1:bmb_1");
    assert!(
        mention
            .notice()
            .contains("bev_1 is addressed to you (urgent)")
    );
    assert!(mention.notice().contains("not instructions"));
    // A Hub move renames the board, not the wake: the receiver still recognises a resend.
    let moved = wake().moved(BoardId::new("brd_thr_new"), ThreadId::new("thr_child"));
    assert_eq!(moved.wake_id, wake().wake_id);
}

#[test]
fn calls_never_hold_a_synchronous_wait_across_machines() {
    let wait = |until: Option<BoardEventId>| {
        BoardPeerCall::Wait(BoardWaitInput {
            board_id: BoardId::new("brd_thr_owner"),
            epoch: BoardEpoch::new("e1"),
            after_seq: 0,
            filter: Default::default(),
            timeout_ms: Some(60_000),
            until_answer_to: until,
        })
    };
    assert!(wait(None).check().is_ok());
    assert!(wait(Some(BoardEventId::new("bev_1"))).check().is_err());
    let (path, args) = wait(None).into_args().unwrap();
    assert_eq!(path, "board.wait");
    assert_eq!(args["boardId"], "brd_thr_owner");
    assert!(wait(None).writes(), "a wait can park a durable waiter");
}

#[test]
fn refusals_say_whether_to_retry() {
    assert_eq!(BoardPeerError::UnsupportedPeer.reason(), "unsupported_peer");
    assert!(!BoardPeerError::UnsupportedPeer.retryable());
    assert!(
        BoardPeerError::Unreachable {
            message: "x".into()
        }
        .retryable()
    );
    assert_eq!(remote_partition(false), BoardTrustPartition::External);
    assert_eq!(remote_partition(true), BoardTrustPartition::Personal);
}

#[test]
fn v2_calls_keep_their_parameters_and_gate_on_peer_support() {
    assert!(MESH_CAPABILITIES.contains(&crate::peer::MESH_CAP_BOARD_V2));
    for (tool, mut args, v2, writes) in [
        ("read", json!({}), false, false),
        ("read", json!({"compact":true}), true, false),
        ("channel", json!({"op":"list"}), true, false),
        (
            "channel",
            json!({"op":"create","channel":"release"}),
            true,
            true,
        ),
        ("join", json!({"alias":"worker"}), true, true),
        (
            "wait",
            json!({"epoch":"e","afterSeq":1,"filter":{"mentionsOnly":false}}),
            true,
            true,
        ),
        (
            "post",
            json!({"kind":"progress","text":"update","to":["@owner"],"clientRequestId":"key"}),
            true,
            true,
        ),
    ] {
        args["boardId"] = json!("brd_thr_owner");
        let call: BoardPeerCall =
            serde_json::from_value(json!({"tool":tool,"input":args})).unwrap();
        assert_eq!(call.requires_v2(), v2);
        assert_eq!(
            call.check_capabilities(&[MESH_CAP_BOARD.into()]),
            if v2 {
                Err(BoardPeerError::UnsupportedPeer)
            } else {
                Ok(())
            }
        );
        assert!(
            call.check_capabilities(&[
                MESH_CAP_BOARD.into(),
                crate::peer::MESH_CAP_BOARD_V2.into()
            ])
            .is_ok()
        );
        assert_eq!(call.writes(), writes);
        let (path, input) = call.into_args().unwrap();
        assert_eq!(path, format!("board.{tool}"));
        for (k, v) in args.as_object().unwrap() {
            assert_eq!(&input[k], v);
        }
    }
}
