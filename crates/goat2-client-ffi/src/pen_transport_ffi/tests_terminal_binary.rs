//! Red-first tests for PR #6884 parity: `terminal_ws.binary/1` (T1) negotiation,
//! Z1+T1 combined negotiation, SchemaBinary mutual exclusion, fail-closed unnegotiated/malformed
//! T1 close codes, legacy JSON fallback, and `send_terminal_input` in `pen_transport_ffi`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_client_core::domains::terminal::TERMINAL_WS_BINARY_CAP;
use goat2_mobile_transport::pen::client::{
    InboundBinaryOutcome, PassThroughBinaryProcessor, SocketNegotiationState, ZstdGrantMode,
};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message as WsMessage;

use super::lifecycle::run_active_ws_session;
use super::terminal_binary::{
    TerminalBinaryNegotiation, decode_inbound_binary_frame, observe_socket_text_grant,
    record_transport_capabilities_offer,
};
use super::*;

#[test]
fn t1_ffi_free_functions_round_trip_and_decode_legacy_json_fallback() {
    let raw = b"\x1b[32mhello \xed\x95\x9c\xea\xb8\x80\xff\xfe".to_vec();
    let encoded = pen_encode_terminal_binary_frame(
        "sub-t1".into(),
        "term-1".into(),
        4,
        512,
        true,
        false,
        raw.clone(),
    )
    .expect("encode T1");
    assert!(pen_is_terminal_binary_frame(encoded.clone()));

    let decoded = pen_decode_terminal_binary_frame(encoded).expect("decode T1");
    assert_eq!(decoded.sub_id, "sub-t1");
    assert_eq!(decoded.terminal_id, "term-1");
    assert_eq!(decoded.epoch, 4);
    assert_eq!(decoded.position, 512);
    assert!(decoded.gap);
    assert!(!decoded.reset);
    assert_eq!(decoded.data, raw);

    // Clean fallback when host sends legacy JSON terminal_output.
    let legacy_json = json!({
        "type": "terminal_output",
        "subId": "sub-old",
        "terminalId": "term-1",
        "cursor": { "epoch": 4, "position": 600 },
        "data": "fallback line\n",
        "reset": true
    })
    .to_string();
    let fallback = pen_decode_terminal_output_json_fallback(legacy_json).expect("fallback decode");
    assert_eq!(fallback.sub_id, "sub-old");
    assert_eq!(fallback.position, 600);
    assert!(fallback.reset);
    assert_eq!(fallback.data, b"fallback line\n");

    // Client-to-host input frame encodes as canonical JSON ClientFrame::TerminalInput.
    let input = pen_encode_terminal_input_frame(
        "term-1".into(),
        "pwd\n".into(),
        Some("thr-1".into()),
        Some("node-1".into()),
        Some("Mac Studio".into()),
    )
    .expect("encode terminal_input");
    let v: Value = serde_json::from_str(&input).unwrap();
    assert_eq!(v["type"], "terminal_input");
    assert_eq!(v["terminalId"], "term-1");
    assert_eq!(v["data"], "pwd\n");
    assert_eq!(v["machine"]["nodeId"], "node-1");
    assert_eq!(v["machine"]["name"], "Mac Studio");
}

#[test]
fn offer_transport_capabilities_and_send_terminal_input_emit_expected_wire_frames() {
    let mgr = PenTransportManager::new(PenTransportConfig::default()).expect("manager");
    mgr.insert_test_active_slot("sock-t1", false);

    // Combined Z1 + T1 offer goes out in a SINGLE transport_negotiate frame.
    mgr.offer_transport_capabilities("sock-t1".into(), "req-comb-1".into(), true, false, true)
        .expect("combined offer");

    // Second offer on the same socket is rejected.
    assert!(matches!(
        mgr.offer_terminal_binary("sock-t1".into(), "req-comb-2".into()),
        Err(PenTransportError::InvalidArgument { .. })
    ));

    // send_terminal_input queues canonical JSON ClientFrame::TerminalInput (never binary T1).
    mgr.send_terminal_input(
        "sock-t1".into(),
        "term-42".into(),
        "echo hi\n".into(),
        None,
        None,
        None,
    )
    .expect("send_terminal_input");

    let outbound = mgr.drain_test_outbound_text("sock-t1");
    assert_eq!(outbound.len(), 2);
    let offer: Value = serde_json::from_str(&outbound[0]).unwrap();
    assert_eq!(offer["type"], "transport_negotiate");
    assert_eq!(offer["reqId"], "req-comb-1");
    let caps: Vec<&str> = offer["offer"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(caps.contains(&"client_ws.zstd/1"));
    assert!(caps.contains(&TERMINAL_WS_BINARY_CAP));

    let input: Value = serde_json::from_str(&outbound[1]).unwrap();
    assert_eq!(input["type"], "terminal_input");
    assert_eq!(input["terminalId"], "term-42");
    assert_eq!(input["data"], "echo hi\n");
}

#[derive(Default)]
struct CaptureListener {
    texts: Mutex<Vec<String>>,
    binaries: Mutex<Vec<Vec<u8>>>,
    closes: Mutex<Vec<PenCloseEvent>>,
}

impl PenSocketListener for CaptureListener {
    fn on_open(&self, _: String, _: u64, _: PenPathKind) -> Result<(), PenListenerError> {
        Ok(())
    }
    fn on_text_frame(&self, _: String, _: u64, text: String) -> Result<(), PenListenerError> {
        self.texts.lock().unwrap().push(text);
        Ok(())
    }
    fn on_binary_frame(&self, _: String, _: u64, data: Vec<u8>) -> Result<(), PenListenerError> {
        self.binaries.lock().unwrap().push(data);
        Ok(())
    }
    fn on_close(&self, event: PenCloseEvent) -> Result<(), PenListenerError> {
        self.closes.lock().unwrap().push(event);
        Ok(())
    }
}

#[test]
fn active_ws_session_negotiates_z1_and_t1_and_falls_back_or_rejects_fail_closed() {
    use crate::zstd_bridge::{ClientWsZstdMode, encode_z1_envelope};

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    rt.block_on(async {
        // --- Case 1: Combined Z1 + T1 grant delivers BOTH Z1 text and T1 binary frames! ---
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let t1_bytes = pen_encode_terminal_binary_frame(
            "sub-1".into(),
            "term-1".into(),
            2,
            99,
            false,
            false,
            b"raw-\xed\x95\x9c-\xff".to_vec(),
        )
        .unwrap();
        let z1_text = r#"{"type":"ping","seq":1,"payload":"hello hello hello hello hello"}"#;
        let z1_bytes = encode_z1_envelope(z1_text, ClientWsZstdMode::Raw).unwrap();
        let t1_for_srv = t1_bytes.clone();
        let z1_for_srv = z1_bytes.clone();

        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let offer_msg = ws.next().await.unwrap().unwrap();
            let offer: Value = serde_json::from_str(&offer_msg.into_text().unwrap()).unwrap();
            let req_id = offer["reqId"].as_str().unwrap().to_owned();
            // Host grants Z1 raw + terminal_ws.binary/1!
            let reply = json!({
                "type": "transport_negotiated",
                "reqId": req_id,
                "granted": ["client_ws.zstd/1", TERMINAL_WS_BINARY_CAP],
            });
            ws.send(WsMessage::Text(reply.to_string().into()))
                .await
                .unwrap();
            ws.send(WsMessage::Binary(z1_for_srv.into())).await.unwrap();
            ws.send(WsMessage::Binary(t1_for_srv.into())).await.unwrap();
            ws.send(WsMessage::Close(None)).await.unwrap();
        });

        let (client_ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}"))
            .await
            .unwrap();
        let mgr = PenTransportManager::new(PenTransportConfig::default()).unwrap();
        let cap = Arc::new(CaptureListener::default());
        let slot = mgr.insert_test_active_slot_with_listener("ws-z1-t1", false, cap.clone());
        mgr.offer_transport_capabilities("ws-z1-t1".into(), "r-1".into(), true, false, true)
            .unwrap();

        let inner = mgr.debug_inner();
        tokio::time::timeout(
            Duration::from_secs(5),
            run_active_ws_session(inner, slot, client_ws, None),
        )
        .await
        .expect("session completes");
        server.await.unwrap();

        let texts = cap.texts.lock().unwrap().clone();
        assert!(
            texts.iter().any(|t| t == z1_text),
            "Z1 frame decoded: {texts:?}"
        );
        let bins = cap.binaries.lock().unwrap().clone();
        assert_eq!(bins, vec![t1_bytes.clone()]);

        // --- Case 2: Host does NOT grant T1 -> clean fallback to JSON + unnegotiated T1 fails closed 1003 ---
        let listener2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr2 = listener2.local_addr().unwrap();
        let t1_for_srv2 = t1_bytes.clone();
        let server2 = tokio::spawn(async move {
            let (tcp, _) = listener2.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let offer_msg = ws.next().await.unwrap().unwrap();
            let offer: Value = serde_json::from_str(&offer_msg.into_text().unwrap()).unwrap();
            let req_id = offer["reqId"].as_str().unwrap().to_owned();
            // Older host grants empty [].
            let reply = json!({
                "type": "transport_negotiated",
                "reqId": req_id,
                "granted": [],
            });
            ws.send(WsMessage::Text(reply.to_string().into()))
                .await
                .unwrap();
            // Legacy JSON terminal_output arrives fine.
            let legacy = json!({
                "type": "terminal_output",
                "subId": "sub-1",
                "terminalId": "term-1",
                "cursor": { "epoch": 1, "position": 5 },
                "data": "hello"
            });
            ws.send(WsMessage::Text(legacy.to_string().into()))
                .await
                .unwrap();
            // Rogue unnegotiated T1 frame must trigger fail-closed 1003!
            ws.send(WsMessage::Binary(t1_for_srv2.into()))
                .await
                .unwrap();
            let _ = ws.next().await;
        });

        let (client_ws2, _) = tokio_tungstenite::connect_async(format!("ws://{addr2}"))
            .await
            .unwrap();
        let cap2 = Arc::new(CaptureListener::default());
        let slot2 = mgr.insert_test_active_slot_with_listener("ws-fallback", false, cap2.clone());
        mgr.offer_terminal_binary("ws-fallback".into(), "r-2".into())
            .unwrap();
        let inner2 = mgr.debug_inner();
        tokio::time::timeout(
            Duration::from_secs(5),
            run_active_ws_session(inner2, slot2, client_ws2, None),
        )
        .await
        .expect("fallback session completes");
        server2.await.unwrap();

        let texts2 = cap2.texts.lock().unwrap().clone();
        assert!(
            texts2.iter().any(|t| t.contains("\"terminal_output\"")),
            "legacy JSON terminal_output delivered: {texts2:?}"
        );
        assert!(cap2.binaries.lock().unwrap().is_empty());
        let closes2 = cap2.closes.lock().unwrap().clone();
        assert_eq!(closes2.len(), 1);
        assert_eq!(closes2[0].code, 1003);
    });
}

#[test]
fn terminal_binary_grant_enforces_schema_binary_mutual_exclusion_and_malformed_close_codes() {
    // 1. Combined offer with SchemaBinary + T1: if a buggy host grants BOTH, fail closed atomically!
    let mut neg = SocketNegotiationState::default();
    let mut term = TerminalBinaryNegotiation::default();
    let _ = record_transport_capabilities_offer(
        &mut neg,
        &mut term,
        "r-sb".into(),
        false,
        true,
        true,
        false,
    )
    .unwrap();
    observe_socket_text_grant(
        &mut neg,
        &mut term,
        &json!({
            "type": "transport_negotiated",
            "reqId": "r-sb",
            "granted": [
                "codec/schema-binary-v1",
                "flow/credit-window-v1",
                TERMINAL_WS_BINARY_CAP
            ]
        })
        .to_string(),
    );
    assert!(!neg.schema_binary_granted());
    assert!(!term.is_granted());

    // 2. Host grants SchemaBinary only -> SchemaBinary active, T1 inactive (clean mutual exclusion).
    let mut neg2 = SocketNegotiationState::default();
    let mut term2 = TerminalBinaryNegotiation::default();
    let _ = record_transport_capabilities_offer(
        &mut neg2,
        &mut term2,
        "r-sb2".into(),
        false,
        true,
        true,
        false,
    )
    .unwrap();
    observe_socket_text_grant(
        &mut neg2,
        &mut term2,
        &json!({
            "type": "transport_negotiated",
            "reqId": "r-sb2",
            "granted": ["codec/schema-binary-v1", "flow/credit-window-v1"]
        })
        .to_string(),
    );
    assert!(neg2.schema_binary_granted());
    assert!(!term2.is_granted());

    // 3. Valid T1 grant: malformed T1 -> 1002 / 1007, unknown magic -> 1002, unnegotiated Z1 -> 1003.
    let mut neg3 = SocketNegotiationState::default();
    let mut term3 = TerminalBinaryNegotiation::default();
    let _ = record_transport_capabilities_offer(
        &mut neg3,
        &mut term3,
        "r-t1".into(),
        false,
        false,
        true,
        false,
    )
    .unwrap();
    observe_socket_text_grant(
        &mut neg3,
        &mut term3,
        &json!({
            "type": "transport_negotiated",
            "reqId": "r-t1",
            "granted": [TERMINAL_WS_BINARY_CAP]
        })
        .to_string(),
    );
    assert!(term3.is_granted());
    assert_eq!(neg3.zstd_mode(), ZstdGrantMode::Off);

    // Truncated T1 -> 1002
    let (out, _) = decode_inbound_binary_frame(
        &mut neg3,
        &term3,
        "s",
        false,
        false,
        b"T1\x01\x00short",
        &PassThroughBinaryProcessor,
    );
    assert!(matches!(
        out,
        InboundBinaryOutcome::Reject {
            close_code: 1002,
            ..
        }
    ));

    // Bad UTF-8 in sub_id -> 1007
    let mut bad_utf8 = pen_encode_terminal_binary_frame(
        "s".into(),
        "t".into(),
        1,
        1,
        false,
        false,
        b"ok".to_vec(),
    )
    .unwrap();
    bad_utf8[28] = 0xff;
    let (out_utf8, _) = decode_inbound_binary_frame(
        &mut neg3,
        &term3,
        "s",
        false,
        false,
        &bad_utf8,
        &PassThroughBinaryProcessor,
    );
    assert!(matches!(
        out_utf8,
        InboundBinaryOutcome::Reject {
            close_code: 1007,
            ..
        }
    ));

    // Unknown magic while T1 is granted -> 1002
    let (out_unk, _) = decode_inbound_binary_frame(
        &mut neg3,
        &term3,
        "s",
        false,
        false,
        b"XX1234",
        &PassThroughBinaryProcessor,
    );
    assert!(matches!(
        out_unk,
        InboundBinaryOutcome::Reject {
            close_code: 1002,
            ..
        }
    ));

    // Unnegotiated Z1 while only T1 is granted -> 1003
    let (out_z1, _) = decode_inbound_binary_frame(
        &mut neg3,
        &term3,
        "s",
        false,
        false,
        b"Z1\x00\x00test",
        &PassThroughBinaryProcessor,
    );
    assert!(matches!(
        out_z1,
        InboundBinaryOutcome::Reject {
            close_code: 1003,
            ..
        }
    ));
}

#[test]
fn cgate_r1_regressions_in_flight_offer_rejection_half_sb_atomicity_and_settled_latch() {
    // P1 #1: T1 offer while a Z1/SchemaBinary offer is already in flight MUST be rejected so
    // the first offer's reply is never shadowed.
    let mgr = PenTransportManager::new(PenTransportConfig::default()).unwrap();
    mgr.insert_test_active_slot("sock-inflight-z1", false);
    mgr.offer_client_ws_zstd("sock-inflight-z1".into(), "r-z1".into(), false)
        .unwrap();
    assert!(matches!(
        mgr.offer_terminal_binary("sock-inflight-z1".into(), "r-t1".into()),
        Err(PenTransportError::InvalidArgument { .. })
    ));

    mgr.insert_test_active_slot("sock-inflight-sb", false);
    mgr.offer_schema_binary("sock-inflight-sb".into(), "r-sb".into())
        .unwrap();
    assert!(matches!(
        mgr.offer_terminal_binary("sock-inflight-sb".into(), "r-t1".into()),
        Err(PenTransportError::InvalidArgument { .. })
    ));

    // P1 #2: Half-SchemaBinary combined grant or duplicate tokens MUST fail closed atomically
    // without partially activating T1.
    let mut neg_half = SocketNegotiationState::default();
    let mut term_half = TerminalBinaryNegotiation::default();
    let _ = record_transport_capabilities_offer(
        &mut neg_half,
        &mut term_half,
        "r-half".into(),
        false,
        true,
        true,
        false,
    )
    .unwrap();
    observe_socket_text_grant(
        &mut neg_half,
        &mut term_half,
        &json!({
            "type": "transport_negotiated",
            "reqId": "r-half",
            "granted": ["codec/schema-binary-v1", TERMINAL_WS_BINARY_CAP]
        })
        .to_string(),
    );
    assert!(!neg_half.schema_binary_granted());
    assert!(!term_half.is_granted());

    // Duplicate token in grant also rejected atomically.
    let mut neg_dup = SocketNegotiationState::default();
    let mut term_dup = TerminalBinaryNegotiation::default();
    let _ = record_transport_capabilities_offer(
        &mut neg_dup,
        &mut term_dup,
        "r-dup".into(),
        false,
        false,
        true,
        false,
    )
    .unwrap();
    observe_socket_text_grant(
        &mut neg_dup,
        &mut term_dup,
        &json!({
            "type": "transport_negotiated",
            "reqId": "r-dup",
            "granted": [TERMINAL_WS_BINARY_CAP, TERMINAL_WS_BINARY_CAP]
        })
        .to_string(),
    );
    assert!(!term_dup.is_granted());

    // P1 #3: After a matched error/rejected reply on a SchemaBinary+T1 offer, `term` latches
    // settled and `neg` is reset so no second offer can ever leak stale `offered_caps`.
    assert!(matches!(
        record_transport_capabilities_offer(
            &mut neg_half,
            &mut term_half,
            "r-second".into(),
            true,
            false,
            false,
            false
        ),
        Err(PenTransportError::InvalidArgument { .. })
    ));
}
