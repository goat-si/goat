//! Lifecycle tests for [`NativeDaemon`]: graceful `SIGTERM` (`1.5s` grace -> `SIGKILL`)
//! teardown, `32 KiB` `stderr` ring buffer capture, and launch-rejected error mapping.

#[test]
fn physical_ios_launch_rejected_error_mappings_and_http_contract() {
    use axum::http::StatusCode;
    use goat2_phone::{ActionEffect, CommandReceipt, CommandVerdict, PhoneError};

    use super::super::PhysicalIosError;

    let err = PhysicalIosError::LaunchRejected;
    assert_eq!(err.code(), "launch_rejected");
    assert_eq!(err.http_status(), StatusCode::CONFLICT);
    assert!(!err.retryable());
    assert!(!err.public_message().is_empty());

    let receipt = CommandReceipt {
        verdict: CommandVerdict::Refused,
        effect: ActionEffect::NotSent,
        snapshot_id: None,
        error_code: Some("launch_rejected".to_owned()),
        nothing_sent: true,
        detail: serde_json::json!({ "reason": "RAW_INTERNAL_DETAIL" }),
    };
    assert_eq!(
        super::super::native_backend_map::map_receipt_error(&receipt),
        Err(PhysicalIosError::LaunchRejected)
    );
    assert_eq!(
        super::super::native_backend_map::map_phone_error(PhoneError::PolicyDenied {
            code: "launch_rejected".to_owned(),
            reason: "RAW_INTERNAL_DETAIL".to_owned(),
        }),
        PhysicalIosError::LaunchRejected
    );
    assert_eq!(
        super::super::native_backend_uds::uds_error(Some(goat2_phone::UdsError {
            code: "launch_rejected".to_owned(),
            message: "RAW_INTERNAL_DETAIL".to_owned(),
            dispatched: None,
        })),
        PhysicalIosError::LaunchRejected
    );
}

#[test]
fn policy_denied_does_not_collapse_to_blocked_bundle_unless_code_is_blocked_bundle() {
    use goat2_phone::{ActionEffect, CommandReceipt, CommandVerdict, PhoneError};

    use super::super::PhysicalIosError;
    use super::super::native_backend_map::{map_phone_error, map_receipt_error};
    use super::super::native_backend_uds::uds_error;

    // Explicit blocked_bundle / hard_denied_app still map to BlockedBundle.
    for code in ["blocked_bundle", "hard_denied_app"] {
        assert_eq!(
            map_phone_error(PhoneError::PolicyDenied {
                code: code.to_owned(),
                reason: "opt-in denylist".to_owned(),
            }),
            PhysicalIosError::BlockedBundle,
            "map_phone_error({code})"
        );
        let rec = CommandReceipt {
            verdict: CommandVerdict::Refused,
            effect: ActionEffect::NotSent,
            snapshot_id: None,
            error_code: Some("policy_denied".to_owned()),
            nothing_sent: true,
            detail: serde_json::json!({ "code": code, "reason": "opt-in denylist" }),
        };
        assert_eq!(
            map_receipt_error(&rec),
            Err(PhysicalIosError::BlockedBundle),
            "map_receipt_error(policy_denied + {code})"
        );
        assert_eq!(
            uds_error(Some(goat2_phone::UdsError {
                code: code.to_owned(),
                message: "opt-in denylist".to_owned(),
                dispatched: None,
            })),
            PhysicalIosError::BlockedBundle,
            "uds_error({code})"
        );
    }

    // Generic policy_denied, secure_element_blocked, target_covered, and
    // secure_field_requires_fill_secret MUST NOT collapse to BlockedBundle!
    for code in [
        "policy_denied",
        "secure_element_blocked",
        "secure_field_requires_fill_secret",
        "target_covered",
        "target_disabled",
    ] {
        let mapped_phone = map_phone_error(PhoneError::PolicyDenied {
            code: code.to_owned(),
            reason: "exact reason".to_owned(),
        });
        assert_ne!(
            mapped_phone,
            PhysicalIosError::BlockedBundle,
            "map_phone_error({code}) must not collapse to BlockedBundle"
        );
        if matches!(code, "target_covered" | "target_disabled") {
            assert!(
                matches!(&mapped_phone, PhysicalIosError::UpstreamError(msg) if msg.contains(code)),
                "expected UpstreamError preserving {code}, got {mapped_phone:?}"
            );
        } else {
            assert_eq!(
                mapped_phone,
                PhysicalIosError::Forbidden,
                "expected Forbidden (not BlockedBundle) for {code}"
            );
        }

        let rec = CommandReceipt {
            verdict: CommandVerdict::Refused,
            effect: ActionEffect::NotSent,
            snapshot_id: None,
            error_code: Some("policy_denied".to_owned()),
            nothing_sent: true,
            detail: serde_json::json!({ "code": code, "reason": "exact reason" }),
        };
        let mapped_rec = map_receipt_error(&rec).expect_err("refused receipt");
        assert_ne!(
            mapped_rec,
            PhysicalIosError::BlockedBundle,
            "map_receipt_error({code}) must not collapse to BlockedBundle"
        );
        assert!(
            matches!(&mapped_rec, PhysicalIosError::UpstreamError(msg) if msg.contains(code)),
            "expected UpstreamError preserving {code}, got {mapped_rec:?}"
        );

        let mapped_uds = uds_error(Some(goat2_phone::UdsError {
            code: code.to_owned(),
            message: "exact reason".to_owned(),
            dispatched: None,
        }));
        assert_ne!(
            mapped_uds,
            PhysicalIosError::BlockedBundle,
            "uds_error({code}) must not collapse to BlockedBundle"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn native_daemon_shutdown_sends_sigterm_and_captures_32kib_stderr_ring() {
    use std::os::unix::fs::PermissionsExt;

    use super::{DaemonConfig, NativeDaemon};

    let tmp = tempfile::tempdir().unwrap();
    let run_dir = tmp.path().join("run");
    let script = tmp.path().join("fake-daemon.sh");
    let term_marker = tmp.path().join("term.ok");

    let body = format!(
        r#"#!/bin/sh
SOCK=""
TOK=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    --socket) SOCK="$2"; shift 2 ;;
    --token-file) TOK="$2"; shift 2 ;;
    *) shift ;;
  esac
done
trap 'echo GRACEFUL_TERM > "{}"; exit 0' TERM
echo "DAEMON_STDERR_LINE_1" >&2
python3 -c '
import socket, sys, os
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.bind(sys.argv[1])
s.listen(1)
with open(sys.argv[2], "w") as f:
    f.write("test-token-123\n")
os.chmod(sys.argv[2], 0o600)
print("{{\"status\":\"ready\",\"wsAddr\":\"127.0.0.1:41234\"}}", flush=True)
import signal
done = False
def on_term(_sig, _frm):
    global done
    done = True
    with open(sys.argv[3], "w") as f:
        f.write("GRACEFUL_TERM\n")
signal.signal(signal.SIGTERM, on_term)
while not done:
    signal.pause()
' "$SOCK" "$TOK" "{}"
"#,
        term_marker.display(),
        term_marker.display()
    );
    std::fs::write(&script, body).unwrap();
    let mut perms = std::fs::metadata(&script).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&script, perms).unwrap();

    let mut cfg = DaemonConfig::for_data_dir(tmp.path().join("data"));
    cfg.executable_override = Some(script);
    let daemon = NativeDaemon::with_run_dir(cfg, run_dir);

    let endpoint = daemon.ensure_running().await.expect("daemon started");
    assert_eq!(endpoint.token, "test-token-123");

    // Wait briefly for stderr drain task to pick up the startup diagnostic line.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(1);
    while !daemon.last_stderr_tail().contains("DAEMON_STDERR_LINE_1")
        && tokio::time::Instant::now() < deadline
    {
        // discipline-allow: test-fixed-sleep bounded poll waiting for async stderr drain after readiness
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(daemon.last_stderr_tail().contains("DAEMON_STDERR_LINE_1"));

    daemon.shutdown().await;
    assert_eq!(
        std::fs::read_to_string(&term_marker).unwrap().trim(),
        "GRACEFUL_TERM"
    );
}

/// A guard choice the daemon reads at start (`--allow-flag-secure`, `--allow-sensitive-apps`)
/// restarts a running daemon before its next use, so opting in reaches the sidecar at once.
#[cfg(unix)]
#[tokio::test]
async fn native_daemon_restarts_when_a_start_time_guard_changes() {
    use std::os::unix::fs::PermissionsExt;

    use super::{DaemonConfig, NativeDaemon};

    let tmp = tempfile::tempdir().unwrap();
    let script = tmp.path().join("fake-daemon.py");
    let starts = tmp.path().join("starts");
    let body = format!(
        r#"#!/usr/bin/env python3
import os, signal, socket, sys
a = sys.argv[1:]
with open({starts:?}, "a") as f:
    f.write(" ".join(a) + "\n")
s = socket.socket(socket.AF_UNIX)
s.bind(a[a.index("--socket") + 1])
s.listen(1)
fd = os.open(a[a.index("--token-file") + 1], os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
os.write(fd, b"tok\n")
os.close(fd)
print('{{"status":"ready","wsAddr":"127.0.0.1:41235"}}', flush=True)
signal.pause()
"#,
        starts = starts.to_string_lossy()
    );
    std::fs::write(&script, body).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut cfg = DaemonConfig::for_data_dir(tmp.path().join("data"));
    cfg.executable_override = Some(script);
    let daemon = NativeDaemon::with_run_dir(cfg, tmp.path().join("run"));
    let toggles = goat2_phone::SidecarDaemonProvider::guard_toggles(&daemon).unwrap();
    let lines = || std::fs::read_to_string(&starts).unwrap_or_default();

    daemon.ensure_running().await.expect("first start");
    daemon.ensure_running().await.expect("reused");
    assert_eq!(
        lines().lines().count(),
        1,
        "unchanged guards reuse the daemon"
    );
    assert!(lines().contains("--allow-flag-secure") && lines().contains("--allow-sensitive-apps"));

    toggles.set_secure_screen_curtain(true);
    daemon.ensure_running().await.expect("restarted");
    let last = lines().lines().last().unwrap().to_owned();
    assert_eq!(lines().lines().count(), 2, "opting in restarts the daemon");
    assert!(!last.contains("--allow-flag-secure") && last.contains("--allow-sensitive-apps"));
    daemon.shutdown().await;
}
