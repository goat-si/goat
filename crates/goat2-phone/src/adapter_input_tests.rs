//! Deterministic contract tests for atomic `SwipeMotion::Place`/edge routing,
//! RAII `TouchCancel` cancellation safety, pre-input foreground probe isolation,
//! `snapshotId` preservation, and fail-closed security gates.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;
use tokio::sync::Notify;

use crate::{
    ActionEffect, CommandTarget, CommandVerdict, DigitizerEdge, Goat2PhoneAdapter, PhoneCommand,
    SnapshotId, SwipeMotion, SwipeRequest,
};

const DEVICE: &str = "ios-input-01";

struct FakeSidecarState {
    fg_binding_cap: AtomicBool,
    atomic_swipe_cap: AtomicBool,
    live_bundle: Mutex<Option<String>>,
    locked: AtomicBool,
    secure_screen: AtomicBool,
    include_secure_box: AtomicBool,
    /// Simulates a 1-slot interactive snapshot ring: only non-background `observe` updates it.
    active_snapshot: Mutex<Option<String>>,
    next_interactive_seq: AtomicUsize,
    next_bg_seq: AtomicUsize,
    observe_calls: Mutex<Vec<Value>>,
    act_calls: Mutex<Vec<Value>>,
    live_input_calls: Mutex<Vec<Value>>,
    touch_move_notify: Arc<Notify>,
    touch_cancel_notify: Arc<Notify>,
    block_touch_move: AtomicBool,
    unblock_touch_move: Arc<Notify>,
}

impl FakeSidecarState {
    fn new(fg_binding: bool, atomic_swipe: bool) -> Arc<Self> {
        Arc::new(Self {
            fg_binding_cap: AtomicBool::new(fg_binding),
            atomic_swipe_cap: AtomicBool::new(atomic_swipe),
            live_bundle: Mutex::new(Some("com.example.shop".to_owned())),
            locked: AtomicBool::new(false),
            secure_screen: AtomicBool::new(false),
            include_secure_box: AtomicBool::new(false),
            active_snapshot: Mutex::new(None),
            next_interactive_seq: AtomicUsize::new(0),
            next_bg_seq: AtomicUsize::new(0),
            observe_calls: Mutex::new(Vec::new()),
            act_calls: Mutex::new(Vec::new()),
            live_input_calls: Mutex::new(Vec::new()),
            touch_move_notify: Arc::new(Notify::new()),
            touch_cancel_notify: Arc::new(Notify::new()),
            block_touch_move: AtomicBool::new(false),
            unblock_touch_move: Arc::new(Notify::new()),
        })
    }
}

struct FakeSidecar {
    _dir: tempfile::TempDir,
    sock: std::path::PathBuf,
    state: Arc<FakeSidecarState>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for FakeSidecar {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn spawn_fake_sidecar(fg_binding: bool, atomic_swipe: bool) -> FakeSidecar {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("agent-iphone-input.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let state = FakeSidecarState::new(fg_binding, atomic_swipe);
    let srv_state = Arc::clone(&state);

    let task = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let st = Arc::clone(&srv_state);
            tokio::spawn(async move {
                let (read_half, mut write_half) = stream.into_split();
                let mut reader = BufReader::new(read_half);
                let mut line = String::new();
                if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                    return;
                }
                let req: Value = serde_json::from_str(line.trim()).unwrap();
                let id = req["id"].clone();
                let method = req["method"].as_str().unwrap_or("").to_owned();
                let params = req["params"].clone();

                let resp = match method.as_str() {
                    "status" => json!({
                        "id": id,
                        "ok": true,
                        "result": {
                            "status": "ready",
                            "capabilities": {
                                "foregroundBinding": st.fg_binding_cap.load(Ordering::SeqCst),
                                "atomicSwipeMotionEdge": st.atomic_swipe_cap.load(Ordering::SeqCst),
                            }
                        }
                    }),
                    "control" if params["action"] == "status" => json!({
                        "id": id,
                        "ok": true,
                        "result": {
                            "deviceId": DEVICE,
                            "allowControl": true,
                            "paused": false,
                            "owner": "test",
                            "controlEpoch": 7
                        }
                    }),
                    "observe" => {
                        st.observe_calls.lock().unwrap().push(params.clone());
                        let is_bg = params.get("background").and_then(Value::as_bool) == Some(true);
                        let snap = if is_bg {
                            let n = st.next_bg_seq.fetch_add(1, Ordering::SeqCst) + 1;
                            format!("bg_probe_{n:04}")
                        } else {
                            let n = st.next_interactive_seq.fetch_add(1, Ordering::SeqCst) + 1;
                            let id_str = format!("snap_{n:04}");
                            *st.active_snapshot.lock().unwrap() = Some(id_str.clone());
                            id_str
                        };
                        let fg = st.live_bundle.lock().unwrap().clone();
                        let locked = st.locked.load(Ordering::SeqCst);
                        let secure = st.secure_screen.load(Ordering::SeqCst);
                        let elements = if st.include_secure_box.load(Ordering::SeqCst) {
                            json!([{
                                "elementRef": { "snapshotId": snap, "refId": "@e1" },
                                "role": "secure_text_field",
                                "label": "Password",
                                "value": null,
                                "bounds": { "x": 50.0, "y": 50.0, "width": 120.0, "height": 40.0 },
                                "enabled": true,
                                "isSecure": true
                            }])
                        } else {
                            json!([{
                                "elementRef": { "snapshotId": snap, "refId": "@e1" },
                                "role": "button",
                                "label": "1",
                                "value": null,
                                "bounds": { "x": 100.0, "y": 400.0, "width": 60.0, "height": 60.0 },
                                "enabled": true,
                                "isSecure": false
                            }])
                        };
                        let mut detail = json!({
                            "method": "phone.observe",
                            "deviceId": DEVICE,
                            "snapshotId": snap,
                            "platform": "physical_ios",
                            "orientation": "portrait",
                            "locked": locked,
                            "secureScreenDetected": secure,
                            "privacyCurtainActive": false,
                            "elements": elements
                        });
                        if let Some(b) = fg {
                            detail["foregroundBundle"] = Value::String(b);
                        }
                        json!({
                            "id": id,
                            "ok": true,
                            "result": {
                                "verdict": "confirmed",
                                "effect": "done",
                                "snapshotId": snap,
                                "errorCode": null,
                                "nothingSent": false,
                                "detail": detail
                            }
                        })
                    }
                    "act" => {
                        st.act_calls.lock().unwrap().push(params.clone());
                        let cmd_type = params["command"]["type"].as_str().unwrap_or("");
                        if cmd_type == "tap" {
                            let req_snap = params["command"]["snapshotId"].as_str();
                            let active = st.active_snapshot.lock().unwrap().clone();
                            if req_snap != active.as_deref() {
                                json!({
                                    "id": id,
                                    "ok": true,
                                    "result": {
                                        "verdict": "refused",
                                        "effect": "not_sent",
                                        "snapshotId": active,
                                        "errorCode": "stale_snapshot",
                                        "nothingSent": true,
                                        "detail": {
                                            "method": "phone.tap",
                                            "reason": "snapshot evicted from ring"
                                        }
                                    }
                                })
                            } else {
                                json!({
                                    "id": id,
                                    "ok": true,
                                    "result": {
                                        "verdict": "confirmed",
                                        "effect": "done",
                                        "snapshotId": active,
                                        "errorCode": null,
                                        "nothingSent": false,
                                        "detail": { "method": "phone.tap" }
                                    }
                                })
                            }
                        } else {
                            json!({
                                "id": id,
                                "ok": true,
                                "result": {
                                    "verdict": "confirmed",
                                    "effect": "done",
                                    "snapshotId": null,
                                    "errorCode": null,
                                    "nothingSent": false,
                                    "detail": { "method": format!("phone.{cmd_type}") }
                                }
                            })
                        }
                    }
                    "live_input" => {
                        st.live_input_calls.lock().unwrap().push(params.clone());
                        let ev_type = params["event"]["type"].as_str().unwrap_or("");
                        if ev_type == "touchCancel" {
                            st.touch_cancel_notify.notify_waiters();
                        } else if ev_type == "touchMove"
                            && st.block_touch_move.load(Ordering::SeqCst)
                        {
                            st.touch_move_notify.notify_waiters();
                            st.unblock_touch_move.notified().await;
                        }
                        json!({ "id": id, "ok": true, "result": { "effect": "done" } })
                    }
                    _ => json!({
                        "id": id,
                        "ok": false,
                        "error": { "code": "method_not_found", "message": method }
                    }),
                };
                let mut bytes = serde_json::to_vec(&resp).unwrap();
                bytes.push(b'\n');
                let _ = write_half.write_all(&bytes).await;
                let _ = write_half.flush().await;
            });
        }
    });

    FakeSidecar {
        _dir: dir,
        sock,
        state,
        task,
    }
}

#[tokio::test]
async fn place_swipe_routes_atomically_when_sidecar_advertises_atomic_swipe_and_fg_binding() {
    let srv = spawn_fake_sidecar(true, true);
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv.sock);
    let target = CommandTarget::with_epoch(DEVICE, 7);

    let obs = adapter.observe(target.clone()).await;
    assert_eq!(obs.verdict, CommandVerdict::Confirmed);
    assert_eq!(
        obs.snapshot_id.as_ref().map(SnapshotId::as_str),
        Some("snap_0001")
    );

    let receipt = adapter
        .swipe_with_options(
            target,
            SwipeRequest {
                start_x: 200.0,
                start_y: 800.0,
                end_x: 200.0,
                end_y: 200.0,
                duration_ms: 400,
                motion: SwipeMotion::Place,
                edge: DigitizerEdge::Bottom,
            },
        )
        .await;
    assert_eq!(receipt.verdict, CommandVerdict::Confirmed);
    assert_eq!(receipt.effect, ActionEffect::Done);

    let acts = srv.state.act_calls.lock().unwrap().clone();
    assert_eq!(
        acts.len(),
        1,
        "expected a single atomic act(swipe) RPC: {acts:?}"
    );
    assert_eq!(acts[0]["command"]["type"], json!("swipe"));
    assert_eq!(acts[0]["command"]["motion"], json!("place"));
    assert_eq!(acts[0]["command"]["edge"], json!("bottom"));
    assert_eq!(
        acts[0]["expectedForegroundBundle"],
        json!("com.example.shop")
    );

    assert!(
        srv.state.live_input_calls.lock().unwrap().is_empty(),
        "atomic swipe must not decompose into live_input frames"
    );
    assert_eq!(
        srv.state.observe_calls.lock().unwrap().len(),
        1,
        "foregroundBinding sidecar must not run redundant pre-swipe observe RPCs"
    );
}

#[tokio::test]
async fn legacy_place_swipe_throttles_background_probes_and_avoids_per_move_observe_storm() {
    let srv = spawn_fake_sidecar(false, false);
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv.sock);
    let target = CommandTarget::with_epoch(DEVICE, 7);

    let obs = adapter.observe(target.clone()).await;
    assert_eq!(obs.verdict, CommandVerdict::Confirmed);
    assert_eq!(
        obs.snapshot_id.as_ref().map(SnapshotId::as_str),
        Some("snap_0001")
    );

    let receipt = adapter
        .swipe_with_options(
            target,
            SwipeRequest {
                start_x: 200.0,
                start_y: 700.0,
                end_x: 200.0,
                end_y: 250.0,
                duration_ms: 400,
                motion: SwipeMotion::Place,
                edge: DigitizerEdge::None,
            },
        )
        .await;
    assert_eq!(receipt.verdict, CommandVerdict::Confirmed);

    let obs_calls = srv.state.observe_calls.lock().unwrap().clone();
    // 1 initial caller observe + at most 2 internal background probes (pre-TouchBegin + first TouchMove).
    let internal_probes = &obs_calls[1..];
    assert!(
        internal_probes.len() <= 2,
        "legacy Place swipe must throttle probes instead of per-TouchMove observe storm; got {} internal probes",
        internal_probes.len()
    );
    assert!(
        internal_probes
            .iter()
            .all(|p| p.get("background").and_then(Value::as_bool) == Some(true)),
        "every internal foreground probe must pass background: true: {internal_probes:?}"
    );
    assert_eq!(
        adapter
            .cached_snapshot_id(DEVICE)
            .as_ref()
            .map(SnapshotId::as_str),
        Some("snap_0001"),
        "internal background probes must preserve caller cached snapshotId"
    );
}

#[tokio::test]
async fn aborted_live_input_swipe_dispatches_raii_touch_cancel_and_taints_session() {
    let srv = spawn_fake_sidecar(false, false);
    srv.state.block_touch_move.store(true, Ordering::SeqCst);
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv.sock);
    let target = CommandTarget::with_epoch(DEVICE, 7);

    assert_eq!(
        adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );

    let move_notified = srv.state.touch_move_notify.notified();
    let cancel_notified = srv.state.touch_cancel_notify.notified();
    {
        let swipe_fut = adapter.swipe_with_options(
            target.clone(),
            SwipeRequest {
                start_x: 200.0,
                start_y: 700.0,
                end_x: 200.0,
                end_y: 250.0,
                duration_ms: 300,
                motion: SwipeMotion::Place,
                edge: DigitizerEdge::None,
            },
        );
        tokio::pin!(swipe_fut);
        // Drive swipe until TouchBegin has succeeded and the first TouchMove is in flight, then drop.
        tokio::select! {
            _ = &mut swipe_fut => panic!("swipe unexpectedly completed while TouchMove was blocked"),
            _ = move_notified => {}
        }
    }

    // Drop of swipe_fut must taint synchronously and spawn a TouchCancel cleanup RPC.
    assert!(
        adapter.is_tainted(DEVICE).await.unwrap(),
        "dropping an in-flight live_input swipe after TouchBegin must taint the session"
    );
    tokio::time::timeout(Duration::from_secs(2), cancel_notified)
        .await
        .expect("RAII Drop guard must dispatch TouchCancel when swipe future is cancelled");
    srv.state.unblock_touch_move.notify_waiters();

    let live = srv.state.live_input_calls.lock().unwrap().clone();
    assert!(
        live.iter().any(|e| e["event"]["type"] == "touchCancel"),
        "expected TouchCancel on wire after future drop: {live:?}"
    );
}

#[tokio::test]
async fn foreground_binding_skips_pre_input_observe_and_preserves_snapshot_across_taps_and_keys() {
    let srv = spawn_fake_sidecar(true, true);
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv.sock);
    let target = CommandTarget::with_epoch(DEVICE, 7);

    let obs = adapter.observe(target.clone()).await;
    assert_eq!(obs.verdict, CommandVerdict::Confirmed);
    assert_eq!(
        obs.snapshot_id.as_ref().map(SnapshotId::as_str),
        Some("snap_0001")
    );

    for _ in 0..4 {
        let tap = adapter
            .act(
                target.clone(),
                PhoneCommand::Tap {
                    ref_id: "@e1".to_owned(),
                    snapshot_id: None,
                },
            )
            .await;
        assert_eq!(
            tap.verdict,
            CommandVerdict::Confirmed,
            "consecutive tap must reuse snap_0001 without eviction: {tap:?}"
        );
    }
    let key = adapter
        .act(
            target.clone(),
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(key.verdict, CommandVerdict::Confirmed);

    assert_eq!(
        srv.state.observe_calls.lock().unwrap().len(),
        1,
        "foregroundBinding sidecar must not execute hidden pre-input observe calls"
    );
    let acts = srv.state.act_calls.lock().unwrap().clone();
    assert_eq!(acts.len(), 5);
    assert!(
        acts.iter()
            .all(|a| a["expectedForegroundBundle"] == json!("com.example.shop")),
        "every mutating act must still bind expectedForegroundBundle: {acts:?}"
    );
    assert_eq!(
        adapter
            .cached_snapshot_id(DEVICE)
            .as_ref()
            .map(SnapshotId::as_str),
        Some("snap_0001")
    );
}

#[tokio::test]
async fn legacy_background_probe_preserves_snapshot_and_security_gates_remain_fail_closed() {
    // 1) Legacy sidecar (no foregroundBinding): background probes preserve ring & host snapshotId.
    let srv = spawn_fake_sidecar(false, false);
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv.sock);
    let target = CommandTarget::with_epoch(DEVICE, 7);

    let obs = adapter.observe(target.clone()).await;
    assert_eq!(obs.verdict, CommandVerdict::Confirmed);
    assert_eq!(
        obs.snapshot_id.as_ref().map(SnapshotId::as_str),
        Some("snap_0001")
    );

    for _ in 0..3 {
        let tap = adapter
            .act(
                target.clone(),
                PhoneCommand::Tap {
                    ref_id: "@e1".to_owned(),
                    snapshot_id: None,
                },
            )
            .await;
        assert_eq!(
            tap.verdict,
            CommandVerdict::Confirmed,
            "legacy background probe must not evict snap_0001: {tap:?}"
        );
    }
    assert_eq!(
        adapter
            .cached_snapshot_id(DEVICE)
            .as_ref()
            .map(SnapshotId::as_str),
        Some("snap_0001")
    );
    let probes = srv.state.observe_calls.lock().unwrap().clone();
    assert!(
        probes[1..]
            .iter()
            .all(|p| p.get("background").and_then(Value::as_bool) == Some(true)),
        "all legacy pre-input probes must set background: true: {probes:?}"
    );

    // 2) Legacy foreground drift refuses AND blind retry without re-observe STILL refuses.
    *srv.state.live_bundle.lock().unwrap() = Some("com.example.other".to_owned());
    let drifted = adapter
        .act(
            target.clone(),
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(drifted.verdict, CommandVerdict::Refused);
    assert_eq!(drifted.error_code.as_deref(), Some("foreground_changed"));
    assert!(drifted.nothing_sent);

    let blind_retry = adapter
        .act(
            target.clone(),
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(blind_retry.verdict, CommandVerdict::Refused);
    assert_eq!(
        blind_retry.error_code.as_deref(),
        Some("foreground_changed"),
        "blind retry after foreground_changed must still fail closed until caller re-observes"
    );

    // 3) Modern sidecar (foregroundBinding + atomicSwipeMotionEdge): security gates stay fail-closed.
    let srv_mod = spawn_fake_sidecar(true, true);
    let mod_adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv_mod.sock);

    // 3a) Denied app cached from observe -> refused hard_denied_app with zero act RPCs.
    *srv_mod.state.live_bundle.lock().unwrap() = Some("com.apple.Passwords".to_owned());
    let denied_obs = mod_adapter.observe(target.clone()).await;
    assert_eq!(denied_obs.verdict, CommandVerdict::Refused);
    assert_eq!(denied_obs.error_code.as_deref(), Some("hard_denied_app"));
    let denied_act = mod_adapter
        .act(
            target.clone(),
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(denied_act.verdict, CommandVerdict::Refused);
    assert_eq!(denied_act.error_code.as_deref(), Some("hard_denied_app"));
    assert!(denied_act.nothing_sent);
    assert!(srv_mod.state.act_calls.lock().unwrap().is_empty());

    // 3b) Locked screen -> refused device_locked with zero act RPCs.
    *srv_mod.state.live_bundle.lock().unwrap() = Some("com.example.shop".to_owned());
    srv_mod.state.locked.store(true, Ordering::SeqCst);
    assert_eq!(
        mod_adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    let locked_act = mod_adapter
        .act(
            target.clone(),
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(locked_act.verdict, CommandVerdict::Refused);
    assert_eq!(locked_act.error_code.as_deref(), Some("device_locked"));
    assert!(locked_act.nothing_sent);
    assert!(srv_mod.state.act_calls.lock().unwrap().is_empty());

    // 3c) Secure screen -> refused secure_screen_detected with zero act RPCs.
    srv_mod.state.locked.store(false, Ordering::SeqCst);
    srv_mod.state.secure_screen.store(true, Ordering::SeqCst);
    assert_eq!(
        mod_adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    let sec_act = mod_adapter
        .act(
            target.clone(),
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(sec_act.verdict, CommandVerdict::Refused);
    assert_eq!(
        sec_act.error_code.as_deref(),
        Some("secure_screen_detected")
    );
    assert!(sec_act.nothing_sent);
    assert!(srv_mod.state.act_calls.lock().unwrap().is_empty());

    // 3d) Atomic swipe endpoint intersecting a secure field -> refused policy_denied with zero act RPCs.
    srv_mod.state.secure_screen.store(false, Ordering::SeqCst);
    srv_mod
        .state
        .include_secure_box
        .store(true, Ordering::SeqCst);
    assert_eq!(
        mod_adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    let sec_swipe = mod_adapter
        .swipe_with_options(
            target.clone(),
            SwipeRequest {
                start_x: 200.0,
                start_y: 700.0,
                end_x: 80.0,
                end_y: 70.0,
                duration_ms: 200,
                motion: SwipeMotion::Place,
                edge: DigitizerEdge::Bottom,
            },
        )
        .await;
    assert_eq!(sec_swipe.verdict, CommandVerdict::Refused);
    assert_eq!(sec_swipe.error_code.as_deref(), Some("policy_denied"));
    assert!(sec_swipe.nothing_sent);
    assert!(srv_mod.state.act_calls.lock().unwrap().is_empty());

    // 3e) Privacy curtain active -> refused privacy_curtain_active with zero act RPCs.
    srv_mod
        .state
        .include_secure_box
        .store(false, Ordering::SeqCst);
    assert_eq!(
        mod_adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    mod_adapter
        .privacy_curtain()
        .set_device_curtain(DEVICE, true);
    let curtained = mod_adapter
        .swipe_with_options(
            target,
            SwipeRequest {
                start_x: 200.0,
                start_y: 700.0,
                end_x: 200.0,
                end_y: 250.0,
                duration_ms: 200,
                motion: SwipeMotion::Place,
                edge: DigitizerEdge::None,
            },
        )
        .await;
    assert_eq!(curtained.verdict, CommandVerdict::Refused);
    assert_eq!(
        curtained.error_code.as_deref(),
        Some("privacy_curtain_active")
    );
    assert!(curtained.nothing_sent);
    assert!(srv_mod.state.act_calls.lock().unwrap().is_empty());
}
