//! Unit and integration tests for `LiveVoiceSessionHandle` and `LiveVoiceV2TransportHandle`.

use std::sync::Arc;

use goat2_mobile_transport::pen::client::OutboundWsFrame;
use serde_json::{Value, json};

use super::*;
use crate::pen_transport_ffi::{PenTransportConfig, PenTransportManager};

fn sample_started_json() -> String {
    json!({
        "sessionId": "sess-ffi-1",
        "epoch": "ep-ffi-1",
        "scopeRevision": 1,
        "acceptedFeatures": {
            "canType": true,
            "canSaveSummary": false,
            "workScopes": ["thread"],
            "playbackFeedback": true,
            "observations": []
        },
        "media": { "kind": "gemini_pcm", "format": "pcm16", "sampleRateHz": 16000 },
        "expiresAt": 1_900_000_000_000_i64
    })
    .to_string()
}

#[test]
fn handle_catalog_and_byok_validation_never_leak_plaintext_keys() {
    let handle = LiveVoiceSessionHandle::new("env-mobile-1".to_owned());
    assert_eq!(handle.schema_version(), 1);
    assert_eq!(handle.state().expect("state"), FfiLiveVoiceState::Idle);

    let cat = handle.byok_provider_catalog_json().expect("catalog");
    assert_eq!(cat.schema_version, 1);
    let cat_val: Value = serde_json::from_str(&cat.payload_json).expect("json");
    assert_eq!(cat_val["consumerOauthProxyingAllowed"], false);
    assert_eq!(cat_val["providers"].as_array().expect("providers").len(), 4);

    let secret = "sk-proj-1234567890abcdefghij";
    let valid = handle
        .validate_byok_key_json("openai".to_owned(), secret.to_owned())
        .expect("valid key");
    assert!(!valid.payload_json.contains(secret));
    let valid_val: Value = serde_json::from_str(&valid.payload_json).expect("json");
    assert_eq!(valid_val["valid"], true);
    assert_eq!(valid_val["authHeaderName"], "authorization");

    // Snapshot after key validation must NEVER contain plaintext key
    let snap = handle.snapshot_json().expect("snap");
    assert!(!snap.payload_json.contains(secret));

    // Consumer OAuth JWT rejected without echoing token
    let jwt =
        "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.signaturevalue12345";
    let err = handle
        .validate_byok_key_json("openai".to_owned(), jwt.to_owned())
        .expect_err("must reject JWT");
    assert!(matches!(err, FfiLiveVoiceError::AuthRejected { .. }));
    assert!(!err.to_string().contains(jwt));

    // Official URL guard rejects lookalike host
    assert!(
        handle
            .validate_provider_url_json("xai".to_owned(), "wss://api.x.ai/v1/realtime".to_owned())
            .is_ok()
    );
    assert!(
        handle
            .validate_provider_url_json(
                "xai".to_owned(),
                "wss://api.x.ai.evil.com/v1/realtime".to_owned(),
            )
            .is_err()
    );
}

#[test]
fn handle_drives_full_duplex_barge_in_background_teardown_and_http_parsers() {
    let handle = LiveVoiceSessionHandle::new("env-mobile-1".to_owned());

    // Route normalization & voice dictation HTTP parsers
    let norm = handle
        .build_voice_http_request_json(
            json!({ "kind": "normalize_route", "path": "/api/voice/live-v2/sessions" }).to_string(),
        )
        .expect("normalize");
    assert!(norm.payload_json.contains("/api/speech/live/v2/sessions"));

    let prewarm_resp = handle
        .parse_voice_http_response_json(
            "voice_prewarm".to_owned(),
            200,
            r#"{"ok":true,"ready":true}"#.to_owned(),
        )
        .expect("prewarm");
    assert!(prewarm_resp.payload_json.contains("\"ready\":true"));

    let transcribe_resp = handle
        .parse_voice_http_response_json(
            "voice_transcribe".to_owned(),
            200,
            r#"{"text":"  hello world  "}"#.to_owned(),
        )
        .expect("transcribe");
    assert!(transcribe_resp.payload_json.contains("\"hello world\""));

    // Connect -> Speaking -> Barge-in -> AppBackgrounded immediate mic teardown
    handle
        .dispatch_event_json(
            json!({
                "type": "begin_connect",
                "targetRef": "thread:thr_1",
                "provider": "gemini",
                "voice": "Kore"
            })
            .to_string(),
        )
        .expect("begin connect");
    handle
        .dispatch_event_json(
            json!({
                "type": "session_started",
                "started": serde_json::from_str::<Value>(&sample_started_json()).unwrap()
            })
            .to_string(),
        )
        .expect("session started");
    let conn = handle
        .dispatch_event_json(json!({ "type": "media_connected" }).to_string())
        .expect("media connected");
    assert_eq!(conn.state, FfiLiveVoiceState::Listening);

    let speak = handle
        .ingest_server_frame(
            json!({
                "v": 2,
                "sessionId": "sess-ffi-1",
                "epoch": "ep-ffi-1",
                "seq": 1,
                "scopeRevision": 1,
                "payload": {
                    "kind": "phase",
                    "turnId": "t-1",
                    "outputGeneration": "gen-1",
                    "input": "listening",
                    "output": "playing"
                }
            })
            .to_string(),
            1_000,
        )
        .expect("speaking");
    assert_eq!(speak.state, FfiLiveVoiceState::Speaking);

    let barge = handle
        .trigger_barge_in(Some("user_spoke".to_owned()))
        .expect("barge in");
    assert_eq!(barge.state, FfiLiveVoiceState::Interrupted);
    assert!(barge.payload_json.contains("cut_local_audio"));

    let bg = handle.on_app_backgrounded().expect("backgrounded");
    assert_eq!(bg.state, FfiLiveVoiceState::Ended);
    assert!(bg.payload_json.contains("teardown_microphone"));
    assert!(bg.payload_json.contains("\"micActive\":false"));
    assert!(handle.revision().expect("rev") >= 5);
}

#[test]
fn live_voice_v2_transport_handle_streams_pcm_gates_barge_in_and_flushes_controls() {
    let mgr = PenTransportManager::new(PenTransportConfig::default()).expect("manager");
    mgr.insert_test_active_slot("lv-sock-1", true);

    assert!(LiveVoiceV2TransportHandle::new(Arc::clone(&mgr), "env-1".into(), 4000).is_err());

    let handle = LiveVoiceV2TransportHandle::new(Arc::clone(&mgr), "env-1".into(), 16_000)
        .expect("transport handle");
    handle
        .attach_test_open_session("lv-sock-1", "thread:thr_1", &sample_started_json())
        .expect("attach");

    // 1. Bidirectional PCM16 uplink (chunks > 16 KiB automatically)
    let queued = handle
        .send_pcm16_uplink(vec![0x22u8; 20_000])
        .expect("uplink");
    assert_eq!(queued, 2);

    // Muted uplink drops silently (0 frames) without error.
    handle.set_muted(true).expect("mute");
    assert_eq!(
        handle.send_pcm16_uplink(vec![0x33u8; 1024]).expect("muted"),
        0
    );
    handle.set_muted(false).expect("unmute");

    // 2. Speaking phase -> downlink PCM16 passes through with outputGeneration.
    let speak = handle
        .ingest_server_frame(
            json!({
                "v": 2,
                "sessionId": "sess-ffi-1",
                "epoch": "ep-ffi-1",
                "seq": 1,
                "scopeRevision": 1,
                "payload": {
                    "kind": "phase",
                    "turnId": "t-1",
                    "outputGeneration": "gen-1",
                    "input": "listening",
                    "output": "playing"
                }
            })
            .to_string(),
            1_000,
        )
        .expect("speaking");
    assert_eq!(speak.state, FfiLiveVoiceState::Speaking);

    let chunk = handle
        .ingest_downlink_pcm16(vec![1, 2, 3, 4])
        .expect("downlink ok")
        .expect("playable chunk");
    assert_eq!(chunk.output_generation.as_deref(), Some("gen-1"));
    assert_eq!(chunk.sample_rate_hz, 16_000);
    assert_eq!(chunk.sequence, 1);

    // Odd-byte downlink PCM16 fails closed.
    assert!(handle.ingest_downlink_pcm16(vec![1, 2, 3]).is_err());

    // 3. Barge-in immediately cuts stale downlink PCM16 and sends JSON interrupt frame!
    let barge = handle
        .trigger_barge_in(Some("user_spoke".into()))
        .expect("barge-in");
    assert_eq!(barge.state, FfiLiveVoiceState::Interrupted);
    assert!(
        handle
            .ingest_downlink_pcm16(vec![5, 6, 7, 8])
            .expect("dropped cleanly")
            .is_none()
    );

    // 4. New generation lifts cut and resumes downlink PCM16.
    handle
        .ingest_server_frame(
            json!({
                "v": 2,
                "sessionId": "sess-ffi-1",
                "epoch": "ep-ffi-1",
                "seq": 2,
                "scopeRevision": 1,
                "payload": {
                    "kind": "phase",
                    "turnId": "t-2",
                    "outputGeneration": "gen-2",
                    "input": "listening",
                    "output": "playing"
                }
            })
            .to_string(),
            1_100,
        )
        .expect("gen-2 playing");
    let chunk2 = handle
        .ingest_downlink_pcm16(vec![9, 10, 11, 12])
        .expect("downlink resumed")
        .expect("playable gen-2");
    assert_eq!(chunk2.output_generation.as_deref(), Some("gen-2"));

    // 5. Typed input + end session flush JSON control frames onto Pen socket.
    handle
        .send_typed_input("Summarize the diff".into())
        .expect("typed input");
    handle
        .end_session(Some("user_end".into()))
        .expect("end session");

    let outbound = mgr.drain_test_outbound_frames("lv-sock-1");
    let binary_count = outbound
        .iter()
        .filter(|f| matches!(f, OutboundWsFrame::Binary(_)))
        .count();
    let texts: Vec<&str> = outbound
        .iter()
        .filter_map(|f| match f {
            OutboundWsFrame::Text(t) => Some(t.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(binary_count, 2);
    assert!(texts.iter().any(|t| t.contains("\"kind\":\"interrupt\"")));
    assert!(texts.iter().any(|t| t.contains("\"kind\":\"typed_input\"")));
    assert!(texts.iter().any(|t| t.contains("\"kind\":\"stop\"")));

    let stats = handle.stats().expect("stats");
    assert_eq!(stats.state, FfiLiveVoiceState::Ended);
    assert_eq!(stats.uplink_frames_sent, 2);
    assert_eq!(stats.downlink_frames_received, 2);
    assert_eq!(stats.downlink_frames_dropped_cut, 1);
    assert_eq!(stats.barge_in_count, 1);
    assert!(stats.controls_sent >= 3);
}

#[test]
fn live_voice_v2_transport_adapter_fences_open_resyncs_gaps_fails_bad_pcm_and_closes_pending() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::pen_transport_ffi::{PenCloseEvent, PenOpenOptions, PenPathKind};

    struct CountingVoiceListener {
        opens: AtomicUsize,
        events: AtomicUsize,
        closes: AtomicUsize,
    }
    impl LiveVoiceV2TransportListener for CountingVoiceListener {
        fn on_open(&self, _: PenPathKind) -> Result<(), FfiLiveVoiceListenerError> {
            self.opens.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn on_audio_downlink(
            &self,
            _: FfiLiveVoiceAudioChunk,
        ) -> Result<(), FfiLiveVoiceListenerError> {
            Ok(())
        }
        fn on_event(&self, _: FfiLiveVoiceEnvelope) -> Result<(), FfiLiveVoiceListenerError> {
            self.events.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn on_barge_in_cut(&self, _: Option<String>) -> Result<(), FfiLiveVoiceListenerError> {
            Ok(())
        }
        fn on_close(&self, _: FfiLiveVoiceTransportClose) -> Result<(), FfiLiveVoiceListenerError> {
            self.closes.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    let mgr = PenTransportManager::new(PenTransportConfig::default()).expect("manager");
    let handle =
        LiveVoiceV2TransportHandle::new(Arc::clone(&mgr), "env-1".into(), 16_000).expect("handle");
    let listener = Arc::new(CountingVoiceListener {
        opens: AtomicUsize::new(0),
        events: AtomicUsize::new(0),
        closes: AtomicUsize::new(0),
    });

    // 1. open_session rejects ws_path session_id mismatch with started_json.
    let mismatch_opts = PenOpenOptions {
        socket_id: "lv-mismatch".into(),
        generation: 1,
        node_id: "node-1".into(),
        remote_noise_pub_b64: "invalid".into(),
        local_noise_key_b64: "invalid".into(),
        local_sign_key_b64: String::new(),
        relays: vec![],
        fallback_relays: vec![],
        direct: vec![],
        service: "goat".into(),
        ws_path: "/ws/speech/live/v2/other-session".into(),
        timeout_ms: 1000,
    };
    assert!(
        handle
            .open_session(
                mismatch_opts.clone(),
                "thread:thr_1".into(),
                sample_started_json(),
                Arc::clone(&listener) as Arc<dyn LiveVoiceV2TransportListener>,
            )
            .is_err()
    );

    // 2. open_session rolls back cleanly when Pen open_socket fails.
    let rollback_opts = PenOpenOptions {
        ws_path: "/ws/speech/live/v2/sess-ffi-1".into(),
        ..mismatch_opts
    };
    assert!(
        handle
            .open_session(
                rollback_opts,
                "thread:thr_1".into(),
                sample_started_json(),
                Arc::clone(&listener) as Arc<dyn LiveVoiceV2TransportListener>,
            )
            .is_err()
    );
    assert_eq!(handle.stats().unwrap().state, FfiLiveVoiceState::Failed);

    // 3. Closing while socket is Pending (P1-2) closes the pending slot without leaking it!
    let handle_pending = LiveVoiceV2TransportHandle::new(Arc::clone(&mgr), "env-1".into(), 16_000)
        .expect("handle pending");
    mgr.insert_test_pending_speech_slot("lv-pending-1", 1);
    assert_eq!(mgr.stats().pending_opens, 1);
    handle_pending
        .attach_test_pending_session("lv-pending-1", 1, "thread:thr_1", &sample_started_json())
        .expect("attach pending");
    handle_pending
        .on_app_backgrounded()
        .expect("background while pending must succeed and close slot");
    assert_eq!(mgr.stats().pending_opens, 0);

    // 4. Adapter generation fencing on_open, sequence-gap automatic Resync flush, and fail-closed
    //    malformed downlink PCM16 error.
    let handle_live = LiveVoiceV2TransportHandle::new(Arc::clone(&mgr), "env-1".into(), 16_000)
        .expect("handle live");
    mgr.insert_test_active_slot("lv-adapter-1", true);
    handle_live
        .attach_test_open_session("lv-adapter-1", "thread:thr_1", &sample_started_json())
        .expect("attach live");
    let adapter =
        handle_live.test_adapter(Arc::clone(&listener) as Arc<dyn LiveVoiceV2TransportListener>);

    // Stale generation on_open must NOT invoke listener.
    adapter
        .on_open("lv-adapter-1".into(), 99, PenPathKind::Direct)
        .expect("stale open ignored");
    assert_eq!(listener.opens.load(Ordering::SeqCst), 0);

    // Sequence gap (seq: 5 when last_seq == 0) automatically flushes a `resync` control frame.
    adapter
        .on_text_frame(
            "lv-adapter-1".into(),
            1,
            json!({
                "v": 2,
                "sessionId": "sess-ffi-1",
                "epoch": "ep-ffi-1",
                "seq": 5,
                "scopeRevision": 1,
                "payload": {
                    "kind": "phase",
                    "turnId": "t-1",
                    "outputGeneration": "gen-1",
                    "input": "listening",
                    "output": "playing"
                }
            })
            .to_string(),
        )
        .expect("gap handled");
    let out = mgr.drain_test_outbound_frames("lv-adapter-1");
    assert!(
        out.iter()
            .any(|f| matches!(f, OutboundWsFrame::Text(t) if t.contains("\"kind\":\"resync\"")))
    );

    // Malformed odd-byte downlink PCM16 returns Err(PenListenerError::Failed) so Pen closes 1011.
    assert!(
        adapter
            .on_binary_frame("lv-adapter-1".into(), 1, vec![1, 2, 3])
            .is_err()
    );

    // 5. Stale-generation on_close fencing (R2 P1): closing gen-1 and immediately opening gen-2
    //    must suppress delayed gen-1 on_close, while local close with no newer session delivers
    //    on_close exactly once.
    let close_listener = Arc::new(CountingVoiceListener {
        opens: AtomicUsize::new(0),
        events: AtomicUsize::new(0),
        closes: AtomicUsize::new(0),
    });
    let handle_fenced =
        LiveVoiceV2TransportHandle::new(Arc::clone(&mgr), "env-1".into(), 16_000).expect("fenced");
    mgr.insert_test_active_slot("lv-gen-1", true);
    handle_fenced
        .attach_test_open_session_gen("lv-gen-1", 1, "thread:thr_1", &sample_started_json())
        .expect("attach gen1");
    let adapter1 = handle_fenced
        .test_adapter(Arc::clone(&close_listener) as Arc<dyn LiveVoiceV2TransportListener>);
    handle_fenced.end_session(None).expect("end gen1");
    // Start gen-2 before gen-1's async on_close drains.
    mgr.insert_test_active_slot("lv-gen-2", true);
    handle_fenced
        .attach_test_open_session_gen("lv-gen-2", 2, "thread:thr_1", &sample_started_json())
        .expect("attach gen2");
    adapter1
        .on_close(PenCloseEvent {
            socket_id: "lv-gen-1".into(),
            generation: 1,
            code: 1000,
            reason: "stale_gen1".into(),
            clean: true,
            refusal_reason: None,
            error: None,
        })
        .expect("stale gen1 close suppressed");
    assert_eq!(close_listener.closes.load(Ordering::SeqCst), 0);
    assert!(handle_fenced.stats().unwrap().socket_open);
    // Locally close gen-2 with no successor -> matching on_close fires once, duplicate ignored.
    let adapter2 = handle_fenced
        .test_adapter(Arc::clone(&close_listener) as Arc<dyn LiveVoiceV2TransportListener>);
    handle_fenced.end_session(None).expect("end gen2");
    adapter2
        .on_close(PenCloseEvent {
            socket_id: "lv-gen-2".into(),
            generation: 2,
            code: 1000,
            reason: "session_ended".into(),
            clean: true,
            refusal_reason: None,
            error: None,
        })
        .expect("gen2 close delivered");
    adapter2
        .on_close(PenCloseEvent {
            socket_id: "lv-gen-2".into(),
            generation: 2,
            code: 1000,
            reason: "duplicate".into(),
            clean: true,
            refusal_reason: None,
            error: None,
        })
        .expect("duplicate gen2 close suppressed");
    assert_eq!(close_listener.closes.load(Ordering::SeqCst), 1);

    // 6. Server-initiated CloseTransport in on_text_frame (R2 P2): clears socket_open and
    //    active_socket_id before invoking listener.on_event, closes the Pen socket, rejects
    //    send_control_json immediately, and allows re-entrant reconnect without InvalidTransition.
    struct ReentrantReconnectListener {
        handle: Arc<LiveVoiceV2TransportHandle>,
        events: AtomicUsize,
        send_rejected: AtomicUsize,
        reconnected: AtomicUsize,
    }
    impl LiveVoiceV2TransportListener for ReentrantReconnectListener {
        fn on_open(&self, _: PenPathKind) -> Result<(), FfiLiveVoiceListenerError> {
            Ok(())
        }
        fn on_audio_downlink(
            &self,
            _: FfiLiveVoiceAudioChunk,
        ) -> Result<(), FfiLiveVoiceListenerError> {
            Ok(())
        }
        fn on_event(&self, env: FfiLiveVoiceEnvelope) -> Result<(), FfiLiveVoiceListenerError> {
            self.events.fetch_add(1, Ordering::SeqCst);
            if env.state == FfiLiveVoiceState::Ended {
                if self
                    .handle
                    .send_control_json(r#"{"kind":"ping"}"#.into())
                    .is_err()
                {
                    self.send_rejected.fetch_add(1, Ordering::SeqCst);
                }
                // Re-entrant reconnect check: open_session must NOT fail with
                // InvalidTransition("a live voice transport socket is already open").
                let err = self
                    .handle
                    .open_session(
                        PenOpenOptions {
                            socket_id: "lv-srv-close-2".into(),
                            generation: 2,
                            node_id: "node-1".into(),
                            remote_noise_pub_b64: "invalid".into(),
                            local_noise_key_b64: "invalid".into(),
                            local_sign_key_b64: String::new(),
                            relays: vec![],
                            fallback_relays: vec![],
                            direct: vec![],
                            service: "goat".into(),
                            ws_path: "/ws/speech/live/v2/sess-ffi-1".into(),
                            timeout_ms: 1000,
                        },
                        "thread:thr_1".into(),
                        sample_started_json(),
                        Arc::new(CountingVoiceListener {
                            opens: AtomicUsize::new(0),
                            events: AtomicUsize::new(0),
                            closes: AtomicUsize::new(0),
                        }),
                    )
                    .expect_err("invalid noise key fails at Pen layer, not InvalidTransition");
                if matches!(err, FfiLiveVoiceError::ProtocolError { ref code, .. } if code == "open_failed")
                {
                    self.reconnected.fetch_add(1, Ordering::SeqCst);
                }
            }
            Ok(())
        }
        fn on_barge_in_cut(&self, _: Option<String>) -> Result<(), FfiLiveVoiceListenerError> {
            Ok(())
        }
        fn on_close(&self, _: FfiLiveVoiceTransportClose) -> Result<(), FfiLiveVoiceListenerError> {
            Ok(())
        }
    }

    let handle_srv_close =
        LiveVoiceV2TransportHandle::new(Arc::clone(&mgr), "env-1".into(), 16_000)
            .expect("srv close");
    mgr.insert_test_active_slot("lv-srv-close-1", true);
    handle_srv_close
        .attach_test_open_session_gen("lv-srv-close-1", 1, "thread:thr_1", &sample_started_json())
        .expect("attach srv close");
    let reentrant = Arc::new(ReentrantReconnectListener {
        handle: Arc::clone(&handle_srv_close),
        events: AtomicUsize::new(0),
        send_rejected: AtomicUsize::new(0),
        reconnected: AtomicUsize::new(0),
    });
    let srv_adapter = handle_srv_close
        .test_adapter(Arc::clone(&reentrant) as Arc<dyn LiveVoiceV2TransportListener>);
    srv_adapter
        .on_text_frame(
            "lv-srv-close-1".into(),
            1,
            json!({
                "v": 2,
                "sessionId": "sess-ffi-1",
                "epoch": "ep-ffi-1",
                "seq": 1,
                "scopeRevision": 1,
                "payload": {
                    "kind": "closed",
                    "code": "user_end",
                    "recoverable": false
                }
            })
            .to_string(),
        )
        .expect("server ended frame handled");
    assert_eq!(reentrant.events.load(Ordering::SeqCst), 1);
    assert_eq!(reentrant.send_rejected.load(Ordering::SeqCst), 1);
    assert_eq!(reentrant.reconnected.load(Ordering::SeqCst), 1);
    let close_frames = mgr.drain_test_outbound_frames("lv-srv-close-1");
    assert!(
        close_frames
            .iter()
            .any(|f| matches!(f, OutboundWsFrame::Close { code: 1000, .. }))
    );
}
