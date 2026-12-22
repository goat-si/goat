//! Cases of `packages/shared/src/qrApproval.test.ts`. The cross-language golden hashes are checked in goat2-client-ffi,
//! which has SHA-256.

use super::{
    ApprovalQrScan, ApprovalQrTarget, ApprovalTranscriptError, MeshJoinApproveV1, TempWebGrantV1,
    classify_approval_qr, mesh_join_approve_v1_transcript, phone_bind_pair_v1_transcript,
    phone_bind_session_v1_transcript, temp_web_grant_v1_transcript,
};

const NOW_SEC: u64 = 1_765_497_600;
const CHALLENGE: &str = "abcdefghijklmnopqrstuv";
const HASH: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdef0123456789_";
const REQUEST: &str = "req_0123456789abcdef01";
const SESSION: &str = "sess_0123456789abcdef0";

fn scan(raw: &str) -> ApprovalQrScan {
    classify_approval_qr(raw, NOW_SEC * 1000)
}

fn mesh(exp_sec: u64) -> String {
    format!(
        "goat2-approve:mesh/v1?c={CHALLENGE}&p={HASH}&m=mesh-1&a=node-a&r={REQUEST}&e={exp_sec}"
    )
}

fn web(origin: &str, exp_sec: u64) -> String {
    format!("goat2-approve:web/v1?s={SESSION}&n={CHALLENGE}&p={HASH}&o={origin}&e={exp_sec}")
}

#[track_caller]
fn assert_invalid(raw: &str, reason: &str) {
    assert_eq!(
        scan(raw),
        ApprovalQrScan::Invalid {
            reason: reason.into()
        },
        "{raw}"
    );
}

#[test]
fn reads_both_approval_payloads() {
    let raw = mesh(NOW_SEC + 90);
    let ApprovalQrScan::MeshJoin(payload) = scan(&format!(" \u{FEFF}{raw}\n")) else {
        panic!("mesh join");
    };
    assert_eq!(payload.join_challenge, CHALLENGE);
    assert_eq!(payload.new_device_pub_key_hash, HASH);
    assert_eq!(payload.target_mesh_id, "mesh-1");
    assert_eq!(payload.approver_node_id, "node-a");
    assert_eq!(payload.request_id, REQUEST);
    assert_eq!(payload.exp_sec, NOW_SEC + 90);
    assert_eq!(payload.raw, raw);

    for origin in [
        "https%3A%2F%2Fapp.trygoat.ai",
        "https%3a%2f%2fnightly.app.trygoat.ai",
    ] {
        let raw = web(origin, NOW_SEC + 60);
        let ApprovalQrScan::TempWeb(payload) = scan(&raw.replace("goat2-approve", "GOAT2-Approve"))
        else {
            panic!("temporary web");
        };
        assert_eq!(payload.qr_session_id, SESSION);
        assert_eq!(payload.nonce, CHALLENGE);
        assert_eq!(payload.web_pub_key_hash, HASH);
        assert!(payload.origin.starts_with("https://"));
        assert_eq!(payload.exp_sec, NOW_SEC + 60);
    }
}

#[test]
fn enforces_expiry_and_the_longest_lifetime() {
    assert!(matches!(
        scan(&mesh(NOW_SEC + 125)),
        ApprovalQrScan::MeshJoin(_)
    ));
    assert!(matches!(
        scan(&web("https%3A%2F%2Fapp.trygoat.ai", NOW_SEC + 65)),
        ApprovalQrScan::TempWeb(_)
    ));
    assert_invalid(
        &mesh(NOW_SEC + 126),
        "Mesh-join QR expiry exceeds maximum 125s window",
    );
    assert_invalid(
        &web("https%3A%2F%2Fapp.trygoat.ai", NOW_SEC + 66),
        "Temporary web QR expiry exceeds maximum 65s window",
    );
    assert_eq!(
        scan(&mesh(NOW_SEC)),
        ApprovalQrScan::Expired {
            target: ApprovalQrTarget::MeshJoin,
            exp_sec: NOW_SEC,
            reason: "Mesh-join QR code has expired".into(),
        }
    );
    assert_eq!(
        scan(&web("https%3A%2F%2Fapp.trygoat.ai", 1)),
        ApprovalQrScan::Expired {
            target: ApprovalQrTarget::TempWeb,
            exp_sec: 1,
            reason: "Temporary web QR code has expired".into(),
        }
    );
    // The millisecond part of the clock is dropped, as every other client does.
    assert!(matches!(
        classify_approval_qr(&mesh(NOW_SEC + 1), NOW_SEC * 1000 + 999),
        ApprovalQrScan::MeshJoin(_)
    ));
    for exp in [
        "0",
        "-1",
        "+5",
        "1e9",
        "",
        "01765497690",
        "9007199254740992",
    ] {
        let raw = mesh(7).replace("&e=7", &format!("&e={exp}"));
        let ApprovalQrScan::Invalid { reason } = scan(&raw) else {
            panic!("{raw}");
        };
        if exp != "+5" {
            assert_eq!(reason, "Invalid expiry (e) timestamp", "{raw}");
        }
    }
}

#[test]
fn refuses_malformed_uris_and_secret_parameters() {
    let ok = mesh(NOW_SEC + 90);
    for (raw, reason) in [
        (
            ok.replace(":mesh", "://mesh"),
            "QR URI must use opaque path without // authority",
        ),
        (format!("{ok}#frag"), "QR URI must not contain a fragment"),
        (
            ok.replace("mesh-1", "mesh 1"),
            "QR URI must not contain whitespace or control characters",
        ),
        (
            ok.replace("mesh-1", "mesh+1"),
            "QR URI must not contain unencoded '+' characters",
        ),
        (
            ok.replace("mesh-1", "mesh%ZZ1"),
            "QR URI contains invalid percent-encoding",
        ),
        (
            ok.replace("mesh-1", "mesh%"),
            "QR URI contains invalid percent-encoding",
        ),
        (
            ok.replace("mesh-1", "%FF"),
            "QR URI contains invalid percent-encoding",
        ),
        (
            ok.replace("mesh-1", "%0Amesh"),
            "Invalid targetMeshId (m) format",
        ),
        (
            ok.replace(CHALLENGE, "tooshort"),
            "Invalid joinChallenge (c) format",
        ),
        (
            ok.replace(HASH, "short"),
            "Invalid newDevicePubKeyHash (p) format",
        ),
        (
            ok.replace("node-a", "node%2Fa"),
            "Invalid approverNodeId (a) format",
        ),
        (
            ok.replace(REQUEST, "short_11chr"),
            "Invalid requestId (r) format",
        ),
        (format!("{ok}&m=mesh-2"), "Duplicate query parameter \"m\""),
        (
            format!("{ok}&extra=1"),
            "Unexpected query parameter \"extra\"",
        ),
        (
            ok.replace("&a=node-a", ""),
            "Missing required query parameter \"a\"",
        ),
        (format!("{ok}&"), "QR URI contains an empty query segment"),
        (
            format!("{ok}&=1"),
            "QR URI contains a malformed query parameter",
        ),
        (
            "goat2-approve:mesh/v1".into(),
            "QR URI is missing query parameters",
        ),
        (
            "goat2-approve:mesh/v1?".into(),
            "QR URI query string is empty",
        ),
        (
            "goat2-approve:unknown/v1?x=1".into(),
            "Unsupported approval QR target \"unknown/v1\"",
        ),
        (
            format!("{ok}&{}", "x".repeat(4096)),
            "QR payload exceeds the maximum allowed size",
        ),
    ] {
        assert_invalid(&raw, reason);
    }

    for key in [
        "token",
        "JWT",
        "room_Key",
        "verify-code",
        "%63ode",
        "numberMatch",
        "pin",
    ] {
        let ApprovalQrScan::Invalid { reason } = scan(&format!("{ok}&{key}=482917")) else {
            panic!("{key}");
        };
        assert!(reason.starts_with("Forbidden secret"), "{key}: {reason}");
        assert!(!reason.contains("482917"), "leaked the value of {key}");
    }
}

#[test]
fn refuses_every_origin_off_the_allowlist() {
    for origin in [
        "",
        "http%3A%2F%2Fapp.trygoat.ai",
        "https%3A%2F%2Fapp.trygoat.ai%2F",
        "https%3A%2F%2Fapp.trygoat.ai%3A443",
        "https%3A%2F%2Fapp.trygoat.ai.evil.com",
        "https%3A%2F%2Fevil-app.trygoat.ai",
        "https%3A%2F%2Fuser%40app.trygoat.ai",
        "https%3A%2F%2Fapp.trygoat.ai%20",
        "javascript%3Aalert(1)",
        "http%3A%2F%2Flocalhost%3A5173",
    ] {
        assert!(
            matches!(
                scan(&web(origin, NOW_SEC + 60)),
                ApprovalQrScan::Invalid { reason } if reason.starts_with("Origin ")
            ),
            "{origin}"
        );
    }
}

#[test]
fn separates_external_approval_links_from_other_codes() {
    for raw in [
        "goat2://approve",
        "goat2://approve?c=abc",
        "goat2-dev://approve?c=abc",
        "GOAT2-preview://approve/web",
        "goat2-nightly://web-login/v1",
        "goat2:///approve",
        "goat2://mesh-join?c=abc",
        "goat2://expo-host/--/approve",
        "goat2:///--/approve",
    ] {
        assert_invalid(
            raw,
            "External deep-link approval URLs are not allowed; scan the in-app QR code",
        );
    }
    for raw in [
        "",
        "   ",
        "ABCD-1234",
        "goat2://pair?pen=abc",
        "goat2://threads/env/approve",
        "goat2://pair?x=/--/approve",
        "https://app.trygoat.ai/approve",
        "goat2-approv\u{e9}:mesh/v1?c=1",
    ] {
        assert_eq!(scan(raw), ApprovalQrScan::NotApprovalQr, "{raw}");
    }
}

#[test]
fn transcripts_frame_every_field_and_refuse_bad_inputs() {
    let key = |byte: u8| [byte; 32];
    let (a, b, c) = (key(1), key(2), key(3));

    let session = phone_bind_session_v1_transcript("한", "", 0x0102_0304_0506, &a, &b).unwrap();
    let mut expected = b"goat2-phone-bind-session/v1\0".to_vec();
    expected.extend([0, 0, 0, 3, 0xED, 0x95, 0x9C, 0, 0, 0, 0]);
    expected.extend([0, 0, 1, 2, 3, 4, 5, 6]);
    expected.extend(a);
    expected.extend(b);
    assert_eq!(session, expected);

    let mesh = |mesh_id, account_id, approved_at_ms, sign: &[u8]| {
        mesh_join_approve_v1_transcript(&MeshJoinApproveV1 {
            mesh_id,
            account_id,
            approver_node_id: "n",
            request_id: REQUEST,
            join_challenge: CHALLENGE,
            qr_expires_at_ms: 1,
            new_device_sign_pub: &a,
            new_device_noise_pub: &b,
            host_fingerprint: "fp",
            verify_code: "482 917",
            approver_phone_id: "p",
            approver_sign_pub: sign,
            approved_at_ms,
        })
    };
    // Length prefixes keep ("ab", "c") and ("a", "bc") apart.
    assert_ne!(mesh("ab", "c", 2, &c), mesh("a", "bc", 2, &c));
    assert_eq!(
        mesh("m", "a", 1 << 53, &c),
        Err(ApprovalTranscriptError::IntegerOutOfRange {
            field: "approved_at_ms"
        })
    );
    assert!(mesh("m", "a", (1 << 53) - 1, &c).is_ok());
    let err = mesh("m", "a", 2, &c[..31]).unwrap_err();
    assert_eq!(
        err.to_string(),
        "approver_sign_pub must be exactly 32 bytes, got 31"
    );

    assert_eq!(
        phone_bind_pair_v1_transcript(&a, &[0; 33], &b),
        Err(ApprovalTranscriptError::KeyLength {
            field: "handshake_hash",
            actual: 33
        })
    );
    assert_eq!(
        temp_web_grant_v1_transcript(&TempWebGrantV1 {
            account_id: "a",
            mesh_id: "m",
            target_node_id: "n",
            grant_id: "g",
            session_id: SESSION,
            nonce: CHALLENGE,
            origin: "https://app.trygoat.ai",
            web_sign_pub: &[],
            web_noise_pub: &b,
            issued_at_ms: 1,
            expires_at_ms: 2,
            idle_timeout_ms: 3,
            approver_phone_id: "p",
            approver_sign_pub: &c,
        }),
        Err(ApprovalTranscriptError::KeyLength {
            field: "web_sign_pub",
            actual: 0
        })
    );
}
