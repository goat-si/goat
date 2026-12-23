//! Unit tests for `pen_transport_ffi` (migrated verbatim from the monolithic module).

use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_mobile_transport::pen::client::{
    BoundedOutboundQueue, InboundBinaryOutcome, InboundBinaryProcessor, OutboundWsFrame,
    SocketNegotiationState, ZstdGrantMode,
};
use goat2_mobile_transport::pen::failback::{REDIAL_CLOSE_CODE, REDIAL_REASON};
use tokio::sync::{Notify, watch};

use crate::error::redact_error_message;

use super::callback_dispatch::{CallbackOrderGate, FrameDelivery, deliver_frame_with_gate};
use super::lifecycle::{finish_socket_once, redial_on_move, wait_watch_true};
use super::manager::{ManagerInner, SlotPhase, SocketSlot};
use super::terminal_binary::TerminalBinaryNegotiation;
use super::*;

#[test]
fn speech_routes_are_read_as_go_reads_the_request_path() {
    for (path, speech) in [
        ("/ws/speech/abc", true),
        ("/ws/speech/live/v2/s1?ticket=x", true),
        ("/ws/%73peech/abc", true),
        ("/ws/speech", false),
        ("/ws?/ws/speech/x", false),
        ("/ws#/ws/speech/x", false),
        ("/ws/speech%2", false),
        ("/ws/other", false),
    ] {
        assert_eq!(is_speech_route(path), speech, "{path}");
    }
}

#[test]
fn z1_frames_decode_only_under_their_grant() {
    use crate::zstd_bridge::{ClientWsZstdMode, encode_z1_envelope};
    let text = r#"{"type":"x","payload":"hello hello hello hello hello hello hello hello hello"}"#;
    let frame = encode_z1_envelope(text, ClientWsZstdMode::Dict).unwrap();
    assert_eq!(
        Z1Processor.process("s", ZstdGrantMode::Dict, &frame),
        InboundBinaryOutcome::DecodedText(text.into())
    );
    // A dictionary frame on a socket granted raw only is the host's 1003 (checked before the payload).
    let mut dict = frame.clone();
    dict[2] = crate::zstd_bridge::Z1_TAG_ZSTD_DICT;
    let refused = Z1Processor.process("s", ZstdGrantMode::Raw, &dict);
    assert!(
        matches!(
            refused,
            InboundBinaryOutcome::Reject {
                close_code: 1003,
                ..
            }
        ),
        "{refused:?}"
    );
    let mut bad = frame.clone();
    bad[3] = 0xff;
    assert!(matches!(
        Z1Processor.process("s", ZstdGrantMode::Dict, &bad),
        InboundBinaryOutcome::Reject {
            close_code: 1002,
            ..
        }
    ));
}

#[test]
fn poisoned_transport_rejects_new_work_but_can_shutdown() {
    let manager = PenTransportManager::new(PenTransportConfig::default()).expect("manager");
    let _ = std::panic::catch_unwind(AssertUnwindSafe(|| {
        let _guard = manager.inner.state.lock().expect("manager lock");
        panic!("poison the manager");
    }));
    assert!(matches!(
        manager.inner.ensure_runtime_handle(),
        Err(PenTransportError::Poisoned)
    ));
    assert!(matches!(
        manager.send_text("missing".into(), "test".into()),
        Err(PenTransportError::Poisoned)
    ));
    manager.shutdown();
    assert!(manager.stats().shutdown);
}

/// Records the close events of one slot.
struct Closes(Mutex<Vec<(u16, String)>>);

impl PenSocketListener for Closes {
    fn on_open(&self, _: String, _: u64, _: PenPathKind) -> Result<(), PenListenerError> {
        Ok(())
    }
    fn on_text_frame(&self, _: String, _: u64, _: String) -> Result<(), PenListenerError> {
        Ok(())
    }
    fn on_binary_frame(&self, _: String, _: u64, _: Vec<u8>) -> Result<(), PenListenerError> {
        Ok(())
    }
    fn on_close(&self, event: PenCloseEvent) -> Result<(), PenListenerError> {
        self.0.lock().unwrap().push((event.code, event.reason));
        Ok(())
    }
}

fn active_slot(inner: &Arc<ManagerInner>, id: &str) -> (Arc<SocketSlot>, Arc<Closes>) {
    let closes = Arc::new(Closes(Mutex::new(Vec::new())));
    let (cancel_tx, cancel_rx) = watch::channel(false);
    let (redial_tx, redial_rx) = watch::channel(false);
    let slot = Arc::new(SocketSlot {
        socket_id: id.into(),
        generation: 1,
        is_speech: false,
        is_device_stream: false,
        listener: Arc::clone(&closes) as Arc<dyn PenSocketListener>,
        phase: Mutex::new(SlotPhase::Active),
        path_kind: Mutex::new(PenPathKind::Relay),
        callback_gate: Mutex::new(CallbackOrderGate::default()),
        closed: AtomicBool::new(false),
        cancel: Arc::new(Notify::new()),
        canceled_flag: Arc::new(AtomicBool::new(false)),
        cancel_tx,
        cancel_rx,
        outbound: Arc::new(BoundedOutboundQueue::new()),
        outbound_write_lock: Mutex::new(()),
        negotiation: Arc::new(Mutex::new(SocketNegotiationState::default())),
        terminal_binary: Mutex::new(TerminalBinaryNegotiation::default()),
        inbound: Arc::default(),
        relay: Mutex::new(None),
        redial_tx,
        redial_rx,
        terminal: Mutex::new(None),
    });
    let mut st = inner.state.lock().unwrap();
    st.slots.insert(id.into(), Arc::clone(&slot));
    st.active_sockets += 1;
    (slot, closes)
}

fn inner() -> Arc<ManagerInner> {
    Arc::new(ManagerInner::build(
        PenTransportConfig::default(),
        None,
        None,
    ))
}

#[test]
fn a_failback_move_wins_over_every_later_finish() {
    let inner = inner();
    for (code, reason) in [
        (1000u16, "app close"),
        (1001, "transport shutdown"),
        (1006, "reader saw EOF"),
    ] {
        let (slot, closes) = active_slot(&inner, "m");
        assert!(redial_on_move(&slot)(), "the move takes a live socket");
        finish_socket_once(&inner, &slot, code, reason.into(), true, None, None);
        assert_eq!(
            *closes.0.lock().unwrap(),
            vec![(REDIAL_CLOSE_CODE, REDIAL_REASON.to_owned())],
            "a {reason} after the move reports the move"
        );
    }
}

#[test]
fn an_earlier_end_or_close_wins_over_a_failback_move() {
    let inner = inner();
    // The socket already finished.
    let (slot, closes) = active_slot(&inner, "a");
    finish_socket_once(&inner, &slot, 1000, "app close".into(), true, None, None);
    assert!(
        !redial_on_move(&slot)(),
        "a finished socket refuses the move"
    );
    assert_eq!(
        *closes.0.lock().unwrap(),
        vec![(1000, "app close".to_owned())]
    );
    // The app's close is queued, the writer has not sent it yet.
    let (slot, closes) = active_slot(&inner, "b");
    slot.outbound
        .try_push(OutboundWsFrame::Close {
            code: 1000,
            reason: "bye".into(),
        })
        .unwrap();
    assert!(
        !redial_on_move(&slot)(),
        "a closing socket refuses the move"
    );
    finish_socket_once(&inner, &slot, 1000, "bye".into(), true, None, None);
    assert_eq!(*closes.0.lock().unwrap(), vec![(1000, "bye".to_owned())]);
    // A socket id reused by a new socket is never touched by the old socket's move.
    let (old, _) = active_slot(&inner, "c");
    let mv = redial_on_move(&old);
    finish_socket_once(&inner, &old, 1000, String::new(), true, None, None);
    drop(old);
    let (fresh, fresh_closes) = active_slot(&inner, "c");
    assert!(!mv(), "the old socket's move found no socket");
    assert!(fresh.terminal.lock().unwrap().is_none());
    assert!(fresh_closes.0.lock().unwrap().is_empty());
}

#[test]
fn open_socket_honors_configured_cap_above_16_for_20_machine_fleet() {
    // Hold accepted TCP sockets open without responding so all 24 opens stay pending
    // simultaneously (proving the old hardcoded 16-socket ceiling is removed).
    let listener_sock = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener_sock.local_addr().expect("local addr");
    let stop_accept = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop_accept);
    let accept_thread = std::thread::spawn(move || {
        let mut held = Vec::new();
        let _ = listener_sock.set_nonblocking(true);
        while !stop_flag.load(Ordering::Acquire) {
            if let Ok((stream, _)) = listener_sock.accept() {
                held.push(stream);
            } else {
                // discipline-allow: test-fixed-sleep non-blocking accept poll on local loopback listener
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        drop(held);
    });

    let mgr = PenTransportManager::new(PenTransportConfig {
        channel: PenChannel::Release,
        pq_mode: PenPqMode::Prefer,
        enforce_socket_cap: true,
        max_active_sockets: 32,
        max_pending_opens: 32,
        allow_loopback_direct: true,
        enforce_relay_allowlist: false,
        direct_hints_path: None,
    })
    .expect("manager with 32 socket cap");

    let keys = pen_new_identity().expect("keys");
    let remote = pen_new_identity().expect("remote");
    for i in 0..24 {
        let listener = Arc::new(Closes(Mutex::new(Vec::new())));
        let opts = PenOpenOptions {
            socket_id: format!("fleet-sock-{i}"),
            generation: 1,
            node_id: remote.node_id.clone(),
            remote_noise_pub_b64: remote.noise_pub_b64.clone(),
            local_noise_key_b64: keys.noise_key_b64.clone(),
            local_sign_key_b64: keys.sign_key_b64.clone(),
            relays: vec![format!("http://{addr}")],
            fallback_relays: Vec::new(),
            direct: Vec::new(),
            service: "goat2".into(),
            ws_path: "/ws".into(),
            timeout_ms: 10_000,
        };
        mgr.open_socket(opts, listener)
            .unwrap_or_else(|e| panic!("socket #{i} should succeed under 32 cap: {e:?}"));
    }
    let st = mgr.stats();
    assert_eq!(
        st.pending_opens, 24,
        "all 24 fleet sockets must be open/pending simultaneously"
    );
    mgr.shutdown();
    stop_accept.store(true, Ordering::Release);
    let _ = accept_thread.join();
}

#[test]
fn default_pen_transport_caps_support_64_machines_without_cap_exceeded() {
    let cfg = default_pen_transport_config();
    assert_eq!(cfg.direct_hints_path, None);
    assert!(
        cfg.max_active_sockets >= 64 && cfg.max_active_sockets <= MAX_CONFIG_SOCKETS,
        "default max_active_sockets ({}) must be in 64..={MAX_CONFIG_SOCKETS}",
        cfg.max_active_sockets
    );
    assert!(
        cfg.max_pending_opens >= 64 && cfg.max_pending_opens <= MAX_CONFIG_SOCKETS,
        "default max_pending_opens ({}) must be in 64..={MAX_CONFIG_SOCKETS}",
        cfg.max_pending_opens
    );

    // Bounds and direct_hints_path validation negatives.
    for bad in [
        PenTransportConfig {
            max_active_sockets: 0,
            ..default_pen_transport_config()
        },
        PenTransportConfig {
            max_active_sockets: MAX_CONFIG_SOCKETS + 1,
            ..default_pen_transport_config()
        },
        PenTransportConfig {
            max_pending_opens: 0,
            ..default_pen_transport_config()
        },
        PenTransportConfig {
            max_pending_opens: MAX_CONFIG_SOCKETS + 1,
            ..default_pen_transport_config()
        },
        PenTransportConfig {
            direct_hints_path: Some("   ".into()),
            ..default_pen_transport_config()
        },
    ] {
        assert!(
            matches!(
                PenTransportManager::new(bad),
                Err(PenTransportError::InvalidArgument { .. })
            ),
            "out-of-bounds caps and empty direct_hints_path must be rejected"
        );
    }

    let listener_sock = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener_sock.local_addr().expect("local addr");
    let stop_accept = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop_accept);
    let accept_thread = std::thread::spawn(move || {
        let mut held = Vec::new();
        while !stop_flag.load(Ordering::Acquire) {
            match listener_sock.accept() {
                Ok((stream, _)) => held.push(stream),
                Err(_) => break,
            }
        }
        drop(held);
    });

    let mut test_cfg = default_pen_transport_config();
    test_cfg.allow_loopback_direct = true;
    test_cfg.enforce_relay_allowlist = false;
    let mgr = PenTransportManager::new(test_cfg).expect("manager with default caps");

    let keys = pen_new_identity().expect("keys");
    let remote = pen_new_identity().expect("remote");
    for i in 0..24 {
        let listener = Arc::new(Closes(Mutex::new(Vec::new())));
        let opts = PenOpenOptions {
            socket_id: format!("default-fleet-sock-{i}"),
            generation: 1,
            node_id: remote.node_id.clone(),
            remote_noise_pub_b64: remote.noise_pub_b64.clone(),
            local_noise_key_b64: keys.noise_key_b64.clone(),
            local_sign_key_b64: keys.sign_key_b64.clone(),
            relays: vec![format!("http://{addr}")],
            fallback_relays: Vec::new(),
            direct: Vec::new(),
            service: "goat2".into(),
            ws_path: "/ws".into(),
            timeout_ms: 10_000,
        };
        mgr.open_socket(opts, listener)
            .unwrap_or_else(|e| panic!("socket #{i} should succeed under default caps: {e:?}"));
    }
    let st = mgr.stats();
    assert_eq!(
        st.pending_opens, 24,
        "all 24 fleet sockets must stay open/pending simultaneously under default caps"
    );
    mgr.shutdown();
    stop_accept.store(true, Ordering::Release);
    let _ = std::net::TcpStream::connect(addr);
    let _ = accept_thread.join();
}

#[test]
fn debug_and_listener_errors_redact_private_keys_and_secrets() {
    let keys = pen_new_identity().expect("keys");
    let keys_dbg = format!("{keys:?}");
    assert!(
        !keys_dbg.contains(&keys.noise_key_b64),
        "PenIdentityKeys Debug leaked noise_key_b64: {keys_dbg}"
    );
    assert!(
        !keys_dbg.contains(&keys.sign_key_b64),
        "PenIdentityKeys Debug leaked sign_key_b64: {keys_dbg}"
    );

    let opts = PenOpenOptions {
        socket_id: "s1".into(),
        generation: 1,
        node_id: keys.node_id.clone(),
        remote_noise_pub_b64: keys.noise_pub_b64.clone(),
        local_noise_key_b64: keys.noise_key_b64.clone(),
        local_sign_key_b64: keys.sign_key_b64.clone(),
        relays: vec!["https://relay.example/?token=RELAY_SECRET_999".into()],
        fallback_relays: Vec::new(),
        direct: Vec::new(),
        service: "goat2".into(),
        ws_path: "/ws?ticket=TICKET_SECRET_888".into(),
        timeout_ms: 1_000,
    };
    let opts_dbg = format!("{opts:?}");
    assert!(
        !opts_dbg.contains(&keys.noise_key_b64),
        "PenOpenOptions Debug leaked local_noise_key_b64: {opts_dbg}"
    );
    assert!(
        !opts_dbg.contains(&keys.sign_key_b64),
        "PenOpenOptions Debug leaked local_sign_key_b64: {opts_dbg}"
    );
    assert!(
        !opts_dbg.contains("TICKET_SECRET_888"),
        "PenOpenOptions Debug leaked ws_path query ticket: {opts_dbg}"
    );

    let unexpected = PenListenerError::from(uniffi::UnexpectedUniFFICallbackError::new(
        "foreign crash Bearer SECRET_JWT_123 pair_code=654321",
    ));
    assert!(!unexpected.to_string().contains("SECRET_JWT_123"));
    assert!(!unexpected.to_string().contains("654321"));

    let listener_err = crate::listener::ListenerError::from(
        uniffi::UnexpectedUniFFICallbackError::new("foreign crash goat_at_SECRET_ACCESS_777"),
    );
    assert!(
        !listener_err
            .to_string()
            .contains("goat_at_SECRET_ACCESS_777")
    );

    let samples = [
        (
            "dial failed https://alice:SUPERPASS@relay.example/ws?ticket=TICKET99&code=PAIR123",
            &["SUPERPASS", "TICKET99", "PAIR123"][..],
        ),
        (
            "Authorization: Bearer SECRET_BEARER_TOKEN_42; pair_code=654321 pairCode=998877",
            &["SECRET_BEARER_TOKEN_42", "654321", "998877"][..],
        ),
        (
            "failed with goat_at_LIVE_ACCESS_111 goat_rt_LIVE_REFRESH_222 and eyJhbGciOiJFUzI1NiJ9.eyJzdWIiOiIxMjM0NSJ9.SIG_SECRET_XYZ",
            &["LIVE_ACCESS_111", "LIVE_REFRESH_222", "SIG_SECRET_XYZ"][..],
        ),
        (
            "DPoP PROOF_SECRET_555 noiseKey=NOISE_KEY_SECRET_666 invite_secret=INVITE_777",
            &["PROOF_SECRET_555", "NOISE_KEY_SECRET_666", "INVITE_777"][..],
        ),
        ("Authorization: Bearer\tTAB_SECRET_1", &["TAB_SECRET_1"][..]),
        (
            "Cookie: a=1; session=SECOND_COOKIE_SECRET_2\nnext=ok",
            &["SECOND_COOKIE_SECRET_2"][..],
        ),
        (
            "login failed password=\"my secret pass 3\" reason=bad",
            &["my secret pass 3", "pass 3"][..],
        ),
        (
            "bad jwt eyJhbGciOiJFUzI1NiJ9.eyJzdWIiOiIxMjM0NSJ9.JWT_DOT_SECRET_4.",
            &["JWT_DOT_SECRET_4"][..],
        ),
        (
            "bad key noise_key_b64=NOISE_B64_SECRET_5 sign_key_b64=SIGN_B64_SECRET_6",
            &["NOISE_B64_SECRET_5", "SIGN_B64_SECRET_6"][..],
        ),
        (
            "Cookie: a=\"1\"; b=\"QUOTED_COOKIE_SECRET_7\"\r\nnext=ok",
            &["QUOTED_COOKIE_SECRET_7"][..],
        ),
        (
            "Set-Cookie: sid=\"SET_COOKIE_SECRET_8\"; Path=/; HttpOnly",
            &["SET_COOKIE_SECRET_8"][..],
        ),
        (
            "err localSignKeyB64=LSK_SECRET_9 local-noise-key-b64=LNK_SECRET_10 X-Api-Key: API_KEY_SECRET_11",
            &["LSK_SECRET_9", "LNK_SECRET_10", "API_KEY_SECRET_11"][..],
        ),
    ];
    for (raw, secrets) in samples {
        let redacted = redact_error_message(raw);
        for secret in secrets {
            assert!(
                !redacted.contains(secret),
                "redact_error_message leaked {secret:?} in {redacted:?}"
            );
        }
    }
    assert_eq!(
        redact_error_message("connection reset by peer (closed 4404)"),
        "connection reset by peer (closed 4404)"
    );
}

#[test]
fn pre_canceled_watch_wakes_immediately_and_terminal_gate_blocks_post_close_frames() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("rt");

    // 1. Pre-cancelled watch channel wakes immediately without lost wakeup.
    let (tx, mut rx) = watch::channel(false);
    let _ = tx.send(true);
    rt.block_on(async {
        tokio::time::timeout(Duration::from_millis(100), wait_watch_true(&mut rx))
            .await
            .expect("pre-canceled watch must wake immediately without lost wakeup");
    });

    // 2. Strict terminal gate: once on_close has run, NO text or binary frame can fire.
    let mgr_inner = inner();
    let events = Arc::new(Mutex::new(Vec::<String>::new()));
    struct OrderedListener {
        events: Arc<Mutex<Vec<String>>>,
        on_text_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    }
    impl PenSocketListener for OrderedListener {
        fn on_open(&self, _: String, _: u64, _: PenPathKind) -> Result<(), PenListenerError> {
            self.events.lock().unwrap().push("open".into());
            Ok(())
        }
        fn on_text_frame(&self, _: String, _: u64, text: String) -> Result<(), PenListenerError> {
            self.events
                .lock()
                .unwrap()
                .push(format!("text-start:{text}"));
            if let Some(hook) = self.on_text_hook.lock().unwrap().take() {
                hook();
            }
            self.events.lock().unwrap().push(format!("text-end:{text}"));
            Ok(())
        }
        fn on_binary_frame(&self, _: String, _: u64, _: Vec<u8>) -> Result<(), PenListenerError> {
            self.events.lock().unwrap().push("binary".into());
            Ok(())
        }
        fn on_close(&self, _: PenCloseEvent) -> Result<(), PenListenerError> {
            self.events.lock().unwrap().push("close".into());
            Ok(())
        }
    }

    let listener = Arc::new(OrderedListener {
        events: Arc::clone(&events),
        on_text_hook: Mutex::new(None),
    });
    let (cancel_tx, cancel_rx) = watch::channel(false);
    let (redial_tx, redial_rx) = watch::channel(false);
    let slot = Arc::new(SocketSlot {
        socket_id: "gate-test".into(),
        generation: 1,
        is_speech: false,
        is_device_stream: false,
        listener: Arc::clone(&listener) as Arc<dyn PenSocketListener>,
        phase: Mutex::new(SlotPhase::Active),
        path_kind: Mutex::new(PenPathKind::Direct),
        callback_gate: Mutex::new(CallbackOrderGate::default()),
        closed: AtomicBool::new(false),
        cancel: Arc::new(Notify::new()),
        canceled_flag: Arc::new(AtomicBool::new(false)),
        cancel_tx,
        cancel_rx,
        outbound: Arc::new(BoundedOutboundQueue::new()),
        outbound_write_lock: Mutex::new(()),
        negotiation: Arc::new(Mutex::new(SocketNegotiationState::default())),
        terminal_binary: Mutex::new(TerminalBinaryNegotiation::default()),
        inbound: Arc::default(),
        relay: Mutex::new(None),
        redial_tx,
        redial_rx,
        terminal: Mutex::new(None),
    });
    {
        let mut st = mgr_inner.state.lock().unwrap();
        st.slots.insert("gate-test".into(), Arc::clone(&slot));
        st.active_sockets += 1;
    }

    // Hook fires `finish_socket_once` mid-`on_text_frame` (simulating concurrent cancel/close):
    // `on_close` MUST be deferred until `on_text_frame` returns!
    let inner_hook = Arc::clone(&mgr_inner);
    let slot_hook = Arc::clone(&slot);
    *listener.on_text_hook.lock().unwrap() = Some(Box::new(move || {
        finish_socket_once(
            &inner_hook,
            &slot_hook,
            1000,
            "mid-frame close".into(),
            true,
            None,
            None,
        );
    }));

    let first = deliver_frame_with_gate(&mgr_inner, &slot, || {
        slot.listener
            .on_text_frame("gate-test".into(), 1, "hello".into())
    });
    assert!(matches!(first, FrameDelivery::Closed));

    // Any subsequent text or binary frame attempt after close MUST be dropped without calling listener.
    let post_text = deliver_frame_with_gate(&mgr_inner, &slot, || {
        slot.listener
            .on_text_frame("gate-test".into(), 1, "after-close".into())
    });
    let post_bin = deliver_frame_with_gate(&mgr_inner, &slot, || {
        slot.listener
            .on_binary_frame("gate-test".into(), 1, vec![1, 2, 3])
    });
    assert!(matches!(post_text, FrameDelivery::Closed));
    assert!(matches!(post_bin, FrameDelivery::Closed));

    assert_eq!(
        *events.lock().unwrap(),
        vec!["text-start:hello", "text-end:hello", "close"],
        "on_close must run strictly after in-flight frame and zero frames may fire after on_close"
    );
}
