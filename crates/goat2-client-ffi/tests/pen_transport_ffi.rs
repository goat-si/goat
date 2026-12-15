//! Integration tests for `PenTransportManager` (`crates/goat2-client-ffi/src/pen_transport_ffi.rs`).
//!
//! Covers:
//! - Lazy Tokio runtime creation + sync-only FFI identity helpers.
//! - Live Rust FFI <-> Go responder (`pen/internal/interoptest`) open/send/close + explained refusals.
//! - Listener error and panic containment -> `1011` single terminal `on_close` + zero lock poisoning.
//! - Lock-free reentrant callbacks (including calling `shutdown()` from inside a Tokio worker callback!).
//! - Ungranted binary fail-closed (`1003`) vs granted `InboundBinaryProcessor` Z1 decoding.
//! - Active/pending socket caps, duplicate socket id rejection, `cancel_open`, and idempotent `shutdown()`.

use goat2_client_ffi::{
    PenChannel, PenCloseEvent, PenDirectHintStore, PenHintStoreError, PenListenerError,
    PenOpenOptions, PenPathKind, PenPqMode, PenSocketListener, PenTransportConfig,
    PenTransportError, PenTransportManager, default_pen_transport_config, pen_new_identity,
    pen_node_id_from_sign_pub, pen_noise_pub_from_key, pen_sign_pub_from_key,
};
use goat2_mobile_transport::pen::client::{
    InboundBinaryOutcome, InboundBinaryProcessor, ZstdGrantMode,
};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .to_path_buf()
}

fn build_go_harness_once() -> PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let pen_dir = repo_root().join("pen");
        let out_dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        std::fs::create_dir_all(&out_dir).expect("create CARGO_TARGET_TMPDIR");
        let bin_path = out_dir.join(format!(
            "pen-ffi-interopharness{}",
            std::env::consts::EXE_SUFFIX
        ));
        let status = Command::new("go")
            .current_dir(&pen_dir)
            .args([
                "build",
                "-o",
                bin_path.to_str().expect("utf8 path"),
                "./internal/interoptest",
            ])
            .status()
            .expect("invoke go build for interoptest");
        assert!(status.success(), "go build ./internal/interoptest failed");
        bin_path
    })
    .clone()
}

struct GoResponder {
    child: Child,
    addr: String,
    node_id: String,
    noise_pub_b64: String,
}

impl GoResponder {
    fn spawn() -> Self {
        let bin = build_go_harness_once();
        let mut child = Command::new(&bin)
            .args(["-channel", "release", "-pq", "prefer"])
            .env_clear()
            .envs(
                ["PATH", "HOME", "TMPDIR", "GOCACHE", "GOMODCACHE"]
                    .into_iter()
                    .filter_map(|k| std::env::var(k).ok().map(|v| (k, v))),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn Go interopharness");

        let stdout = child.stdout.take().expect("stdout");
        let (tx, rx) = mpsc::channel::<String>();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            if reader.read_line(&mut line).is_ok() {
                let _ = tx.send(line);
            }
        });

        let ready = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("Go interopharness READY within 10s");
        let parts: Vec<&str> = ready.split_whitespace().collect();
        assert_eq!(parts.len(), 5, "unexpected READY line: {ready:?}");
        assert_eq!(parts[0], "READY");
        Self {
            child,
            addr: parts[1].to_string(),
            node_id: parts[2].to_string(),
            noise_pub_b64: parts[3].to_string(),
        }
    }

    fn relay_url(&self) -> String {
        format!("http://{}", self.addr)
    }
}

impl Drop for GoResponder {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[allow(dead_code)]
#[derive(Debug)]
enum RecordedEvent {
    Open {
        socket_id: String,
        generation: u64,
        path: PenPathKind,
    },
    Text {
        socket_id: String,
        generation: u64,
        text: String,
    },
    Binary {
        socket_id: String,
        generation: u64,
        data: Vec<u8>,
    },
    Close(PenCloseEvent),
}

struct RecordingListener {
    tx: mpsc::Sender<RecordedEvent>,
    close_count: AtomicUsize,
    fail_on_text: AtomicBool,
    panic_on_text: AtomicBool,
    reentrant_mgr: Mutex<Option<Arc<PenTransportManager>>>,
    shutdown_on_open: AtomicBool,
}

impl RecordingListener {
    fn new() -> (Arc<Self>, mpsc::Receiver<RecordedEvent>) {
        let (tx, rx) = mpsc::channel();
        (
            Arc::new(Self {
                tx,
                close_count: AtomicUsize::new(0),
                fail_on_text: AtomicBool::new(false),
                panic_on_text: AtomicBool::new(false),
                reentrant_mgr: Mutex::new(None),
                shutdown_on_open: AtomicBool::new(false),
            }),
            rx,
        )
    }
}

impl PenSocketListener for RecordingListener {
    fn on_open(
        &self,
        socket_id: String,
        generation: u64,
        path: PenPathKind,
    ) -> Result<(), PenListenerError> {
        if let Some(mgr) = self.reentrant_mgr.lock().unwrap().clone() {
            // Prove zero lock held across callback: reentrant stats + socket_path + send/shutdown.
            let _ = mgr.stats();
            let _ = mgr.socket_path(socket_id.clone());
            if self.shutdown_on_open.load(Ordering::Acquire) {
                mgr.shutdown();
            } else {
                let _ = mgr.send_text(socket_id.clone(), "reentrant-hello".into());
            }
        }
        let _ = self.tx.send(RecordedEvent::Open {
            socket_id,
            generation,
            path,
        });
        Ok(())
    }

    fn on_text_frame(
        &self,
        socket_id: String,
        generation: u64,
        text: String,
    ) -> Result<(), PenListenerError> {
        if self.panic_on_text.load(Ordering::Acquire) {
            panic!("simulated foreign callback panic");
        }
        if self.fail_on_text.load(Ordering::Acquire) {
            return Err(PenListenerError::Failed {
                reason: "simulated listener error".into(),
            });
        }
        let _ = self.tx.send(RecordedEvent::Text {
            socket_id,
            generation,
            text,
        });
        Ok(())
    }

    fn on_binary_frame(
        &self,
        socket_id: String,
        generation: u64,
        data: Vec<u8>,
    ) -> Result<(), PenListenerError> {
        let _ = self.tx.send(RecordedEvent::Binary {
            socket_id,
            generation,
            data,
        });
        Ok(())
    }

    fn on_close(&self, event: PenCloseEvent) -> Result<(), PenListenerError> {
        self.close_count.fetch_add(1, Ordering::AcqRel);
        let _ = self.tx.send(RecordedEvent::Close(event));
        Ok(())
    }
}

fn make_open_opts(
    go: &GoResponder,
    socket_id: &str,
    generation: u64,
    service: &str,
) -> PenOpenOptions {
    let keys = pen_new_identity().expect("new identity");
    PenOpenOptions {
        socket_id: socket_id.into(),
        generation,
        node_id: go.node_id.clone(),
        remote_noise_pub_b64: go.noise_pub_b64.clone(),
        local_noise_key_b64: keys.noise_key_b64,
        local_sign_key_b64: keys.sign_key_b64,
        relays: vec![go.relay_url()],
        fallback_relays: vec![],
        direct: vec![],
        service: service.into(),
        ws_path: "/ws".into(),
        timeout_ms: 10_000,
    }
}

fn wait_for<F>(rx: &mpsc::Receiver<RecordedEvent>, timeout: Duration, mut pred: F) -> RecordedEvent
where
    F: FnMut(&RecordedEvent) -> bool,
{
    let deadline = Instant::now() + timeout;
    loop {
        let rem = deadline.saturating_duration_since(Instant::now());
        assert!(
            !rem.is_zero(),
            "timed out waiting for expected listener event"
        );
        let ev = rx.recv_timeout(rem).expect("listener event before timeout");
        if pred(&ev) {
            return ev;
        }
    }
}

#[test]
fn identity_helpers_and_lazy_runtime_startup() {
    let keys = pen_new_identity().expect("pen_new_identity");
    assert_eq!(
        pen_noise_pub_from_key(keys.noise_key_b64.clone()).unwrap(),
        keys.noise_pub_b64
    );
    assert_eq!(
        pen_sign_pub_from_key(keys.sign_key_b64.clone()).unwrap(),
        keys.sign_pub_b64
    );
    assert_eq!(
        pen_node_id_from_sign_pub(keys.sign_pub_b64.clone()).unwrap(),
        keys.node_id
    );

    let mgr = PenTransportManager::new(default_pen_transport_config()).expect("create manager");
    let st = mgr.stats();
    assert!(
        !st.runtime_started,
        "runtime must be lazy until first open_socket"
    );
    assert!(!st.shutdown);
    assert_eq!(st.active_sockets, 0);
    assert_eq!(st.pending_opens, 0);
}

fn test_transport_config() -> PenTransportConfig {
    PenTransportConfig {
        enforce_relay_allowlist: false,
        ..default_pen_transport_config()
    }
}

#[test]
fn ffi_open_send_close_and_explained_refusals_against_go() {
    let go = GoResponder::spawn();
    let mgr = PenTransportManager::new(PenTransportConfig {
        channel: PenChannel::Release,
        pq_mode: PenPqMode::Prefer,
        enforce_socket_cap: true,
        max_active_sockets: 4,
        max_pending_opens: 4,
        allow_loopback_direct: false,
        enforce_relay_allowlist: false,
    })
    .expect("manager");

    // 1. Live open + text echo + clean close.
    let (listener, rx) = RecordingListener::new();
    mgr.open_socket(make_open_opts(&go, "sock-1", 1, "echo"), listener.clone())
        .expect("open_socket");

    match wait_for(&rx, Duration::from_secs(10), |e| {
        matches!(e, RecordedEvent::Open { .. })
    }) {
        RecordedEvent::Open {
            socket_id,
            generation,
            path,
        } => {
            assert_eq!(socket_id, "sock-1");
            assert_eq!(generation, 1);
            assert_eq!(path, PenPathKind::Relay);
        }
        _ => unreachable!(),
    }
    assert_eq!(mgr.socket_path("sock-1".into()), PenPathKind::Relay);

    mgr.send_text("sock-1".into(), "ffi-hello".into())
        .expect("send_text");
    match wait_for(&rx, Duration::from_secs(5), |e| {
        matches!(e, RecordedEvent::Text { .. })
    }) {
        RecordedEvent::Text { text, .. } => assert_eq!(text, "ffi-hello"),
        _ => unreachable!(),
    }

    assert!(
        mgr.close_socket("sock-1".into(), 1000, "done".into())
            .unwrap()
    );
    match wait_for(&rx, Duration::from_secs(5), |e| {
        matches!(e, RecordedEvent::Close(_))
    }) {
        RecordedEvent::Close(ev) => {
            assert_eq!(ev.socket_id, "sock-1");
            assert_eq!(ev.generation, 1);
            assert_eq!(ev.code, 1000);
            assert!(ev.clean);
            assert_eq!(ev.refusal_reason, None);
        }
        _ => unreachable!(),
    }
    assert_eq!(listener.close_count.load(Ordering::Acquire), 1);

    // 2. Authenticated explained refusals vs plain 4401.
    for (i, (service, expected)) in [
        ("refuse-unlisted", Some("unlisted")),
        ("refuse-unregistered", Some("unregistered")),
        ("refuse-plain", None),
    ]
    .into_iter()
    .enumerate()
    {
        let sid = format!("refuse-{i}");
        let (l, r) = RecordingListener::new();
        mgr.open_socket(
            make_open_opts(&go, &sid, (i + 2) as u64, service),
            l.clone(),
        )
        .expect("open refusal socket");
        match wait_for(&r, Duration::from_secs(10), |e| {
            matches!(e, RecordedEvent::Close(_))
        }) {
            RecordedEvent::Close(ev) => {
                assert_eq!(ev.code, 4401, "service={service}");
                assert_eq!(ev.refusal_reason.as_deref(), expected, "service={service}");
            }
            _ => unreachable!(),
        }
        assert_eq!(l.close_count.load(Ordering::Acquire), 1);
    }

    mgr.shutdown();
    assert!(matches!(
        mgr.open_socket(make_open_opts(&go, "after-sd", 99, "echo"), listener),
        Err(PenTransportError::ShutDown)
    ));
}

#[test]
fn listener_error_and_panic_terminate_with_1011_without_poisoning() {
    let go = GoResponder::spawn();
    let mgr = PenTransportManager::new(test_transport_config()).expect("manager");

    // Case A: listener returns Err on text frame -> 1011 close, manager stays healthy.
    let (l_err, rx_err) = RecordingListener::new();
    l_err.fail_on_text.store(true, Ordering::Release);
    mgr.open_socket(make_open_opts(&go, "err-sock", 1, "echo"), l_err.clone())
        .expect("open err-sock");
    wait_for(&rx_err, Duration::from_secs(10), |e| {
        matches!(e, RecordedEvent::Open { .. })
    });
    mgr.send_text("err-sock".into(), "trigger-err".into())
        .expect("send");
    match wait_for(&rx_err, Duration::from_secs(5), |e| {
        matches!(e, RecordedEvent::Close(_))
    }) {
        RecordedEvent::Close(ev) => assert_eq!(ev.code, 1011),
        _ => unreachable!(),
    }
    assert_eq!(l_err.close_count.load(Ordering::Acquire), 1);

    // Case B: listener panics on text frame -> caught, 1011 close, zero lock poisoning!
    let (l_panic, rx_panic) = RecordingListener::new();
    l_panic.panic_on_text.store(true, Ordering::Release);
    mgr.open_socket(
        make_open_opts(&go, "panic-sock", 2, "echo"),
        l_panic.clone(),
    )
    .expect("open panic-sock");
    wait_for(&rx_panic, Duration::from_secs(10), |e| {
        matches!(e, RecordedEvent::Open { .. })
    });
    mgr.send_text("panic-sock".into(), "trigger-panic".into())
        .expect("send");
    match wait_for(&rx_panic, Duration::from_secs(5), |e| {
        matches!(e, RecordedEvent::Close(_))
    }) {
        RecordedEvent::Close(ev) => assert_eq!(ev.code, 1011),
        _ => unreachable!(),
    }
    assert_eq!(l_panic.close_count.load(Ordering::Acquire), 1);

    let st = mgr.stats();
    assert!(st.listener_failures >= 2);
    assert!(st.panics_caught >= 1);
    assert_eq!(st.active_sockets, 0);

    // Case C: subsequent socket works cleanly after panic!
    let (l_ok, rx_ok) = RecordingListener::new();
    mgr.open_socket(make_open_opts(&go, "ok-sock", 3, "echo"), l_ok)
        .expect("open ok-sock after panic");
    wait_for(&rx_ok, Duration::from_secs(10), |e| {
        matches!(e, RecordedEvent::Open { .. })
    });
    mgr.send_text("ok-sock".into(), "still-alive".into())
        .expect("send");
    match wait_for(&rx_ok, Duration::from_secs(5), |e| {
        matches!(e, RecordedEvent::Text { .. })
    }) {
        RecordedEvent::Text { text, .. } => assert_eq!(text, "still-alive"),
        _ => unreachable!(),
    }
    mgr.shutdown();
}

#[test]
fn reentrant_callbacks_and_shutdown_inside_tokio_worker_never_deadlock_or_panic() {
    let go = GoResponder::spawn();

    // 1. Reentrant send_text + stats from inside on_open.
    let mgr = PenTransportManager::new(test_transport_config()).expect("manager");
    let (l, rx) = RecordingListener::new();
    *l.reentrant_mgr.lock().unwrap() = Some(Arc::clone(&mgr));
    mgr.open_socket(make_open_opts(&go, "reent-1", 1, "echo"), l)
        .expect("open");
    match wait_for(&rx, Duration::from_secs(10), |e| {
        matches!(e, RecordedEvent::Text { .. })
    }) {
        RecordedEvent::Text { text, .. } => assert_eq!(text, "reentrant-hello"),
        _ => unreachable!(),
    }
    mgr.shutdown();

    // 2. Calling shutdown() reentrantly FROM INSIDE on_open (running on a Tokio worker thread!).
    let mgr2 = PenTransportManager::new(test_transport_config()).expect("manager2");
    let (l2, rx2) = RecordingListener::new();
    *l2.reentrant_mgr.lock().unwrap() = Some(Arc::clone(&mgr2));
    l2.shutdown_on_open.store(true, Ordering::Release);
    mgr2.open_socket(make_open_opts(&go, "reent-sd", 1, "echo"), l2.clone())
        .expect("open");
    match wait_for(&rx2, Duration::from_secs(10), |e| {
        matches!(e, RecordedEvent::Close(_))
    }) {
        RecordedEvent::Close(ev) => assert_eq!(ev.code, 1001),
        _ => unreachable!(),
    }
    assert_eq!(l2.close_count.load(Ordering::Acquire), 1);
    assert!(mgr2.stats().shutdown);
}

#[test]
fn ungranted_binary_fails_closed_1003_and_granted_z1_processor_decodes_to_text() {
    let go = GoResponder::spawn();

    // 1. Default manager with no Z1 grant: unsolicited binary Z1 frame MUST fail closed with 1003.
    let mgr_default = PenTransportManager::new(test_transport_config()).expect("manager");
    let (l1, rx1) = RecordingListener::new();
    mgr_default
        .open_socket(make_open_opts(&go, "ungranted-bin", 1, "echo"), l1)
        .expect("open");
    wait_for(&rx1, Duration::from_secs(10), |e| {
        matches!(e, RecordedEvent::Open { .. })
    });
    mgr_default
        .send_text("ungranted-bin".into(), "SEND_Z1:secret".into())
        .expect("trigger unsolicited binary");
    match wait_for(&rx1, Duration::from_secs(5), |e| {
        matches!(e, RecordedEvent::Close(_))
    }) {
        RecordedEvent::Close(ev) => assert_eq!(ev.code, 1003),
        _ => unreachable!(),
    }
    mgr_default.shutdown();

    // 2. Manager with Stage 1-shaped Z1 InboundBinaryProcessor + granted negotiation -> decoded text!
    struct MockStage1ZstdProcessor;
    impl InboundBinaryProcessor for MockStage1ZstdProcessor {
        fn supports_zstd(&self) -> bool {
            true
        }
        fn process(
            &self,
            _socket_id: &str,
            mode: ZstdGrantMode,
            payload: &[u8],
        ) -> InboundBinaryOutcome {
            assert_ne!(mode, ZstdGrantMode::Off);
            assert!(payload.starts_with(b"Z1"));
            match std::str::from_utf8(&payload[2..]) {
                Ok(body) => InboundBinaryOutcome::DecodedText(format!("decoded-z1:{body}")),
                Err(e) => InboundBinaryOutcome::Reject {
                    close_code: 1007,
                    reason: e.to_string(),
                },
            }
        }
    }

    let mgr_z1 = PenTransportManager::with_binary_processor(
        test_transport_config(),
        Arc::new(MockStage1ZstdProcessor),
    )
    .expect("manager with z1 processor");
    let (l2, rx2) = RecordingListener::new();
    mgr_z1
        .open_socket(make_open_opts(&go, "z1-sock", 1, "echo"), l2)
        .expect("open");
    wait_for(&rx2, Duration::from_secs(10), |e| {
        matches!(e, RecordedEvent::Open { .. })
    });
    mgr_z1
        .offer_zstd_for_socket("z1-sock", "req-z1-1".into(), false)
        .expect("offer_zstd");
    // Echo server echoes the offer back; now send a matching `transport_negotiated` reply so the
    // echo server reflects it back and the reader loop observes the grant synchronously!
    mgr_z1
        .send_text(
            "z1-sock".into(),
            r#"{"type":"transport_negotiated","reqId":"req-z1-1","granted":["client_ws.zstd/1"]}"#
                .into(),
        )
        .expect("send grant");
    wait_for(
        &rx2,
        Duration::from_secs(5),
        |e| matches!(e, RecordedEvent::Text { text, .. } if text.contains("transport_negotiated")),
    );
    // Now trigger a binary Z1 frame from the Go server!
    mgr_z1
        .send_text("z1-sock".into(), "SEND_Z1:hello-stage1".into())
        .expect("trigger z1");
    match wait_for(
        &rx2,
        Duration::from_secs(5),
        |e| matches!(e, RecordedEvent::Text { text, .. } if text.starts_with("decoded-z1:")),
    ) {
        RecordedEvent::Text { text, .. } => assert_eq!(text, "decoded-z1:hello-stage1"),
        _ => unreachable!(),
    }
    mgr_z1.shutdown();
}

#[test]
fn socket_caps_duplicate_ids_and_cancel_open_work() {
    let go = GoResponder::spawn();
    let mgr = PenTransportManager::new(PenTransportConfig {
        channel: PenChannel::Release,
        pq_mode: PenPqMode::Prefer,
        enforce_socket_cap: true,
        max_active_sockets: 1,
        max_pending_opens: 2,
        allow_loopback_direct: false,
        enforce_relay_allowlist: false,
    })
    .expect("manager");

    let (l1, rx1) = RecordingListener::new();
    mgr.open_socket(make_open_opts(&go, "cap-1", 1, "echo"), l1.clone())
        .expect("open first");

    // Duplicate socket_id rejected.
    let (l_dup, _) = RecordingListener::new();
    assert!(matches!(
        mgr.open_socket(make_open_opts(&go, "cap-1", 2, "echo"), l_dup),
        Err(PenTransportError::SocketAlreadyExists { .. })
    ));

    // Cap of 1 exceeded.
    let (l_cap, _) = RecordingListener::new();
    assert!(matches!(
        mgr.open_socket(make_open_opts(&go, "cap-2", 1, "echo"), l_cap),
        Err(PenTransportError::CapExceeded { .. })
    ));

    // Wrong generation cancel returns false; matching generation cancels cleanly with single on_close.
    assert!(!mgr.cancel_open("cap-1".into(), 999).unwrap());
    assert!(mgr.cancel_open("cap-1".into(), 1).unwrap());
    match wait_for(&rx1, Duration::from_secs(5), |e| {
        matches!(e, RecordedEvent::Close(_))
    }) {
        RecordedEvent::Close(ev) => {
            assert_eq!(ev.code, 1000);
            assert_eq!(ev.reason, "canceled");
        }
        _ => unreachable!(),
    }
    assert_eq!(l1.close_count.load(Ordering::Acquire), 1);
    assert_eq!(mgr.stats().active_sockets, 0);
    assert_eq!(mgr.stats().pending_opens, 0);
    mgr.shutdown();
}

#[test]
fn learns_direct_from_authenticated_go_and_reconnects_without_a_relay() {
    let go = GoResponder::spawn();
    let mgr = PenTransportManager::new(PenTransportConfig {
        channel: PenChannel::Release,
        pq_mode: PenPqMode::Prefer,
        enforce_socket_cap: true,
        max_active_sockets: 4,
        max_pending_opens: 4,
        allow_loopback_direct: true,
        enforce_relay_allowlist: false,
    })
    .expect("manager");

    let mut opts = make_open_opts(&go, "learn-relay", 1, "echo");
    opts.local_sign_key_b64.clear();
    let (l, rx) = RecordingListener::new();
    mgr.open_socket(opts.clone(), l).expect("open relay");
    wait_for(&rx, Duration::from_secs(10), |e| {
        matches!(
            e,
            RecordedEvent::Open {
                path: PenPathKind::Relay,
                ..
            }
        )
    });
    opts.socket_id = "learned-direct".into();
    opts.relays.clear();
    let (l, rx) = RecordingListener::new();
    let deadline = Instant::now() + Duration::from_secs(3);
    while let Err(e) = mgr.open_socket(opts.clone(), l.clone()) {
        assert!(
            Instant::now() < deadline,
            "no learned address after relay open: {e:?}"
        );
        // discipline-allow: test-fixed-sleep Poll the real cache-only open after READY and the relay callback until the bounded refresh completes.
        std::thread::sleep(Duration::from_millis(10));
    }
    wait_for(&rx, Duration::from_secs(10), |e| {
        matches!(
            e,
            RecordedEvent::Open {
                path: PenPathKind::Direct,
                ..
            }
        )
    });
    opts.socket_id = "after-forget".into();
    mgr.forget_direct_addrs(go.node_id.clone());
    assert!(mgr.open_socket(opts, l).is_err());
    mgr.shutdown();
}

#[test]
fn only_the_go_speech_route_accepts_unframed_pcm() {
    let go = GoResponder::spawn();
    let manager = PenTransportManager::new(test_transport_config()).expect("manager");
    for (id, path) in [("voice", "/ws/speech/live"), ("other", "/speech/live")] {
        let mut opts = make_open_opts(&go, id, 1, "echo");
        opts.ws_path = path.into();
        let (listener, rx) = RecordingListener::new();
        manager.open_socket(opts, listener).expect("open");
        wait_for(&rx, Duration::from_secs(10), |e| {
            matches!(e, RecordedEvent::Open { .. })
        });
        if id == "voice" {
            manager
                .send_binary(id.into(), vec![1, 2])
                .expect("send pcm");
            let event = wait_for(&rx, Duration::from_secs(5), |e| {
                matches!(e, RecordedEvent::Binary { .. } | RecordedEvent::Close(_))
            });
            assert!(matches!(event, RecordedEvent::Binary { data,.. } if data == [1,2]));
            for bad in [vec![], vec![1], vec![0; 16 * 1024 + 2]] {
                assert!(manager.send_binary(id.into(), bad).is_err());
            }
        } else {
            assert!(manager.send_binary(id.into(), vec![1, 2]).is_err());
        }
    }
    manager.shutdown();
}

// ---- Go-owned direct-hint store (pen_direct_hints_ffi.rs) ----

#[derive(Default)]
struct FakeGoStore {
    snapshot: Mutex<String>,
    reservation: Mutex<String>,
    calls: Mutex<Vec<String>>,
    observed: Mutex<Vec<(String, String, String, bool)>>,
    phones: Mutex<Vec<String>>,
    completed: Mutex<Vec<(bool, String)>>,
    token_gate: Mutex<Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>>,
    hints_gate: Mutex<Option<mpsc::Receiver<()>>>,
    panic_hints: AtomicBool,
}

impl FakeGoStore {
    fn with_snapshot(snapshot: &str) -> Arc<Self> {
        let s = Arc::new(Self::default());
        *s.snapshot.lock().unwrap() = snapshot.into();
        *s.reservation.lock().unwrap() = "7".into();
        s
    }
    fn called(&self, what: &str) -> bool {
        self.calls.lock().unwrap().iter().any(|c| c == what)
    }
}

impl PenDirectHintStore for FakeGoStore {
    fn dial_token(&self, _node_id: String) -> Result<String, PenHintStoreError> {
        self.calls.lock().unwrap().push("dial_token".into());
        if let Some((entered, release)) = self.token_gate.lock().unwrap().take() {
            let _ = entered.send(());
            let _ = release.recv_timeout(Duration::from_secs(10));
        }
        Ok("v1.0.0.1".into())
    }
    fn hints(
        &self,
        token: String,
        _node_id: String,
        _key: String,
    ) -> Result<String, PenHintStoreError> {
        self.calls.lock().unwrap().push("hints".into());
        assert_eq!(token, "v1.0.0.1");
        if self.panic_hints.load(Ordering::Acquire) {
            panic!("store panicked");
        }
        // A store stuck on storage: it answers only once the test releases it.
        let gate = self.hints_gate.lock().unwrap().take();
        if let Some(gate) = gate {
            let _ = gate.recv_timeout(Duration::from_secs(10));
        }
        Ok(self.snapshot.lock().unwrap().clone())
    }
    fn observe(
        &self,
        token: String,
        _node_id: String,
        key: String,
        phone: String,
        winner: String,
        raced: String,
        refused: bool,
    ) -> Result<String, PenHintStoreError> {
        assert_eq!(token, "v1.0.0.1");
        self.phones.lock().unwrap().push(phone);
        self.observed
            .lock()
            .unwrap()
            .push((key, winner.clone(), raced, refused));
        Ok(if winner.is_empty() {
            String::new()
        } else {
            self.reservation.lock().unwrap().clone()
        })
    }
    fn complete(
        &self,
        reservation: String,
        token: String,
        _node_id: String,
        _key: String,
        phone: String,
        answered: bool,
        direct: String,
        _relays: String,
    ) -> Result<(), PenHintStoreError> {
        assert_eq!((reservation.as_str(), token.as_str()), ("7", "v1.0.0.1"));
        self.phones.lock().unwrap().push(phone);
        self.completed.lock().unwrap().push((answered, direct));
        Ok(())
    }
}

fn loopback_config() -> PenTransportConfig {
    PenTransportConfig {
        channel: PenChannel::Release,
        pq_mode: PenPqMode::Prefer,
        enforce_socket_cap: true,
        max_active_sockets: 4,
        max_pending_opens: 4,
        allow_loopback_direct: true,
        enforce_relay_allowlist: false,
    }
}

fn until<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(v) = f() {
            return v;
        }
        // discipline-allow: test-wall-clock The deadline only bounds the poll; nothing asserts a duration.
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        // discipline-allow: test-fixed-sleep Bounded poll for a background report the store records.
        std::thread::sleep(Duration::from_millis(10));
    }
}

// Go-to-Rust upgrade and restart: the Go-owned cache is the only place hints live. A Rust launch
// reports its relay win, asks the node under Go's reservation and hands Go the authenticated answer;
// the next launch (a fresh manager) dials those candidates alone, with no relay, and a launch whose
// cache holds nothing closes asynchronously instead of failing open_socket.
#[test]
fn a_restart_dials_from_the_hints_the_go_cache_kept_without_a_relay() {
    let go = GoResponder::spawn();
    let first = FakeGoStore::with_snapshot(r#"{"direct":[],"relays":[]}"#);
    let mgr = PenTransportManager::new_with_direct_hint_store(loopback_config(), first.clone())
        .expect("manager");
    let mut opts = make_open_opts(&go, "learn", 1, "echo");
    opts.local_sign_key_b64.clear();
    let (l, rx) = RecordingListener::new();
    mgr.open_socket(opts.clone(), l).expect("open relay");
    wait_for(&rx, Duration::from_secs(10), |e| {
        matches!(
            e,
            RecordedEvent::Open {
                path: PenPathKind::Relay,
                ..
            }
        )
    });
    let learned = until("the completed ask", || {
        first.completed.lock().unwrap().first().cloned()
    });
    assert!(
        learned.0 && !learned.1.is_empty(),
        "no authenticated answer reached Go: {learned:?}"
    );
    let (key, winner, _, refused) = first.observed.lock().unwrap()[0].clone();
    assert_eq!((winner.as_str(), refused), ("relay", false));
    assert_eq!(
        key, go.noise_pub_b64,
        "the key Go compares must be the canonical b64url"
    );
    let phone = pen_noise_pub_from_key(opts.local_noise_key_b64.clone()).expect("phone pub");
    assert!(
        first.phones.lock().unwrap().iter().all(|p| *p == phone),
        "Go must learn which phone key the dial used"
    );
    mgr.shutdown();

    let direct: Vec<String> = learned.1.lines().map(String::from).collect();
    let restarted = FakeGoStore::with_snapshot(
        &serde_json::json!({ "direct": direct, "relays": [] }).to_string(),
    );
    let mgr = PenTransportManager::new_with_direct_hint_store(loopback_config(), restarted.clone())
        .expect("manager");
    opts.socket_id = "after-restart".into();
    opts.relays.clear();
    let (l, rx) = RecordingListener::new();
    mgr.open_socket(opts.clone(), l)
        .expect("a cache-only open is accepted");
    wait_for(&rx, Duration::from_secs(10), |e| {
        matches!(
            e,
            RecordedEvent::Open {
                path: PenPathKind::Direct,
                ..
            }
        )
    });
    mgr.shutdown();

    let empty = FakeGoStore::with_snapshot(r#"{"direct":[],"relays":[]}"#);
    let mgr =
        PenTransportManager::new_with_direct_hint_store(loopback_config(), empty).expect("manager");
    opts.socket_id = "nothing-cached".into();
    let (l, rx) = RecordingListener::new();
    mgr.open_socket(opts, l)
        .expect("accepted; the verdict comes from the task");
    match wait_for(&rx, Duration::from_secs(10), |e| {
        matches!(e, RecordedEvent::Close(_))
    }) {
        RecordedEvent::Close(ev) => assert!(!ev.clean),
        _ => unreachable!(),
    }
    mgr.shutdown();
}

// An open accepted before an unpair, still waiting for its token when the phone forgets the node,
// takes no hints and reports nothing afterwards (Rust's admission generation moved).
#[test]
fn a_forget_during_the_token_call_keeps_the_dial_off_the_hints() {
    let go = GoResponder::spawn();
    let store = FakeGoStore::with_snapshot(r#"{"direct":["127.0.0.1:9"],"relays":[]}"#);
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    *store.token_gate.lock().unwrap() = Some((entered_tx, release_rx));
    let mgr = PenTransportManager::new_with_direct_hint_store(loopback_config(), store.clone())
        .expect("manager");
    let mut opts = make_open_opts(&go, "queued", 1, "echo");
    opts.local_sign_key_b64.clear();
    let (l, rx) = RecordingListener::new();
    mgr.open_socket(opts, l).expect("open");
    entered_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("token call entered");
    mgr.forget_direct_addrs(go.node_id.clone());
    release_tx.send(()).expect("release");
    wait_for(&rx, Duration::from_secs(10), |e| {
        matches!(
            e,
            RecordedEvent::Open {
                path: PenPathKind::Relay,
                ..
            }
        )
    });
    assert!(
        !store.called("hints"),
        "the dial read hints after the unpair"
    );
    assert!(store.observed.lock().unwrap().is_empty());
    mgr.shutdown();
}

// A store stuck on storage or panicking only costs the dial its cached hints: the relay opens
// while the store is still stuck (it is released only after the open), and the dial still
// reports with its token.
#[test]
fn a_slow_or_panicking_store_costs_the_dial_only_its_hints() {
    let go = GoResponder::spawn();
    for (i, stuck) in [true, false].into_iter().enumerate() {
        let store = FakeGoStore::with_snapshot(r#"{"direct":[],"relays":[]}"#);
        let (release, gate) = mpsc::channel();
        if stuck {
            *store.hints_gate.lock().unwrap() = Some(gate);
        }
        store.panic_hints.store(!stuck, Ordering::Release);
        let mgr = PenTransportManager::new_with_direct_hint_store(loopback_config(), store.clone())
            .expect("manager");
        let mut opts = make_open_opts(&go, &format!("slow-{i}"), 1, "echo");
        opts.local_sign_key_b64.clear();
        let (l, rx) = RecordingListener::new();
        mgr.open_socket(opts, l).expect("open");
        wait_for(&rx, Duration::from_secs(10), |e| {
            matches!(
                e,
                RecordedEvent::Open {
                    path: PenPathKind::Relay,
                    ..
                }
            )
        });
        let _ = release.send(());
        until("the report", || {
            store.observed.lock().unwrap().first().cloned()
        });
        mgr.shutdown();
    }
}

// The node's refusal is reported for Go to forget under the token; its "unregistered" answer
// (GOAT there restarting) is not.
#[test]
fn refusals_are_reported_but_unregistered_is_not() {
    let go = GoResponder::spawn();
    let store = FakeGoStore::with_snapshot(r#"{"direct":[],"relays":[]}"#);
    let mgr = PenTransportManager::new_with_direct_hint_store(loopback_config(), store.clone())
        .expect("manager");
    for (i, service) in ["refuse-unregistered", "refuse-unlisted"]
        .into_iter()
        .enumerate()
    {
        let (l, rx) = RecordingListener::new();
        mgr.open_socket(make_open_opts(&go, &format!("r-{i}"), 1, service), l)
            .expect("open");
        wait_for(&rx, Duration::from_secs(10), |e| {
            matches!(e, RecordedEvent::Close(_))
        });
    }
    until("the refusal report", || {
        store.observed.lock().unwrap().first().cloned()
    });
    let observed = store.observed.lock().unwrap().clone();
    assert_eq!(observed.len(), 1, "{observed:?}");
    assert!(observed[0].3 && observed[0].1.is_empty());
    mgr.shutdown();
}
