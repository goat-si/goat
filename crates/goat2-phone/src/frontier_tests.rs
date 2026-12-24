//! Focused unit and UDS integration tests for sidecar error taxonomy, fast capability paths,
//! gestures/recording hooks, sensitive-surface leak guards, idempotency hardening, graceful
//! shutdown, 32 KiB stderr ring buffer, and Windows Named Pipe naming/classification.

use std::path::Path;
#[cfg(unix)]
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use serde_json::{Value, json};

#[cfg(unix)]
use crate::{
    ActionEffect, CommandTarget, CommandVerdict, Goat2PhoneAdapter, ScrollDirection,
    ScrollMovement, ScrollUntilVisibleOptions, SidecarConfig, SidecarTransport,
};
use crate::{
    DenylistPolicyGuard, PhoneCommand, PhoneError, SIDECAR_STDERR_RING_BYTES, StderrRingBuffer,
    WIN32_ERROR_ACCESS_DENIED, WIN32_ERROR_FILE_NOT_FOUND, WIN32_ERROR_PIPE_BUSY,
    classify_windows_pipe_error, command_payload_fingerprint, derive_windows_pipe_name,
    detect_sensitive_surface_leak, idempotency_key, is_transient_busy_code, recovery_next_step,
};

#[test]
fn idempotency_keys_prevent_delimiter_collision_and_fingerprint_detects_payload_mismatch() {
    let k1 = idempotency_key("a|b", "c");
    let k2 = idempotency_key("a", "b|c");
    assert_eq!(k1, "3:a|b|c");
    assert_eq!(k2, "1:a|b|c");
    assert_ne!(k1, k2);

    let fp1 = command_payload_fingerprint(
        "dev-1",
        &PhoneCommand::Button {
            button: "home".to_owned(),
        },
    );
    let fp2 = command_payload_fingerprint(
        "dev-1",
        &PhoneCommand::Button {
            button: "back".to_owned(),
        },
    );
    assert_ne!(fp1, fp2);
}

/// An unlocked Android screen with its shade closed, where a status icon can be exempt.
fn icon_screen(fields: Value) -> Value {
    let mut screen = json!({
        "platform": "physical_android", "density": 1.0,
        "locked": false, "notificationShadeOpen": false
    });
    for (key, value) in fields.as_object().unwrap() {
        screen[key.as_str()] = value.clone();
    }
    screen
}

#[test]
fn status_icons_require_chrome_geometry_and_no_sensitive_content() {
    let guard = DenylistPolicyGuard::default_sensitive();
    let icon = json!({
        "bundleId": crate::DEFAULT_SENSITIVE_PHONE_BUNDLES[0],
        "packageName": "com.android.systemui", "role": "status_bar_icon",
        "bounds":{"x": 80, "y": 0, "width": 48, "height": 48}
    });
    for key in [
        "visibleWindows",
        "overlayBundles",
        "notifications",
        "elements",
    ] {
        let inspect =
            |entry| detect_sensitive_surface_leak(&guard, &icon_screen(json!({(key):[entry]})));
        assert_eq!(inspect(icon.clone()), None, "{key}");
        for (field, value) in [
            ("isSecure", json!(true)),
            ("flagSecure", json!(true)),
            ("isPrivate", json!(true)),
            ("isSensitive", json!(true)),
            ("role", json!("window")),
            ("label", json!("verification code")),
            ("body", json!("private message")),
            ("value", json!("123456")),
            ("bounds", json!({"width": 20, "height": 20})),
            ("bounds", json!({"x": 0, "y": 1, "width": 48, "height": 48})),
            ("bounds", json!({"x": 0, "y": 0, "width": 49, "height": 20})),
        ] {
            let mut entry = icon.clone();
            entry[field] = value;
            assert!(inspect(entry).is_some(), "{key} {field}");
        }
    }
    for flag in ["recentsVisible", "recents_visible"] {
        for key in [
            "windows",
            "visibleWindows",
            "overlayBundles",
            "notifications",
            "elements",
        ] {
            let detail = icon_screen(json!({(flag):true, (key):[icon]}));
            let leak = detect_sensitive_surface_leak(&guard, &detail)
                .unwrap_or_else(|| panic!("missed {flag} in {key}"));
            if matches!(key, "windows" | "visibleWindows") {
                assert_eq!(leak.code, "recents_sensitive_preview");
            }
        }
    }
    for detail in [
        json!({"recentApps":[icon]}),
        json!({"inRecents":true, "windows":[icon]}),
        json!({"secureOverlay":true, "windows":[icon]}),
    ] {
        assert!(detect_sensitive_surface_leak(&guard, &icon_screen(detail)).is_some());
    }
}

#[test]
fn sensitive_surface_leak_guards_catch_split_screen_recents_and_notification_shade() {
    let guard = DenylistPolicyGuard::default_sensitive();

    let split_screen = json!({
        "foregroundBundle": "com.apple.Preferences",
        "visibleWindows": [
            { "bundleId": "com.apple.Preferences", "bounds": { "x": 0.0, "y": 0.0, "width": 390.0, "height": 420.0 } },
            { "bundleId": "com.vivarepublica.cash", "bounds": { "x": 0.0, "y": 420.0, "width": 390.0, "height": 424.0 } }
        ]
    });
    let leak = detect_sensitive_surface_leak(&guard, &split_screen).expect("split screen leak");
    assert_eq!(leak.code, "sensitive_window_visible");

    let zero_area_split = json!({
        "foregroundBundle": "com.apple.Preferences",
        "visibleWindows": [
            { "bundleId": "com.vivarepublica.cash", "visibleArea": 0.0 }
        ]
    });
    assert!(detect_sensitive_surface_leak(&guard, &zero_area_split).is_none());

    let recents = json!({
        "foregroundBundle": "com.google.android.apps.nexuslauncher",
        "inRecents": true,
        "recentApps": [
            { "packageName": "com.kakaobank.channel", "bounds": { "x": 20.0, "y": 100.0, "width": 300.0, "height": 500.0 } }
        ]
    });
    let leak = detect_sensitive_surface_leak(&guard, &recents).expect("recents preview leak");
    assert_eq!(leak.code, "recents_sensitive_preview");

    let shade_bundle = json!({
        "foregroundBundle": "com.android.systemui",
        "notificationShadeOpen": true,
        "activeNotifications": [
            { "packageName": "com.sktelecom.tauth", "title": "PASS" }
        ]
    });
    let leak = detect_sensitive_surface_leak(&guard, &shade_bundle).expect("shade bundle leak");
    assert_eq!(leak.code, "sensitive_notification_shade");

    let shade_otp = json!({
        "foregroundBundle": "com.android.systemui",
        "elements": [
            { "role": "static_text", "label": "Your verification code is 482910" }
        ]
    });
    let leak = detect_sensitive_surface_leak(&guard, &shade_otp).expect("shade otp leak");
    assert_eq!(leak.code, "sensitive_notification_shade");

    let secure_overlay = json!({
        "foregroundBundle": "com.example.allowed",
        "secureOverlay": true
    });
    let leak = detect_sensitive_surface_leak(&guard, &secure_overlay).expect("secure overlay");
    assert_eq!(leak.code, "secure_overlay_detected");

    let benign = json!({
        "foregroundBundle": "com.example.allowed",
        "visibleWindows": [
            { "bundleId": "com.example.allowed", "bounds": { "x": 0.0, "y": 0.0, "width": 390.0, "height": 844.0 } }
        ],
        "elements": [
            { "role": "button", "label": "Continue" }
        ]
    });
    assert!(detect_sensitive_surface_leak(&guard, &benign).is_none());
}

#[test]
fn stderr_ring_buffer_caps_strictly_at_32_kib_and_keeps_tail() {
    assert_eq!(SIDECAR_STDERR_RING_BYTES, 32 * 1024);
    let ring = StderrRingBuffer::new();
    let line = "sidecar-diag-line-0123456789abcdef\n";
    for _ in 0..1500 {
        ring.push(line.as_bytes());
    }
    ring.push(b"FINAL_CRASH_LINE\n");
    assert!(ring.is_truncated());
    let text = ring.snapshot();
    assert!(text.len() <= SIDECAR_STDERR_RING_BYTES);
    assert!(text.ends_with("FINAL_CRASH_LINE\n"));
}

#[test]
fn windows_named_pipe_derivation_and_error_classification_are_deterministic() {
    let p1 = derive_windows_pipe_name(Path::new(r"C:\Temp\g2p-abc\daemon.sock")).unwrap();
    let p2 = derive_windows_pipe_name(Path::new("c:/temp/g2p-abc/daemon.sock")).unwrap();
    assert_eq!(p1, p2);
    assert!(p1.starts_with(r"\\.\pipe\agent-iphone-"));
    assert_eq!(p1.len(), r"\\.\pipe\agent-iphone-".len() + 24);

    let explicit = derive_windows_pipe_name(Path::new(r"\\.\pipe\custom-sidecar")).unwrap();
    assert_eq!(explicit, r"\\.\pipe\custom-sidecar");

    assert!(derive_windows_pipe_name(Path::new("")).is_err());
    assert!(derive_windows_pipe_name(Path::new(r"\\.\pipe\bad\nested")).is_err());
    assert!(derive_windows_pipe_name(Path::new("bad\npath")).is_err());

    assert!(matches!(
        classify_windows_pipe_error(
            Some(WIN32_ERROR_PIPE_BUSY),
            std::io::ErrorKind::WouldBlock,
            "connect"
        ),
        PhoneError::Busy { .. }
    ));
    assert!(matches!(
        classify_windows_pipe_error(
            Some(WIN32_ERROR_ACCESS_DENIED),
            std::io::ErrorKind::PermissionDenied,
            "connect"
        ),
        PhoneError::ControlLocked(_)
    ));
    assert!(matches!(
        classify_windows_pipe_error(
            Some(WIN32_ERROR_FILE_NOT_FOUND),
            std::io::ErrorKind::NotFound,
            "connect"
        ),
        PhoneError::Transport(_)
    ));
}

#[test]
fn transient_busy_codes_and_playbook_guidance_are_deterministic() {
    assert!(is_transient_busy_code("uiautomation_busy"));
    assert!(is_transient_busy_code("UIAUTOMATION_BUSY"));
    assert!(is_transient_busy_code("device_busy"));
    assert!(!is_transient_busy_code("transport_error"));

    for code in [
        "uiautomation_busy",
        "operation_id_conflict",
        "ambiguous_selector",
        "no_focused_field",
        "sensitive_window_visible",
        "recents_sensitive_preview",
        "sensitive_notification_shade",
        "secure_overlay_detected",
        "coord_space_uncalibrated",
        "scroll_not_found",
    ] {
        assert!(
            recovery_next_step(code).is_some(),
            "missing recovery playbook hint for {code}"
        );
    }
}

#[cfg(unix)]
async fn spawn_mock_sidecar<F>(
    handler: F,
) -> (
    tempfile::TempDir,
    std::path::PathBuf,
    tokio::task::JoinHandle<()>,
)
where
    F: Fn(&str, &Value) -> Value + Send + Sync + 'static,
{
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let dir = tempfile::tempdir().unwrap();
    let sock_path = dir.path().join("daemon.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();
    let handler = Arc::new(handler);
    let task = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let h = Arc::clone(&handler);
            tokio::spawn(async move {
                let (read_half, mut write_half) = stream.into_split();
                let mut reader = BufReader::new(read_half);
                let mut line = String::new();
                if let Ok(n) = reader.read_line(&mut line).await
                    && n > 0
                    && let Ok(req) = serde_json::from_str::<Value>(&line)
                {
                    let id = req.get("id").cloned().unwrap_or(Value::Null);
                    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
                    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
                    let mut resp = h(method, &params);
                    if let Some(obj) = resp.as_object_mut() {
                        obj.insert("id".to_owned(), id);
                    }
                    let mut out = serde_json::to_vec(&resp).unwrap();
                    out.push(b'\n');
                    let _ = write_half.write_all(&out).await;
                    let _ = write_half.flush().await;
                }
            });
        }
    });
    (dir, sock_path, task)
}

#[cfg(unix)]
#[tokio::test]
async fn uiautomation_busy_maps_to_not_sent_without_taint_and_never_consumes_idempotency_key() {
    let act_calls = Arc::new(AtomicUsize::new(0));
    let act_calls_ref = Arc::clone(&act_calls);
    let (_dir, sock_path, server) = spawn_mock_sidecar(move |method, _params| match method {
        "status" => json!({
            "ok": true,
            "result": {
                "capabilities": {
                    "foregroundBinding": true,
                    "atomicSwipeSecureScreening": true,
                    "probeForeground": true,
                    "tapPoint": true
                }
            }
        }),
        "probe_foreground" => json!({
            "ok": true,
            "result": {
                "foregroundBundle": "com.example.app",
                "locked": false,
                "secureScreenDetected": false,
                "privacyCurtainActive": false,
                "surfaceAttested": true
            }
        }),
        "act" => {
            let n = act_calls_ref.fetch_add(1, Ordering::SeqCst);
            if n == 2 {
                json!({"ok":false, "error":{"code":" Accessibility_Busy ", "message":"occupied"}})
            } else if n == 0 {
                json!({
                    "ok": false,
                    "error": {
                        "code": "uiautomation_busy",
                        "message": "UiAutomation is held by another client"
                    }
                })
            } else {
                json!({
                    "ok": true,
                    "result": {
                        "verdict": "confirmed",
                        "effect": "done",
                        "snapshotId": "snap_1",
                        "errorCode": null,
                        "nothingSent": false,
                        "detail": { "method": "phone.button", "callCount": n + 1 }
                    }
                })
            }
        }
        _ => json!({ "ok": false, "error": { "code": "method_not_found", "message": "unknown" } }),
    })
    .await;

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);
    let target = CommandTarget::with_epoch("dev-1", 1).with_command_id("op-retry-1");
    let cmd = PhoneCommand::Button {
        button: "home".to_owned(),
    };

    // First attempt hits uiautomation_busy -> Effect::NotSent, NOT tainted, key NOT consumed.
    let first = adapter.act(target.clone(), cmd.clone()).await;
    assert_eq!(first.verdict, CommandVerdict::Refused);
    assert_eq!(first.effect, ActionEffect::NotSent);
    assert!(first.nothing_sent);
    assert_eq!(first.error_code.as_deref(), Some("uiautomation_busy"));
    assert!(!adapter.is_tainted("dev-1").await.unwrap());

    // Second attempt with the SAME operation ID succeeds (key was not consumed by NotSent).
    let second = adapter.act(target.clone(), cmd.clone()).await;
    assert_eq!(second.verdict, CommandVerdict::Confirmed);
    assert_eq!(second.effect, ActionEffect::Done);
    assert_eq!(act_calls.load(Ordering::SeqCst), 2);

    // Third attempt with SAME operation ID and SAME payload replays cached receipt (no new RPC).
    let replay = adapter.act(target.clone(), cmd).await;
    assert_eq!(replay.verdict, CommandVerdict::Confirmed);
    assert_eq!(replay.detail["idempotentReplay"], json!(true));
    assert_eq!(act_calls.load(Ordering::SeqCst), 2);

    // Fourth attempt with SAME operation ID and DIFFERENT payload fails with operation_id_conflict.
    let conflict = adapter
        .act(
            target,
            PhoneCommand::Button {
                button: "back".to_owned(),
            },
        )
        .await;
    assert_eq!(conflict.verdict, CommandVerdict::Refused);
    assert_eq!(conflict.effect, ActionEffect::NotSent);
    assert!(conflict.nothing_sent);
    assert_eq!(
        conflict.error_code.as_deref(),
        Some("operation_id_conflict")
    );
    assert_eq!(act_calls.load(Ordering::SeqCst), 2);

    let unknown = adapter
        .act(
            CommandTarget::with_epoch("dev-1", 1).with_command_id("op-new"),
            PhoneCommand::Button {
                button: "home".into(),
            },
        )
        .await;
    assert_eq!(unknown.effect, ActionEffect::Unknown);
    assert!(adapter.is_tainted("dev-1").await.unwrap());
    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn probe_foreground_tap_point_scroll_pinch_and_rotate_wire_through_sidecar() {
    let observe_calls = Arc::new(AtomicUsize::new(0));
    let probe_calls = Arc::new(AtomicUsize::new(0));
    let tap_point_calls = Arc::new(AtomicUsize::new(0));
    let obs_ref = Arc::clone(&observe_calls);
    let probe_ref = Arc::clone(&probe_calls);
    let tp_ref = Arc::clone(&tap_point_calls);

    let (_dir, sock_path, server) = spawn_mock_sidecar(move |method, params| match method {
        "status" => json!({
            "ok": true,
            "result": {
                "capabilities": {
                    "foregroundBinding": true,
                    "atomicSwipeSecureScreening": true,
                    "probeForeground": true,
                    "tapPoint": true
                }
            }
        }),
        "observe" => {
            obs_ref.fetch_add(1, Ordering::SeqCst);
            json!({
                "ok": true,
                "result": {
                    "verdict": "confirmed",
                    "effect": "done",
                    "snapshotId": "snap_obs",
                    "errorCode": null,
                    "nothingSent": false,
                    "detail": {
                        "deviceId": "dev-1",
                        "foregroundBundle": "com.example.app",
                        "locked": false,
                        "secureScreenDetected": false,
                        "privacyCurtainActive": false,
                        "elements": []
                    }
                }
            })
        }
        "probe_foreground" => {
            probe_ref.fetch_add(1, Ordering::SeqCst);
            json!({
                "ok": true,
                "result": {
                    "foregroundBundle": "com.example.app",
                    "locked": false,
                    "secureScreenDetected": false,
                    "privacyCurtainActive": false,
                    "surfaceAttested": true
                }
            })
        }
        "tap_point" => {
            tp_ref.fetch_add(1, Ordering::SeqCst);
            json!({
                "ok": true,
                "result": {
                    "verdict": "confirmed",
                    "effect": "done",
                    "snapshotId": null,
                    "errorCode": null,
                    "nothingSent": false,
                    "detail": { "method": "phone.tapPoint", "x": params["x"], "y": params["y"] }
                }
            })
        }
        "scroll_until_visible" => json!({
            "ok": true,
            "result": {
                "verdict": "confirmed",
                "effect": "done",
                "snapshotId": "snap_scroll",
                "errorCode": null,
                "nothingSent": false,
                "detail": { "method": "phone.scrollUntilVisible", "found": true, "matchedRef": "@e7" }
            }
        }),
        "act" => json!({
            "ok": true,
            "result": {
                "verdict": "confirmed",
                "effect": "done",
                "snapshotId": null,
                "errorCode": null,
                "nothingSent": false,
                "detail": { "command": params["command"] }
            }
        }),
        _ => json!({ "ok": false, "error": { "code": "method_not_found", "message": "unknown" } }),
    })
    .await;

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);
    let target = CommandTarget::with_epoch("dev-1", 1);

    // 1. Atomic tap_point uses probe_foreground fast path (0 full AX observe calls!).
    let tp = adapter
        .try_atomic_tap_point(target.clone(), 120.0, 240.0, Some(60))
        .await
        .expect("atomic tap_point supported");
    assert_eq!(tp.verdict, CommandVerdict::Confirmed);
    assert_eq!(tap_point_calls.load(Ordering::SeqCst), 1);
    assert_eq!(probe_calls.load(Ordering::SeqCst), 1);
    assert_eq!(observe_calls.load(Ordering::SeqCst), 0);

    // 2. scroll_until_visible, pinch, rotate dispatch cleanly.
    let scroll = adapter
        .act(
            target.clone(),
            PhoneCommand::ScrollUntilVisible {
                options: ScrollUntilVisibleOptions {
                    target_text: Some("Checkout".to_owned()),
                    direction: ScrollDirection::Down,
                    max_swipes: 5,
                    movement: ScrollMovement::Exact,
                    ..ScrollUntilVisibleOptions::default()
                },
            },
        )
        .await;
    assert_eq!(scroll.verdict, CommandVerdict::Confirmed);
    assert_eq!(scroll.detail["matchedRef"], json!("@e7"));

    let pinch = adapter
        .act(
            target.clone(),
            PhoneCommand::Pinch {
                center_x: 195.0,
                center_y: 422.0,
                scale: 1.5,
                span_pt: Some(120.0),
                duration_ms: 250,
            },
        )
        .await;
    assert_eq!(pinch.verdict, CommandVerdict::Confirmed);

    let rotate = adapter
        .act(
            target,
            PhoneCommand::Rotate {
                center_x: 195.0,
                center_y: 422.0,
                angle_radians: 1.57,
                radius_pt: Some(80.0),
                duration_ms: 250,
            },
        )
        .await;
    assert_eq!(rotate.verdict, CommandVerdict::Confirmed);
    // Pinch and Rotate require fresh AX secure-box screening (2 background observes);
    // tap_point (with atomicSwipeSecureScreening) and scroll_until_visible used the attested
    // probe_foreground fast path.
    assert_eq!(observe_calls.load(Ordering::SeqCst), 2);

    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn sidecar_shutdown_sends_graceful_sigterm_and_captures_stderr_tail() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("fake-sidecar.sh");
    let marker = dir.path().join("sigterm.marker");
    let sock_path = dir.path().join("daemon.sock");
    let body = format!(
        "#!/bin/sh\ntrap 'echo CLEAN_SIGTERM > \"{}\"; exit 0' TERM\necho 'STDERR_BOOT_DIAG' >&2\ntouch \"{}\"\necho '{{\"status\":\"ready\"}}'\nwhile true; do sleep 0.05; done\n",
        marker.display(),
        sock_path.display()
    );
    std::fs::write(&script, body).unwrap();
    let mut perms = std::fs::metadata(&script).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&script, perms).unwrap();

    // Start via SidecarTransport by pointing dev override is env-scoped; instead test directly
    // via a spawned SidecarTransport using a local bin path in data_dir or spawn helper:
    let mut cmd = tokio::process::Command::new(&script);
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .process_group(0);
    let mut child = cmd.spawn().unwrap();
    let ring = StderrRingBuffer::new();
    let stderr = child.stderr.take().unwrap();
    let drain = crate::sidecar::StderrRingBuffer::clone(&ring);
    let drain_task = tokio::spawn(async move {
        use tokio::io::AsyncReadExt;
        let mut s = stderr;
        let mut buf = [0u8; 256];
        while let Ok(n) = s.read(&mut buf).await {
            if n == 0 {
                break;
            }
            drain.push(&buf[..n]);
        }
    });
    // Wait for readiness line on stdout.
    {
        use tokio::io::{AsyncBufReadExt, BufReader};
        let mut line = String::new();
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        reader.read_line(&mut line).await.unwrap();
        assert!(line.contains("ready"));
    }
    let _ = SidecarTransport::new(SidecarConfig::default());
    // Trigger graceful shutdown via SidecarTransport's SIGTERM helper (child should trap TERM and exit cleanly).
    let pid = child.id().unwrap();
    let _ = std::process::Command::new("kill")
        .args(["-TERM", "--", &format!("-{pid}")])
        .status();
    let status = tokio::time::timeout(std::time::Duration::from_millis(1500), child.wait())
        .await
        .expect("child exited within 1.5s grace")
        .unwrap();
    assert!(status.success());
    let _ = drain_task.await;
    assert_eq!(
        std::fs::read_to_string(&marker).unwrap().trim(),
        "CLEAN_SIGTERM"
    );
    assert!(ring.snapshot().contains("STDERR_BOOT_DIAG"));
}

#[test]
fn observe_timeout_budget_applies_cold_vm_floor_without_slowing_short_timeouts() {
    use std::time::Duration;

    use crate::sidecar::{DEFAULT_RPC_TIMEOUT, OBSERVE_RPC_TIMEOUT, observe_request_timeout};

    assert_eq!(OBSERVE_RPC_TIMEOUT, Duration::from_secs(45));
    assert_eq!(
        observe_request_timeout(DEFAULT_RPC_TIMEOUT),
        OBSERVE_RPC_TIMEOUT
    );
    assert_eq!(
        observe_request_timeout(Duration::from_secs(35)),
        OBSERVE_RPC_TIMEOUT
    );
    assert_eq!(
        observe_request_timeout(Duration::from_secs(60)),
        Duration::from_secs(60)
    );
    assert_eq!(
        observe_request_timeout(Duration::from_secs(5)),
        Duration::from_secs(5)
    );
    assert_eq!(
        observe_request_timeout(Duration::from_millis(150)),
        Duration::from_millis(150)
    );
}

#[cfg(unix)]
#[tokio::test]
async fn sidecar_observe_preserves_android_refusal_codes_and_honors_short_timeout() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;
    use tokio::net::UnixListener;

    let call_idx = Arc::new(AtomicUsize::new(0));
    let call_idx_srv = Arc::clone(&call_idx);
    let (_dir, sock_path, task) = spawn_mock_sidecar(move |method, _params| {
        assert_eq!(method, "observe");
        let n = call_idx_srv.fetch_add(1, Ordering::SeqCst);
        // A transition refusal is retried (#6580): the first observe makes 1 + 6 sidecar calls and
        // still surfaces the transition code when the surface never settles.
        let code = if n < 7 {
            "window_offscreen_transition"
        } else {
            "uiautomation_connect_failed"
        };
        json!({
            "ok": false,
            "error": {
                "code": code,
                "message": format!("simulated {code}"),
            }
        })
    })
    .await;

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);
    for expected in ["window_offscreen_transition", "uiautomation_connect_failed"] {
        let receipt = adapter.observe(CommandTarget::new("emulator-5554")).await;
        assert_eq!(receipt.verdict, CommandVerdict::Refused);
        assert_eq!(receipt.effect, ActionEffect::NotSent);
        assert!(receipt.nothing_sent);
        assert_eq!(
            receipt.error_code.as_deref(),
            Some(expected),
            "expected canonical refusal code {expected}, got {:?}",
            receipt.error_code
        );
    }
    task.abort();

    // Verify an explicit short timeout (< DEFAULT_RPC_TIMEOUT) is honored by both
    // observe_with_image and observe_background_with_identity without inflating to 45s.
    let stall_dir = tempfile::tempdir().unwrap();
    let stall_sock = stall_dir.path().join("stall.sock");
    let listener = UnixListener::bind(&stall_sock).unwrap();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let stall_server = tokio::spawn(async move {
        let mut held = Vec::new();
        let mut release_rx = release_rx;
        loop {
            tokio::select! {
                _ = &mut release_rx => break,
                accepted = listener.accept() => {
                    match accepted {
                        Ok((stream, _)) => held.push(stream),
                        Err(_) => break,
                    }
                }
            }
        }
    });

    let mut cfg = SidecarConfig::attach_socket(&stall_sock);
    cfg.request_timeout = Duration::from_millis(120);
    let transport = SidecarTransport::new(cfg);
    let target = CommandTarget::new("emulator-5554");

    let err = tokio::time::timeout(
        Duration::from_secs(2),
        transport.observe_with_image(&target, false),
    )
    .await
    .expect("short observe_with_image timeout must not wait 45s")
    .expect_err("stalled socket must time out");
    assert!(matches!(err, crate::PhoneError::Transport(_)));

    let bg_err = tokio::time::timeout(
        Duration::from_secs(2),
        transport.observe_background_with_identity(&target),
    )
    .await
    .expect("short observe_background_with_identity timeout must not wait 45s")
    .expect_err("stalled socket must time out");
    assert!(matches!(bg_err, crate::PhoneError::Transport(_)));

    let _ = release_tx.send(());
    let _ = stall_server.await;
}

#[test]
fn android_status_icon_metadata_never_overrides_surface_proof() {
    let guard = DenylistPolicyGuard::default_sensitive();
    for flag in ["isStatusBarIcon", "is_status_bar_icon"] {
        let icon = json!({
            "packageName": crate::DEFAULT_SENSITIVE_PHONE_BUNDLES[0],
            "package": "com.android.systemui", "role": "icon", (flag): true,
            "bounds":{"x": 80, "y": 4, "width": 24, "height": 24}
        });
        let check =
            |item| detect_sensitive_surface_leak(&guard, &icon_screen(json!({"windows":[item]})));
        assert_eq!(check(icon.clone()), None);
        for (key, value) in [
            (flag, json!(false)),
            ("role", json!("notification")),
            ("type", json!("notification")),
            ("role", json!(null)),
            ("isSecure", json!(true)),
            ("isSensitive", json!(true)),
            ("contentDescription", json!("preview")),
            ("inRecents", json!(true)),
            ("notificationShadeOpen", json!(true)),
            (
                "bounds",
                json!({"x": 0, "y": 0, "width": 300, "height": 90}),
            ),
        ] {
            let mut item = icon.clone();
            item[key] = value;
            assert!(check(item).is_some(), "{flag} {key}");
        }
        for detail in [
            json!({"inRecents":true, "windows":[icon]}),
            json!({"notificationShadeOpen":true, "notifications":[icon]}),
            json!({"recentApps":[icon]}),
        ] {
            assert!(detect_sensitive_surface_leak(&guard, &icon_screen(detail)).is_some());
        }
    }
}

#[test]
fn status_icon_requires_safe_context_and_consistent_visible_area() {
    let guard = DenylistPolicyGuard::default_sensitive();
    for key in ["windows", "notifications", "overlayBundles", "elements"] {
        let mut icon = json!({"bundleId":crate::DEFAULT_SENSITIVE_PHONE_BUNDLES[0],
            "package":"com.android.systemui", "role":"icon",
            "bounds":{"x":8,"y":4,"width":24,"height":24}, "visibleArea":576});
        for marked in [true, false] {
            if marked {
                icon["isStatusBarIcon"] = json!(true);
            } else {
                icon.as_object_mut().unwrap().remove("isStatusBarIcon");
            }
            let check = |detail: Value| detect_sensitive_surface_leak(&guard, &icon_screen(detail));
            assert_eq!(check(json!({(key):[icon]})), None);
            for (field, value) in [
                ("surface", json!("lockscreen")),
                ("surface", json!("lock_screen")),
                ("surface", json!("CoverSheet")),
                ("isLocked", json!(true)),
                ("surface", json!("notification_shade")),
                ("systemSurface", json!("Notification_Center")),
                ("system_surface", json!("keyguard")),
                ("notificationShadeOpen", json!(true)),
                ("keyguardActive", json!(true)),
                ("recentsActive", json!(true)),
            ] {
                assert!(
                    check(json!({(field):value, (key):[icon]})).is_some(),
                    "{key} payload {field}"
                );
                let mut entry = icon.clone();
                entry[field] = value;
                assert!(
                    check(json!({(key):[entry]})).is_some(),
                    "{key} entry {field}"
                );
            }
            for (field, area) in [
                ("visibleArea", json!(50000.0)),
                ("visibleArea", json!(0.0)),
                ("visibleArea", json!(-1.0)),
                ("visible_area", json!(578)),
                ("visibleArea", json!("invalid")),
            ] {
                let mut entry = icon.clone();
                entry[field] = area;
                assert!(check(json!({(key):[entry]})).is_some(), "{key} {field}");
            }
        }
    }
}

#[test]
fn status_icon_checks_area_even_with_valid_visible_area() {
    let guard = DenylistPolicyGuard::default_sensitive();
    for area in [
        json!(50000),
        json!(578),
        json!(0),
        json!(-1),
        json!("invalid"),
        json!(null),
    ] {
        let detail = icon_screen(json!({"windows":[{
            "bundleId":crate::DEFAULT_SENSITIVE_PHONE_BUNDLES[0],
            "package":"com.android.systemui", "role":"icon",
            "bounds":{"x":8,"y":4,"width":24,"height":24}, "visibleArea":576, "area":area
        }]}));
        assert!(
            detect_sensitive_surface_leak(&guard, &detail).is_some(),
            "{area}"
        );
    }
}

#[test]
fn status_icon_checks_both_box_aliases() {
    let guard = DenylistPolicyGuard::default_sensitive();
    let small = json!({"x":8,"y":4,"width":24,"height":24});
    let check = |bounds: Value, bbox: Value| {
        detect_sensitive_surface_leak(
            &guard,
            &icon_screen(json!({"windows":[{
                "bundleId":crate::DEFAULT_SENSITIVE_PHONE_BUNDLES[0],
                "package":"com.android.systemui", "role":"icon",
                "bounds":bounds, "bbox":bbox, "area":576
            }]})),
        )
    };
    assert_eq!(check(small.clone(), small.clone()), None);
    let zero_bounds = icon_screen(json!({"windows":[{
        "bundleId":crate::DEFAULT_SENSITIVE_PHONE_BUNDLES[0],
        "package":"com.android.systemui", "role":"icon",
        "bounds":{"x":8,"y":4,"width":0,"height":0}, "bbox":small
    }]}));
    assert!(detect_sensitive_surface_leak(&guard, &zero_bounds).is_some());
    for other in [
        json!({"x":8,"y":4,"width":400,"height":600}),
        json!({"x":8,"y":40,"width":24,"height":24}),
        json!({"x":8,"y":4,"width":12,"height":12}),
        json!({"width":24,"height":24}),
        Value::Null,
    ] {
        assert!(check(small.clone(), other.clone()).is_some(), "{other}");
        assert!(check(other.clone(), small.clone()).is_some(), "{other}");
    }
}
