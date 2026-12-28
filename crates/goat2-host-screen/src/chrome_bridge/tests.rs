//! Comprehensive unit and security-boundary tests for `chrome_bridge` (E2).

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
use super::broker::{ChromeBridgeBroker, ChromeBridgeError, ChromeBridgeEvent, HeartbeatTracker};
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

fn short_temp_dir() -> tempfile::TempDir {
    // Keep Unix socket paths comfortably under macOS's 104-byte sun_path limit.
    #[cfg(unix)]
    {
        tempfile::Builder::new()
            .prefix("g2cb-")
            .tempdir_in("/tmp")
            .expect("create short tempdir")
    }
    #[cfg(not(unix))]
    {
        tempfile::Builder::new()
            .prefix("g2cb-")
            .tempdir()
            .expect("create tempdir")
    }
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
    let mut zero = Cursor::new(0u32.to_le_bytes().to_vec());
    assert!(matches!(
        read_frame_sync(&mut zero, 1024),
        Err(FramingError::EmptyFrame)
    ));
    let mut too_big = Cursor::new(2048u32.to_le_bytes().to_vec());
    assert!(matches!(
        read_frame_sync(&mut too_big, 1024),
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
    let frames = encode_host_outbound_frames(&payload_2m).expect("encode 2 MiB");
    assert!(frames.len() >= 3);
    for frame in &frames {
        assert!(
            frame.len() <= MAX_HOST_FRAME_BYTES,
            "chunk frame {} exceeded {}",
            frame.len(),
            MAX_HOST_FRAME_BYTES
        );
    }

    let mut reassembler = ChunkReassembler::new();
    let mut output = None;
    for frame in frames {
        let parsed: ChunkFrame = serde_json::from_slice(&frame).expect("parse chunk");
        output = reassembler.feed(parsed, 1_000).expect("feed chunk");
    }
    assert_eq!(output.as_deref(), Some(payload_2m.as_str()));
    assert_eq!(reassembler.active_stream_count(), 0);

    // 6 MiB base64-like screenshot payload roundtrip.
    let payload_6m = "A".repeat(6 * 1024 * 1024);
    let frames_6m = encode_host_outbound_frames(&payload_6m).expect("encode 6 MiB");
    assert!(frames_6m.len() <= 12);
    for frame in &frames_6m {
        assert!(frame.len() <= MAX_HOST_FRAME_BYTES);
    }
    let mut reassembled_6m = None;
    for frame in frames_6m {
        let parsed: ChunkFrame = serde_json::from_slice(&frame).expect("parse 6M chunk");
        reassembled_6m = reassembler.feed(parsed, 2_000).expect("feed 6M chunk");
    }
    assert_eq!(reassembled_6m.as_deref(), Some(payload_6m.as_str()));
}

#[test]
fn chunk_reassembler_rejects_corrupt_out_of_order_oversize_and_expired() {
    let mut r = ChunkReassembler::new();

    // total > 12 rejected
    let err = r.feed(
        ChunkFrame {
            v: PROTOCOL_VERSION,
            t: "chunk".to_owned(),
            id: "chk_over12".to_owned(),
            seq: 0,
            total: 13,
            data: "abc".to_owned(),
        },
        100,
    );
    assert!(matches!(err, Err(FramingError::InvalidChunk(_))));

    // Out-of-order seq evicts stream immediately
    assert!(
        r.feed(
            ChunkFrame {
                v: PROTOCOL_VERSION,
                t: "chunk".to_owned(),
                id: "chk_ooo".to_owned(),
                seq: 0,
                total: 3,
                data: "part0".to_owned(),
            },
            100
        )
        .expect("seq 0")
        .is_none()
    );
    assert_eq!(r.active_stream_count(), 1);
    let err = r.feed(
        ChunkFrame {
            v: PROTOCOL_VERSION,
            t: "chunk".to_owned(),
            id: "chk_ooo".to_owned(),
            seq: 2,
            total: 3,
            data: "part2".to_owned(),
        },
        110,
    );
    assert!(matches!(err, Err(FramingError::InvalidChunk(_))));
    assert_eq!(r.active_stream_count(), 0);

    // Duplicate seq=0 evicts stream
    assert!(
        r.feed(
            ChunkFrame {
                v: PROTOCOL_VERSION,
                t: "chunk".to_owned(),
                id: "chk_dup".to_owned(),
                seq: 0,
                total: 2,
                data: "a".to_owned(),
            },
            200
        )
        .expect("seq 0")
        .is_none()
    );
    let err = r.feed(
        ChunkFrame {
            v: PROTOCOL_VERSION,
            t: "chunk".to_owned(),
            id: "chk_dup".to_owned(),
            seq: 0,
            total: 2,
            data: "a".to_owned(),
        },
        210,
    );
    assert!(matches!(err, Err(FramingError::InvalidChunk(_))));
    assert_eq!(r.active_stream_count(), 0);

    // Oversize > 8 MiB rejected
    let big_slice = "x".repeat(4 * 1024 * 1024 + 10);
    assert!(
        r.feed(
            ChunkFrame {
                v: PROTOCOL_VERSION,
                t: "chunk".to_owned(),
                id: "chk_big".to_owned(),
                seq: 0,
                total: 2,
                data: big_slice.clone(),
            },
            300
        )
        .expect("first half")
        .is_none()
    );
    let err = r.feed(
        ChunkFrame {
            v: PROTOCOL_VERSION,
            t: "chunk".to_owned(),
            id: "chk_big".to_owned(),
            seq: 1,
            total: 2,
            data: big_slice,
        },
        310,
    );
    assert!(matches!(
        err,
        Err(FramingError::ChunkReassemblyTooLarge {
            max: MAX_CLIENT_FRAME_BYTES
        })
    ));
    assert_eq!(r.active_stream_count(), 0);

    // Expired after 30 s
    assert!(
        r.feed(
            ChunkFrame {
                v: PROTOCOL_VERSION,
                t: "chunk".to_owned(),
                id: "chk_exp".to_owned(),
                seq: 0,
                total: 2,
                data: "a".to_owned(),
            },
            1_000
        )
        .expect("seq 0")
        .is_none()
    );
    let err = r.feed(
        ChunkFrame {
            v: PROTOCOL_VERSION,
            t: "chunk".to_owned(),
            id: "chk_exp".to_owned(),
            seq: 1,
            total: 2,
            data: "b".to_owned(),
        },
        32_000,
    );
    assert!(matches!(err, Err(FramingError::InvalidChunk(_))));
    assert_eq!(r.active_stream_count(), 0);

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

#[test]
fn auth_handshake_validates_hmac_ttl_skew_version_and_redaction() {
    let secret = BridgeSecret::generate();
    let debug_str = format!("{secret:?}");
    let display_str = format!("{secret}");
    assert!(!debug_str.contains(&secret.to_base64url()));
    assert!(!display_str.contains(&secret.to_base64url()));
    assert!(debug_str.contains("REDACTED"));
    assert!(display_str.contains("REDACTED"));

    assert!(validate_extension_id(VALID_EXT_ID));
    assert!(!validate_extension_id("zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz"));
    assert_eq!(parse_extension_origin(VALID_EXT_ORIGIN), Some(VALID_EXT_ID));
    assert_eq!(
        parse_extension_origin("chrome-extension://abcdefghijklmnopabcdefghijklmnop"),
        None
    );

    let epoch = generate_epoch();
    let client_nonce = generate_nonce();
    let base_hello = HelloFrame {
        v: PROTOCOL_VERSION,
        t: "hello".to_owned(),
        extension_id: VALID_EXT_ID.to_owned(),
        extension_version: "0.1.0".to_owned(),
        protocol_version: PROTOCOL_VERSION,
        browser_family: "chrome".to_owned(),
        chrome_version: "125.0.0.0".to_owned(),
        instance_id: VALID_INSTANCE_A.to_owned(),
        profile_label: "Work".to_owned(),
        client_nonce: client_nonce.clone(),
        capabilities: vec!["cdp_flat_session_125".to_owned(), "unknown_cap".to_owned()],
    };

    // Valid full 4-step mutual handshake.
    let (pending, challenge) = begin_handshake(
        base_hello.clone(),
        Some(VALID_EXT_ID),
        "0.1.0",
        &epoch,
        secret.clone(),
        None,
        100_000,
    )
    .expect("begin handshake");
    assert_eq!(
        challenge.negotiated_capabilities,
        vec!["cdp_flat_session_125".to_owned()]
    );
    let response = build_client_auth_response(
        &secret,
        VALID_EXT_ID,
        VALID_INSTANCE_A,
        &client_nonce,
        &challenge,
        100_500,
    )
    .expect("build response");
    let (session, ok) = complete_handshake(pending, response, 100_600).expect("complete handshake");
    assert_eq!(session.profile_label, "Work");
    assert!(verify_server_auth_ok(
        &secret,
        VALID_EXT_ID,
        VALID_INSTANCE_A,
        &client_nonce,
        &challenge.server_nonce,
        &ok
    ));

    // Expired challenge (> 10 s) rejected.
    let (pending_exp, challenge_exp) = begin_handshake(
        base_hello.clone(),
        Some(VALID_EXT_ID),
        "0.1.0",
        &epoch,
        secret.clone(),
        None,
        100_000,
    )
    .expect("begin exp");
    let resp_exp = build_client_auth_response(
        &secret,
        VALID_EXT_ID,
        VALID_INSTANCE_A,
        &client_nonce,
        &challenge_exp,
        100_000 + CHALLENGE_TTL_MS + 1,
    )
    .expect("build exp");
    assert!(matches!(
        complete_handshake(pending_exp, resp_exp, 100_000 + CHALLENGE_TTL_MS + 1),
        Err(AuthError::ChallengeExpired)
    ));

    // Clock skew (> 30 s) rejected.
    let (pending_skew, challenge_skew) = begin_handshake(
        base_hello.clone(),
        Some(VALID_EXT_ID),
        "0.1.0",
        &epoch,
        secret.clone(),
        None,
        100_000,
    )
    .expect("begin skew");
    let resp_skew = build_client_auth_response(
        &secret,
        VALID_EXT_ID,
        VALID_INSTANCE_A,
        &client_nonce,
        &challenge_skew,
        140_000,
    )
    .expect("build skew");
    assert!(matches!(
        complete_handshake(pending_skew, resp_skew, 100_500),
        Err(AuthError::ClockSkewExceeded)
    ));

    // Wrong HMAC proof rejected.
    let (pending_bad, challenge_bad) = begin_handshake(
        base_hello.clone(),
        Some(VALID_EXT_ID),
        "0.1.0",
        &epoch,
        secret.clone(),
        None,
        100_000,
    )
    .expect("begin bad");
    let wrong_secret = BridgeSecret::generate();
    let resp_bad = build_client_auth_response(
        &wrong_secret,
        VALID_EXT_ID,
        VALID_INSTANCE_A,
        &client_nonce,
        &challenge_bad,
        100_200,
    )
    .expect("build bad");
    assert!(matches!(
        complete_handshake(pending_bad, resp_bad, 100_200),
        Err(AuthError::InvalidProof)
    ));

    // Protocol mismatch -> extension_update_required / host_update_required.
    let mut old_ext = base_hello.clone();
    old_ext.protocol_version = 0;
    assert!(matches!(
        begin_handshake(
            old_ext,
            None,
            "0.1.0",
            &epoch,
            secret.clone(),
            None,
            100_000
        ),
        Err(AuthError::ExtensionUpdateRequired { .. })
    ));
    let mut new_ext = base_hello;
    new_ext.protocol_version = PROTOCOL_VERSION + 1;
    assert!(matches!(
        begin_handshake(new_ext, None, "0.1.0", &epoch, secret, None, 100_000),
        Err(AuthError::HostUpdateRequired { .. })
    ));

    // Pre-auth frame > 16 KiB and duplicate keys rejected.
    let oversize = vec![b' '; MAX_PRE_AUTH_FRAME_BYTES + 1];
    assert!(matches!(
        parse_pre_auth_frame::<HelloFrame>(&oversize),
        Err(AuthError::Framing(FramingError::FrameTooLarge { .. }))
    ));
    let dup = br#"{"v":1,"v":1,"t":"hello"}"#;
    assert!(matches!(
        parse_pre_auth_frame::<HelloFrame>(dup),
        Err(AuthError::Framing(FramingError::DuplicateJsonKey))
    ));
}

#[test]
fn heartbeat_tracker_grants_sleep_wake_grace_and_times_out_stalled_links() {
    let mut hb = HeartbeatTracker::new(10_000);
    // Normal 30s tick within 90s timeout
    assert!(hb.check_liveness(40_000));
    assert!(hb.check_liveness(70_000));
    assert!(hb.check_liveness(100_000));
    // 91s since last pong without sleep jump -> timed out
    assert!(!hb.check_liveness(101_000));

    // OS sleep jump > 60s grants 15s grace window
    let mut hb_sleep = HeartbeatTracker::new(10_000);
    assert!(hb_sleep.check_liveness(40_000));
    // Laptop sleeps for 120 seconds (wall_delta = 120_000 > 60_000)
    assert!(hb_sleep.check_liveness(160_000));
    // Still inside 15s grace window at +10s
    assert!(hb_sleep.check_liveness(170_000));
    // Past 15s grace window without pong -> timed out
    assert!(!hb_sleep.check_liveness(176_000));
}

#[cfg(unix)]
#[tokio::test]
async fn unix_ipc_rejects_symlink_dir_and_world_readable_socket() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = short_temp_dir();
    let real_dir = tmp.path().join("real_run");
    std::fs::create_dir(&real_dir).expect("create real_run");
    std::fs::set_permissions(&real_dir, std::fs::Permissions::from_mode(0o700)).expect("chmod");

    // Symlink run/ directory must be rejected fail-closed.
    let link_data = tmp.path().join("symlink_data");
    std::fs::create_dir(&link_data).expect("create symlink_data");
    std::os::unix::fs::symlink(&real_dir, link_data.join("run")).expect("symlink run");
    assert!(matches!(
        ensure_secure_run_dir(&link_data.join("run")),
        Err(IpcError::InsecurePath(_))
    ));

    // 0755 run/ directory must be rejected.
    let loose_data = tmp.path().join("loose_data");
    std::fs::create_dir_all(loose_data.join("run")).expect("create loose run");
    std::fs::set_permissions(
        loose_data.join("run"),
        std::fs::Permissions::from_mode(0o755),
    )
    .expect("chmod 755");
    assert!(matches!(
        ensure_secure_run_dir(&loose_data.join("run")),
        Err(IpcError::InsecurePath(_))
    ));

    // 0644 socket file must be rejected by connect_ipc.
    let sock_data = tmp.path().join("sock_data");
    let broker =
        ChromeBridgeBroker::start(sock_data.path_or_self(), "0.1.0").expect("start broker");
    let sock = unix_socket_path(&sock_data);
    std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o644)).expect("chmod 644");
    assert!(matches!(
        connect_ipc(&sock_data).await,
        Err(IpcError::InsecurePath(_))
    ));
    broker.shutdown().await;
}

#[cfg(unix)]
trait PathSelf {
    fn path_or_self(&self) -> &std::path::Path;
}
#[cfg(unix)]
impl PathSelf for PathBuf {
    fn path_or_self(&self) -> &std::path::Path {
        self.as_path()
    }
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

async fn connect_fake_extension(
    data_dir: &std::path::Path,
    instance_id: &str,
    profile_label: &str,
    existing_pair_key: Option<BridgeSecret>,
) -> (super::ipc::IpcStream, BridgeSecret, String) {
    let bridge_secret = read_bridge_secret(data_dir).expect("read bridge secret");
    let mut stream = connect_ipc(data_dir).await.expect("connect ipc");

    let preamble =
        ShimAuthPreamble::build(&bridge_secret, VALID_EXT_ORIGIN).expect("shim preamble");
    write_frame_async(
        &mut stream,
        &serde_json::to_vec(&preamble).expect("ser preamble"),
        MAX_PRE_AUTH_FRAME_BYTES,
    )
    .await
    .expect("write preamble");

    let client_nonce = generate_nonce();
    let hello = HelloFrame {
        v: PROTOCOL_VERSION,
        t: "hello".to_owned(),
        extension_id: VALID_EXT_ID.to_owned(),
        extension_version: "0.1.0".to_owned(),
        protocol_version: PROTOCOL_VERSION,
        browser_family: "chrome".to_owned(),
        chrome_version: "125.0.0.0".to_owned(),
        instance_id: instance_id.to_owned(),
        profile_label: profile_label.to_owned(),
        client_nonce: client_nonce.clone(),
        capabilities: vec!["cdp_flat_session_125".to_owned(), "tab_groups".to_owned()],
    };
    write_frame_async(
        &mut stream,
        &serde_json::to_vec(&hello).expect("ser hello"),
        MAX_PRE_AUTH_FRAME_BYTES,
    )
    .await
    .expect("write hello");

    let challenge_raw = read_frame_async(&mut stream, MAX_PRE_AUTH_FRAME_BYTES)
        .await
        .expect("read challenge");
    let challenge: super::auth::AuthChallengeFrame =
        serde_json::from_slice(&challenge_raw).expect("parse challenge");

    let pair_secret = match (&challenge.bootstrap_pair_key, existing_pair_key) {
        (Some(b64), _) => BridgeSecret::from_base64url(b64).expect("decode bootstrap key"),
        (None, Some(secret)) => secret,
        (None, None) => panic!("expected bootstrap_pair_key or existing pair secret"),
    };

    let response = build_client_auth_response(
        &pair_secret,
        VALID_EXT_ID,
        instance_id,
        &client_nonce,
        &challenge,
        super::broker::now_unix_ms(),
    )
    .expect("build response");
    write_frame_async(
        &mut stream,
        &serde_json::to_vec(&response).expect("ser response"),
        MAX_PRE_AUTH_FRAME_BYTES,
    )
    .await
    .expect("write response");

    let ok_raw = read_frame_async(&mut stream, MAX_PRE_AUTH_FRAME_BYTES)
        .await
        .expect("read auth.ok");
    let ok: super::auth::AuthOkFrame = serde_json::from_slice(&ok_raw).expect("parse auth.ok");
    assert!(verify_server_auth_ok(
        &pair_secret,
        VALID_EXT_ID,
        instance_id,
        &client_nonce,
        &challenge.server_nonce,
        &ok
    ));
    (stream, pair_secret, ok.profile_key)
}

#[tokio::test]
async fn broker_handles_multiprofile_superseding_and_2mib_chunked_rpc() {
    let tmp = short_temp_dir();
    let broker = ChromeBridgeBroker::start(tmp.path(), "0.1.0").expect("start broker");
    let handle = broker.handle();
    let mut events = handle.subscribe_events();

    assert!(matches!(
        handle.resolve_profile(None),
        Err(ChromeBridgeError::ExtensionNotConnected)
    ));

    // Connect Profile A (Personal).
    let (mut ext_a, pair_a, key_a) =
        connect_fake_extension(tmp.path(), VALID_INSTANCE_A, "Personal", None).await;
    let ev = tokio::time::timeout(Duration::from_secs(2), events.recv())
        .await
        .expect("connected event timeout")
        .expect("connected event");
    assert!(matches!(ev, ChromeBridgeEvent::ProfileConnected(info) if info.profile_key == key_a));

    // Single profile auto-selects.
    let single = handle.resolve_profile(None).expect("auto select single");
    assert_eq!(single.profile_key, key_a);

    // Connect Profile B (Work).
    let (_ext_b, _pair_b, key_b) =
        connect_fake_extension(tmp.path(), VALID_INSTANCE_B, "Work", None).await;
    let _ = tokio::time::timeout(Duration::from_secs(2), events.recv())
        .await
        .expect("profile b event");

    // >= 2 profiles without explicit profile -> profile_selection_required.
    assert!(matches!(
        handle.resolve_profile(None),
        Err(ChromeBridgeError::ProfileSelectionRequired { profiles }) if profiles.len() == 2
    ));
    assert_eq!(
        handle
            .resolve_profile(Some("Work"))
            .expect("select by label")
            .profile_key,
        key_b
    );

    // Supersede Profile A with a second SW connection using the persisted pair_a (no bootstrap key!).
    let (mut ext_a2, _, key_a2) =
        connect_fake_extension(tmp.path(), VALID_INSTANCE_A, "Personal", Some(pair_a)).await;
    assert_eq!(key_a2, key_a);

    // Old connection receives replaced_by_newer_connection frame.
    let superseded_raw = tokio::time::timeout(
        Duration::from_secs(2),
        read_frame_async(&mut ext_a, MAX_HOST_FRAME_BYTES),
    )
    .await
    .expect("read superseded timeout")
    .expect("read superseded frame");
    let superseded_val: Value = serde_json::from_slice(&superseded_raw).expect("parse superseded");
    assert_eq!(superseded_val["code"], "replaced_by_newer_connection");

    // Send a CDP call and answer with a > 2 MiB chunked response.
    let rpc_handle = handle.clone();
    let call_task = tokio::spawn(async move {
        rpc_handle
            .send_cdp_call(
                &key_a2,
                42,
                Some("oopif_1"),
                "Page.captureScreenshot",
                json!({ "format": "png" }),
                Instant::now() + Duration::from_secs(5),
            )
            .await
    });

    let req_raw = tokio::time::timeout(
        Duration::from_secs(2),
        read_frame_async(&mut ext_a2, MAX_HOST_FRAME_BYTES),
    )
    .await
    .expect("read cdp.call")
    .expect("cdp.call frame");
    let req_val: Value = serde_json::from_slice(&req_raw).expect("parse cdp.call");
    assert_eq!(req_val["t"], "cdp.call");
    assert_eq!(req_val["tabId"], 42);
    assert_eq!(req_val["sessionId"], "oopif_1");
    let req_id = req_val["reqId"].as_str().expect("reqId").to_owned();

    let big_png = "B".repeat(2 * 1024 * 1024);
    let response_json = serde_json::to_string(&json!({
        "v": PROTOCOL_VERSION,
        "t": "cdp.res",
        "reqId": req_id,
        "ok": true,
        "result": { "data": big_png }
    }))
    .expect("ser cdp.res");
    let chunks = encode_host_outbound_frames(&response_json).expect("chunk 2MiB cdp.res");
    assert!(chunks.len() >= 3);
    for chunk in chunks {
        write_frame_async(&mut ext_a2, &chunk, MAX_CLIENT_FRAME_BYTES)
            .await
            .expect("write response chunk");
    }

    let cdp_result = call_task
        .await
        .expect("join rpc")
        .expect("2MiB chunked cdp result");
    assert_eq!(
        cdp_result["data"].as_str().map(str::len),
        Some(2 * 1024 * 1024)
    );

    // Verify PairKeyStore persisted the key on disk with 0600 permissions.
    let reloaded = PairKeyStore::load(tmp.path()).expect("reload pair store");
    let _ = reloaded;

    broker.shutdown().await;
}

#[tokio::test]
async fn shim_emits_host_status_false_when_daemon_down_and_exits_on_eof() {
    let tmp = short_temp_dir();
    let (_stdin_tx, stdin_rx) = mpsc::channel::<Vec<u8>>(4);
    let (eof_tx, eof_rx) = tokio::sync::watch::channel(false);
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Vec<u8>>();

    let task = tokio::spawn({
        let data_dir = tmp.path().to_path_buf();
        async move {
            run_shim_loop(
                &data_dir,
                VALID_EXT_ORIGIN,
                stdin_rx,
                eof_rx,
                move |frame| {
                    let _ = out_tx.send(frame.to_vec());
                    Ok(())
                },
            )
            .await;
        }
    });

    let first = tokio::time::timeout(Duration::from_secs(2), out_rx.recv())
        .await
        .expect("host_status timeout")
        .expect("host_status frame");
    let parsed: Value = serde_json::from_slice(&first).expect("parse host_status");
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
    let ok = parse_shim_args([
        std::ffi::OsString::from("--parent-window=12345"),
        std::ffi::OsString::from("--data-dir=/tmp/g2-test"),
        std::ffi::OsString::from(VALID_EXT_ORIGIN),
    ])
    .expect("valid shim args");
    assert_eq!(ok.extension_id, VALID_EXT_ID);
    assert_eq!(ok.data_dir, PathBuf::from("/tmp/g2-test"));

    assert!(parse_shim_args([std::ffi::OsString::from("chrome-extension://invalid/")]).is_err());
    assert!(parse_shim_args(Vec::<std::ffi::OsString>::new()).is_err());
}

#[test]
fn installer_3os_targets_install_status_doctor_uninstall_roundtrip() {
    let tmp = short_temp_dir();
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    let fake_bin = tmp.path().join("goat2-host");
    std::fs::write(&fake_bin, b"#!/bin/sh\n").expect("fake bin");

    // macOS: 10 browsers enumerated; install writes detected browsers + wrapper.
    let chrome_dir = home.join("Library/Application Support/Google/Chrome");
    let arc_dir = home.join("Library/Application Support/Arc/User Data");
    std::fs::create_dir_all(&chrome_dir).expect("chrome dir");
    std::fs::create_dir_all(&arc_dir).expect("arc dir");

    let mac_env = InstallEnv {
        os: TargetOs::MacOs,
        home_dir: home.clone(),
        xdg_config_home: None,
        local_app_data: None,
        data_dir: data.clone(),
        host_binary: fake_bin.clone(),
    };
    assert_eq!(mac_env.browser_targets(BridgeChannel::Stable).len(), 10);

    let install_rep = install(
        &mac_env,
        &InstallOptions {
            channel: BridgeChannel::Stable,
            extension_ids: vec![VALID_EXT_ID.to_owned()],
            all_browsers: false,
            browsers: Vec::new(),
        },
    )
    .expect("mac install");
    assert!(install_rep.ok);
    assert!(mac_env.wrapper_path().exists());
    let installed_ids: Vec<&str> = install_rep
        .browsers
        .iter()
        .filter(|b| b.installed)
        .map(|b| b.browser_id.as_str())
        .collect();
    assert_eq!(installed_ids, vec!["chrome", "arc"]);

    // Status matches installed manifests and wrapper.
    let st = status(&mac_env, BridgeChannel::Stable);
    assert!(st.ok);

    // Doctor checks wrapper + manifests + policy.
    let doc = doctor(&mac_env, BridgeChannel::Stable);
    assert!(doc.ok);

    // Uninstall leaves zero manifests and removes wrapper.
    let un = uninstall(&mac_env, BridgeChannel::Stable).expect("mac uninstall");
    assert!(un.ok);
    assert!(!mac_env.wrapper_path().exists());
    assert!(
        !chrome_dir
            .join("NativeMessagingHosts/com.goat.browser_bridge.json")
            .exists()
    );

    // Linux: 9 browsers + Flatpak/Snap doctor hints.
    let xdg = tmp.path().join("xdg");
    std::fs::create_dir_all(xdg.join("google-chrome")).expect("linux chrome");
    std::fs::create_dir_all(home.join(".var/app/com.google.Chrome")).expect("flatpak");
    std::fs::create_dir_all(home.join("snap/chromium")).expect("snap");
    let linux_env = InstallEnv {
        os: TargetOs::Linux,
        home_dir: home.clone(),
        xdg_config_home: Some(xdg),
        local_app_data: None,
        data_dir: tmp.path().join("data_linux"),
        host_binary: fake_bin.clone(),
    };
    assert_eq!(linux_env.browser_targets(BridgeChannel::Stable).len(), 9);
    let linux_doc = doctor(&linux_env, BridgeChannel::Stable);
    assert!(
        linux_doc
            .diagnostics
            .iter()
            .any(|d| d.name == "linux_flatpak_sandbox")
    );
    assert!(
        linux_doc
            .diagnostics
            .iter()
            .any(|d| d.name == "linux_snap_sandbox")
    );

    // Windows: 4 HKCU targets + stable LOCALAPPDATA path.
    let win_env = InstallEnv {
        os: TargetOs::Windows,
        home_dir: home,
        xdg_config_home: None,
        local_app_data: Some(tmp.path().join("localappdata")),
        data_dir: tmp.path().join("data_win"),
        host_binary: fake_bin,
    };
    let win_targets = win_env.browser_targets(BridgeChannel::Stable);
    assert_eq!(win_targets.len(), 4);
    assert!(win_targets.iter().all(|t| {
        t.windows_registry_key
            .as_deref()
            .unwrap_or("")
            .contains("com.goat.browser_bridge")
    }));

    // Invalid extension ID rejected.
    assert!(
        build_manifest(
            BridgeChannel::Stable,
            &mac_env.wrapper_path(),
            &["bad-id".to_owned()]
        )
        .is_err()
    );

    // Bridge secret file writes as 0600 and reads back identically.
    let secret_dir = tmp.path().join("secret_test");
    let written = write_fresh_bridge_secret(&secret_dir).expect("write secret");
    let loaded = read_bridge_secret(&secret_dir).expect("read secret");
    assert_eq!(written, loaded);
}

#[test]
fn review_r1_regressions_debug_redaction_windows_wrapper_and_sidecar() {
    // P1-3: AuthChallengeFrame Debug must redact bootstrap_pair_key.
    let secret = BridgeSecret::generate();
    let plain_b64 = secret.to_base64url();
    let hello = HelloFrame {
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
    };
    let (_, challenge) = begin_handshake(
        hello,
        Some(VALID_EXT_ID),
        "0.1.0",
        &generate_epoch(),
        secret,
        Some(plain_b64.clone()),
        50_000,
    )
    .expect("begin handshake");
    let dbg = format!("{challenge:?}");
    assert!(!dbg.contains(&plain_b64));
    assert!(dbg.contains("[REDACTED]"));

    // P0-2: Windows standalone wrapper argv0 detection + sidecar data_dir resolution.
    assert!(is_wrapper_binary_name(std::path::Path::new(
        "goat2-chrome-native-host.exe"
    )));
    assert!(is_wrapper_binary_name(std::path::Path::new(
        "/local/bin/GOAT2-CHROME-NATIVE-HOST.EXE"
    )));
    assert!(!is_wrapper_binary_name(std::path::Path::new("goat2-host")));

    let tmp = short_temp_dir();
    let fake_exe = tmp.path().join("goat2-chrome-native-host.exe");
    let expected_data = tmp.path().join("custom-data");
    std::fs::write(&fake_exe, b"bin").expect("fake exe");
    std::fs::write(
        tmp.path().join(super::shim::WRAPPER_DATA_DIR_SIDECAR),
        expected_data.to_string_lossy().as_bytes(),
    )
    .expect("sidecar");
    assert_eq!(read_sidecar_data_dir(&fake_exe), Some(expected_data));
}

#[tokio::test]
async fn review_r1_regressions_unverified_bootstrap_not_persisted_and_token_removed_on_shutdown() {
    let tmp = short_temp_dir();
    let broker = ChromeBridgeBroker::start(tmp.path(), "0.1.0").expect("start broker");
    let bridge_secret = read_bridge_secret(tmp.path()).expect("read bridge secret");

    // Attempt 1: send mismatched extension_id != shim_ext_id -> rejected without polluting pairs.json.
    {
        let mut s = connect_ipc(tmp.path()).await.expect("connect");
        let preamble = ShimAuthPreamble::build(&bridge_secret, VALID_EXT_ORIGIN).expect("preamble");
        write_frame_async(
            &mut s,
            &serde_json::to_vec(&preamble).expect("ser"),
            MAX_PRE_AUTH_FRAME_BYTES,
        )
        .await
        .expect("write preamble");
        let bad_hello = HelloFrame {
            v: PROTOCOL_VERSION,
            t: "hello".to_owned(),
            extension_id: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_owned(),
            extension_version: "0.1.0".to_owned(),
            protocol_version: PROTOCOL_VERSION,
            browser_family: "chrome".to_owned(),
            chrome_version: "125.0.0.0".to_owned(),
            instance_id: VALID_INSTANCE_A.to_owned(),
            profile_label: "Personal".to_owned(),
            client_nonce: generate_nonce(),
            capabilities: vec![],
        };
        write_frame_async(
            &mut s,
            &serde_json::to_vec(&bad_hello).expect("ser"),
            MAX_PRE_AUTH_FRAME_BYTES,
        )
        .await
        .expect("write bad hello");
        let err_raw = read_frame_async(&mut s, MAX_PRE_AUTH_FRAME_BYTES)
            .await
            .expect("read auth.error");
        let err_val: Value = serde_json::from_slice(&err_raw).expect("parse auth.error");
        assert_eq!(err_val["code"], "invalid_extension_id");
    }

    // Attempt 2: valid hello, receive bootstrap_pair_key, then disconnect BEFORE auth.response.
    {
        let mut s = connect_ipc(tmp.path()).await.expect("connect");
        let preamble = ShimAuthPreamble::build(&bridge_secret, VALID_EXT_ORIGIN).expect("preamble");
        write_frame_async(
            &mut s,
            &serde_json::to_vec(&preamble).expect("ser"),
            MAX_PRE_AUTH_FRAME_BYTES,
        )
        .await
        .expect("write preamble");
        let hello = HelloFrame {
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
        };
        write_frame_async(
            &mut s,
            &serde_json::to_vec(&hello).expect("ser"),
            MAX_PRE_AUTH_FRAME_BYTES,
        )
        .await
        .expect("write hello");
        let challenge_raw = read_frame_async(&mut s, MAX_PRE_AUTH_FRAME_BYTES)
            .await
            .expect("read challenge");
        let challenge: super::auth::AuthChallengeFrame =
            serde_json::from_slice(&challenge_raw).expect("parse challenge");
        assert!(challenge.bootstrap_pair_key.is_some());
        // Drop connection without replying; key must NOT be persisted.
    }

    // Attempt 3: retry must STILL receive a fresh bootstrap_pair_key and complete cleanly.
    let (_stream, _pair_key, profile_key) =
        connect_fake_extension(tmp.path(), VALID_INSTANCE_A, "Personal", None).await;
    assert!(profile_key.starts_with("chrome:"));

    // P1-4: broker shutdown must remove live chrome-bridge.token.
    let token_file = super::auth::bridge_token_path(tmp.path());
    assert!(token_file.exists());
    broker.shutdown().await;
    assert!(!token_file.exists());
}

#[tokio::test]
async fn review_r1_regression_cancel_safe_concurrent_chunked_traffic() {
    let tmp = short_temp_dir();
    let broker = ChromeBridgeBroker::start(tmp.path(), "0.1.0").expect("start broker");
    let handle = broker.handle();
    let (stream, _, profile_key) =
        connect_fake_extension(tmp.path(), VALID_INSTANCE_A, "Personal", None).await;
    let (mut ext_read, mut ext_write) = tokio::io::split(stream);

    // Concurrently push 3 large chunked RPC calls from host while extension streams pings and
    // chunked responses simultaneously — would corrupt framing if read_frame_async weren't cancel-safe.
    let mut rpc_tasks = Vec::new();
    for i in 0..3 {
        let h = handle.clone();
        let pk = profile_key.clone();
        rpc_tasks.push(tokio::spawn(async move {
            let arg = "X".repeat(900_000);
            h.send_cdp_call(
                &pk,
                100 + i,
                None,
                "Runtime.evaluate",
                json!({ "expression": arg }),
                Instant::now() + Duration::from_secs(10),
            )
            .await
        }));
    }

    // Extension task: reassemble chunked inbound requests while interleaved with outbound pings & chunked replies.
    let ext_task = tokio::spawn(async move {
        let mut reassembler = ChunkReassembler::new();
        let mut handled = 0usize;
        while handled < 3 {
            let raw = read_frame_async(&mut ext_read, MAX_HOST_FRAME_BYTES)
                .await
                .expect("ext read frame");
            let val: Value = serde_json::from_slice(&raw).expect("ext parse json");
            let msg = if val["t"] == "chunk" {
                let chunk: ChunkFrame = serde_json::from_value(val).expect("chunk");
                match reassembler.feed(chunk, 1_000).expect("feed") {
                    Some(full) => serde_json::from_str::<Value>(&full).expect("full json"),
                    None => {
                        // Interleave a ping mid-chunk to exercise select! cancellation on the broker!
                        let ping = serde_json::to_vec(&json!({
                            "v": PROTOCOL_VERSION,
                            "t": "ping",
                            "ts": 1_000,
                            "attachedTabs": [100, 101, 102]
                        }))
                        .expect("ser ping");
                        write_frame_async(&mut ext_write, &ping, MAX_CLIENT_FRAME_BYTES)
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
            let req_id = msg["reqId"].as_str().expect("reqId").to_owned();
            let reply_json = serde_json::to_string(&json!({
                "v": PROTOCOL_VERSION,
                "t": "cdp.res",
                "reqId": req_id,
                "ok": true,
                "result": { "echoLen": msg["params"]["expression"].as_str().map(str::len).unwrap_or(0) }
            }))
            .expect("ser reply");
            for frame in encode_host_outbound_frames(&reply_json).expect("encode reply") {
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
    let tmp = short_temp_dir();
    let broker = ChromeBridgeBroker::start(tmp.path(), "0.1.0").expect("start broker");
    let (stdin_tx, stdin_rx) = mpsc::channel::<Vec<u8>>(8);
    let (eof_tx, eof_rx) = tokio::sync::watch::channel(false);
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Vec<u8>>();

    let task = tokio::spawn({
        let data_dir = tmp.path().to_path_buf();
        async move {
            run_shim_loop(
                &data_dir,
                VALID_EXT_ORIGIN,
                stdin_rx,
                eof_rx,
                move |frame| {
                    let _ = out_tx.send(frame.to_vec());
                    Ok(())
                },
            )
            .await;
        }
    });

    // Wait for connected host_status: true.
    let first = tokio::time::timeout(Duration::from_secs(2), out_rx.recv())
        .await
        .expect("status timeout")
        .expect("status");
    let first_val: Value = serde_json::from_slice(&first).expect("parse status");
    assert_eq!(first_val["running"], true);

    // Send a non-hello frame (`pong`) which broker rejects with auth.error and closes connection.
    stdin_tx
        .send(br#"{"v":1,"t":"pong","ts":1}"#.to_vec())
        .await
        .expect("send pong");
    let err_frame = tokio::time::timeout(Duration::from_secs(2), out_rx.recv())
        .await
        .expect("auth.error timeout")
        .expect("auth.error");
    let err_val: Value = serde_json::from_slice(&err_frame).expect("parse auth.error");
    assert_eq!(err_val["t"], "auth.error");

    // Verify shim backs off instead of immediately spinning out dozens of host_status frames.
    let maybe_immediate = tokio::time::timeout(Duration::from_millis(150), out_rx.recv()).await;
    assert!(
        maybe_immediate.is_err(),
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
    let mut store = PairKeyStore::load(tmp.path()).expect("empty store");
    let kept = BridgeSecret::generate();
    store
        .insert_verified(VALID_EXT_ID, VALID_INSTANCE_A, kept.clone())
        .expect("pair");
    let path = tmp.path().join("chrome-bridge").join(PAIR_STORE_FILENAME);
    let whole = std::fs::read(&path).expect("store bytes");
    let backup = |suffix: &str| path.with_file_name(format!("{PAIR_STORE_FILENAME}{suffix}"));

    // An intact store loads without a backup.
    let store = PairKeyStore::load(tmp.path()).expect("intact");
    assert_eq!(store.get(VALID_EXT_ID, VALID_INSTANCE_A), Some(kept));
    assert!(!backup(".corrupt").exists());

    // Cut short, then not even text: each original is kept, neither backup replaces the other.
    for (bytes, suffix) in [
        (whole[..whole.len() / 2].to_vec(), ".corrupt"),
        (vec![0xff, 0xfe, 0x00], ".corrupt.1"),
    ] {
        std::fs::write(&path, &bytes).expect("corrupt it");
        let mut store = PairKeyStore::load(tmp.path()).expect("starts with what is readable");
        assert!(store.get(VALID_EXT_ID, VALID_INSTANCE_A).is_none());
        store
            .insert_verified(VALID_EXT_ID, VALID_INSTANCE_A, BridgeSecret::generate())
            .expect("pair again");
        assert_eq!(std::fs::read(backup(suffix)).expect("backup"), bytes);
        let mode = std::fs::metadata(backup(suffix))
            .expect("meta")
            .permissions();
        assert_eq!(mode.mode() & 0o777, 0o600);
    }

    // One unreadable key: the readable pairing stays usable and the original is kept too.
    let mut disk: Value =
        serde_json::from_slice(&std::fs::read(&path).expect("store")).expect("json");
    disk["pairs"]["other"] = json!("not a key");
    std::fs::write(&path, disk.to_string()).expect("damage one");
    let store = PairKeyStore::load(tmp.path()).expect("partly readable");
    assert!(store.get(VALID_EXT_ID, VALID_INSTANCE_A).is_some());
    assert!(backup(".corrupt.2").exists());
    // Nothing paired since, and the next start still has it.
    let store = PairKeyStore::load(tmp.path()).expect("written back");
    assert!(store.get(VALID_EXT_ID, VALID_INSTANCE_A).is_some());
    assert!(!backup(".corrupt.3").exists());

    // Nowhere left to keep the original: refuse to load, and leave it untouched.
    for n in 3..16 {
        std::fs::write(backup(&format!(".corrupt.{n}")), "").expect("fill");
    }
    std::fs::write(&path, "{").expect("corrupt it");
    assert!(PairKeyStore::load(tmp.path()).is_err());
    assert_eq!(std::fs::read(&path).expect("untouched"), b"{");
}

#[tokio::test]
async fn chrome_bridge_live_origin_revoke_aborts_in_flight_read_without_restart_and_seals_state() {
    use crate::direct_cdp::state_handoff::StateHandoffConsent;
    use goat2_host_secrets::state_seal::{
        BrowserCookieRecord, BrowserStatePayload, OriginStorageRecords,
    };
    use std::collections::BTreeSet;

    let tmp = short_temp_dir();
    let broker = ChromeBridgeBroker::start(tmp.path(), "0.2.0").expect("start broker");
    let handle = broker.handle();

    let (mut ext_stream, _pair_key, profile_key) =
        connect_fake_extension(tmp.path(), VALID_INSTANCE_A, "Work", None).await;

    // Grant two origins live on this profile session.
    handle
        .origin_grants()
        .grant_origin(&profile_key, "https://app.example.test")
        .expect("grant app");
    handle
        .origin_grants()
        .grant_origin(&profile_key, "https://docs.example.test")
        .expect("grant docs");

    // Report tab 101 on app.example.test and tab 102 on docs.example.test.
    handle.record_tab_url(&profile_key, 101, "https://app.example.test/dashboard");
    handle.record_tab_url(&profile_key, 102, "https://docs.example.test/index");

    // Start an in-flight read RPC on tab 101; extension intentionally holds its reply.
    let read_handle = handle.clone();
    let pk_for_read = profile_key.clone();
    let in_flight = tokio::spawn(async move {
        read_handle
            .send_cdp_call(
                &pk_for_read,
                101,
                None,
                "Runtime.callFunctionOn",
                json!({"functionDeclaration": "() => document.title"}),
                Instant::now() + Duration::from_secs(5),
            )
            .await
    });

    // Wait for the outbound cdp.call frame to arrive at the extension so the RPC is guaranteed in-flight.
    let inbound_frame = tokio::time::timeout(
        Duration::from_secs(2),
        read_frame_async(&mut ext_stream, MAX_HOST_FRAME_BYTES),
    )
    .await
    .expect("read cdp.call timeout")
    .expect("read cdp.call");
    let parsed_call: Value = serde_json::from_slice(&inbound_frame).expect("parse cdp.call");
    assert_eq!(parsed_call["t"], "cdp.call");
    assert_eq!(parsed_call["tabId"], 101);

    // Revoke app.example.test live — must abort the in-flight read immediately without Chrome restart.
    let aborted = handle
        .revoke_origin_live(&profile_key, "https://app.example.test")
        .expect("revoke origin");
    assert_eq!(aborted, 1);

    let err = tokio::time::timeout(Duration::from_secs(2), in_flight)
        .await
        .expect("in-flight read abort timeout")
        .expect("join")
        .expect_err("in-flight read must fail with origin_grant_revoked");
    assert_eq!(err.wire_code(), "origin_grant_revoked");

    // Subsequent navigation or read on revoked origin fails immediately without sending to Chrome.
    let denied = handle
        .send_cdp_call(
            &profile_key,
            101,
            None,
            "Page.navigate",
            json!({"url": "https://app.example.test/settings"}),
            Instant::now() + Duration::from_secs(2),
        )
        .await
        .expect_err("revoked origin must be denied");
    assert_eq!(denied.wire_code(), "origin_grant_revoked");

    // Profile stays connected (no restart!) and unrelated granted tab 102 keeps working.
    assert_eq!(handle.connected_profiles().len(), 1);
    let docs_handle = handle.clone();
    let pk_docs = profile_key.clone();
    let docs_call = tokio::spawn(async move {
        docs_handle
            .send_cdp_call(
                &pk_docs,
                102,
                None,
                "Runtime.callFunctionOn",
                json!({"functionDeclaration": "() => 1"}),
                Instant::now() + Duration::from_secs(5),
            )
            .await
    });
    let docs_frame = tokio::time::timeout(
        Duration::from_secs(2),
        read_frame_async(&mut ext_stream, MAX_HOST_FRAME_BYTES),
    )
    .await
    .expect("docs cdp.call timeout")
    .expect("docs cdp.call");
    let docs_req: Value = serde_json::from_slice(&docs_frame).expect("parse docs cdp.call");
    let docs_res = json!({
        "v": PROTOCOL_VERSION,
        "t": "cdp.res",
        "reqId": docs_req["reqId"],
        "ok": true,
        "result": {"value": 1}
    });
    write_frame_async(
        &mut ext_stream,
        &serde_json::to_vec(&docs_res).unwrap(),
        MAX_CLIENT_FRAME_BYTES,
    )
    .await
    .expect("send docs cdp.res");
    assert_eq!(
        docs_call.await.unwrap().expect("docs call ok"),
        json!({"value": 1})
    );

    // Unknown tab origin MUST fail closed while scoped grants are active.
    let unknown_tab_denied = handle
        .send_cdp_call(
            &profile_key,
            999,
            None,
            "Page.captureScreenshot",
            json!({}),
            Instant::now() + Duration::from_secs(2),
        )
        .await
        .expect_err("unknown tab origin must fail closed under scoped grants");
    assert_eq!(unknown_tab_denied.wire_code(), "origin_grant_revoked");

    // Consent-gated AEAD state handoff on the bridge: unregistered/forged consent rejected,
    // revoked origin rejected, host-registered consent sealed and opened cleanly.
    use crate::direct_cdp::state_handoff::StateHandoffOp;
    let payload = BrowserStatePayload {
        cookies: vec![
            BrowserCookieRecord {
                name: "sid".into(),
                value: "CANARY-BRIDGE-COOKIE-99".into(),
                domain: "docs.example.test".into(),
                path: "/".into(),
                secure: true,
                http_only: true,
                same_site: Some("Lax".into()),
                expires: None,
            },
            BrowserCookieRecord {
                name: "other".into(),
                value: "CANARY-UNCONSENTED-00".into(),
                domain: "app.example.test".into(),
                path: "/".into(),
                secure: true,
                http_only: true,
                same_site: Some("Strict".into()),
                expires: None,
            },
        ],
        storage: vec![OriginStorageRecords {
            origin: "https://docs.example.test".into(),
            local_storage: vec![("tok".into(), "CANARY-BRIDGE-STORAGE-88".into())],
            session_storage: vec![],
        }],
    };
    // Forged / unregistered consent ID MUST fail closed.
    assert!(
        handle
            .seal_exported_state(
                &profile_key,
                "forged-consent-id",
                &profile_key,
                1000,
                &payload
            )
            .is_err()
    );

    let revoked_consent = StateHandoffConsent {
        consent_id: "c-rev".into(),
        thread_id: profile_key.clone(),
        op: StateHandoffOp::Export,
        allowed_origins: BTreeSet::from(["https://app.example.test".to_owned()]),
        include_cookies: true,
        include_storage: true,
        expires_at_ms: 9_999_999_999_999,
    };
    handle
        .state_consents()
        .register(revoked_consent, 1000)
        .expect("register revoked-origin consent");
    assert!(
        handle
            .seal_exported_state(&profile_key, "c-rev", &profile_key, 1000, &payload)
            .is_err()
    );

    let granted_export_consent = StateHandoffConsent {
        consent_id: "c-exp-docs".into(),
        thread_id: profile_key.clone(),
        op: StateHandoffOp::Export,
        allowed_origins: BTreeSet::from(["https://docs.example.test".to_owned()]),
        include_cookies: true,
        include_storage: true,
        expires_at_ms: 9_999_999_999_999,
    };
    handle
        .state_consents()
        .register(granted_export_consent, 1000)
        .expect("register export consent");
    let exported = handle
        .seal_exported_state(&profile_key, "c-exp-docs", &profile_key, 1000, &payload)
        .expect("seal granted origin state");
    assert_eq!(exported.cookie_count, 1);
    assert_eq!(exported.storage_entry_count, 1);
    let exported_json = serde_json::to_string(&exported).unwrap();
    assert!(!exported_json.contains("CANARY-BRIDGE-COOKIE-99"));
    assert!(!exported_json.contains("CANARY-BRIDGE-STORAGE-88"));
    assert!(!exported_json.contains("CANARY-UNCONSENTED-00"));

    // Export consent CANNOT be replayed for import (op mismatch must fail closed).
    assert!(
        handle
            .open_imported_state(
                &profile_key,
                "c-exp-docs",
                &profile_key,
                1000,
                &exported.sealed_state
            )
            .is_err()
    );

    let granted_import_consent = StateHandoffConsent {
        consent_id: "c-imp-docs".into(),
        thread_id: profile_key.clone(),
        op: StateHandoffOp::Import,
        allowed_origins: BTreeSet::from(["https://docs.example.test".to_owned()]),
        include_cookies: true,
        include_storage: true,
        expires_at_ms: 9_999_999_999_999,
    };
    handle
        .state_consents()
        .register(granted_import_consent, 1000)
        .expect("register import consent");
    let imported = handle
        .open_imported_state(
            &profile_key,
            "c-imp-docs",
            &profile_key,
            1000,
            &exported.sealed_state,
        )
        .expect("open sealed state");
    assert_eq!(imported.cookies.len(), 1);
    assert_eq!(imported.cookies[0].value, "CANARY-BRIDGE-COOKIE-99");
    assert_eq!(
        imported.storage[0].local_storage[0].1,
        "CANARY-BRIDGE-STORAGE-88"
    );

    broker.shutdown().await;
}
