//! Deterministic contract tests for atomic `SwipeMotion::Place`/edge routing,
//! RAII `TouchCancel` cancellation & recovery ordering, capability cache invalidation
//! on daemon replacement, negotiated background probes, `dispatchSecurityGuard` vs
//! same-bundle transitions, trajectory secure-box screening, and fail-closed security gates.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;
use tokio::sync::{Notify, mpsc};

use crate::{
    ActionEffect, CommandTarget, CommandVerdict, CoverRecheck, DigitizerEdge, Goat2PhoneAdapter,
    Goat2PhoneConfig, PhoneCommand, PhoneError, PolicyContext, PolicyDecision, PolicyGuard,
    SnapshotId, SwipeMotion, SwipeRequest,
};

const DEVICE: &str = "ios-input-01";

#[derive(Debug, Clone, Copy, Default)]
struct FakeCaps {
    fg_binding: bool,
    dispatch_security_guard: bool,
    atomic_swipe: bool,
    background_observe: bool,
}

struct FakeSidecarState {
    caps: Mutex<FakeCaps>,
    /// When `false`, simulates an older daemon that ignores `background: true` and advances
    /// its interactive snapshot ring on every `observe` call.
    honor_background_flag: AtomicBool,
    live_bundle: Mutex<Option<String>>,
    locked: AtomicBool,
    secure_screen: AtomicBool,
    include_secure_box: AtomicBool,
    active_snapshot: Mutex<Option<String>>,
    next_interactive_seq: AtomicUsize,
    next_bg_seq: AtomicUsize,
    observe_calls: Mutex<Vec<Value>>,
    act_calls: Mutex<Vec<Value>>,
    live_input_calls: Mutex<Vec<Value>>,
    touch_move_notify: Arc<Notify>,
    touch_cancel_tx: mpsc::UnboundedSender<Value>,
    block_touch_move: AtomicBool,
    unblock_touch_move: Arc<Notify>,
    /// If non-zero, switches `live_bundle` to `com.apple.Passwords` after this many `touchMove`s.
    deny_after_n_moves: AtomicUsize,
    seen_moves: AtomicUsize,
    touch_begin_unknown: AtomicBool,
    touch_cancel_fail: AtomicBool,
    live_input_unimplemented: AtomicBool,
}

impl FakeSidecarState {
    fn new(
        caps: FakeCaps,
        honor_background_flag: bool,
    ) -> (Arc<Self>, mpsc::UnboundedReceiver<Value>) {
        let (touch_cancel_tx, touch_cancel_rx) = mpsc::unbounded_channel();
        let state = Arc::new(Self {
            caps: Mutex::new(caps),
            honor_background_flag: AtomicBool::new(honor_background_flag),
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
            touch_cancel_tx,
            block_touch_move: AtomicBool::new(false),
            unblock_touch_move: Arc::new(Notify::new()),
            deny_after_n_moves: AtomicUsize::new(0),
            seen_moves: AtomicUsize::new(0),
            touch_begin_unknown: AtomicBool::new(false),
            touch_cancel_fail: AtomicBool::new(false),
            live_input_unimplemented: AtomicBool::new(false),
        });
        (state, touch_cancel_rx)
    }
}

struct FakeSidecar {
    _dir: Option<tempfile::TempDir>,
    sock: std::path::PathBuf,
    state: Arc<FakeSidecarState>,
    touch_cancel_rx: mpsc::UnboundedReceiver<Value>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for FakeSidecar {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn spawn_fake_sidecar_at(
    sock: std::path::PathBuf,
    dir: Option<tempfile::TempDir>,
    caps: FakeCaps,
    honor_background_flag: bool,
) -> FakeSidecar {
    let listener = UnixListener::bind(&sock).unwrap();
    let (state, touch_cancel_rx) = FakeSidecarState::new(caps, honor_background_flag);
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
                    "status" => {
                        let c = *st.caps.lock().unwrap();
                        json!({
                            "id": id,
                            "ok": true,
                            "result": {
                                "status": "ready",
                                "capabilities": {
                                    "foregroundBinding": c.fg_binding,
                                    "dispatchSecurityGuard": c.dispatch_security_guard,
                                    "atomicSwipeMotionEdge": c.atomic_swipe,
                                    "backgroundObserve": c.background_observe,
                                }
                            }
                        })
                    }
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
                    "clear_taint" => json!({ "id": id, "ok": true, "result": { "cleared": true } }),
                    "observe" => {
                        st.observe_calls.lock().unwrap().push(params.clone());
                        let is_bg = st.honor_background_flag.load(Ordering::SeqCst)
                            && params.get("background").and_then(Value::as_bool) == Some(true);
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
                        if st.live_input_unimplemented.load(Ordering::SeqCst) {
                            json!({
                                "id": id,
                                "ok": false,
                                "error": { "code": "unimplemented", "message": "live_input unsupported" }
                            })
                        } else {
                            st.live_input_calls.lock().unwrap().push(params.clone());
                            let ev_type = params["event"]["type"].as_str().unwrap_or("");
                            if ev_type == "touchBegin"
                                && st.touch_begin_unknown.load(Ordering::SeqCst)
                            {
                                json!({ "id": id, "ok": true, "result": { "effect": "unknown" } })
                            } else if ev_type == "touchCancel" {
                                let _ = st.touch_cancel_tx.send(params.clone());
                                if st.touch_cancel_fail.load(Ordering::SeqCst) {
                                    json!({
                                        "id": id,
                                        "ok": false,
                                        "error": { "code": "transport_error", "message": "cancel failed" }
                                    })
                                } else {
                                    json!({ "id": id, "ok": true, "result": { "effect": "done" } })
                                }
                            } else {
                                if ev_type == "touchMove" {
                                    let count = st.seen_moves.fetch_add(1, Ordering::SeqCst) + 1;
                                    let deny_at = st.deny_after_n_moves.load(Ordering::SeqCst);
                                    if deny_at > 0 && count == deny_at {
                                        *st.live_bundle.lock().unwrap() =
                                            Some("com.apple.Passwords".to_owned());
                                    }
                                    if st.block_touch_move.load(Ordering::SeqCst) {
                                        st.touch_move_notify.notify_waiters();
                                        st.unblock_touch_move.notified().await;
                                    }
                                }
                                json!({ "id": id, "ok": true, "result": { "effect": "done" } })
                            }
                        }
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
        touch_cancel_rx,
        task,
    }
}

fn spawn_fake_sidecar(caps: FakeCaps, honor_background_flag: bool) -> FakeSidecar {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("agent-iphone-input.sock");
    spawn_fake_sidecar_at(sock, Some(dir), caps, honor_background_flag)
}

#[tokio::test]
async fn place_swipe_routes_atomically_when_sidecar_advertises_atomic_swipe_and_fg_binding() {
    let srv = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: true,
            background_observe: true,
        },
        true,
    );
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
        "dispatchSecurityGuard + foregroundBinding sidecar must not run redundant pre-swipe observes"
    );
}

#[tokio::test]
async fn fg_binding_skips_per_move_observes_while_legacy_revalidates_every_move() {
    // 1) Sidecar with foregroundBinding: true (without atomicSwipeMotionEdge) relies on daemon
    //    per-TouchMove foreground binding with zero per-TouchMove client observe calls.
    let srv_fg = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: false,
            atomic_swipe: false,
            background_observe: true,
        },
        true,
    );
    let adapter_fg = Goat2PhoneAdapter::with_sidecar_socket(&srv_fg.sock);
    let target = CommandTarget::with_epoch(DEVICE, 7);

    assert_eq!(
        adapter_fg.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    let receipt = adapter_fg
        .swipe_with_options(
            target.clone(),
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
    let obs_calls = srv_fg.state.observe_calls.lock().unwrap().clone();
    // 1 caller observe + 1 pre-TouchBegin background probe; 0 per-TouchMove observes.
    assert_eq!(
        obs_calls.len(),
        2,
        "foregroundBinding sidecar must not run per-TouchMove observes: {obs_calls:?}"
    );
    assert_eq!(obs_calls[1]["background"], json!(true));
    assert_eq!(
        adapter_fg
            .cached_snapshot_id(DEVICE)
            .as_ref()
            .map(SnapshotId::as_str),
        Some("snap_0001")
    );

    // 2) Legacy sidecar (no foregroundBinding): MUST NOT skip probes on a time interval.
    //    Switching to com.apple.Passwords right after the 1st TouchMove aborts BEFORE the 2nd TouchMove.
    let srv_legacy = spawn_fake_sidecar(FakeCaps::default(), true);
    srv_legacy
        .state
        .deny_after_n_moves
        .store(1, Ordering::SeqCst);
    let adapter_legacy = Goat2PhoneAdapter::with_sidecar_socket(&srv_legacy.sock);
    assert_eq!(
        adapter_legacy.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    let aborted = adapter_legacy
        .swipe_with_options(
            target,
            SwipeRequest {
                start_x: 200.0,
                start_y: 700.0,
                end_x: 200.0,
                end_y: 250.0,
                duration_ms: 120,
                motion: SwipeMotion::Place,
                edge: DigitizerEdge::None,
            },
        )
        .await;
    assert_eq!(aborted.verdict, CommandVerdict::Unverifiable);
    assert!(adapter_legacy.is_tainted(DEVICE).await.unwrap());
    let live = srv_legacy.state.live_input_calls.lock().unwrap().clone();
    let move_count = live
        .iter()
        .filter(|e| e["event"]["type"] == "touchMove")
        .count();
    assert_eq!(
        move_count, 1,
        "legacy sidecar must revalidate every move and abort before 2nd TouchMove: {live:?}"
    );
    assert!(
        live.iter().any(|e| e["event"]["type"] == "touchCancel"),
        "aborted swipe must cancel contact: {live:?}"
    );
}

#[tokio::test]
async fn aborted_live_input_swipe_taints_live_generation_and_serializes_recovery() {
    let mut srv = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: false,
            background_observe: true,
        },
        true,
    );
    srv.state.block_touch_move.store(true, Ordering::SeqCst);
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv.sock);
    let target = CommandTarget::with_epoch(DEVICE, 7);

    let obs1 = adapter.observe(target.clone()).await;
    assert_eq!(obs1.verdict, CommandVerdict::Confirmed);
    assert_eq!(
        obs1.snapshot_id.as_ref().map(SnapshotId::as_str),
        Some("snap_0001")
    );

    let move_notified = srv.state.touch_move_notify.notified();
    let concurrent_snap: SnapshotId;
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
        tokio::select! {
            _ = &mut swipe_fut => panic!("swipe unexpectedly completed while TouchMove was blocked"),
            _ = move_notified => {}
        }
        // Take a concurrent observation DURING the gesture BEFORE dropping swipe_fut.
        let obs_during = adapter.observe(target.clone()).await;
        assert_eq!(obs_during.verdict, CommandVerdict::Confirmed);
        concurrent_snap = obs_during.snapshot_id.unwrap();
        assert_eq!(concurrent_snap.as_str(), "snap_0002");
        // Now drop swipe_fut while armed!
    }

    assert!(
        adapter.is_tainted(DEVICE).await.unwrap(),
        "dropping in-flight swipe must taint synchronously"
    );
    // Retained channel guarantees zero lost-notification window even if Drop spawned early.
    let cancel_ev = tokio::time::timeout(Duration::from_secs(2), srv.touch_cancel_rx.recv())
        .await
        .expect("timed out waiting for RAII TouchCancel")
        .expect("touch_cancel channel closed");
    assert_eq!(cancel_ev["event"]["type"], json!("touchCancel"));
    srv.state.unblock_touch_move.notify_waiters();

    // Concurrent observation taken before cancellation MUST NOT clear taint!
    let stale_err = adapter
        .clear_taint(DEVICE, &concurrent_snap)
        .await
        .expect_err("pre-cancellation concurrent observation must not clear taint");
    assert!(
        matches!(stale_err, PhoneError::StaleSnapshot { .. }),
        "expected StaleSnapshot, got {stale_err:?}"
    );
    assert!(adapter.is_tainted(DEVICE).await.unwrap());

    // Fresh observation taken AFTER confirmed TouchCancel clears taint cleanly.
    let obs_after = adapter.observe(target).await;
    assert_eq!(obs_after.verdict, CommandVerdict::Confirmed);
    let post_snap = obs_after.snapshot_id.unwrap();
    adapter
        .clear_taint(DEVICE, &post_snap)
        .await
        .expect("post-release observation must clear taint");
    assert!(!adapter.is_tainted(DEVICE).await.unwrap());
}

#[tokio::test]
async fn unknown_touch_begin_attempts_cancel_and_retains_taint_until_release_confirmed() {
    let mut srv = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: false,
            background_observe: true,
        },
        true,
    );
    srv.state.touch_begin_unknown.store(true, Ordering::SeqCst);
    srv.state.touch_cancel_fail.store(true, Ordering::SeqCst);
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv.sock);
    let target = CommandTarget::with_epoch(DEVICE, 7);

    assert_eq!(
        adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    let res = adapter
        .swipe_with_options(
            target.clone(),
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
    assert_eq!(res.verdict, CommandVerdict::Unverifiable);
    assert!(adapter.is_tainted(DEVICE).await.unwrap());

    // Ambiguous TouchBegin MUST attempt TouchCancel immediately.
    let first_cancel = tokio::time::timeout(Duration::from_secs(2), srv.touch_cancel_rx.recv())
        .await
        .expect("TouchBegin Unknown must attempt TouchCancel")
        .unwrap();
    assert_eq!(first_cancel["event"]["type"], json!("touchCancel"));

    // While TouchCancel continues to fail, clear_taint MUST retain taint even with a new snapshot.
    let obs_while_stuck = adapter.observe(target.clone()).await;
    let stuck_snap = obs_while_stuck.snapshot_id.unwrap();
    let retained_err = adapter
        .clear_taint(DEVICE, &stuck_snap)
        .await
        .expect_err("taint must remain when contact release cannot be confirmed");
    assert!(
        matches!(retained_err, PhoneError::TaintedSession { .. }),
        "expected TaintedSession while release unconfirmed, got {retained_err:?}"
    );
    assert!(adapter.is_tainted(DEVICE).await.unwrap());

    // Once TouchCancel succeeds, retry inside clear_taint confirms release, rejects pre-release
    // snapshot, and accepts a post-release observation.
    srv.state.touch_cancel_fail.store(false, Ordering::SeqCst);
    let pre_release_err = adapter
        .clear_taint(DEVICE, &stuck_snap)
        .await
        .expect_err("snapshot captured before release confirmation must be rejected");
    assert!(matches!(pre_release_err, PhoneError::StaleSnapshot { .. }));
    assert!(adapter.is_tainted(DEVICE).await.unwrap());

    let obs_post_release = adapter.observe(target).await;
    let post_snap = obs_post_release.snapshot_id.unwrap();
    adapter
        .clear_taint(DEVICE, &post_snap)
        .await
        .expect("post-release observation clears taint once release confirmed");
    assert!(!adapter.is_tainted(DEVICE).await.unwrap());
}

#[tokio::test]
async fn dispatch_security_guard_vs_same_bundle_lock_secure_and_custom_policy() {
    // 1) Sidecar with BOTH foregroundBinding + dispatchSecurityGuard skips redundant observes
    //    and preserves snapshot across consecutive taps & keys, while still running custom PolicyGuard.
    struct DenyPressKeyPolicy;
    impl PolicyGuard for DenyPressKeyPolicy {
        fn profile_name(&self) -> &str {
            "deny_press_key_test"
        }
        fn evaluate(&self, ctx: &PolicyContext) -> PolicyDecision {
            if ctx.method == "phone.pressKey" {
                return PolicyDecision::Deny {
                    code: "custom_policy_denied".to_owned(),
                    reason: "pressKey blocked by custom host policy".to_owned(),
                };
            }
            PolicyDecision::Allow
        }
    }

    let srv_fast = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: true,
            background_observe: true,
        },
        true,
    );
    let fast_adapter = Goat2PhoneAdapter::new(Goat2PhoneConfig {
        sidecar: crate::SidecarConfig::attach_socket(&srv_fast.sock),
        policy_guard: Some(Arc::new(DenyPressKeyPolicy)),
        ..Goat2PhoneConfig::default()
    });
    let target = CommandTarget::with_epoch(DEVICE, 7);

    let obs = fast_adapter.observe(target.clone()).await;
    assert_eq!(obs.verdict, CommandVerdict::Confirmed);
    assert_eq!(
        obs.snapshot_id.as_ref().map(SnapshotId::as_str),
        Some("snap_0001")
    );
    for _ in 0..4 {
        let tap = fast_adapter
            .act(
                target.clone(),
                PhoneCommand::Tap {
                    ref_id: "@e1".to_owned(),
                    snapshot_id: None,
                },
            )
            .await;
        assert_eq!(tap.verdict, CommandVerdict::Confirmed);
    }
    assert_eq!(srv_fast.state.observe_calls.lock().unwrap().len(), 1);
    assert_eq!(srv_fast.state.act_calls.lock().unwrap().len(), 4);
    assert!(
        srv_fast
            .state
            .act_calls
            .lock()
            .unwrap()
            .iter()
            .all(|a| a["expectedForegroundBundle"] == json!("com.example.shop"))
    );

    // Custom PolicyGuard still blocks pressKey on the same bundle without hitting the wire.
    let custom_denied = fast_adapter
        .act(
            target.clone(),
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(custom_denied.verdict, CommandVerdict::Refused);
    assert_eq!(
        custom_denied.error_code.as_deref(),
        Some("custom_policy_denied")
    );
    assert!(custom_denied.nothing_sent);
    assert_eq!(srv_fast.state.act_calls.lock().unwrap().len(), 4);

    // 2) Sidecar with foregroundBinding: true ONLY (dispatchSecurityGuard: false):
    //    MUST still catch same-bundle transitions to locked or secureScreenDetected before act!
    let srv_fg_only = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: false,
            atomic_swipe: false,
            background_observe: true,
        },
        true,
    );
    let fg_only = Goat2PhoneAdapter::with_sidecar_socket(&srv_fg_only.sock);
    assert_eq!(
        fg_only.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );

    // Same bundle ("com.example.shop"), but phone locks!
    srv_fg_only.state.locked.store(true, Ordering::SeqCst);
    let locked_act = fg_only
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
    assert!(srv_fg_only.state.act_calls.lock().unwrap().is_empty());

    // Unlock, then same bundle presents a secure screen!
    srv_fg_only.state.locked.store(false, Ordering::SeqCst);
    srv_fg_only
        .state
        .secure_screen
        .store(true, Ordering::SeqCst);
    let sec_act = fg_only
        .act(
            target,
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
    assert!(srv_fg_only.state.act_calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn background_observe_negotiation_and_legacy_desync_fail_closed() {
    let target = CommandTarget::with_epoch(DEVICE, 7);

    // 1) Sidecar advertising capabilities.backgroundObserve: true preserves snapshotId & cover tree.
    let srv_bg = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: false,
            dispatch_security_guard: false,
            atomic_swipe: false,
            background_observe: true,
        },
        true,
    );
    let adapter_bg = Goat2PhoneAdapter::with_sidecar_socket(&srv_bg.sock);
    let obs = adapter_bg.observe(target.clone()).await;
    assert_eq!(obs.verdict, CommandVerdict::Confirmed);
    assert_eq!(
        obs.snapshot_id.as_ref().map(SnapshotId::as_str),
        Some("snap_0001")
    );
    for _ in 0..3 {
        let tap = adapter_bg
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
            "backgroundObserve: true must preserve snap_0001: {tap:?}"
        );
    }
    assert_eq!(
        adapter_bg
            .cached_snapshot_id(DEVICE)
            .as_ref()
            .map(SnapshotId::as_str),
        Some("snap_0001")
    );
    let probes = srv_bg.state.observe_calls.lock().unwrap().clone();
    assert!(
        probes[1..]
            .iter()
            .all(|p| p.get("background").and_then(Value::as_bool) == Some(true))
    );

    // Legacy foreground drift refuses AND blind retry without re-observe STILL refuses.
    *srv_bg.state.live_bundle.lock().unwrap() = Some("com.example.other".to_owned());
    let drifted = adapter_bg
        .act(
            target.clone(),
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(drifted.verdict, CommandVerdict::Refused);
    assert_eq!(drifted.error_code.as_deref(), Some("foreground_changed"));
    let blind_retry = adapter_bg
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
        Some("foreground_changed")
    );

    // 2) True legacy sidecar (backgroundObserve: false AND ignores `background: true`, advancing
    //    its interactive ring to snap_0002): host fails closed by clearing cached snapshot_id and
    //    cover_elements instead of retaining stale host state mismatched with daemon state.
    let srv_legacy = spawn_fake_sidecar(FakeCaps::default(), false);
    let adapter_legacy = Goat2PhoneAdapter::with_sidecar_socket(&srv_legacy.sock);
    let legacy_obs = adapter_legacy.observe(target.clone()).await;
    assert_eq!(legacy_obs.verdict, CommandVerdict::Confirmed);
    let snap1 = legacy_obs.snapshot_id.unwrap();
    assert_eq!(snap1.as_str(), "snap_0001");

    // Pre-key probe advances legacy daemon ring to snap_0002 -> host clears cached snapshot fail-closed.
    let key = adapter_legacy
        .act(
            target.clone(),
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(key.verdict, CommandVerdict::Confirmed);
    assert_eq!(
        adapter_legacy.cached_snapshot_id(DEVICE),
        None,
        "unnegotiated legacy daemon advancing snapshotId must invalidate host snapshot cache"
    );
    let recheck = adapter_legacy.recheck_covered_ref_tap(
        DEVICE,
        "@e1",
        Some(&snap1),
        &json!({ "reason": "target center point is obscured by an overlapping UI element" }),
    );
    assert_eq!(
        recheck,
        CoverRecheck::Unknown("snapshot_mismatch"),
        "cover recheck must fail closed after unnegotiated legacy probe advanced daemon state"
    );
    let next_tap = adapter_legacy
        .act(
            target,
            PhoneCommand::Tap {
                ref_id: "@e1".to_owned(),
                snapshot_id: None,
            },
        )
        .await;
    assert_eq!(next_tap.verdict, CommandVerdict::Refused);
    assert_eq!(next_tap.error_code.as_deref(), Some("no_active_snapshot"));
    assert!(next_tap.nothing_sent);
}

#[tokio::test]
async fn capability_cache_invalidates_on_sidecar_replacement_downgrade_and_upgrade() {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("replaceable.sock");
    let target = CommandTarget::with_epoch(DEVICE, 7);

    // 1) Start binding-capable daemon -> strict adapter succeeds.
    let srv1 = spawn_fake_sidecar_at(
        sock.clone(),
        None,
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: true,
            background_observe: true,
        },
        true,
    );
    let strict =
        Goat2PhoneAdapter::with_sidecar_socket(&sock).with_require_device_foreground_binding(true);
    assert_eq!(
        strict.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    let ok1 = strict
        .act(
            target.clone(),
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(ok1.verdict, CommandVerdict::Confirmed);
    assert_eq!(srv1.state.act_calls.lock().unwrap().len(), 1);

    // 2) Replace daemon at the same socket path with a legacy daemon (DOWNGRADE: fg_binding=false).
    drop(srv1);
    let _ = std::fs::remove_file(&sock);
    let srv2 = spawn_fake_sidecar_at(sock.clone(), None, FakeCaps::default(), true);

    let downgraded = strict
        .act(
            target.clone(),
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(downgraded.verdict, CommandVerdict::Refused);
    assert_eq!(
        downgraded.error_code.as_deref(),
        Some("foreground_binding_unsupported"),
        "downgraded sidecar replacement must invalidate cached foregroundBinding capability"
    );
    assert!(downgraded.nothing_sent);
    assert!(srv2.state.act_calls.lock().unwrap().is_empty());

    // 3) Replace daemon again with a binding-capable daemon (UPGRADE: fg_binding=true).
    drop(srv2);
    let _ = std::fs::remove_file(&sock);
    let srv3 = spawn_fake_sidecar_at(
        sock.clone(),
        None,
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: true,
            background_observe: true,
        },
        true,
    );

    let upgraded = strict
        .act(
            target,
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(
        upgraded.verdict,
        CommandVerdict::Confirmed,
        "upgraded sidecar replacement must invalidate cached false capability: {upgraded:?}"
    );
    assert_eq!(srv3.state.act_calls.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn swipe_crossing_secure_box_and_unimplemented_nondefault_swipe_fail_closed() {
    let target = CommandTarget::with_epoch(DEVICE, 7);

    // 1) Swipe whose start (20, 70) and end (220, 70) are both OUTSIDE secure box (50..170, 50..90)
    //    but whose segment crosses the secure box MUST be refused on atomic, paced, and flick paths.
    let srv_atomic = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: true,
            background_observe: true,
        },
        true,
    );
    srv_atomic
        .state
        .include_secure_box
        .store(true, Ordering::SeqCst);
    let atomic_adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv_atomic.sock);
    assert_eq!(
        atomic_adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );

    for (motion, edge) in [
        (SwipeMotion::Place, DigitizerEdge::Bottom),
        (SwipeMotion::Flick, DigitizerEdge::None),
    ] {
        let crossing = atomic_adapter
            .swipe_with_options(
                target.clone(),
                SwipeRequest {
                    start_x: 20.0,
                    start_y: 70.0,
                    end_x: 220.0,
                    end_y: 70.0,
                    duration_ms: 200,
                    motion,
                    edge,
                },
            )
            .await;
        assert_eq!(crossing.verdict, CommandVerdict::Refused);
        assert_eq!(crossing.error_code.as_deref(), Some("policy_denied"));
        assert!(crossing.nothing_sent);
    }
    assert!(srv_atomic.state.act_calls.lock().unwrap().is_empty());

    // Paced fallback path also blocks crossing gestures before TouchBegin.
    let srv_paced = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: false,
            background_observe: true,
        },
        true,
    );
    srv_paced
        .state
        .include_secure_box
        .store(true, Ordering::SeqCst);
    let paced_adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv_paced.sock);
    assert_eq!(
        paced_adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    let paced_crossing = paced_adapter
        .swipe_with_options(
            target.clone(),
            SwipeRequest {
                start_x: 20.0,
                start_y: 70.0,
                end_x: 220.0,
                end_y: 70.0,
                duration_ms: 200,
                motion: SwipeMotion::Place,
                edge: DigitizerEdge::None,
            },
        )
        .await;
    assert_eq!(paced_crossing.verdict, CommandVerdict::Refused);
    assert_eq!(paced_crossing.error_code.as_deref(), Some("policy_denied"));
    assert!(paced_crossing.nothing_sent);
    assert!(srv_paced.state.live_input_calls.lock().unwrap().is_empty());

    // 2) Legacy sidecar without atomicSwipeMotionEdge where live_input is unimplemented MUST
    //    refuse Place/edge honestly (`unimplemented`) instead of silently dropping motion/edge.
    let srv_unimpl = spawn_fake_sidecar(FakeCaps::default(), true);
    srv_unimpl
        .state
        .live_input_unimplemented
        .store(true, Ordering::SeqCst);
    let unimpl_adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv_unimpl.sock);
    assert_eq!(
        unimpl_adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    let refused = unimpl_adapter
        .swipe_with_options(
            target,
            SwipeRequest {
                start_x: 200.0,
                start_y: 700.0,
                end_x: 200.0,
                end_y: 250.0,
                duration_ms: 200,
                motion: SwipeMotion::Place,
                edge: DigitizerEdge::Bottom,
            },
        )
        .await;
    assert_eq!(refused.verdict, CommandVerdict::Refused);
    assert_eq!(refused.error_code.as_deref(), Some("unimplemented"));
    assert!(refused.nothing_sent);
    assert!(
        srv_unimpl.state.act_calls.lock().unwrap().is_empty(),
        "unsupported Place/edge must not silently fall back to legacy act(swipe)"
    );
}
