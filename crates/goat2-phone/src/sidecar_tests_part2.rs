use super::*;

#[test]
fn redact_secure_element_values_clears_only_secure_values_and_drops_malformed_elements() {
    let mut detail = json!({
        "elements": [
            { "isSecure": true, "value": "pin-1234" },
            { "is_secure": true, "value": "pin-5678" },
            { "isSecure": false, "value": "visible" },
            { "value": "no-flag" }
        ]
    });
    crate::redact_secure_element_values(&mut detail);
    assert_eq!(detail["elements"][0]["value"], Value::Null);
    assert_eq!(detail["elements"][1]["value"], Value::Null);
    assert_eq!(detail["elements"][2]["value"], json!("visible"));
    assert_eq!(detail["elements"][3]["value"], json!("no-flag"));

    let mut malformed = json!({ "elements": { "isSecure": true, "value": "leak" } });
    crate::redact_secure_element_values(&mut malformed);
    assert_eq!(malformed["elements"], json!([]));
    assert_eq!(malformed["elementsMalformed"], json!(true));
    assert!(detail.get("elementsMalformed").is_none());
}

#[cfg(unix)]
#[test]
fn sidecar_socket_dir_fits_unix_sun_path_limit_and_binds_real_listener() {
    use std::os::unix::fs::PermissionsExt;

    let dir = crate::sidecar::make_uid_scoped_socket_dir().expect("create socket dir");
    let sock = dir.join("daemon.sock");
    let len = sock.as_os_str().as_encoded_bytes().len();
    let mode = std::fs::symlink_metadata(&dir)
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    let bind_res = std::os::unix::net::UnixListener::bind(&sock);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        len < 104,
        "sidecar socket path ({len} bytes) exceeds macOS 104-byte sun_path limit: {}",
        sock.display()
    );
    assert_eq!(mode, 0o700, "socket dir must be owner-only 0700");
    assert!(
        bind_res.is_ok(),
        "real UnixListener::bind failed on {}: {:?}",
        sock.display(),
        bind_res.err()
    );

    // When TMPDIR itself is too long to fit sun_path, fall back to /tmp/g2p-<hex>.
    let deep = std::path::PathBuf::from(format!("/tmp/{}", "a".repeat(80)));
    let fallback_dir =
        crate::sidecar::make_uid_scoped_socket_dir_in(&deep, "daemon.sock").expect("fallback dir");
    let fallback_sock = fallback_dir.join("daemon.sock");
    let fallback_len = fallback_sock.as_os_str().as_encoded_bytes().len();
    let fallback_mode = std::fs::symlink_metadata(&fallback_dir)
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    let fallback_bind = std::os::unix::net::UnixListener::bind(&fallback_sock);
    let _ = std::fs::remove_dir_all(&fallback_dir);
    assert_eq!(
        fallback_dir.parent(),
        Some(std::path::Path::new("/tmp")),
        "expected /tmp fallback, got {}",
        fallback_dir.display()
    );
    assert!(
        fallback_dir
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("g2p-")),
        "expected g2p-* dir name, got {}",
        fallback_dir.display()
    );
    assert!(
        fallback_len < 104,
        "fallback socket path too long: {fallback_len}"
    );
    assert_eq!(fallback_mode, 0o700);
    assert!(
        fallback_bind.is_ok(),
        "fallback bind failed: {:?}",
        fallback_bind.err()
    );
}

/// Real published `agent-iphone-v0.1.0-alpha.1` Cargo binaries print `agent-iphone 0.1.0`
/// (base semver without `-alpha.1`). The provisioner must accept that base semver after
/// archive/file SHA-256 verification while still rejecting mismatched semver versions.
#[tokio::test]
async fn provisioner_accepts_base_semver_version_for_prerelease_pin_and_rejects_mismatched_semver()
{
    let dir = tempfile::tempdir().unwrap();
    let host_dir = dir.path().join("bin");
    std::fs::create_dir_all(&host_dir).unwrap();
    let host_exe = host_dir.join("goat2-host");
    let platform = TargetPlatform::DarwinArm64;
    let bundled = host_dir.join(platform.binary_file_name());
    std::fs::write(&bundled, b"bundled-binary").unwrap();

    let base_ver = SIDECAR_VERSION.split('-').next().expect("semver has base");
    let base_ops = CountingMockOps::new(format!("agent-iphone {base_ver}"));
    let req = ProvisionRequest {
        data_dir: dir.path(),
        host_exe: Some(&host_exe),
        platform,
        auto_install: false,
        dev_bin_override: None,
        dev_dex_override: None,
        archive_override: None,
    };
    let resolved = provision_sidecar_with_ops(&req, &base_ops)
        .await
        .expect("bundled binary printing base Cargo semver must be accepted");
    assert_eq!(resolved.source, ProvisionSource::Bundled);
    assert_eq!(resolved.executable, bundled);

    let wrong_ops = CountingMockOps::new("agent-iphone 9.9.9");
    let err = provision_sidecar_with_ops(&req, &wrong_ops)
        .await
        .unwrap_err();
    assert!(
        matches!(err, ProvisionError::VersionMismatch { .. }),
        "mismatched semver must still fail closed: {err:?}"
    );
}

/// When `agent-iphone` lists shutdown simulators (`locked: null`) ahead of a booted simulator
/// (`locked: false`), `default_device_id` must prefer the booted simulator instead of returning
/// the first shutdown entry.
#[cfg(unix)]
#[tokio::test]
async fn default_device_id_prefers_booted_simulator_over_shutdown_entries() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let dir = tempfile::tempdir().unwrap();
    let sock_path = dir.path().join("booted-pref.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();

    let server = tokio::spawn(async move {
        let devices = json!({
            "devices": [
                {
                    "deviceId": "30C23765-8343-4876-AD49-DF62F02084A4",
                    "hostId": "local",
                    "platform": "ios_simulator",
                    "name": "iPad Air 13-inch (M4)",
                    "osVersion": "iOS 27.0",
                    "transport": "simctl",
                    "locked": null,
                    "orientation": "landscape_left",
                    "scaleFactor": 2.0
                },
                {
                    "deviceId": "7F48C86F-2ED9-4006-9172-0D77F2046F44",
                    "hostId": "local",
                    "platform": "ios_simulator",
                    "name": "iPhone 17e",
                    "osVersion": "iOS 27.0",
                    "transport": "simctl",
                    "locked": false,
                    "orientation": "portrait",
                    "scaleFactor": 3.0
                }
            ]
        });
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let mut line = String::new();
            if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                continue;
            }
            let req: Value = serde_json::from_str(&line).unwrap();
            let resp = json!({ "id": req["id"], "ok": true, "result": devices });
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);
    let default_id = adapter
        .default_device_id()
        .await
        .expect("default_device_id should succeed");
    assert_eq!(default_id, "7F48C86F-2ED9-4006-9172-0D77F2046F44");
    server.abort();
}

#[test]
fn sidecar_config_for_data_dir_and_auto_install_override_parsing() {
    assert_eq!(
        crate::provision::parse_auto_install_override("1"),
        Some(true)
    );
    assert_eq!(
        crate::provision::parse_auto_install_override("true"),
        Some(true)
    );
    assert_eq!(
        crate::provision::parse_auto_install_override("0"),
        Some(false)
    );
    assert_eq!(
        crate::provision::parse_auto_install_override("false"),
        Some(false)
    );
    assert_eq!(
        crate::provision::parse_auto_install_override("off"),
        Some(false)
    );
    assert_eq!(crate::provision::parse_auto_install_override("maybe"), None);

    let cfg = crate::SidecarConfig::for_data_dir("/tmp/goat2-phone-test-data");
    assert_eq!(
        cfg.data_dir.as_deref(),
        Some(Path::new("/tmp/goat2-phone-test-data"))
    );
    if std::env::var_os(crate::AUTO_INSTALL_ENV).is_none() {
        assert!(
            cfg.auto_install,
            "host-rooted SidecarConfig must enable SHA-256 auto-install by default"
        );
    }
}

/// Proves that a lazily spawned `agent-iphone` sidecar (`attach_existing_socket: false`)
/// works end-to-end across `list_devices`, `default_device_id`, `describe_summary`, and
/// `emergency_stop_all` (and accepts base Cargo semver output from `--version`).
#[cfg(unix)]
#[tokio::test]
async fn lazily_spawned_sidecar_supports_list_describe_default_and_estop() {
    use std::os::unix::fs::PermissionsExt;

    let Some(platform) = TargetPlatform::current() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let bin_dir = dir.path().join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let host_exe = bin_dir.join("goat2-host");
    std::fs::write(&host_exe, b"stub-host").unwrap();
    let base_ver = SIDECAR_VERSION.split('-').next().expect("semver has base");

    let script = format!(
        r#"#!/usr/bin/env python3
import json, os, socket, sys

if len(sys.argv) >= 2 and sys.argv[1] == "--version":
    print("agent-iphone {base_ver}", flush=True)
    sys.exit(0)

sock_path = None
for i, arg in enumerate(sys.argv):
    if arg == "--socket" and i + 1 < len(sys.argv):
        sock_path = sys.argv[i + 1]
if not sock_path:
    sys.exit(2)
if os.path.exists(sock_path):
    os.unlink(sock_path)

srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
srv.bind(sock_path)
srv.listen(8)
print(json.dumps({{"ready": True, "socket": sock_path}}), flush=True)

devices = [
    {{
        "deviceId": "30C23765-8343-4876-AD49-DF62F02084A4",
        "hostId": "local",
        "platform": "ios_simulator",
        "name": "iPad Air 13-inch (M4)",
        "osVersion": "iOS 27.0",
        "transport": "simctl",
        "locked": None,
        "orientation": "landscape_left",
        "scaleFactor": 2.0,
    }},
    {{
        "deviceId": "7F48C86F-2ED9-4006-9172-0D77F2046F44",
        "hostId": "local",
        "platform": "ios_simulator",
        "name": "iPhone 17e",
        "osVersion": "iOS 27.0",
        "transport": "simctl",
        "locked": False,
        "orientation": "portrait",
        "scaleFactor": 3.0,
    }},
]

while True:
    conn, _ = srv.accept()
    with conn:
        data = b""
        while b"\n" not in data:
            chunk = conn.recv(65536)
            if not chunk:
                break
            data += chunk
        if not data:
            continue
        req = json.loads(data.decode("utf-8"))
        method = req.get("method")
        if method in ("list_devices", "refresh_devices"):
            resp = {{"id": req["id"], "ok": True, "result": {{"devices": devices}}}}
        elif method == "status":
            resp = {{"id": req["id"], "ok": False, "error": {{"code": "method_not_found", "message": "use describe"}}}}
        elif method == "describe":
            resp = {{"id": req["id"], "ok": True, "result": {{"source": "lazy-sidecar", "pid": os.getpid(), "devices": devices}}}}
        elif method == "emergency_stop_all":
            resp = {{"id": req["id"], "ok": True, "result": {{"stoppedDevices": 1, "privacyCurtainActive": True, "errors": []}}}}
        else:
            resp = {{"id": req["id"], "ok": False, "error": {{"code": "method_not_found", "message": method}}}}
        conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
"#
    );
    let sidecar_path = bin_dir.join(platform.binary_file_name());
    std::fs::write(&sidecar_path, script).unwrap();
    let mut perms = std::fs::metadata(&sidecar_path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&sidecar_path, perms).unwrap();

    let sock_path = dir.path().join("lazy.sock");
    let adapter = Goat2PhoneAdapter::new(crate::Goat2PhoneConfig {
        sidecar: crate::SidecarConfig {
            socket_path: Some(sock_path),
            attach_existing_socket: false,
            data_dir: Some(dir.path().to_path_buf()),
            host_exe: Some(host_exe),
            dex_path: None,
            auto_install: false,
            request_timeout: Duration::from_secs(10),
            daemon_provider: None,
        },
        ..crate::Goat2PhoneConfig::default()
    });

    let listed = adapter.list_devices().await;
    assert_eq!(
        listed.len(),
        2,
        "lazy sidecar must return discovered devices"
    );
    assert_eq!(
        adapter.default_device_id().await.unwrap(),
        "7F48C86F-2ED9-4006-9172-0D77F2046F44",
        "default_device_id must pick booted simulator over shutdown entry"
    );
    let summary = adapter.describe_summary(None).await;
    assert_eq!(summary["source"], json!("lazy-sidecar"));
    let pid = summary["pid"].as_i64().expect("sidecar pid") as i32;
    assert!(
        goat2_engine_api::owned_groups::pgids().contains(&pid),
        "lazily spawned Unix sidecar process group must be recorded while running"
    );

    let estop = adapter.emergency_stop_all().await;
    assert_eq!(estop.stopped_devices, 1);
    assert!(estop.privacy_curtain_active);

    adapter.shutdown().await;
    assert!(
        !goat2_engine_api::owned_groups::pgids().contains(&pid),
        "lazily spawned Unix sidecar process group must be released on shutdown"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn sim11_and10_sidecar_describe_syncs_orientation_os_version_and_android_emulator_caps() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let dir = tempfile::tempdir().unwrap();
    let sock_path = dir.path().join("sim11-and10.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();

    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let mut line = String::new();
            if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                continue;
            }
            let req: Value = serde_json::from_str(&line).unwrap();
            let id = req["id"].clone();
            let method = req["method"].as_str().unwrap_or("");
            let resp = match method {
                "observe" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "verdict": "confirmed",
                        "effect": "done",
                        "snapshotId": "snap_and_0001",
                        "errorCode": null,
                        "nothingSent": false,
                        "detail": {
                            "method": "phone.observe",
                            "deviceId": "emulator-5554",
                            "snapshotId": "snap_and_0001",
                            "platform": "android_emulator",
                            "orientation": "landscape_left",
                            "osVersion": "15.0 (API 35)",
                            "foregroundBundle": "com.android.settings",
                            "locked": false,
                            "secureScreenDetected": false,
                            "privacyCurtainActive": false,
                            "elements": [],
                        }
                    }
                }),
                "status" | "describe" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "devices": [{
                            "deviceId": "emulator-5554",
                            "hostId": "local",
                            "platform": "android_emulator",
                            "name": "goat-dev",
                            "osVersion": "android",
                            "transport": "adb_smart_socket",
                            "locked": false,
                            "orientation": "portrait",
                            "scaleFactor": 2.625,
                        }],
                        "driverCapabilities": [{
                            "platform": "physical_android",
                            "supportsAxTree": true,
                            "supportsHevcStream": true,
                            "supportsHidInput": true,
                            "supportsLockState": true,
                            "supportsZeroTouchSecret": true,
                            "implemented": true,
                        }],
                    }
                }),
                _ => json!({
                    "id": id,
                    "ok": false,
                    "error": { "code": "method_not_found", "message": method }
                }),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);
    let obs = adapter.observe("emulator-5554").await;
    assert_eq!(obs.verdict, CommandVerdict::Confirmed);

    let summary = adapter.describe_summary(Some("emulator-5554")).await;
    assert_eq!(
        summary["devices"][0]["orientation"],
        json!("landscape_left"),
        "describe_summary must sync latest observed orientation (SIM-11): {summary}"
    );
    assert_eq!(
        summary["devices"][0]["osVersion"],
        json!("15.0 (API 35)"),
        "describe_summary must surface reported osVersion instead of placeholder 'android' (AND-10): {summary}"
    );
    let caps = summary["driverCapabilities"].as_array().unwrap();
    assert!(
        caps.iter()
            .any(|c| c["platform"] == json!("android_emulator")),
        "driverCapabilities must include android_emulator (AND-10): {summary}"
    );

    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn sim01_sidecar_tap_fills_cached_snapshot_and_maps_unobserved_ref_to_stale_snapshot() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let dir = tempfile::tempdir().unwrap();
    let sock_path = dir.path().join("sim01-snap.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();

    let seen_act_params: std::sync::Arc<std::sync::Mutex<Vec<Value>>> =
        std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen_srv = std::sync::Arc::clone(&seen_act_params);

    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let mut line = String::new();
            if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                continue;
            }
            let req: Value = serde_json::from_str(&line).unwrap();
            let id = req["id"].clone();
            let method = req["method"].as_str().unwrap_or("");
            let params = req["params"].clone();
            let resp = match method {
                "observe" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "verdict": "confirmed",
                        "effect": "done",
                        "snapshotId": "snap_sim_0007",
                        "errorCode": null,
                        "nothingSent": false,
                        "detail": {
                            "method": "phone.observe",
                            "deviceId": "sim-ios-01",
                            "snapshotId": "snap_sim_0007",
                            "platform": "ios_simulator",
                            "orientation": "portrait",
                            "foregroundBundle": "com.example.app",
                            "locked": false,
                            "secureScreenDetected": false,
                            "privacyCurtainActive": false,
                            "elements": [],
                        }
                    }
                }),
                "act" => {
                    seen_srv.lock().unwrap().push(params.clone());
                    let snap = params["command"].get("snapshotId").and_then(Value::as_str);
                    if snap.is_none() {
                        // Simulate a sidecar returning invalid_argument or no_active_snapshot when no observe happened.
                        json!({
                            "id": id,
                            "ok": false,
                            "error": { "code": "no_active_snapshot", "message": "observe first" }
                        })
                    } else {
                        json!({
                            "id": id,
                            "ok": true,
                            "result": {
                                "verdict": "confirmed",
                                "effect": "done",
                                "snapshotId": snap,
                                "errorCode": null,
                                "nothingSent": false,
                                "detail": {
                                    "method": "phone.tap",
                                    "refId": params["command"]["refId"],
                                    "snapshotId": snap,
                                }
                            }
                        })
                    }
                }
                _ => json!({
                    "id": id,
                    "ok": false,
                    "error": { "code": "method_not_found", "message": method }
                }),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);

    // 1. Before any observe(), tapping '@e6' must return Refused with stale_snapshot/no_active_snapshot
    //    (NOT unverifiable/transport_error and NOT tainting the session!).
    let before = adapter
        .act(
            CommandTarget::with_epoch("sim-ios-01", 2),
            PhoneCommand::Tap {
                ref_id: "@e6".to_owned(),
                snapshot_id: None,
            },
        )
        .await;
    assert_eq!(before.verdict, CommandVerdict::Refused, "{before:?}");
    assert!(before.nothing_sent, "{before:?}");
    assert!(
        matches!(
            before.error_code.as_deref(),
            Some("stale_snapshot" | "no_active_snapshot")
        ),
        "expected stale_snapshot or no_active_snapshot, got: {before:?}"
    );
    assert!(
        !adapter.is_tainted("sim-ios-01").await.unwrap(),
        "no_active_snapshot must not taint the session"
    );

    // 2. After observe(), tapping '@e6' without an explicit snapshot_id must automatically
    //    forward the latest observed snapshotId ('snap_sim_0007') to the sidecar.
    let obs = adapter.observe("sim-ios-01").await;
    assert_eq!(obs.verdict, CommandVerdict::Confirmed);
    let after = adapter
        .act(
            CommandTarget::with_epoch("sim-ios-01", 2),
            PhoneCommand::Tap {
                ref_id: "@e6".to_owned(),
                snapshot_id: None,
            },
        )
        .await;
    assert_eq!(after.verdict, CommandVerdict::Confirmed, "{after:?}");
    let acts = seen_act_params.lock().unwrap();
    let last_act = acts.last().expect("act sent");
    assert_eq!(
        last_act["command"]["snapshotId"],
        json!("snap_sim_0007"),
        "adapter must forward latest cached snapshotId to sidecar: {last_act}"
    );

    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn sim13_sidecar_emergency_stop_device_pauses_only_target_without_global_estop() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let dir = tempfile::tempdir().unwrap();
    let sock_path = dir.path().join("sim13-sidecar.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();

    let calls: std::sync::Arc<std::sync::Mutex<Vec<(String, Value)>>> =
        std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let calls_srv = std::sync::Arc::clone(&calls);

    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let mut line = String::new();
            if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                continue;
            }
            let req: Value = serde_json::from_str(&line).unwrap();
            let id = req["id"].clone();
            let method = req["method"].as_str().unwrap_or("").to_owned();
            let params = req["params"].clone();
            calls_srv
                .lock()
                .unwrap()
                .push((method.clone(), params.clone()));
            let resp = match method.as_str() {
                "control" if params["action"] == "pause" => json!({
                    "id": id,
                    "ok": true,
                    "result": { "deviceId": params["deviceId"], "controlEpoch": 9 }
                }),
                "control" if params["action"] == "resume" => json!({
                    "id": id,
                    "ok": true,
                    "result": { "deviceId": params["deviceId"], "controlEpoch": 10 }
                }),
                "list_devices" => json!({
                    "id": id,
                    "ok": true,
                    "result": [
                        {
                            "deviceId": "sim-ios-01",
                            "hostId": "local",
                            "platform": "ios_simulator",
                            "name": "iPhone 17e",
                            "osVersion": "iOS 27.0",
                            "transport": "simctl",
                            "locked": false,
                            "orientation": "portrait",
                            "scaleFactor": 3.0
                        },
                        {
                            "deviceId": "usb-iphone-02",
                            "hostId": "local",
                            "platform": "physical_ios",
                            "name": "iPhone USB",
                            "osVersion": "iOS 27.0",
                            "transport": "usb",
                            "locked": false,
                            "orientation": "portrait",
                            "scaleFactor": 3.0
                        }
                    ]
                }),
                "emergency_stop_all" | "estop" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "stoppedDevices": 2,
                        "elapsedMs": 1,
                        "privacyCurtainActive": true,
                        "errors": []
                    }
                }),
                _ => json!({
                    "id": id,
                    "ok": false,
                    "error": { "code": "method_not_found", "message": method }
                }),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);
    assert_eq!(adapter.list_devices().await.len(), 2);

    let report = adapter.emergency_stop_device("sim-ios-01").await;
    assert_eq!(report.stopped_devices, 1);
    assert!(report.privacy_curtain_active);
    assert!(!adapter.privacy_curtain().is_global_curtain());
    assert!(adapter.privacy_curtain().is_active("sim-ios-01"));
    assert!(!adapter.privacy_curtain().is_active("usb-iphone-02"));

    {
        let recorded = calls.lock().unwrap();
        assert!(
            !recorded
                .iter()
                .any(|(m, _)| m == "estop" || m == "emergency_stop_all"),
            "device-scoped emergencyStop must never invoke global estop on sidecar: {recorded:?}"
        );
        assert!(
            recorded.iter().any(|(m, p)| {
                m == "control" && p["action"] == "pause" && p["deviceId"] == "sim-ios-01"
            }),
            "must pause only sim-ios-01 on sidecar: {recorded:?}"
        );
    }

    adapter.resume("sim-ios-01").await.unwrap();
    assert!(!adapter.privacy_curtain().is_active("sim-ios-01"));

    // R1-P1 #1: Global emergency_stop_all() followed by sidecar resume("sim-ios-01") must demote
    // global_curtain so sim-ios-01 is unblocked while usb-iphone-02 stays curtained.
    let all = adapter.emergency_stop_all().await;
    assert_eq!(all.stopped_devices, 2);
    assert!(adapter.privacy_curtain().is_global_curtain());
    adapter.resume("sim-ios-01").await.unwrap();
    assert!(!adapter.privacy_curtain().is_global_curtain());
    assert!(!adapter.privacy_curtain().is_active("sim-ios-01"));
    assert!(adapter.privacy_curtain().is_active("usb-iphone-02"));

    server.abort();
}

/// AND-12: `clear_taint()` forwards `clear_taint` RPC to the sidecar daemon, stays fail-closed on
/// `stale_snapshot`, and gracefully tolerates older daemons returning `method_not_found`.
#[cfg(unix)]
#[tokio::test]
async fn and12_clear_taint_forwards_to_sidecar_and_tolerates_legacy_method_not_found() {
    use std::sync::Arc;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let tmp = tempfile::tempdir().unwrap();
    let sock_modern = tmp.path().join("modern.sock");
    let sock_legacy = tmp.path().join("legacy.sock");

    let calls: Arc<std::sync::Mutex<Vec<(String, Value)>>> =
        Arc::new(std::sync::Mutex::new(Vec::new()));
    let calls_modern = Arc::clone(&calls);

    let listener_modern = UnixListener::bind(&sock_modern).unwrap();
    let server_modern = tokio::spawn(async move {
        while let Ok((stream, _)) = listener_modern.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read_half)
                .read_line(&mut line)
                .await
                .is_err()
                || line.is_empty()
            {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let id = req["id"].clone();
            let method = req["method"].as_str().unwrap_or("").to_owned();
            let params = req["params"].clone();
            calls_modern
                .lock()
                .unwrap()
                .push((method.clone(), params.clone()));
            let resp = match method.as_str() {
                "clear_taint" => {
                    if params["snapshotId"] == "snap-stale" {
                        json!({
                            "id": id,
                            "ok": false,
                            "error": { "code": "stale_snapshot", "message": "snapshot predates taint" }
                        })
                    } else {
                        json!({
                            "id": id,
                            "ok": true,
                            "result": { "cleared": true, "deviceId": params["deviceId"] }
                        })
                    }
                }
                _ => json!({
                    "id": id,
                    "ok": false,
                    "error": { "code": "method_not_found", "message": method }
                }),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let listener_legacy = UnixListener::bind(&sock_legacy).unwrap();
    let server_legacy = tokio::spawn(async move {
        while let Ok((stream, _)) = listener_legacy.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read_half)
                .read_line(&mut line)
                .await
                .is_err()
                || line.is_empty()
            {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let resp = json!({
                "id": req["id"],
                "ok": false,
                "error": { "code": "method_not_found", "message": "unknown method clear_taint" }
            });
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let modern = Goat2PhoneAdapter::with_sidecar_socket(&sock_modern);
    // Stale snapshot rejected by daemon must return StaleSnapshot (fail-closed).
    let stale_err = modern
        .clear_taint("emulator-5554", &SnapshotId::new("snap-stale").unwrap())
        .await
        .expect_err("daemon stale_snapshot must fail closed");
    assert!(
        matches!(stale_err, PhoneError::StaleSnapshot { .. }),
        "{stale_err:?}"
    );

    // Fresh snapshot clears daemon taint over UDS.
    modern
        .clear_taint("emulator-5554", &SnapshotId::new("snap-fresh-2").unwrap())
        .await
        .expect("fresh post-taint snapshot must clear daemon taint");
    assert!(
        calls.lock().unwrap().iter().any(|(m, p)| {
            m == "clear_taint"
                && p["deviceId"] == "emulator-5554"
                && p["snapshotId"] == "snap-fresh-2"
        }),
        "clear_taint RPC must be forwarded to sidecar: {:?}",
        calls.lock().unwrap()
    );

    // Older daemon returning method_not_found must be tolerated cleanly.
    let legacy = Goat2PhoneAdapter::with_sidecar_socket(&sock_legacy);
    legacy
        .clear_taint("emulator-5554", &SnapshotId::new("snap-fresh-3").unwrap())
        .await
        .expect("legacy daemon method_not_found must not fail local clear_taint");

    server_modern.abort();
    server_legacy.abort();
}
