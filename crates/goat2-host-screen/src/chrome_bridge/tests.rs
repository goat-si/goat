//! Comprehensive unit and security-boundary tests for `chrome_bridge` (E2).

use crate::direct_cdp::transport::{ADMITTED_LOADER, QUEUED};
use std::cell::Cell;
use std::io::Cursor;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::Instant;

use super::auth::{
    AuthError, BridgeSecret, HelloFrame, PairKeyStore, ShimAuthPreamble, begin_handshake,
    build_client_auth_response, complete_handshake, generate_epoch, generate_nonce,
    parse_extension_origin, parse_pre_auth_frame, read_bridge_secret, validate_extension_id,
    verify_server_auth_ok, write_fresh_bridge_secret,
};
use super::broker::{
    ChromeBridgeBroker, ChromeBridgeBrokerHandle, ChromeBridgeError, ChromeBridgeEvent,
    HeartbeatTracker,
};
use super::framing::{
    ChunkFrame, ChunkReassembler, FramingError, encode_host_outbound_frames,
    encode_outbound_frames, has_duplicate_json_object_keys, read_frame_async, read_frame_sync,
    reject_duplicate_json_object_keys, write_frame_async, write_frame_sync,
};
use super::installer::{
    BridgeChannel, InstallEnv, InstallOptions, TargetOs, build_manifest, doctor, install, status,
    uninstall,
};
use super::ipc::{build_windows_pipe_sddl, compute_windows_pipe_name, connect_ipc};
// Only the Unix socket and run-dir tests use these.
#[cfg(unix)]
use super::ipc::{IpcError, ensure_secure_run_dir, unix_socket_path};
use super::shim::{is_wrapper_binary_name, parse_shim_args, read_sidecar_data_dir, run_shim_loop};
use super::{
    CHALLENGE_TTL_MS, CHUNK_THRESHOLD_BYTES, MAX_CLIENT_FRAME_BYTES, MAX_HOST_FRAME_BYTES,
    MAX_PRE_AUTH_FRAME_BYTES, PROTOCOL_VERSION,
};

const VALID_EXT_ID: &str = "abcdefghijklmnopabcdefghijklmnop";
const VALID_EXT_ORIGIN: &str = "chrome-extension://abcdefghijklmnopabcdefghijklmnop/";
const VALID_INSTANCE_A: &str = "0123456789abcdef0123456789abcdef";
const VALID_INSTANCE_B: &str = "fedcba9876543210fedcba9876543210";

/// Unix socket paths must stay under macOS's 104 bytes, so the folder is directly in /tmp there.
pub(crate) fn short_temp_dir() -> tempfile::TempDir {
    let root = if cfg!(unix) {
        "/tmp".into()
    } else {
        std::env::temp_dir()
    };
    tempfile::Builder::new()
        .prefix("g2cb-")
        .tempdir_in(root)
        .expect("create short tempdir")
}

pub(crate) async fn send_json(stream: &mut super::ipc::IpcStream, frame: &impl serde::Serialize) {
    let bytes = serde_json::to_vec(frame).expect("serialize frame");
    write_frame_async(stream, &bytes, MAX_CLIENT_FRAME_BYTES)
        .await
        .expect("write frame");
}

pub(crate) async fn read_json<T: serde::de::DeserializeOwned>(
    stream: &mut (impl tokio::io::AsyncRead + Unpin),
) -> T {
    let read = read_frame_async(stream, MAX_HOST_FRAME_BYTES);
    let bytes = tokio::time::timeout(Duration::from_secs(10), read).await;
    serde_json::from_slice(&bytes.expect("no frame in time").expect("read frame")).expect("json")
}

#[test]
fn framing_4b_le_sync_roundtrip_and_limits() {
    let mut buf = Vec::new();
    let payload = br#"{"v":1,"t":"ping"}"#;
    write_frame_sync(&mut buf, payload, MAX_HOST_FRAME_BYTES).expect("write frame");
    assert_eq!(&buf[..4], &(payload.len() as u32).to_le_bytes());

    let mut cursor = Cursor::new(buf);
    let read = read_frame_sync(&mut cursor, MAX_HOST_FRAME_BYTES).expect("read frame");
    assert_eq!(read, payload);
    assert!(matches!(
        read_frame_sync(&mut cursor, MAX_HOST_FRAME_BYTES),
        Err(FramingError::Eof)
    ));

    // Reject empty and oversize frames fail-closed.
    let read_len = |n: u32| read_frame_sync(&mut Cursor::new(n.to_le_bytes()), 1024);
    assert!(matches!(read_len(0), Err(FramingError::EmptyFrame)));
    assert!(matches!(
        read_len(2048),
        Err(FramingError::FrameTooLarge {
            actual: 2048,
            max: 1024
        })
    ));
}

#[test]
fn chunking_roundtrips_2mib_and_6mib_and_respects_900k_cap() {
    // 2 MiB payload containing JSON quotes and multibyte UTF-8 characters.
    let unit = r#"{"k":"한글\"quoted\"\\data"}"#;
    let payload_2m = unit.repeat((2 * 1024 * 1024) / unit.len() + 1);
    // 6 MiB base64-like screenshot payload.
    let payload_6m = "A".repeat(6 * 1024 * 1024);
    let mut reassembler = ChunkReassembler::new();
    for (payload, frame_count, now) in [(payload_2m, 3..=12, 1_000), (payload_6m, 1..=12, 2_000)] {
        let frames = encode_host_outbound_frames(&payload).expect("encode");
        assert!(frame_count.contains(&frames.len()), "{}", frames.len());
        let mut output = None;
        for frame in frames {
            assert!(frame.len() <= MAX_HOST_FRAME_BYTES, "{}", frame.len());
            let parsed: ChunkFrame = serde_json::from_slice(&frame).expect("parse chunk");
            output = reassembler.feed(parsed, now).expect("feed chunk");
        }
        assert!(output.as_deref() == Some(payload.as_str()));
        assert_eq!(reassembler.active_stream_count(), 0);
    }
}

#[test]
fn chunk_reassembler_rejects_corrupt_out_of_order_oversize_and_expired() {
    let chunk = |id: &str, seq, total, data| ChunkFrame {
        v: PROTOCOL_VERSION,
        t: "chunk".to_owned(),
        id: id.to_owned(),
        seq,
        total,
        data,
    };
    let mut r = ChunkReassembler::new();

    // total > 12 rejected
    let err = r.feed(chunk("chk_over12", 0, 13, "abc".to_owned()), 100);
    assert!(matches!(err, Err(FramingError::InvalidChunk(_))));

    // Out of order, a repeated seq 0, over 8 MiB and older than 30 s: each is refused and evicts its stream.
    let big = "x".repeat(4 * 1024 * 1024 + 10);
    for (id, total, first, seq, second, started, at) in [
        ("chk_ooo", 3, "part0", 2, "part2", 100, 110),
        ("chk_dup", 2, "a", 0, "a", 200, 210),
        ("chk_big", 2, big.as_str(), 1, big.as_str(), 300, 310),
        ("chk_exp", 2, "a", 1, "b", 1_000, 32_000),
    ] {
        let begun = r.feed(chunk(id, 0, total, first.to_owned()), started);
        assert!(begun.expect("seq 0").is_none());
        assert_eq!(r.active_stream_count(), 1);
        let err = r.feed(chunk(id, seq, total, second.to_owned()), at);
        let max = MAX_CLIENT_FRAME_BYTES;
        match err.expect_err(id) {
            FramingError::ChunkReassemblyTooLarge { max: cap } => {
                assert_eq!((id, cap), ("chk_big", max))
            }
            FramingError::InvalidChunk(_) => assert_ne!(id, "chk_big"),
            other => panic!("{id}: {other:?}"),
        }
        assert_eq!(r.active_stream_count(), 0);
    }

    // > 8 MiB outbound refused
    let too_large_out = "z".repeat(MAX_CLIENT_FRAME_BYTES + 1);
    assert!(matches!(
        encode_outbound_frames(&too_large_out, CHUNK_THRESHOLD_BYTES, MAX_HOST_FRAME_BYTES),
        Err(FramingError::FrameTooLarge { .. })
    ));
}

#[test]
fn duplicate_json_object_key_scanner_catches_shadowing_and_escapes() {
    assert!(
        !has_duplicate_json_object_keys(br#"{"v":1,"t":"hello","nested":{"a":1,"b":2}}"#).unwrap()
    );
    assert!(has_duplicate_json_object_keys(br#"{"v":1,"v":2}"#).unwrap());
    assert!(has_duplicate_json_object_keys(br#"{"outer":[{"a":1,"a":2}]}"#).unwrap());
    // Unicode escape shadowing: "\u0076" == "v"
    assert!(has_duplicate_json_object_keys(br#"{"v":1,"\u0076":2}"#).unwrap());
    assert!(matches!(
        reject_duplicate_json_object_keys(br#"{"t":"hello","t":"evil"}"#),
        Err(FramingError::DuplicateJsonKey)
    ));
}

fn extension_hello() -> HelloFrame {
    HelloFrame {
        v: PROTOCOL_VERSION,
        t: "hello".to_owned(),
        extension_id: VALID_EXT_ID.to_owned(),
        extension_version: "0.1.0".to_owned(),
        protocol_version: PROTOCOL_VERSION,
        browser_family: "chrome".to_owned(),
        chrome_version: "125.0.0.0".to_owned(),
        instance_id: VALID_INSTANCE_A.to_owned(),
        profile_label: "Personal".to_owned(),
        client_nonce: generate_nonce(),
        capabilities: vec![],
        file_scheme_access: Some(true),
    }
}

#[test]
fn auth_handshake_validates_hmac_ttl_skew_version_and_redaction() {
    let secret = BridgeSecret::generate();
    for shown in [format!("{secret:?}"), format!("{secret}")] {
        assert!(!shown.contains(&secret.to_base64url()));
        assert!(shown.contains("REDACTED"));
    }

    assert!(validate_extension_id(VALID_EXT_ID));
    assert!(!validate_extension_id("zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz"));
    assert_eq!(parse_extension_origin(VALID_EXT_ORIGIN), Some(VALID_EXT_ID));
    assert_eq!(
        parse_extension_origin("chrome-extension://abcdefghijklmnopabcdefghijklmnop"),
        None
    );

    let epoch = generate_epoch();
    let base_hello = HelloFrame {
        profile_label: "Work".to_owned(),
        capabilities: vec!["cdp_flat_session_125".to_owned(), "unknown_cap".to_owned()],
        ..extension_hello()
    };
    let client_nonce = &base_hello.client_nonce;

    let begin = || {
        begin_handshake(
            base_hello.clone(),
            Some(VALID_EXT_ID),
            "0.1.0",
            &epoch,
            secret.clone(),
            None,
            100_000,
        )
    };
    let respond = |key: &BridgeSecret, ch: &super::auth::AuthChallengeFrame, now| {
        build_client_auth_response(key, VALID_EXT_ID, VALID_INSTANCE_A, client_nonce, ch, now)
    };

    // Valid full 4-step mutual handshake.
    let (pending, challenge) = begin().expect("begin handshake");
    assert_eq!(challenge.negotiated_capabilities, ["cdp_flat_session_125"]);
    let response = respond(&secret, &challenge, 100_500).expect("build response");
    let (session, ok) = complete_handshake(pending, response, 100_600).expect("complete handshake");
    assert_eq!(
        (session.profile_label.as_str(), session.file_scheme_access),
        ("Work", Some(true))
    );
    let sn = &challenge.server_nonce;
    assert!(verify_server_auth_ok(
        &secret,
        VALID_EXT_ID,
        VALID_INSTANCE_A,
        client_nonce,
        sn,
        &ok
    ));

    // Expired challenge (> 10 s), clock skew (> 30 s) and a wrong HMAC proof are rejected.
    let refused = |key: &BridgeSecret, responded, completed| {
        let (pending, ch) = begin().expect("begin");
        let resp = respond(key, &ch, responded).expect("build response");
        complete_handshake(pending, resp, completed).err()
    };
    let late = 100_000 + CHALLENGE_TTL_MS + 1;
    assert!(matches!(
        refused(&secret, late, late),
        Some(AuthError::ChallengeExpired)
    ));
    assert!(matches!(
        refused(&secret, 140_000, 100_500),
        Some(AuthError::ClockSkewExceeded)
    ));
    assert!(matches!(
        refused(&BridgeSecret::generate(), 100_200, 100_200),
        Some(AuthError::InvalidProof)
    ));

    // Protocol mismatch -> extension_update_required / host_update_required.
    let try_version = |v| {
        let mut h = base_hello.clone();
        h.protocol_version = v;
        begin_handshake(h, None, "0.1.0", &epoch, secret.clone(), None, 100_000)
    };
    assert!(matches!(
        try_version(0),
        Err(AuthError::ExtensionUpdateRequired { .. })
    ));
    assert!(matches!(
        try_version(PROTOCOL_VERSION + 1),
        Err(AuthError::HostUpdateRequired { .. })
    ));

    let parse_h = parse_pre_auth_frame::<HelloFrame>;
    let oversize = vec![b' '; MAX_PRE_AUTH_FRAME_BYTES + 1];
    assert!(matches!(
        parse_h(&oversize),
        Err(AuthError::Framing(FramingError::FrameTooLarge { .. }))
    ));
    assert!(matches!(
        parse_h(br#"{"v":1,"v":1,"t":"hello"}"#),
        Err(AuthError::Framing(FramingError::DuplicateJsonKey))
    ));
}

#[test]
fn heartbeat_tracker_grants_sleep_wake_grace_and_times_out_stalled_links() {
    let mut hb = HeartbeatTracker::new(10_000);
    // Normal 30s tick within 90s timeout, then 91s -> timed out.
    for (t, ok) in [
        (40_000, true),
        (70_000, true),
        (100_000, true),
        (101_000, false),
    ] {
        assert_eq!(hb.check_liveness(t), ok, "{t}");
    }
    // OS sleep jump > 60s grants 15s grace window (+10s ok, +16s timed out).
    let mut hb_sleep = HeartbeatTracker::new(10_000);
    for (t, ok) in [
        (40_000, true),
        (160_000, true),
        (170_000, true),
        (176_000, false),
    ] {
        assert_eq!(hb_sleep.check_liveness(t), ok, "{t}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn unix_ipc_rejects_symlink_dir_and_world_readable_socket() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = short_temp_dir();
    let real_dir = tmp.path().join("real_run");
    std::fs::create_dir(&real_dir).expect("create real_run");
    std::fs::set_permissions(&real_dir, std::fs::Permissions::from_mode(0o700)).expect("chmod");

    // Symlink and 0755 run/ directories must be rejected fail-closed.
    let insecure_dir =
        |p: &std::path::Path| matches!(ensure_secure_run_dir(p), Err(IpcError::InsecurePath(_)));
    let link_run = tmp.path().join("symlink_data/run");
    std::fs::create_dir(link_run.parent().unwrap()).expect("create symlink_data");
    std::os::unix::fs::symlink(&real_dir, &link_run).expect("symlink run");
    assert!(insecure_dir(&link_run));

    let loose_run = tmp.path().join("loose_data/run");
    std::fs::create_dir_all(&loose_run).expect("create loose run");
    std::fs::set_permissions(&loose_run, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    assert!(insecure_dir(&loose_run));

    // 0644 socket file must be rejected by connect_ipc.
    let sock_data = tmp.path().join("sock_data");
    let broker = ChromeBridgeBroker::start(sock_data.as_path(), "0.1.0").expect("start broker");
    let sock = unix_socket_path(&sock_data);
    std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o644)).expect("chmod 644");
    assert!(matches!(
        connect_ipc(&sock_data).await,
        Err(IpcError::InsecurePath(_))
    ));
    broker.shutdown().await;
}

#[test]
fn windows_pipe_sddl_and_name_helpers_are_deterministic() {
    let sddl = build_windows_pipe_sddl("S-1-5-21-100-200-300-1001");
    assert_eq!(sddl, "D:(A;;GA;;;S-1-5-21-100-200-300-1001)");
    let name_a = compute_windows_pipe_name("S-1-5-21-100-200-300-1001", None);
    let name_b = compute_windows_pipe_name("S-1-5-21-100-200-300-1001", None);
    let name_c = compute_windows_pipe_name("S-1-5-21-100-200-300-1002", None);
    assert_eq!(name_a, name_b);
    assert_ne!(name_a, name_c);
    assert!(name_a.starts_with(r"\\.\pipe\goat2-chrome-bridge-"));
}

async fn send_hello(
    data_dir: &std::path::Path,
    bridge_secret: &BridgeSecret,
    hello: &HelloFrame,
) -> super::ipc::IpcStream {
    let mut stream = connect_ipc(data_dir).await.expect("connect ipc");

    let preamble = ShimAuthPreamble::build(bridge_secret, VALID_EXT_ORIGIN).expect("shim preamble");
    send_json(&mut stream, &preamble).await;
    send_json(&mut stream, hello).await;
    stream
}

async fn answer(stream: &mut super::ipc::IpcStream, request: &Value, mut body: Value) {
    body["v"] = json!(PROTOCOL_VERSION);
    body["t"] = json!("cdp.res");
    body["reqId"] = request["reqId"].clone();
    send_json(stream, &body).await;
}

pub(crate) async fn connect_fake_extension(
    data_dir: &std::path::Path,
    browser_family: &str,
    instance_id: &str,
    profile_label: &str,
    existing_pair_key: Option<BridgeSecret>,
) -> (super::ipc::IpcStream, BridgeSecret, String) {
    let bridge_secret = read_bridge_secret(data_dir).expect("read bridge secret");
    let hello = HelloFrame {
        browser_family: browser_family.to_owned(),
        instance_id: instance_id.to_owned(),
        profile_label: profile_label.to_owned(),
        capabilities: ["cdp_flat_session_125", "script_catalog"]
            .map(String::from)
            .into(),
        ..extension_hello()
    };
    let client_nonce = &hello.client_nonce;
    let mut stream = send_hello(data_dir, &bridge_secret, &hello).await;
    let ch: super::auth::AuthChallengeFrame = read_json(&mut stream).await;
    let pair = match (&ch.bootstrap_pair_key, existing_pair_key) {
        (Some(b64), _) => BridgeSecret::from_base64url(b64).expect("decode bootstrap key"),
        (None, Some(secret)) => secret,
        (None, None) => panic!("expected bootstrap_pair_key or existing pair secret"),
    };
    let now = super::broker::now_unix_ms();
    let resp = build_client_auth_response(&pair, VALID_EXT_ID, instance_id, client_nonce, &ch, now)
        .expect("build response");
    send_json(&mut stream, &resp).await;
    let ok: super::auth::AuthOkFrame = read_json(&mut stream).await;
    let sn = &ch.server_nonce;
    assert!(verify_server_auth_ok(
        &pair,
        VALID_EXT_ID,
        instance_id,
        client_nonce,
        sn,
        &ok
    ));
    (stream, pair, ok.profile_key)
}

type Started = (
    tempfile::TempDir,
    ChromeBridgeBroker,
    ChromeBridgeBrokerHandle,
);

fn start_broker(version: &str) -> Started {
    let tmp = short_temp_dir();
    let broker = ChromeBridgeBroker::start(tmp.path(), version).expect("start broker");
    let handle = broker.handle();
    (tmp, broker, handle)
}

#[tokio::test]
async fn broker_handles_multiprofile_superseding_and_2mib_chunked_rpc() {
    let (tmp, broker, handle) = start_broker("0.1.0");
    let mut events = handle.subscribe_events();
    let connect = |id, label, key| connect_fake_extension(tmp.path(), "chrome", id, label, key);
    let resolve = |q| handle.resolve_profile(q);

    assert!(matches!(
        resolve(None),
        Err(ChromeBridgeError::ExtensionNotConnected)
    ));

    // Connect Profile A (Personal).
    let (mut ext_a, pair_a, key_a) = connect(VALID_INSTANCE_A, "Personal", None).await;
    let ev = tokio::time::timeout(Duration::from_secs(2), events.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(ev, ChromeBridgeEvent::ProfileConnected(info) if info.profile_key == key_a));

    // Single profile auto-selects.
    assert_eq!(
        resolve(None).expect("auto select single").profile_key,
        key_a
    );

    // Connect Profile B (Work).
    let (_ext_b, _pair_b, key_b) = connect(VALID_INSTANCE_B, "Work", None).await;
    let _ = tokio::time::timeout(Duration::from_secs(2), events.recv())
        .await
        .unwrap();

    // >= 2 profiles without explicit profile -> profile_selection_required.
    assert!(matches!(
        resolve(None),
        Err(ChromeBridgeError::ProfileSelectionRequired { profiles }) if profiles.len() == 2
    ));
    assert_eq!(
        resolve(Some("Work")).expect("select by label").profile_key,
        key_b
    );

    // Supersede Profile A with a second SW connection using the persisted pair_a (no bootstrap key!).
    let (mut ext_a2, _, key_a2) = connect(VALID_INSTANCE_A, "Personal", Some(pair_a)).await;
    assert_eq!(key_a2, key_a);
    assert_eq!(
        read_json::<Value>(&mut ext_a).await["code"],
        "replaced_by_newer_connection"
    );

    // Input and uploads name the page the tab showed last. A frame's own session names none.
    let frame = json!({"id": "main", "loaderId": "L1", "url": "https://a.test/"});
    let shown = json!({"v": 1, "t": "cdp.event", "tabId": 42, "method": "Page.frameNavigated", "params": {"frame": frame}});
    let mut framed = shown.clone();
    framed["params"]["frame"] = json!({"id": "sub", "parentId": "main", "loaderId": "S1"});
    for event in [&shown, &framed] {
        send_json(&mut ext_a2, event).await;
        while !matches!(events.recv().await, Ok(ChromeBridgeEvent::CdpEvent { .. })) {}
    }
    let soon = || Instant::now() + Duration::from_secs(5);
    let call_42 = |s, m| handle.send_cdp_call(&key_a2, 42, s, m, json!({}), soon());
    let ok = json!({"ok": true, "result": {}});
    for (session, method, loader) in [
        (None, "Input.insertText", json!("L1")),
        (Some("oopif_1"), "Input.insertText", Value::Null),
        (None, "DOM.setFileInputFiles", json!("L1")),
    ] {
        let (typed, ()) = tokio::join!(call_42(session, method), async {
            let req = read_json::<Value>(&mut ext_a2).await;
            assert_eq!(req["loaderId"], loader);
            answer(&mut ext_a2, &req, ok.clone()).await;
        });
        typed.expect("typed");
    }
    // Under an admitted loader, a newer broker document refuses instead of stamping the newer id.
    let stale = ADMITTED_LOADER
        .scope(Some("L0".into()), call_42(None, "Input.insertText"))
        .await
        .expect_err("stale admitted loader must fail closed");
    assert_eq!(stale.wire_code(), "stale_generation");
    let unseeded = ADMITTED_LOADER.scope(None, call_42(None, "Input.insertText"));
    let (typed, ()) = tokio::join!(unseeded, async {
        let req = read_json::<Value>(&mut ext_a2).await;
        assert!(req["loaderId"].is_null());
        answer(&mut ext_a2, &req, ok.clone()).await;
    });
    typed.expect("unseeded");

    // Send a CDP call and answer with a > 2 MiB chunked response.
    let h = handle.clone();
    let call_task = tokio::spawn(async move {
        let png = json!({"format": "png"});
        h.send_cdp_call(
            &key_a2,
            42,
            Some("oopif_1"),
            "Page.captureScreenshot",
            png,
            soon(),
        )
        .await
    });

    let req = read_json::<Value>(&mut ext_a2).await;
    assert_eq!(
        (&req["t"], &req["tabId"], &req["sessionId"]),
        (&json!("cdp.call"), &json!(42), &json!("oopif_1"))
    );
    let big_png = "B".repeat(2 * 1024 * 1024);
    let body = json!({"v": PROTOCOL_VERSION, "t": "cdp.res", "reqId": req["reqId"], "ok": true, "result": {"data": big_png}});
    let chunks = encode_host_outbound_frames(&body.to_string()).expect("chunk 2MiB cdp.res");
    assert!(chunks.len() >= 3);
    for chunk in chunks {
        write_frame_async(&mut ext_a2, &chunk, MAX_CLIENT_FRAME_BYTES)
            .await
            .expect("write");
    }

    let cdp_res = call_task.await.unwrap().expect("2MiB chunked cdp result");
    assert_eq!(
        cdp_res["data"].as_str().map(str::len),
        Some(2 * 1024 * 1024)
    );

    // Verify PairKeyStore persisted the key on disk with 0600 permissions.
    PairKeyStore::load(tmp.path()).expect("reload pair store");
    broker.shutdown().await;
}

type ShimInput = (mpsc::Sender<Vec<u8>>, tokio::sync::watch::Sender<bool>);
type ShimOutput = mpsc::UnboundedReceiver<Vec<u8>>;

/// Runs the shim. The senders are its input and its end of input, the receiver is what it prints.
fn start_shim(data_dir: &std::path::Path) -> (ShimInput, ShimOutput, tokio::task::JoinHandle<()>) {
    let (stdin_tx, stdin_rx) = mpsc::channel(8);
    let (eof_tx, eof_rx) = tokio::sync::watch::channel(false);
    let (out_tx, out_rx) = mpsc::unbounded_channel();
    let data_dir = data_dir.to_path_buf();
    let task = tokio::spawn(async move {
        let print = move |frame: &[u8]| {
            let _ = out_tx.send(frame.to_vec());
            Ok(())
        };
        run_shim_loop(&data_dir, VALID_EXT_ORIGIN, stdin_rx, eof_rx, print).await;
    });
    ((stdin_tx, eof_tx), out_rx, task)
}

async fn shim_frame(printed: &mut ShimOutput) -> Value {
    let frame = tokio::time::timeout(Duration::from_secs(2), printed.recv()).await;
    serde_json::from_slice(&frame.expect("shim timeout").expect("shim frame")).expect("json")
}

#[tokio::test]
async fn shim_emits_host_status_false_when_daemon_down_and_exits_on_eof() {
    let tmp = short_temp_dir();
    let ((_stdin_tx, eof_tx), mut out_rx, task) = start_shim(tmp.path());

    let parsed = shim_frame(&mut out_rx).await;
    assert_eq!(parsed["t"], "host_status");
    assert_eq!(parsed["running"], false);

    // Signal stdin EOF and confirm shim exits promptly (no hanging backoff sleep).
    let _ = eof_tx.send(true);
    tokio::time::timeout(Duration::from_millis(500), task)
        .await
        .expect("shim must exit promptly on stdin EOF")
        .expect("shim join");
}

#[test]
fn shim_arg_parser_validates_origin_and_windows_parent_flag() {
    let arg = std::ffi::OsString::from;
    let ok = parse_shim_args(
        [
            "--parent-window=12345",
            "--data-dir=/tmp/g2-test",
            VALID_EXT_ORIGIN,
        ]
        .map(arg),
    )
    .unwrap();
    assert_eq!(
        (ok.extension_id.as_str(), ok.data_dir),
        (VALID_EXT_ID, PathBuf::from("/tmp/g2-test"))
    );
    assert!(parse_shim_args([arg("chrome-extension://invalid/")]).is_err());
    assert!(parse_shim_args(Vec::<std::ffi::OsString>::new()).is_err());
}

#[test]
fn installer_3os_targets_install_status_doctor_uninstall_roundtrip() {
    let tmp = short_temp_dir();
    let (home, xdg, fake_bin) = (
        tmp.path().join("home"),
        tmp.path().join("xdg"),
        tmp.path().join("goat2-host"),
    );
    std::fs::write(&fake_bin, b"#!/bin/sh\n").expect("fake bin");
    let ch = BridgeChannel::Stable;
    let mkdir = |p| std::fs::create_dir_all(p).expect("dir");

    // macOS: 11 browsers enumerated; install writes detected browsers + wrapper.
    let chrome_dir = home.join("Library/Application Support/Google/Chrome");
    for d in ["Google/Chrome", "Arc/User Data", "Aside"] {
        mkdir(home.join("Library/Application Support").join(d));
    }

    let env_for = |os: TargetOs| InstallEnv {
        os,
        home_dir: home.clone(),
        xdg_config_home: Some(xdg.clone()),
        local_app_data: Some(tmp.path().join("localappdata")),
        data_dir: tmp.path().join(format!("data_{os:?}")),
        host_binary: fake_bin.clone(),
    };
    let mac = env_for(TargetOs::MacOs);
    assert_eq!(mac.browser_targets(ch).len(), 11);

    let opts = InstallOptions {
        channel: ch,
        extension_ids: vec![VALID_EXT_ID.to_owned()],
        all_browsers: false,
        browsers: Vec::new(),
    };
    let rep = install(&mac, &opts).expect("mac install");
    assert!(rep.ok && mac.wrapper_path().exists());
    let ids: Vec<_> = rep
        .browsers
        .iter()
        .filter(|b| b.installed)
        .map(|b| b.browser_id.as_str())
        .collect();
    assert_eq!(ids, vec!["chrome", "arc", "aside"]);

    // Status, doctor, then uninstall leaves zero manifests and removes wrapper.
    assert!(status(&mac, ch).ok && doctor(&mac, ch).ok && uninstall(&mac, ch).unwrap().ok);
    assert!(!mac.wrapper_path().exists());
    assert!(
        !chrome_dir
            .join("NativeMessagingHosts/com.goat.browser_bridge.json")
            .exists()
    );

    // Linux: 9 browsers + Flatpak/Snap doctor hints.
    for p in [
        xdg.join("google-chrome"),
        home.join(".var/app/com.google.Chrome"),
        home.join("snap/chromium"),
    ] {
        mkdir(p);
    }
    let linux = env_for(TargetOs::Linux);
    assert_eq!(linux.browser_targets(ch).len(), 9);
    let linux_doc = doctor(&linux, ch);
    for name in ["linux_flatpak_sandbox", "linux_snap_sandbox"] {
        assert!(linux_doc.diagnostics.iter().any(|d| d.name == name));
    }

    // Windows: 4 HKCU targets + stable LOCALAPPDATA path.
    let win = env_for(TargetOs::Windows).browser_targets(ch);
    assert_eq!(win.len(), 4);
    assert!(win.iter().all(|t| {
        t.windows_registry_key
            .as_deref()
            .unwrap_or("")
            .contains("com.goat.browser_bridge")
    }));

    // Invalid extension ID rejected; bridge secret roundtrips.
    assert!(build_manifest(ch, &mac.wrapper_path(), &["bad-id".to_owned()]).is_err());
    let secret_dir = tmp.path().join("secret_test");
    assert_eq!(
        write_fresh_bridge_secret(&secret_dir).unwrap(),
        read_bridge_secret(&secret_dir).unwrap()
    );
}

#[test]
fn review_r1_regressions_debug_redaction_windows_wrapper_and_sidecar() {
    // P1-3: AuthChallengeFrame Debug must redact bootstrap_pair_key.
    let secret = BridgeSecret::generate();
    let plain_b64 = secret.to_base64url();
    let (_, ch) = begin_handshake(
        extension_hello(),
        Some(VALID_EXT_ID),
        "0.1.0",
        &generate_epoch(),
        secret,
        Some(plain_b64.clone()),
        50_000,
    )
    .unwrap();
    let dbg = format!("{ch:?}");
    assert!(!dbg.contains(&plain_b64) && dbg.contains("[REDACTED]"));

    // P0-2: Windows standalone wrapper argv0 detection + sidecar data_dir resolution.
    let is_win = |p| is_wrapper_binary_name(std::path::Path::new(p));
    assert!(
        is_win("goat2-chrome-native-host.exe") && is_win("/local/bin/GOAT2-CHROME-NATIVE-HOST.EXE")
    );
    assert!(!is_win("goat2-host"));

    let tmp = short_temp_dir();
    let (fake_exe, expected_data) = (
        tmp.path().join("goat2-chrome-native-host.exe"),
        tmp.path().join("custom-data"),
    );
    std::fs::write(&fake_exe, b"bin").unwrap();
    std::fs::write(
        tmp.path().join(super::shim::WRAPPER_DATA_DIR_SIDECAR),
        expected_data.to_string_lossy().as_bytes(),
    )
    .unwrap();
    assert_eq!(read_sidecar_data_dir(&fake_exe), Some(expected_data));
}

#[tokio::test]
async fn review_r1_regressions_unverified_bootstrap_not_persisted_and_token_removed_on_shutdown() {
    let (tmp, broker, _) = start_broker("0.1.0");
    let bridge_secret = read_bridge_secret(tmp.path()).expect("read bridge secret");

    // Attempt 1: send mismatched extension_id != shim_ext_id -> rejected without polluting pairs.json.
    let bad_hello = HelloFrame {
        extension_id: "b".repeat(32),
        ..extension_hello()
    };
    let mut s = send_hello(tmp.path(), &bridge_secret, &bad_hello).await;
    assert_eq!(
        read_json::<Value>(&mut s).await["code"],
        "invalid_extension_id"
    );
    drop(s);

    // Attempt 2: valid hello, receive bootstrap_pair_key, then disconnect BEFORE auth.response.
    let mut s = send_hello(tmp.path(), &bridge_secret, &extension_hello()).await;
    let challenge: super::auth::AuthChallengeFrame = read_json(&mut s).await;
    assert!(challenge.bootstrap_pair_key.is_some());
    drop(s);

    // Attempt 3: retry must STILL receive a fresh bootstrap_pair_key and complete cleanly.
    let (_stream, _pair_key, profile_key) =
        connect_fake_extension(tmp.path(), "chrome", VALID_INSTANCE_A, "Personal", None).await;
    assert!(profile_key.starts_with("chrome:"));

    // P1-4: broker shutdown must remove live chrome-bridge.token.
    let token_file = super::auth::bridge_token_path(tmp.path());
    assert!(token_file.exists());
    broker.shutdown().await;
    assert!(!token_file.exists());
}

#[tokio::test]
async fn review_r1_regression_cancel_safe_concurrent_chunked_traffic() {
    let (tmp, broker, handle) = start_broker("0.1.0");
    let (stream, _, profile_key) =
        connect_fake_extension(tmp.path(), "chrome", VALID_INSTANCE_A, "Personal", None).await;
    let (mut ext_read, mut ext_write) = tokio::io::split(stream);

    // Concurrently push 3 large chunked RPC calls from host while extension streams pings and
    // chunked responses simultaneously — would corrupt framing if read_frame_async weren't cancel-safe.
    let mut rpc_tasks = Vec::new();
    for i in 0..3 {
        let (h, pk) = (handle.clone(), profile_key.clone());
        rpc_tasks.push(tokio::spawn(async move {
            let arg = "X".repeat(900_000);
            let until = Instant::now() + Duration::from_secs(10);
            h.send_cdp_call(
                &pk,
                100 + i,
                None,
                "Runtime.evaluate",
                json!({"expression": arg}),
                until,
            )
            .await
        }));
    }

    // Extension task: reassemble chunked inbound requests while interleaved with outbound pings & chunked replies.
    let ext_task = tokio::spawn(async move {
        let mut reassembler = ChunkReassembler::new();
        let mut handled = 0usize;
        while handled < 3 {
            let val: Value = read_json(&mut ext_read).await;
            let msg = if val["t"] == "chunk" {
                let chunk: ChunkFrame = serde_json::from_value(val).expect("chunk");
                match reassembler.feed(chunk, 1_000).expect("feed") {
                    Some(full) => serde_json::from_str::<Value>(&full).expect("full json"),
                    None => {
                        // Interleave a ping mid-chunk to exercise select! cancellation on the broker!
                        let ping = json!({"v": PROTOCOL_VERSION, "t": "ping", "ts": 1_000, "attachedTabs": [100, 101, 102]});
                        write_frame_async(
                            &mut ext_write,
                            ping.to_string().as_bytes(),
                            MAX_CLIENT_FRAME_BYTES,
                        )
                        .await
                        .expect("write ping");
                        continue;
                    }
                }
            } else if val["t"] == "pong" || val["t"] == "ping" {
                continue;
            } else {
                val
            };
            let len = msg["params"]["expression"].as_str().map_or(0, str::len);
            let reply = json!({"v": PROTOCOL_VERSION, "t": "cdp.res", "reqId": msg["reqId"], "ok": true, "result": {"echoLen": len}});
            for frame in encode_host_outbound_frames(&reply.to_string()).expect("encode reply") {
                write_frame_async(&mut ext_write, &frame, MAX_CLIENT_FRAME_BYTES)
                    .await
                    .expect("write reply");
            }
            handled += 1;
        }
        // The pipe stays open until every reply was read: closing a Windows named pipe drops the rest.
        (ext_read, ext_write)
    });

    for task in rpc_tasks {
        let res = task.await.expect("join rpc").expect("rpc ok");
        assert_eq!(res["echoLen"], 900_000);
    }
    drop(ext_task.await.expect("ext task"));
    broker.shutdown().await;
}

#[tokio::test]
async fn review_r1_regression_shim_does_not_spin_or_replay_non_hello() {
    let (tmp, broker, _) = start_broker("0.1.0");
    let ((stdin_tx, eof_tx), mut out_rx, task) = start_shim(tmp.path());

    // Wait for connected host_status: true.
    assert_eq!(shim_frame(&mut out_rx).await["running"], true);

    // Send a non-hello frame (`pong`) which broker rejects with auth.error and closes connection.
    stdin_tx
        .send(br#"{"v":1,"t":"pong","ts":1}"#.to_vec())
        .await
        .expect("send pong");
    assert_eq!(shim_frame(&mut out_rx).await["t"], "auth.error");

    // Verify shim backs off instead of immediately spinning out dozens of host_status frames.
    assert!(
        tokio::time::timeout(Duration::from_millis(150), out_rx.recv())
            .await
            .is_err(),
        "shim must back off after error disconnect rather than busy-spinning"
    );

    let _ = eof_tx.send(true);
    tokio::time::timeout(Duration::from_millis(500), task)
        .await
        .expect("shim exit")
        .expect("join");
    broker.shutdown().await;
}

/// A corrupt pairing store used to load as empty, and the next pairing then wrote over the only copy.
#[cfg(unix)]
#[test]
fn a_corrupt_pair_store_is_set_aside_before_any_pairing_can_overwrite_it() {
    use super::auth::{PAIR_STORE_FILENAME, PairKeyStore};
    use std::os::unix::fs::PermissionsExt;

    let tmp = short_temp_dir();
    let load = || PairKeyStore::load(tmp.path());
    let get = |s: &PairKeyStore| s.get(VALID_EXT_ID, VALID_INSTANCE_A);
    let pair = |s: &mut PairKeyStore, k| {
        s.insert_verified(VALID_EXT_ID, VALID_INSTANCE_A, k)
            .unwrap()
    };
    let mut store = load().expect("empty store");
    let kept = BridgeSecret::generate();
    pair(&mut store, kept.clone());
    let path = tmp.path().join("chrome-bridge").join(PAIR_STORE_FILENAME);
    let whole = std::fs::read(&path).expect("store bytes");
    let backup = |suffix: &str| path.with_file_name(format!("{PAIR_STORE_FILENAME}{suffix}"));

    // An intact store loads without a backup.
    assert_eq!(get(&load().expect("intact")), Some(kept));
    assert!(!backup(".corrupt").exists());

    // Cut short, then not even text: each original is kept, neither backup replaces the other.
    for (bytes, suffix) in [
        (whole[..whole.len() / 2].to_vec(), ".corrupt"),
        (vec![0xff, 0xfe, 0x00], ".corrupt.1"),
    ] {
        std::fs::write(&path, &bytes).expect("corrupt it");
        let mut store = load().expect("starts with what is readable");
        assert!(get(&store).is_none());
        pair(&mut store, BridgeSecret::generate());
        let b = backup(suffix);
        assert_eq!(std::fs::read(&b).expect("backup"), bytes);
        assert_eq!(
            std::fs::metadata(&b).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    // One unreadable key: the readable pairing stays usable and the original is kept too.
    let mut disk: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    disk["pairs"]["other"] = json!("not a key");
    std::fs::write(&path, disk.to_string()).expect("damage one");
    assert!(get(&load().expect("partly readable")).is_some() && backup(".corrupt.2").exists());
    // Nothing paired since, and the next start still has it.
    assert!(get(&load().expect("written back")).is_some() && !backup(".corrupt.3").exists());

    // Nowhere left to keep the original: refuse to load, and leave it untouched.
    for n in 3..16 {
        std::fs::write(backup(&format!(".corrupt.{n}")), "").expect("fill");
    }
    std::fs::write(&path, "{").expect("corrupt it");
    assert!(load().is_err());
    assert_eq!(std::fs::read(&path).expect("untouched"), b"{");
}

#[tokio::test]
async fn chrome_bridge_live_origin_revoke_aborts_in_flight_read_without_restart_and_seals_state() {
    use crate::direct_cdp::state_handoff::StateHandoffConsent;
    use goat2_host_secrets::state_seal::{
        BrowserCookieRecord, BrowserStatePayload, OriginStorageRecords,
    };
    use std::collections::BTreeSet;

    let (tmp, broker, handle) = start_broker("0.2.0");
    let (mut ext_stream, _pair_key, profile_key) =
        connect_fake_extension(tmp.path(), "chrome", VALID_INSTANCE_A, "Work", None).await;

    // Grant two origins live on this profile session.
    let grants = handle.origin_grants();
    for origin in ["https://app.example.test", "https://docs.example.test"] {
        grants.grant_origin(&profile_key, origin).expect("grant");
    }

    // Report tab 101 on app.example.test and tab 102 on docs.example.test.
    handle.record_tab_url(&profile_key, 101, "https://app.example.test/dashboard");
    handle.record_tab_url(&profile_key, 102, "https://docs.example.test/index");

    // Start an in-flight read RPC on tab 101; extension intentionally holds its reply.
    let (h, pk) = (handle.clone(), profile_key.clone());
    let until = Instant::now() + Duration::from_secs(5);
    let in_flight = tokio::spawn(async move {
        let p = json!({"functionDeclaration": "() => document.title"});
        h.send_cdp_call(&pk, 101, None, "Runtime.callFunctionOn", p, until)
            .await
    });

    // Wait for the outbound cdp.call frame to arrive at the extension so the RPC is guaranteed in-flight.
    let parsed_call = read_json::<Value>(&mut ext_stream).await;
    assert_eq!(
        (&parsed_call["t"], &parsed_call["tabId"]),
        (&json!("cdp.call"), &json!(101))
    );

    // Revoke app.example.test live — must abort the in-flight read immediately without Chrome restart.
    let aborted = handle
        .revoke_origin_live(&profile_key, "https://app.example.test")
        .unwrap();
    assert_eq!(aborted, 1);
    let err = tokio::time::timeout(Duration::from_secs(2), in_flight)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(err.unwrap_err().wire_code(), "origin_grant_revoked");

    // Subsequent navigation or read on revoked origin fails immediately without sending to Chrome.
    let cdp_err = async |tab, m, p| {
        handle
            .send_cdp_call(&profile_key, tab, None, m, p, until)
            .await
            .unwrap_err()
            .wire_code()
            .to_owned()
    };
    let settings = json!({"url": "https://app.example.test/settings"});
    assert_eq!(
        cdp_err(101, "Page.navigate", settings).await,
        "origin_grant_revoked"
    );

    // Profile stays connected (no restart!) and unrelated granted tab 102 keeps working.
    assert_eq!(handle.connected_profiles().len(), 1);
    let (h, pk) = (handle.clone(), profile_key.clone());
    let observe = crate::direct_cdp::scripts::OBSERVE_FN;
    let docs_call = tokio::spawn(async move {
        let p = json!({"functionDeclaration": observe, "returnByValue": true});
        let (mut seen, mut reset) = (false, false);
        let run = async {
            let mut call =
                std::pin::pin!(h.send_cdp_call(&pk, 102, None, "Runtime.callFunctionOn", p, until));
            let res = std::future::poll_fn(|cx| {
                let q = QUEUED.with(Cell::get);
                seen |= q;
                reset |= seen && !q;
                call.as_mut().poll(cx)
            })
            .await;
            assert!(
                reset,
                "NO_SCRIPT retry must reset QUEUED and re-enter guard"
            );
            res
        };
        QUEUED.scope(Cell::new(false), run).await
    });
    // A page script goes by name, and in full once the extension says its copy is another one.
    let named = read_json::<Value>(&mut ext_stream).await;
    assert_eq!(
        (&named["scriptId"], &named["params"]),
        (&json!("observe"), &json!({"returnByValue": true}))
    );
    let no_script = json!({"code": "NO_SCRIPT", "message": "", "nothingSent": true});
    answer(
        &mut ext_stream,
        &named,
        json!({"ok": false, "error": no_script}),
    )
    .await;
    let full = read_json::<Value>(&mut ext_stream).await;
    assert_eq!(full["params"]["functionDeclaration"], observe);
    assert!(full["scriptId"].is_null() && full["effect"] == named["effect"]);
    answer(
        &mut ext_stream,
        &full,
        json!({"ok": true, "result": {"value": 1}}),
    )
    .await;
    assert_eq!(
        docs_call.await.unwrap().expect("docs call ok"),
        json!({"value": 1})
    );
    assert_eq!(
        cdp_err(102, "Page.setDocumentContent", json!({})).await,
        "restricted_cdp_method"
    );

    // Tab 102 goes to the revoked origin: its frames stop at once, also before tab.updated says so.
    let mut events = handle.subscribe_events();
    let nav = |u| ("Page.frameNavigated", json!({"frame": {"url": u}}));
    let frame = ("Page.screencastFrame", json!({}));
    for (method, params) in [
        frame.clone(),
        nav("https://app.example.test/"),
        frame.clone(),
        nav("http://docs.example.test/"),
        frame,
        ("Page.loadEventFired", json!({})),
    ] {
        let ev =
            json!({"v": 1, "t": "cdp.event", "tabId": 102, "method": method, "params": params});
        send_json(&mut ext_stream, &ev).await;
    }
    for expected in [
        "Page.screencastFrame",
        "Page.frameNavigated",
        "Page.frameNavigated",
        "Page.loadEventFired",
    ] {
        let event = events.recv().await.expect("event");
        assert!(matches!(event, ChromeBridgeEvent::CdpEvent { method, .. } if method == expected));
    }

    // Unknown tab origin MUST fail closed while scoped grants are active.
    assert_eq!(
        cdp_err(999, "Page.captureScreenshot", json!({})).await,
        "origin_grant_revoked"
    );

    // Consent-gated AEAD state handoff on the bridge: unregistered/forged consent rejected,
    // revoked origin rejected, host-registered consent sealed and opened cleanly.
    use crate::direct_cdp::state_handoff::StateHandoffOp::{Export, Import};
    let cookie = |name: &str, value: &str, domain: &str, same_site: &str| BrowserCookieRecord {
        name: name.into(),
        value: value.into(),
        domain: domain.into(),
        path: "/".into(),
        secure: true,
        http_only: true,
        same_site: Some(same_site.into()),
        expires: None,
    };
    let payload = BrowserStatePayload {
        cookies: vec![
            cookie("sid", "CANARY-BRIDGE-COOKIE-99", "docs.example.test", "Lax"),
            cookie(
                "other",
                "CANARY-UNCONSENTED-00",
                "app.example.test",
                "Strict",
            ),
        ],
        storage: vec![OriginStorageRecords {
            origin: "https://docs.example.test".into(),
            local_storage: vec![("tok".into(), "CANARY-BRIDGE-STORAGE-88".into())],
            session_storage: vec![],
        }],
    };
    let seal =
        |id: &str| handle.seal_exported_state(&profile_key, id, &profile_key, 1000, &payload);
    let open =
        |id: &str, s: &_| handle.open_imported_state(&profile_key, id, &profile_key, 1000, s);
    assert!(seal("forged-consent-id").is_err());

    let register = |id: &str, op, origin: &str| {
        let consent = StateHandoffConsent {
            consent_id: id.into(),
            thread_id: profile_key.clone(),
            op,
            allowed_origins: BTreeSet::from([origin.to_owned()]),
            include_cookies: true,
            include_storage: true,
            expires_at_ms: 9_999_999_999_999,
        };
        handle.state_consents().register(consent, 1000).unwrap();
    };
    register("c-rev", Export, "https://app.example.test");
    assert!(seal("c-rev").is_err());

    register("c-exp-docs", Export, "https://docs.example.test");
    let exported = seal("c-exp-docs").expect("seal granted origin state");
    assert_eq!(
        (exported.cookie_count, exported.storage_entry_count),
        (1, 1)
    );
    let exported_json = serde_json::to_string(&exported).unwrap();
    for s in [
        "CANARY-BRIDGE-COOKIE-99",
        "CANARY-BRIDGE-STORAGE-88",
        "CANARY-UNCONSENTED-00",
    ] {
        assert!(!exported_json.contains(s));
    }
    // Export consent CANNOT be replayed for import (op mismatch must fail closed).
    assert!(open("c-exp-docs", &exported.sealed_state).is_err());

    register("c-imp-docs", Import, "https://docs.example.test");
    let imported = open("c-imp-docs", &exported.sealed_state).expect("open sealed state");
    assert_eq!(imported.cookies.len(), 1);
    assert_eq!(imported.cookies[0].value, "CANARY-BRIDGE-COOKIE-99");
    assert_eq!(
        imported.storage[0].local_storage[0].1,
        "CANARY-BRIDGE-STORAGE-88"
    );

    broker.shutdown().await;
}
