//! Real-wiring integration test for #6793 covering `DeviceService` + `spawn_device_event_watcher`
//! + `Goat2PhoneEngine` + `HostPhoneAccessPolicy` (pause notifier re-entrancy & provenance parity).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use goat2_contracts::{ComputerUseControlState, RunId, ThreadId};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;
use tokio::sync::watch;

use super::{HostPhoneAccessPolicy, spawn_device_event_watcher};
use crate::device::test_support::{FakeDeviceHost, FakeHubDevice};
use crate::device::{
    DeviceCloseInput, DeviceConfigureInput, DeviceIdleConfig, DeviceOpenInput, DevicePlatform,
    DeviceService, LOCAL_DEVICE_HOST_ID,
};
use crate::screen::phone_port::{
    AppLimits, Goat2PhoneEngine, PhoneAccessPolicy, PhoneBinding, PhoneCallCtx, PhoneEngine,
    PhoneMethod,
};

#[tokio::test]
async fn issue_6793_real_wiring_pause_does_not_deadlock_and_preserves_sidecar_transition_provenance()
 {
    const EMU: &str = "emulator-5554";
    let tmp = tempfile::tempdir().unwrap();
    let sock_path = tmp.path().join("sidecar-6793-real.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();
    let sidecar_paused = Arc::new(AtomicBool::new(false));
    let sidecar_paused_srv = Arc::clone(&sidecar_paused);

    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let paused_flag = Arc::clone(&sidecar_paused_srv);
            tokio::spawn(async move {
                let (read_half, mut write_half) = stream.into_split();
                let mut reader = BufReader::new(read_half);
                let mut line = String::new();
                while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                    let req: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
                    line.clear();
                    let id = req.get("id").cloned().unwrap_or(json!(1));
                    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
                    let params = req.get("params").cloned().unwrap_or(json!({}));
                    let is_paused = paused_flag.load(Ordering::SeqCst);
                    let resp = match method {
                        "status" => {
                            json!({ "id": id, "ok": true, "result": { "capabilities": {} } })
                        }
                        "describe" => json!({ "id": id, "ok": true, "result": { "devices": [] } }),
                        "refresh_devices" => {
                            json!({ "id": id, "ok": true, "result": { "devices": [{
                            "deviceId": EMU, "platform": "android_emulator", "name": "goat-dev",
                            "osVersion": "15", "transport": "adb", "locked": false,
                            "orientation": "portrait", "scaleFactor": 1.0, "hostId": "local"
                        }] } })
                        }
                        "control" => match params.get("action").and_then(Value::as_str) {
                            Some("status") => json!({
                                "id": id,
                                "ok": true,
                                "result": {
                                    "deviceId": EMU,
                                    "owner": Value::Null,
                                    "controlEpoch": 2,
                                    "allowControl": !is_paused,
                                    "paused": is_paused
                                }
                            }),
                            Some("pause") => {
                                paused_flag.store(true, Ordering::SeqCst);
                                json!({ "id": id, "ok": true, "result": { "controlEpoch": 3 } })
                            }
                            Some("resume") => {
                                paused_flag.store(false, Ordering::SeqCst);
                                json!({ "id": id, "ok": true, "result": { "controlEpoch": 4 } })
                            }
                            _ => json!({ "id": id, "ok": true, "result": { "controlEpoch": 2 } }),
                        },
                        "observe" => json!({
                            "id": id,
                            "ok": true,
                            "result": {
                                "verdict": "confirmed",
                                "effect": "done",
                                "snapshotId": "snap-6793-real",
                                "nothingSent": false,
                                "detail": {
                                    "snapshotId": "snap-6793-real",
                                    "foregroundBundle": "com.goat.mobile",
                                    "platform": "android_emulator",
                                    "locked": false,
                                    "secureScreenDetected": false,
                                    "privacyCurtainActive": false,
                                    "surfaceAttested": true,
                                    "control": { "paused": false, "allowControl": true },
                                    "elements": []
                                }
                            }
                        }),
                        _ => json!({ "id": id, "ok": true, "result": {} }),
                    };
                    let mut out = serde_json::to_string(&resp).unwrap();
                    out.push('\n');
                    let _ = write_half.write_all(out.as_bytes()).await;
                }
            });
        }
    });

    let fake_host = FakeDeviceHost::with_android(vec![FakeHubDevice {
        id: EMU.to_owned(),
        platform: DevicePlatform::Android,
        name: "Pixel_8".to_owned(),
        version: "15".to_owned(),
        booted: true,
        physical: false,
    }]);
    let devices = DeviceService::with_host_and_idle_config(
        tmp.path().join("data"),
        "test-token".into(),
        fake_host,
        DeviceIdleConfig::default(),
    );
    devices
        .configure(DeviceConfigureInput {
            enabled: Some(true),
            agent_access_enabled: Some(true),
            ..DeviceConfigureInput::default()
        })
        .await
        .unwrap();
    devices.list(false, None).await.unwrap();

    let (_cua_tx, cua_rx) = watch::channel(ComputerUseControlState::default());
    let policy = Arc::new(HostPhoneAccessPolicy::new(
        Arc::clone(&devices),
        cua_rx,
        Arc::new(|_| None),
    ));
    let concrete_engine = Arc::new(Goat2PhoneEngine::with_sidecar_socket(&sock_path));
    concrete_engine.attach_access_policy(Arc::clone(&policy) as Arc<dyn PhoneAccessPolicy>);
    let engine: Arc<dyn PhoneEngine> = Arc::clone(&concrete_engine) as Arc<dyn PhoneEngine>;
    let watcher = spawn_device_event_watcher(&devices, &engine).expect("watcher spawned");

    let mk_ctx = || PhoneCallCtx {
        thread: ThreadId::new("thr-6793-real"),
        run_id: RunId::new("run-6793-real"),
        turn_id: "turn-1".to_owned(),
        cell_id: "cell-1".to_owned(),
        call_id: 1,
        binding: Some(PhoneBinding {
            device_id: EMU.to_owned(),
            control_epoch: Some(2),
            host: None,
        }),
        target_ref: None,
        limits: AppLimits::default(),
        deadline: tokio::time::Instant::now() + Duration::from_secs(5),
        secret_requests: None,
        cursor_batch_hook: None,
        upload_roots: Default::default(),
    };

    // 1) Operator pauses an unpaused emulator: MUST NOT self-deadlock on `DeviceService::inner`
    // AND must fence the active sidecar via `pause`!
    tokio::time::timeout(
        Duration::from_secs(2),
        devices.pause_device(Some(LOCAL_DEVICE_HOST_ID), EMU),
    )
    .await
    .expect("pause_device must not self-deadlock via pause_state_listener re-entrancy")
    .unwrap();
    assert!(
        sidecar_paused.load(Ordering::SeqCst),
        "operator pause_device must propagate pause/epoch fence to the active sidecar"
    );
    let desc_op = engine
        .call(mk_ctx(), PhoneMethod::PhoneDescribe, json!({}))
        .await
        .expect("describe after operator pause");
    assert_eq!(desc_op.value["pauseSource"], "operator");

    // Resume back to clean state.
    devices
        .resume_device(Some(LOCAL_DEVICE_HOST_ID), EMU)
        .await
        .unwrap();
    assert!(!engine.is_device_stopped(EMU));

    // 2) Open an emulator session and simulate a sidecar transition pause (without operator pause).
    devices
        .open(DeviceOpenInput {
            host_id: Some(LOCAL_DEVICE_HOST_ID.to_owned()),
            thread_id: "thr-6793-real".to_owned(),
            device_id: EMU.to_owned(),
            platform: DevicePlatform::Android,
            boot: Some(false),
        })
        .await
        .unwrap();
    sidecar_paused.store(true, Ordering::SeqCst);

    // PhoneDescribe reads lock_state -> latches SidecarTransition -> notifies DeviceService.
    let mut sse_rx = devices.subscribe();
    let desc = engine
        .call(mk_ctx(), PhoneMethod::PhoneDescribe, json!({}))
        .await
        .expect("describe must succeed");
    assert_eq!(desc.value["pauseSource"], "sidecar_transition");
    // Wait for the bridge-overlaid broadcast event and yield so the background event watcher
    // processes it before we assert provenance stayed SidecarTransition.
    let _ = tokio::time::timeout(Duration::from_secs(2), sse_rx.recv())
        .await
        .expect("bridge overlay notification must arrive");
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }

    // PhoneObserve under real HostPhoneAccessPolicy must STILL report sidecar_transition
    // (proving watcher did not promote it to Operator and HostPhoneAccessPolicy did not overwrite it).
    let obs = engine
        .call(mk_ctx(), PhoneMethod::PhoneObserve, json!({}))
        .await
        .expect("observe must succeed");
    assert_eq!(obs.value["control"]["paused"], true);
    assert_eq!(obs.value["pauseSource"], "sidecar_transition");

    // 3) Closing the emulator session clears the SidecarTransition pause cleanly!
    devices
        .close(DeviceCloseInput {
            host_id: Some(LOCAL_DEVICE_HOST_ID.to_owned()),
            thread_id: "thr-6793-real".to_owned(),
            device_id: Some(EMU.to_owned()),
            shutdown: Some(false),
        })
        .await
        .unwrap();
    assert!(
        !engine.is_device_stopped(EMU),
        "closing unpaused emulator session must clear SidecarTransition latch"
    );
    assert!(
        !sidecar_paused.load(Ordering::SeqCst),
        "closing unpaused emulator session must clear stale sidecar pause"
    );

    // 4) When an operator explicitly pauses on top of a SidecarTransition latch, provenance
    // upgrades to Operator and session close MUST NOT clear it.
    devices
        .open(DeviceOpenInput {
            host_id: Some(LOCAL_DEVICE_HOST_ID.to_owned()),
            thread_id: "thr-6793-real".to_owned(),
            device_id: EMU.to_owned(),
            platform: DevicePlatform::Android,
            boot: Some(false),
        })
        .await
        .unwrap();
    sidecar_paused.store(true, Ordering::SeqCst);
    let desc_before_op = engine
        .call(mk_ctx(), PhoneMethod::PhoneDescribe, json!({}))
        .await
        .unwrap();
    assert_eq!(desc_before_op.value["pauseSource"], "sidecar_transition");
    devices
        .pause_device(Some(LOCAL_DEVICE_HOST_ID), EMU)
        .await
        .unwrap();
    let desc_after_op = engine
        .call(mk_ctx(), PhoneMethod::PhoneDescribe, json!({}))
        .await
        .unwrap();
    assert_eq!(desc_after_op.value["pauseSource"], "operator");
    devices
        .close(DeviceCloseInput {
            host_id: Some(LOCAL_DEVICE_HOST_ID.to_owned()),
            thread_id: "thr-6793-real".to_owned(),
            device_id: Some(EMU.to_owned()),
            shutdown: Some(false),
        })
        .await
        .unwrap();
    assert!(
        engine.is_device_stopped(EMU),
        "session close must NEVER clear an explicit operator pause"
    );

    devices.shutdown_all().await;
    watcher.abort();
    server.abort();
}
