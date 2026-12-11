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
    atomic_swipe_secure_screening: bool,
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
    /// When set, background (`background: true`) probes answer without an `elements` array.
    omit_bg_elements: AtomicBool,
    /// When set, background probes answer with these elements instead of the screen's.
    bg_elements_override: Mutex<Option<Value>>,
    /// When set, background probes are marked `truncated: true`.
    bg_truncated: AtomicBool,
    active_snapshot: Mutex<Option<String>>,
    next_interactive_seq: AtomicUsize,
    next_bg_seq: AtomicUsize,
    observe_calls: Mutex<Vec<Value>>,
    act_calls: Mutex<Vec<Value>>,
    batch_calls: Mutex<Vec<Value>>,
    live_input_calls: Mutex<Vec<Value>>,
    status_tx: mpsc::UnboundedSender<()>,
    touch_move_notify: Arc<Notify>,
    touch_cancel_tx: mpsc::UnboundedSender<Value>,
    block_touch_move: AtomicBool,
    unblock_touch_move: Arc<Notify>,
    /// If non-zero, switches `live_bundle` to `com.apple.Passwords` after this many `touchMove`s.
    deny_after_n_moves: AtomicUsize,
    /// If non-zero, locks the device (same bundle) after this many `touchMove`s.
    lock_after_n_moves: AtomicUsize,
    /// If non-zero, makes a secure box appear after this many `touchMove`s.
    secure_box_after_n_moves: AtomicUsize,
    seen_moves: AtomicUsize,
    touch_begin_unknown: AtomicBool,
    touch_cancel_fail: AtomicBool,
    block_touch_cancel: AtomicBool,
    touch_cancel_entered_tx: mpsc::UnboundedSender<()>,
    unblock_touch_cancel: Arc<Notify>,
    hold_next_interactive_observe: AtomicBool,
    observe_held_tx: mpsc::UnboundedSender<()>,
    release_held_observe: Arc<Notify>,
    live_input_unimplemented: AtomicBool,
    last_touch_pos: Mutex<Option<(f64, f64)>>,
}

struct FakeSidecarChannels {
    touch_cancel_rx: mpsc::UnboundedReceiver<Value>,
    touch_cancel_entered_rx: mpsc::UnboundedReceiver<()>,
    observe_held_rx: mpsc::UnboundedReceiver<()>,
    status_rx: mpsc::UnboundedReceiver<()>,
}

impl FakeSidecarState {
    fn new(caps: FakeCaps, honor_background_flag: bool) -> (Arc<Self>, FakeSidecarChannels) {
        let (touch_cancel_tx, touch_cancel_rx) = mpsc::unbounded_channel();
        let (touch_cancel_entered_tx, touch_cancel_entered_rx) = mpsc::unbounded_channel();
        let (observe_held_tx, observe_held_rx) = mpsc::unbounded_channel();
        let (status_tx, status_rx) = mpsc::unbounded_channel();
        let state = Arc::new(Self {
            caps: Mutex::new(caps),
            honor_background_flag: AtomicBool::new(honor_background_flag),
            live_bundle: Mutex::new(Some("com.example.shop".to_owned())),
            locked: AtomicBool::new(false),
            secure_screen: AtomicBool::new(false),
            include_secure_box: AtomicBool::new(false),
            omit_bg_elements: AtomicBool::new(false),
            bg_elements_override: Mutex::new(None),
            bg_truncated: AtomicBool::new(false),
            active_snapshot: Mutex::new(None),
            next_interactive_seq: AtomicUsize::new(0),
            next_bg_seq: AtomicUsize::new(0),
            observe_calls: Mutex::new(Vec::new()),
            act_calls: Mutex::new(Vec::new()),
            batch_calls: Mutex::new(Vec::new()),
            live_input_calls: Mutex::new(Vec::new()),
            status_tx,
            touch_move_notify: Arc::new(Notify::new()),
            touch_cancel_tx,
            block_touch_move: AtomicBool::new(false),
            unblock_touch_move: Arc::new(Notify::new()),
            deny_after_n_moves: AtomicUsize::new(0),
            lock_after_n_moves: AtomicUsize::new(0),
            secure_box_after_n_moves: AtomicUsize::new(0),
            seen_moves: AtomicUsize::new(0),
            touch_begin_unknown: AtomicBool::new(false),
            touch_cancel_fail: AtomicBool::new(false),
            block_touch_cancel: AtomicBool::new(false),
            touch_cancel_entered_tx,
            unblock_touch_cancel: Arc::new(Notify::new()),
            hold_next_interactive_observe: AtomicBool::new(false),
            observe_held_tx,
            release_held_observe: Arc::new(Notify::new()),
            live_input_unimplemented: AtomicBool::new(false),
            last_touch_pos: Mutex::new(None),
        });
        (
            state,
            FakeSidecarChannels {
                touch_cancel_rx,
                touch_cancel_entered_rx,
                observe_held_rx,
                status_rx,
            },
        )
    }
}

struct FakeSidecar {
    _dir: Option<tempfile::TempDir>,
    sock: std::path::PathBuf,
    state: Arc<FakeSidecarState>,
    touch_cancel_rx: mpsc::UnboundedReceiver<Value>,
    touch_cancel_entered_rx: mpsc::UnboundedReceiver<()>,
    observe_held_rx: mpsc::UnboundedReceiver<()>,
    status_rx: mpsc::UnboundedReceiver<()>,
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
    let (state, channels) = FakeSidecarState::new(caps, honor_background_flag);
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
                        let _ = st.status_tx.send(());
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
                                    "atomicSwipeSecureScreening": c.atomic_swipe_secure_screening,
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
                        if !is_bg
                            && st
                                .hold_next_interactive_observe
                                .swap(false, Ordering::SeqCst)
                        {
                            let _ = st.observe_held_tx.send(());
                            st.release_held_observe.notified().await;
                        }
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
                        if is_bg && st.omit_bg_elements.load(Ordering::SeqCst) {
                            detail.as_object_mut().unwrap().remove("elements");
                        }
                        if is_bg && let Some(els) = st.bg_elements_override.lock().unwrap().clone()
                        {
                            detail["elements"] = els;
                        }
                        if is_bg && st.bg_truncated.load(Ordering::SeqCst) {
                            detail["truncated"] = json!(true);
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
                        let c = *st.caps.lock().unwrap();
                        let cmd_type = params["command"]["type"].as_str().unwrap_or("");
                        let live_fg = st.live_bundle.lock().unwrap().clone();
                        let expected_fg = params
                            .get("expectedForegroundBundle")
                            .and_then(Value::as_str);
                        if c.dispatch_security_guard && st.locked.load(Ordering::SeqCst) {
                            json!({
                                "id": id,
                                "ok": true,
                                "result": {
                                    "verdict": "refused",
                                    "effect": "not_sent",
                                    "snapshotId": null,
                                    "errorCode": "device_locked",
                                    "nothingSent": true,
                                    "detail": { "method": format!("phone.{cmd_type}"), "reason": "device locked at dispatch" }
                                }
                            })
                        } else if c.dispatch_security_guard
                            && st.secure_screen.load(Ordering::SeqCst)
                        {
                            json!({
                                "id": id,
                                "ok": true,
                                "result": {
                                    "verdict": "refused",
                                    "effect": "not_sent",
                                    "snapshotId": null,
                                    "errorCode": "secure_screen_detected",
                                    "nothingSent": true,
                                    "detail": { "method": format!("phone.{cmd_type}"), "reason": "secure screen at dispatch" }
                                }
                            })
                        } else if c.fg_binding
                            && let Some(exp) = expected_fg
                            && live_fg.as_deref() != Some(exp)
                        {
                            json!({
                                "id": id,
                                "ok": true,
                                "result": {
                                    "verdict": "refused",
                                    "effect": "not_sent",
                                    "snapshotId": null,
                                    "errorCode": "foreground_changed",
                                    "nothingSent": true,
                                    "detail": { "method": format!("phone.{cmd_type}"), "reason": "foreground mismatch at dispatch" }
                                }
                            })
                        } else if c.atomic_swipe_secure_screening
                            && cmd_type == "swipe"
                            && st.include_secure_box.load(Ordering::SeqCst)
                            && crate::swipe::segment_intersects_box(
                                params["command"]["startX"].as_f64().unwrap_or(0.0),
                                params["command"]["startY"].as_f64().unwrap_or(0.0),
                                params["command"]["endX"].as_f64().unwrap_or(0.0),
                                params["command"]["endY"].as_f64().unwrap_or(0.0),
                                &crate::BoundingBox {
                                    x: 50.0,
                                    y: 50.0,
                                    width: 120.0,
                                    height: 40.0,
                                },
                            )
                        {
                            json!({
                                "id": id,
                                "ok": true,
                                "result": {
                                    "verdict": "refused",
                                    "effect": "not_sent",
                                    "snapshotId": null,
                                    "errorCode": "policy_denied",
                                    "nothingSent": true,
                                    "detail": { "method": "phone.swipe", "reason": "swipe crosses secure box at dispatch" }
                                }
                            })
                        } else if cmd_type == "tap" {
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
                            let c = *st.caps.lock().unwrap();
                            let live_fg = st.live_bundle.lock().unwrap().clone();
                            let expected_fg = params
                                .get("expectedForegroundBundle")
                                .and_then(Value::as_str);
                            let lifts = matches!(ev_type, "touchEnd" | "touchCancel");
                            if ev_type == "touchBegin"
                                && st.touch_begin_unknown.load(Ordering::SeqCst)
                            {
                                json!({ "id": id, "ok": true, "result": { "effect": "unknown" } })
                            } else if ev_type == "touchCancel" {
                                let _ = st.touch_cancel_entered_tx.send(());
                                if st.block_touch_cancel.load(Ordering::SeqCst) {
                                    st.unblock_touch_cancel.notified().await;
                                }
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
                            } else if !lifts
                                && c.dispatch_security_guard
                                && st.locked.load(Ordering::SeqCst)
                            {
                                json!({
                                    "id": id,
                                    "ok": false,
                                    "error": { "code": "control_locked", "message": "device locked at live_input dispatch" }
                                })
                            } else if !lifts
                                && c.dispatch_security_guard
                                && st.secure_screen.load(Ordering::SeqCst)
                            {
                                json!({
                                    "id": id,
                                    "ok": false,
                                    "error": { "code": "policy_denied", "message": "secure screen at live_input dispatch" }
                                })
                            } else if !lifts
                                && c.fg_binding
                                && let Some(exp) = expected_fg
                                && live_fg.as_deref() != Some(exp)
                            {
                                json!({
                                    "id": id,
                                    "ok": false,
                                    "error": { "code": "policy_denied", "message": "foreground mismatch at live_input dispatch" }
                                })
                            } else if !lifts
                                && c.atomic_swipe_secure_screening
                                && st.include_secure_box.load(Ordering::SeqCst)
                                && matches!(ev_type, "touchBegin" | "touchMove")
                                && {
                                    let x = params["event"]["x"].as_f64().unwrap_or(0.0);
                                    let y = params["event"]["y"].as_f64().unwrap_or(0.0);
                                    let (prev_x, prev_y) = if ev_type == "touchMove" {
                                        st.last_touch_pos.lock().unwrap().unwrap_or((x, y))
                                    } else {
                                        (x, y)
                                    };
                                    crate::swipe::segment_intersects_box(
                                        prev_x,
                                        prev_y,
                                        x,
                                        y,
                                        &crate::BoundingBox {
                                            x: 50.0,
                                            y: 50.0,
                                            width: 120.0,
                                            height: 40.0,
                                        },
                                    )
                                }
                            {
                                json!({
                                    "id": id,
                                    "ok": false,
                                    "error": { "code": "policy_denied", "message": "touch segment intersects secure box at dispatch" }
                                })
                            } else {
                                if ev_type == "touchBegin" || ev_type == "touchMove" {
                                    let x = params["event"]["x"].as_f64().unwrap_or(0.0);
                                    let y = params["event"]["y"].as_f64().unwrap_or(0.0);
                                    *st.last_touch_pos.lock().unwrap() = Some((x, y));
                                } else if lifts {
                                    *st.last_touch_pos.lock().unwrap() = None;
                                }
                                if ev_type == "touchMove" {
                                    let count = st.seen_moves.fetch_add(1, Ordering::SeqCst) + 1;
                                    let deny_at = st.deny_after_n_moves.load(Ordering::SeqCst);
                                    if deny_at > 0 && count == deny_at {
                                        *st.live_bundle.lock().unwrap() =
                                            Some("com.apple.Passwords".to_owned());
                                    }
                                    let lock_at = st.lock_after_n_moves.load(Ordering::SeqCst);
                                    if lock_at > 0 && count == lock_at {
                                        st.locked.store(true, Ordering::SeqCst);
                                    }
                                    let box_at = st.secure_box_after_n_moves.load(Ordering::SeqCst);
                                    if box_at > 0 && count == box_at {
                                        st.include_secure_box.store(true, Ordering::SeqCst);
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
                    "batch" => {
                        st.batch_calls.lock().unwrap().push(params.clone());
                        let c = *st.caps.lock().unwrap();
                        let steps = params["batch"]["steps"]
                            .as_array()
                            .cloned()
                            .unwrap_or_default();
                        let mut receipts = Vec::new();
                        let mut halted = false;
                        let mut final_verdict = "confirmed";
                        let mut completed = 0usize;
                        for step in &steps {
                            let step_type = step["type"].as_str().unwrap_or("");
                            if c.atomic_swipe_secure_screening
                                && step_type == "swipe"
                                && st.include_secure_box.load(Ordering::SeqCst)
                                && crate::swipe::segment_intersects_box(
                                    step["startX"].as_f64().unwrap_or(0.0),
                                    step["startY"].as_f64().unwrap_or(0.0),
                                    step["endX"].as_f64().unwrap_or(0.0),
                                    step["endY"].as_f64().unwrap_or(0.0),
                                    &crate::BoundingBox {
                                        x: 50.0,
                                        y: 50.0,
                                        width: 120.0,
                                        height: 40.0,
                                    },
                                )
                            {
                                receipts.push(json!({
                                    "verdict": "refused",
                                    "effect": "not_sent",
                                    "snapshotId": null,
                                    "errorCode": "policy_denied",
                                    "nothingSent": true,
                                    "detail": {
                                        "method": "phone.swipe",
                                        "reason": "swipe crosses secure box at batch dispatch"
                                    }
                                }));
                                halted = true;
                                final_verdict = "refused";
                                break;
                            }
                            completed += 1;
                            receipts.push(json!({
                                "verdict": "confirmed",
                                "effect": "done",
                                "snapshotId": null,
                                "errorCode": null,
                                "nothingSent": false,
                                "detail": {}
                            }));
                        }
                        json!({
                            "id": id,
                            "ok": true,
                            "result": {
                                "completedSteps": completed,
                                "totalSteps": steps.len(),
                                "halted": halted,
                                "finalVerdict": final_verdict,
                                "receipts": receipts,
                            }
                        })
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
        touch_cancel_rx: channels.touch_cancel_rx,
        touch_cancel_entered_rx: channels.touch_cancel_entered_rx,
        observe_held_rx: channels.observe_held_rx,
        status_rx: channels.status_rx,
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
            atomic_swipe_secure_screening: true,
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
    // 1) Sidecar with foregroundBinding + dispatchSecurityGuard + atomicSwipeSecureScreening
    //    relies on daemon atomic per-TouchMove checks with zero per-TouchMove client observe calls.
    let srv_fg = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: false,
            atomic_swipe_secure_screening: true,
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
    // 1 caller observe; 0 pre-TouchBegin and 0 per-TouchMove client observes.
    assert_eq!(
        obs_calls.len(),
        1,
        "foregroundBinding + dispatchSecurityGuard sidecar must not run per-TouchMove observes: {obs_calls:?}"
    );
    assert_eq!(
        adapter_fg
            .cached_snapshot_id(DEVICE)
            .as_ref()
            .map(SnapshotId::as_str),
        Some("snap_0001")
    );

    // 1b) Sidecar with foregroundBinding: true ONLY (dispatchSecurityGuard: false):
    //     a same-bundle transition to locked mid-gesture MUST abort before the next TouchMove!
    let srv_fg_only = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: false,
            atomic_swipe: false,
            atomic_swipe_secure_screening: false,
            background_observe: true,
        },
        true,
    );
    srv_fg_only
        .state
        .lock_after_n_moves
        .store(1, Ordering::SeqCst);
    let adapter_fg_only = Goat2PhoneAdapter::with_sidecar_socket(&srv_fg_only.sock);
    assert_eq!(
        adapter_fg_only.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    let locked_mid = adapter_fg_only
        .swipe_with_options(
            target.clone(),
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
    assert_eq!(locked_mid.verdict, CommandVerdict::Unverifiable);
    assert!(adapter_fg_only.is_tainted(DEVICE).await.unwrap());
    let fg_only_live = srv_fg_only.state.live_input_calls.lock().unwrap().clone();
    assert_eq!(
        fg_only_live
            .iter()
            .filter(|e| e["event"]["type"] == "touchMove")
            .count(),
        1,
        "without dispatchSecurityGuard, same-bundle lock must abort before 2nd TouchMove: {fg_only_live:?}"
    );
    assert!(
        fg_only_live
            .iter()
            .any(|e| e["event"]["type"] == "touchCancel")
    );

    // 1c) Even with BOTH foregroundBinding + dispatchSecurityGuard, a dynamic custom PolicyGuard
    //     flipping mid-gesture MUST abort before the next TouchMove!
    struct FlippingPolicy(Arc<AtomicBool>);
    impl PolicyGuard for FlippingPolicy {
        fn profile_name(&self) -> &str {
            "flipping_test"
        }
        fn evaluate(&self, ctx: &PolicyContext) -> PolicyDecision {
            if ctx.method == "phone.live_input" && self.0.swap(true, Ordering::SeqCst) {
                return PolicyDecision::Deny {
                    code: "dynamic_mid_gesture_deny".to_owned(),
                    reason: "custom host policy flipped mid-gesture".to_owned(),
                };
            }
            PolicyDecision::Allow
        }
    }
    let flipped = Arc::new(AtomicBool::new(false));
    let srv_dyn = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: false,
            atomic_swipe_secure_screening: true,
            background_observe: true,
        },
        true,
    );
    let adapter_dyn = Goat2PhoneAdapter::new(Goat2PhoneConfig {
        sidecar: crate::SidecarConfig::attach_socket(&srv_dyn.sock),
        policy_guard: Some(Arc::new(FlippingPolicy(Arc::clone(&flipped)))),
        ..Goat2PhoneConfig::default()
    });
    assert_eq!(
        adapter_dyn.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    let dyn_aborted = adapter_dyn
        .swipe_with_options(
            target.clone(),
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
    assert_eq!(dyn_aborted.verdict, CommandVerdict::Unverifiable);
    assert!(adapter_dyn.is_tainted(DEVICE).await.unwrap());
    let dyn_live = srv_dyn.state.live_input_calls.lock().unwrap().clone();
    assert_eq!(
        dyn_live
            .iter()
            .filter(|e| e["event"]["type"] == "touchMove")
            .count(),
        1,
        "dynamic custom policy must run per TouchMove and abort before 2nd move: {dyn_live:?}"
    );
    assert!(dyn_live.iter().any(|e| e["event"]["type"] == "touchCancel"));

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
            atomic_swipe_secure_screening: true,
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
            atomic_swipe_secure_screening: true,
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
            atomic_swipe_secure_screening: true,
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
            atomic_swipe_secure_screening: false,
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
            atomic_swipe_secure_screening: false,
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
    //    its interactive ring to snap_0002): the host keeps the snapshot the caller saw (it cannot
    //    tell this daemon from one that honored the flag without advertising it) and the daemon,
    //    which checks every snapshot ID it receives, refuses the one it no longer holds.
    let srv_legacy = spawn_fake_sidecar(FakeCaps::default(), false);
    let adapter_legacy = Goat2PhoneAdapter::with_sidecar_socket(&srv_legacy.sock);
    let legacy_obs = adapter_legacy.observe(target.clone()).await;
    assert_eq!(legacy_obs.verdict, CommandVerdict::Confirmed);
    let snap1 = legacy_obs.snapshot_id.unwrap();
    assert_eq!(snap1.as_str(), "snap_0001");

    // Pre-key probe advances the legacy daemon ring to snap_0002; the host still holds snap_0001.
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
        adapter_legacy.cached_snapshot_id(DEVICE).as_ref(),
        Some(&snap1),
        "a foreground probe never replaces the snapshot the caller saw"
    );
    // A cover recheck reads that snapshot's own tree, as with a negotiated sidecar.
    let recheck = adapter_legacy.recheck_covered_ref_tap(
        DEVICE,
        "@e1",
        Some(&snap1),
        &json!({ "reason": "target center point is obscured by an overlapping UI element" }),
    );
    assert!(matches!(recheck, CoverRecheck::Clear { .. }), "{recheck:?}");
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
    assert_eq!(
        next_tap.error_code.as_deref(),
        Some("stale_snapshot"),
        "the daemon refuses the snapshot its ring no longer holds: {next_tap:?}"
    );
    assert!(next_tap.nothing_sent);
    let acts = srv_legacy.state.act_calls.lock().unwrap().clone();
    let taps: Vec<_> = acts
        .iter()
        .filter(|a| a["command"]["type"] == "tap")
        .map(|a| a["command"]["snapshotId"].clone())
        .collect();
    assert_eq!(taps, [json!("snap_0001")]);
}

/// agent-iphone up to v0.1.0-alpha.13 advertised no capabilities (no `status` method, a bare
/// `ping`), and the pinned v0.1.0-alpha.14 still does not advertise `backgroundObserve`; both
/// honor `background: true`: the probe answers with its own snapshot ID and leaves
/// the interactive one alone. Clearing the caller's snapshot after that probe refused every ref
/// tap and fill as `stale_snapshot`, even right after a fresh observe. The caller's snapshot stays
/// bound and the daemon, which checks every snapshot ID it receives, decides whether it is stale.
#[tokio::test]
async fn unadvertised_sidecar_honoring_background_probe_keeps_ref_taps_and_fills_working() {
    let target = CommandTarget::with_epoch(DEVICE, 7);
    let srv = spawn_fake_sidecar(FakeCaps::default(), true);
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv.sock);
    for round in 1..=2 {
        let obs = adapter.observe(target.clone()).await;
        assert_eq!(obs.verdict, CommandVerdict::Confirmed);
        let snap = obs.snapshot_id.expect("observe snapshot");
        assert_eq!(snap.as_str(), format!("snap_{round:04}"));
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
            "round {round}: {tap:?}"
        );
        let fill = adapter
            .act(
                target.clone(),
                PhoneCommand::Fill {
                    ref_id: "@e1".to_owned(),
                    text: "hello".to_owned(),
                    snapshot_id: None,
                },
            )
            .await;
        assert_eq!(
            fill.verdict,
            CommandVerdict::Confirmed,
            "round {round}: {fill:?}"
        );
        assert_eq!(
            adapter
                .cached_snapshot_id(DEVICE)
                .as_ref()
                .map(SnapshotId::as_str),
            Some(snap.as_str())
        );
    }
    let acts = srv.state.act_calls.lock().unwrap().clone();
    let sent: Vec<_> = acts
        .iter()
        .map(|a| {
            (
                a["command"]["type"].as_str().unwrap_or("").to_owned(),
                a["command"]["snapshotId"].as_str().unwrap_or("").to_owned(),
            )
        })
        .collect();
    assert_eq!(
        sent,
        [
            ("tap", "snap_0001"),
            ("fill", "snap_0001"),
            ("tap", "snap_0002"),
            ("fill", "snap_0002"),
        ]
        .map(|(t, s)| (t.to_owned(), s.to_owned()))
    );
    let probes = srv.state.observe_calls.lock().unwrap().clone();
    assert!(
        probes
            .iter()
            .filter(|p| p.get("background").and_then(Value::as_bool) == Some(true))
            .count()
            >= 4,
        "every mutation ran a background foreground probe: {probes:?}"
    );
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
            atomic_swipe_secure_screening: true,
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
            atomic_swipe_secure_screening: true,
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
            atomic_swipe_secure_screening: true,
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
            atomic_swipe_secure_screening: true,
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

#[tokio::test]
async fn held_observe_across_release_untainted_begin_window_and_overlapping_clear_protection() {
    let target = CommandTarget::with_epoch(DEVICE, 7);

    // 1) R2-P1-4 + R2-P1-5: Ambiguous TouchBegin installs pending-release taint BEFORE awaiting
    //    TouchCancel (zero untainted interval), AND an observe() started BEFORE TouchCancel
    //    completes whose response arrives AFTER release MUST NOT clear taint!
    let mut srv = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: false,
            atomic_swipe_secure_screening: true,
            background_observe: true,
        },
        true,
    );
    srv.state.touch_begin_unknown.store(true, Ordering::SeqCst);
    srv.state.block_touch_cancel.store(true, Ordering::SeqCst);
    let adapter = Arc::new(Goat2PhoneAdapter::with_sidecar_socket(&srv.sock));
    assert_eq!(
        adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );

    let swipe_adapter = Arc::clone(&adapter);
    let swipe_target = target.clone();
    let swipe_task = tokio::spawn(async move {
        swipe_adapter
            .swipe_with_options(
                swipe_target,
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
            .await
    });

    // Wait until TouchCancel is actively in flight on the fake sidecar.
    tokio::time::timeout(Duration::from_secs(2), srv.touch_cancel_entered_rx.recv())
        .await
        .expect("timed out waiting for TouchCancel entry")
        .unwrap();

    // While TouchCancel is still in flight, session MUST ALREADY be tainted (zero untainted window),
    // and any concurrent mutating act is serialized behind the lock and refused tainted_session!
    assert!(adapter.is_tainted(DEVICE).await.unwrap());
    let act_adapter = Arc::clone(&adapter);
    let act_target = target.clone();
    let concurrent_act_task = tokio::spawn(async move {
        act_adapter
            .act(
                act_target,
                PhoneCommand::PressKey {
                    key: "Return".to_owned(),
                },
            )
            .await
    });
    tokio::task::yield_now().await;
    assert!(
        srv.state.act_calls.lock().unwrap().is_empty(),
        "concurrent act must never dispatch while TouchCancel is in flight"
    );

    // Start an observe() BEFORE TouchCancel finishes and hold its response across release.
    srv.state
        .hold_next_interactive_observe
        .store(true, Ordering::SeqCst);
    let obs_adapter = Arc::clone(&adapter);
    let obs_target = target.clone();
    let held_obs_task = tokio::spawn(async move { obs_adapter.observe(obs_target).await });
    tokio::time::timeout(Duration::from_secs(2), srv.observe_held_rx.recv())
        .await
        .expect("timed out waiting for held observe")
        .unwrap();

    // Now unblock TouchCancel and let the ambiguous swipe and serialized concurrent act finish!
    srv.state.block_touch_cancel.store(false, Ordering::SeqCst);
    srv.state.unblock_touch_cancel.notify_waiters();
    let swipe_res = swipe_task.await.unwrap();
    assert_eq!(swipe_res.verdict, CommandVerdict::Unverifiable);
    let concurrent_act = concurrent_act_task.await.unwrap();
    assert_eq!(concurrent_act.verdict, CommandVerdict::Refused);
    assert_eq!(
        concurrent_act.error_code.as_deref(),
        Some("tainted_session")
    );
    assert!(concurrent_act.nothing_sent);
    assert!(srv.state.act_calls.lock().unwrap().is_empty());

    // Now let the held observe() response arrive AFTER release completed!
    srv.state.release_held_observe.notify_waiters();
    let held_obs = held_obs_task.await.unwrap();
    assert_eq!(held_obs.verdict, CommandVerdict::Confirmed);
    let held_snap = held_obs.snapshot_id.unwrap();

    // Held observe started BEFORE release MUST be rejected with StaleSnapshot!
    let stale_err = adapter
        .clear_taint(DEVICE, &held_snap)
        .await
        .expect_err("observation started before TouchCancel completion must not clear taint");
    assert!(
        matches!(stale_err, PhoneError::StaleSnapshot { .. }),
        "expected StaleSnapshot for held pre-release observe, got {stale_err:?}"
    );
    assert!(adapter.is_tainted(DEVICE).await.unwrap());

    // 2) R3-P1-1: A newer taint with pending_release: None MUST NOT discard an older unconfirmed
    //    contact release!
    let mut srv2 = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: false,
            atomic_swipe_secure_screening: true,
            background_observe: true,
        },
        true,
    );
    srv2.state.touch_cancel_fail.store(true, Ordering::SeqCst);
    let adapter2 = Arc::new(Goat2PhoneAdapter::with_sidecar_socket(&srv2.sock));
    assert_eq!(
        adapter2.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    let (_tx1, rx1) = tokio::sync::watch::channel(Some(Err(())));
    adapter2.mark_adapter_tainted_with_release(
        DEVICE,
        Some(crate::adapter::PendingContactRelease {
            status: rx1,
            control_epoch: 7,
            contact_id: 1,
            expected_fg: Some("com.example.shop".to_owned()),
            expected_peer: None,
            use_sidecar: true,
        }),
    );
    // Newer taint without its own release (e.g., an in-flight act returning Unknown) MUST preserve
    // the outstanding pending release!
    adapter2.mark_adapter_tainted_with_release(DEVICE, None);

    let obs_after_merge = adapter2.observe(target.clone()).await;
    let snap_after_merge = obs_after_merge.snapshot_id.unwrap();
    let preserved_err = adapter2
        .clear_taint(DEVICE, &snap_after_merge)
        .await
        .expect_err("newer taint without release must preserve older unconfirmed release");
    assert!(matches!(preserved_err, PhoneError::TaintedSession { .. }));
    assert!(adapter2.is_tainted(DEVICE).await.unwrap());

    // 3) R3-P1-2: Two concurrent clear_taint calls serialize release retries via per-device lock:
    //    only ONE TouchCancel retry enters at a time (never a duplicate late cancel).
    srv2.state.touch_cancel_fail.store(false, Ordering::SeqCst);
    srv2.state.block_touch_cancel.store(true, Ordering::SeqCst);
    // Drain prior cancel notifications from step 2.
    while srv2.touch_cancel_entered_rx.try_recv().is_ok() {}
    while srv2.touch_cancel_rx.try_recv().is_ok() {}

    let c1_adapter = Arc::clone(&adapter2);
    let c2_adapter = Arc::clone(&adapter2);
    let s1 = snap_after_merge.clone();
    let s2 = snap_after_merge.clone();
    let c1 = tokio::spawn(async move { c1_adapter.clear_taint(DEVICE, &s1).await });
    let c2 = tokio::spawn(async move { c2_adapter.clear_taint(DEVICE, &s2).await });

    // Wait for the first clear_taint's TouchCancel to enter the fake sidecar.
    tokio::time::timeout(Duration::from_secs(2), srv2.touch_cancel_entered_rx.recv())
        .await
        .expect("first clear_taint should issue TouchCancel")
        .unwrap();
    tokio::task::yield_now().await;
    // Second concurrent clear_taint MUST be queued on device_recovery_lock (no second TouchCancel).
    assert!(
        srv2.touch_cancel_entered_rx.try_recv().is_err(),
        "concurrent clear_taint must not send a second parallel TouchCancel"
    );

    srv2.state.block_touch_cancel.store(false, Ordering::SeqCst);
    srv2.state.unblock_touch_cancel.notify_waiters();
    let _ = c1.await.unwrap();
    let _ = c2.await.unwrap();
    // Exactly 1 TouchCancel retry was issued across both concurrent clear_taint calls!
    assert!(srv2.touch_cancel_rx.try_recv().is_ok());
    assert!(
        srv2.touch_cancel_rx.try_recv().is_err(),
        "second clear_taint must not issue a redundant late TouchCancel after first confirmed release"
    );

    // Fresh post-release observe clears taint cleanly.
    let final_obs = adapter2.observe(target).await;
    adapter2
        .clear_taint(DEVICE, &final_obs.snapshot_id.unwrap())
        .await
        .expect("fresh post-release observation clears taint");
    assert!(!adapter2.is_tainted(DEVICE).await.unwrap());
}

#[tokio::test]
async fn mid_probe_daemon_replacement_fails_closed_without_inheriting_old_caps() {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("mid-probe.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let sock_for_srv = sock.clone();

    // First listener accepts "status", replaces the socket file on disk with a brand-new
    // legacy listener BEFORE replying `{ foregroundBinding: true }`, simulating a mid-probe swap.
    let swap_done = Arc::new(Notify::new());
    let swap_done_srv = Arc::clone(&swap_done);
    let legacy_acts = Arc::new(Mutex::new(Vec::<Value>::new()));
    let legacy_acts_srv = Arc::clone(&legacy_acts);

    let srv_task = tokio::spawn(async move {
        if let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let mut line = String::new();
            if reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                let req: Value = serde_json::from_str(line.trim()).unwrap();
                let id = req["id"].clone();
                // Replace the socket inode BEFORE replying with the old daemon's capabilities!
                drop(listener);
                let _ = std::fs::remove_file(&sock_for_srv);
                let legacy_listener = UnixListener::bind(&sock_for_srv).unwrap();
                let acts_ref = Arc::clone(&legacy_acts_srv);
                tokio::spawn(async move {
                    while let Ok((s, _)) = legacy_listener.accept().await {
                        let (rh, mut wh) = s.into_split();
                        let mut r = BufReader::new(rh);
                        let mut l = String::new();
                        if r.read_line(&mut l).await.unwrap_or(0) == 0 {
                            continue;
                        }
                        let rq: Value = serde_json::from_str(l.trim()).unwrap();
                        let rid = rq["id"].clone();
                        let resp = match rq["method"].as_str().unwrap_or("") {
                            "status" => json!({
                                "id": rid,
                                "ok": true,
                                "result": { "status": "ready", "capabilities": { "foregroundBinding": false } }
                            }),
                            "act" => {
                                acts_ref.lock().unwrap().push(rq["params"].clone());
                                json!({ "id": rid, "ok": true, "result": { "verdict": "confirmed", "effect": "done", "snapshotId": null, "errorCode": null, "nothingSent": false, "detail": {} } })
                            }
                            _ => {
                                json!({ "id": rid, "ok": false, "error": { "code": "method_not_found", "message": "unknown" } })
                            }
                        };
                        let mut b = serde_json::to_vec(&resp).unwrap();
                        b.push(b'\n');
                        let _ = wh.write_all(&b).await;
                    }
                });
                swap_done_srv.notify_waiters();
                let old_reply = json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "status": "ready",
                        "capabilities": {
                            "foregroundBinding": true,
                            "dispatchSecurityGuard": true
                        }
                    }
                });
                let mut out = serde_json::to_vec(&old_reply).unwrap();
                out.push(b'\n');
                let _ = write_half.write_all(&out).await;
                let _ = write_half.flush().await;
            }
        }
    });

    let strict =
        Goat2PhoneAdapter::with_sidecar_socket(&sock).with_require_device_foreground_binding(true);
    let target = CommandTarget::with_epoch(DEVICE, 7);
    let res = strict
        .act(
            target,
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(res.verdict, CommandVerdict::Refused);
    assert_eq!(
        res.error_code.as_deref(),
        Some("foreground_binding_unsupported"),
        "mid-probe daemon swap must fail closed instead of attaching old capabilities to replacement"
    );
    assert!(res.nothing_sent);
    assert!(legacy_acts.lock().unwrap().is_empty());
    srv_task.abort();
}

#[tokio::test]
async fn swipe_rechecks_newly_appeared_secure_box_and_first_legacy_tap_fails_closed() {
    let target = CommandTarget::with_epoch(DEVICE, 7);

    // 1) R2-P1-6: Initial observe() has NO secure boxes. Before atomic Place and default Flick
    //    swipes (dispatchSecurityGuard: false), a password box appears in the same app. The fresh
    //    probe discovers it and act(Swipe) MUST refuse with policy_denied (0 act RPCs).
    let srv_box = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: true,
            atomic_swipe_secure_screening: false,
            background_observe: true,
        },
        true,
    );
    let box_adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv_box.sock);
    assert_eq!(
        box_adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );

    // Secure box appears after caller's last observe(), inside the same app.
    srv_box
        .state
        .include_secure_box
        .store(true, Ordering::SeqCst);

    for (motion, edge) in [
        (SwipeMotion::Place, DigitizerEdge::Bottom),
        (SwipeMotion::Flick, DigitizerEdge::None),
    ] {
        let refused = box_adapter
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
        assert_eq!(refused.verdict, CommandVerdict::Refused);
        assert_eq!(
            refused.error_code.as_deref(),
            Some("policy_denied"),
            "fresh probe discovering a new secure box must block crossing {motion:?} swipe before act"
        );
        assert!(refused.nothing_sent);
    }
    assert!(srv_box.state.act_calls.lock().unwrap().is_empty());

    // 2) R2-P2-1: Tap as the FIRST action after observe() on a true legacy daemon
    //    (backgroundObserve: false, ignores background: true and advances ring to snap_0002)
    //    fails closed with stale_snapshot: the host sends the snapshot the caller saw and the
    //    daemon refuses it before any input.
    let srv_legacy = spawn_fake_sidecar(FakeCaps::default(), false);
    let legacy_adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv_legacy.sock);
    let obs = legacy_adapter.observe(target.clone()).await;
    assert_eq!(obs.verdict, CommandVerdict::Confirmed);
    assert_eq!(
        obs.snapshot_id.as_ref().map(SnapshotId::as_str),
        Some("snap_0001")
    );
    let first_tap = legacy_adapter
        .act(
            target.clone(),
            PhoneCommand::Tap {
                ref_id: "@e1".to_owned(),
                snapshot_id: None,
            },
        )
        .await;
    assert_eq!(first_tap.verdict, CommandVerdict::Refused);
    assert_eq!(
        first_tap.error_code.as_deref(),
        Some("stale_snapshot"),
        "first tap after unnegotiated legacy probe advances ring must fail closed"
    );
    assert!(first_tap.nothing_sent);
    let acts = srv_legacy.state.act_calls.lock().unwrap().clone();
    assert_eq!(acts.len(), 1, "{acts:?}");
    assert_eq!(acts[0]["command"]["snapshotId"], json!("snap_0001"));

    // 3) R2-P2-2: Fast-path sidecar (foregroundBinding + dispatchSecurityGuard) enforces same-bundle
    //    lock & secure-screen transitions at dispatch!
    let srv_fast = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: true,
            atomic_swipe_secure_screening: true,
            background_observe: true,
        },
        true,
    );
    let fast_adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv_fast.sock);
    assert_eq!(
        fast_adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    srv_fast.state.locked.store(true, Ordering::SeqCst);
    let locked_at_dispatch = fast_adapter
        .act(
            target.clone(),
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(locked_at_dispatch.verdict, CommandVerdict::Refused);
    assert_eq!(
        locked_at_dispatch.error_code.as_deref(),
        Some("device_locked")
    );
    assert!(locked_at_dispatch.nothing_sent);

    srv_fast.state.locked.store(false, Ordering::SeqCst);
    srv_fast.state.secure_screen.store(true, Ordering::SeqCst);
    let secure_at_dispatch = fast_adapter
        .act(
            target,
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(secure_at_dispatch.verdict, CommandVerdict::Refused);
    assert_eq!(
        secure_at_dispatch.error_code.as_deref(),
        Some("secure_screen_detected")
    );
    assert!(secure_at_dispatch.nothing_sent);
}

#[tokio::test]
async fn dispatch_socket_verifies_peer_identity_before_writing_and_blocks_post_probe_swap() {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("bound-dispatch.sock");
    let target = CommandTarget::with_epoch(DEVICE, 7);

    let srv1 = spawn_fake_sidecar_at(
        sock.clone(),
        None,
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: true,
            atomic_swipe_secure_screening: true,
            background_observe: true,
        },
        true,
    );
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    assert_eq!(
        adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    // Probe and capture srv1's verified peer identity.
    let (_, srv1_peer) = adapter.sidecar_capabilities_with_peer().await;
    let srv1_peer = srv1_peer.expect("verified capability probe must yield peer identity");

    // Replace socket at the same path with a legacy daemon AFTER verification and BEFORE dispatch.
    drop(srv1);
    let _ = std::fs::remove_file(&sock);
    let srv2 = spawn_fake_sidecar_at(sock.clone(), None, FakeCaps::default(), true);

    let err = adapter
        .sidecar_transport()
        .act_with_foreground_bound(
            &target,
            &PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
            Some("com.example.shop"),
            Some(srv1_peer),
        )
        .await
        .expect_err("bound dispatch must refuse before writing when socket identity changed");
    assert!(
        matches!(err, PhoneError::ControlLocked(_)),
        "expected ControlLocked before writing to replacement daemon, got {err:?}"
    );
    assert!(
        srv2.state.act_calls.lock().unwrap().is_empty(),
        "replacement daemon must not receive a single written byte when expected_peer mismatches"
    );
}

#[tokio::test]
async fn paced_move_rechecks_newly_appeared_secure_box_and_fast_path_live_input_enforces_lock() {
    let target = CommandTarget::with_epoch(DEVICE, 7);

    // 1) R3-P1-4: Without atomicSwipeSecureScreening, a secure box appearing after the 1st
    //    TouchMove on a crossing trajectory MUST be detected by the 2nd TouchMove's live probe
    //    and abort BEFORE sending the 2nd TouchMove!
    let srv_box = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: false,
            atomic_swipe_secure_screening: false,
            background_observe: true,
        },
        true,
    );
    srv_box
        .state
        .secure_box_after_n_moves
        .store(1, Ordering::SeqCst);
    let adapter_box = Goat2PhoneAdapter::with_sidecar_socket(&srv_box.sock);
    assert_eq!(
        adapter_box.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    let aborted = adapter_box
        .swipe_with_options(
            target.clone(),
            SwipeRequest {
                start_x: 20.0,
                start_y: 70.0,
                end_x: 220.0,
                end_y: 70.0,
                duration_ms: 120,
                motion: SwipeMotion::Place,
                edge: DigitizerEdge::None,
            },
        )
        .await;
    assert_eq!(aborted.verdict, CommandVerdict::Unverifiable);
    assert!(adapter_box.is_tainted(DEVICE).await.unwrap());
    let live_box = srv_box.state.live_input_calls.lock().unwrap().clone();
    assert_eq!(
        live_box
            .iter()
            .filter(|e| e["event"]["type"] == "touchMove")
            .count(),
        1,
        "2nd TouchMove must not be sent after live probe detects a newly appeared secure box: {live_box:?}"
    );
    assert!(live_box.iter().any(|e| e["event"]["type"] == "touchCancel"));

    // 2) Fast-path live_input (fg_binding + dispatchSecurityGuard + atomicSwipeSecureScreening):
    //    same-bundle lock after 1st TouchMove is enforced by the sidecar's live_input handler at
    //    dispatch, aborting the gesture, cancelling touch, and tainting!
    let srv_fast = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: false,
            atomic_swipe_secure_screening: true,
            background_observe: true,
        },
        true,
    );
    srv_fast.state.lock_after_n_moves.store(1, Ordering::SeqCst);
    let adapter_fast = Goat2PhoneAdapter::with_sidecar_socket(&srv_fast.sock);
    assert_eq!(
        adapter_fast.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    let fast_aborted = adapter_fast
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
    assert_eq!(fast_aborted.verdict, CommandVerdict::Unverifiable);
    assert!(adapter_fast.is_tainted(DEVICE).await.unwrap());
    let live_fast = srv_fast.state.live_input_calls.lock().unwrap().clone();
    assert!(
        live_fast
            .iter()
            .any(|e| e["event"]["type"] == "touchCancel"),
        "fast-path live_input lock refusal must cancel touch: {live_fast:?}"
    );
}

#[tokio::test]
async fn r4_batch_swipe_screening_local_batch_lock_and_bound_touch_cancel() {
    use crate::BatchActionRequest;
    let target = CommandTarget::with_epoch(DEVICE, 7);

    // 1) R4-P1-1: Local in-process batch respects per-device recovery lock & adapter taint.
    let (local_adapter, _driver) = Goat2PhoneAdapter::with_mock_default();
    let local_id = local_adapter.default_device_id().await.unwrap();
    let lease = local_adapter.claim_control(&local_id, "op").await.unwrap();
    let (_tx_l, rx_l) = tokio::sync::watch::channel(Some(Err(())));
    local_adapter.mark_adapter_tainted_with_release(
        &local_id,
        Some(crate::adapter::PendingContactRelease {
            status: rx_l,
            control_epoch: lease.control_epoch,
            contact_id: 1,
            expected_fg: None,
            expected_peer: None,
            use_sidecar: false,
        }),
    );
    let local_batch = local_adapter
        .act_batch(
            CommandTarget::with_epoch(&local_id, lease.control_epoch),
            BatchActionRequest::new(vec![PhoneCommand::Button {
                button: "home".to_owned(),
            }]),
        )
        .await;
    assert_eq!(local_batch.final_verdict, CommandVerdict::Refused);
    assert_eq!(
        local_batch.receipts[0].error_code.as_deref(),
        Some("tainted_session")
    );

    // 2) R4-P1-2: Sidecar batch containing a Swipe step on a daemon without
    //    atomicSwipeSecureScreening routes step-by-step via `act` and refuses a crossing swipe
    //    after discovering a newly appeared secure box (0 swipe `act` RPCs sent).
    let srv_batch = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: true,
            atomic_swipe_secure_screening: false,
            background_observe: true,
        },
        true,
    );
    let batch_adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv_batch.sock);
    assert_eq!(
        batch_adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    srv_batch
        .state
        .include_secure_box
        .store(true, Ordering::SeqCst);
    let batch_res = batch_adapter
        .act_batch(
            target.clone(),
            BatchActionRequest::new(vec![
                PhoneCommand::PressKey {
                    key: "Return".to_owned(),
                },
                PhoneCommand::Swipe {
                    start_x: 20,
                    start_y: 70,
                    end_x: 220,
                    end_y: 70,
                    duration_ms: 200,
                    motion: SwipeMotion::Place,
                    edge: DigitizerEdge::Bottom,
                },
            ]),
        )
        .await;
    assert_eq!(batch_res.final_verdict, CommandVerdict::Refused);
    assert_eq!(batch_res.completed_steps, 1);
    assert_eq!(
        batch_res.receipts[1].error_code.as_deref(),
        Some("policy_denied")
    );
    assert!(
        !srv_batch
            .state
            .act_calls
            .lock()
            .unwrap()
            .iter()
            .any(|a| a["command"]["type"] == "swipe"),
        "crossing swipe inside batch must be blocked before hitting sidecar"
    );

    // 3) R4-P1-4: Replacement daemon CANNOT falsely confirm TouchCancel for an aborted gesture
    //    that started on the original daemon instance; taint MUST remain retained!
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("cancel-bound.sock");
    let srv1 = spawn_fake_sidecar_at(
        sock.clone(),
        None,
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: false,
            atomic_swipe_secure_screening: true,
            background_observe: true,
        },
        true,
    );
    srv1.state.block_touch_move.store(true, Ordering::SeqCst);
    let cancel_adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    assert_eq!(
        cancel_adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );

    let move_notified = srv1.state.touch_move_notify.notified();
    let srv2: FakeSidecar;
    {
        let swipe_fut = cancel_adapter.swipe_with_options(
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
        );
        tokio::pin!(swipe_fut);
        tokio::select! {
            _ = &mut swipe_fut => panic!("swipe unexpectedly completed while blocked"),
            _ = move_notified => {}
        }
        // Swap daemon on disk BEFORE dropping swipe_fut so TouchCancelGuard targets srv1's
        // verified peer identity, NOT the replacement srv2!
        drop(srv1);
        let _ = std::fs::remove_file(&sock);
        srv2 = spawn_fake_sidecar_at(
            sock.clone(),
            None,
            FakeCaps {
                fg_binding: true,
                dispatch_security_guard: true,
                atomic_swipe: false,
                atomic_swipe_secure_screening: true,
                background_observe: true,
            },
            true,
        );
    }

    assert!(cancel_adapter.is_tainted(DEVICE).await.unwrap());
    let fresh_obs = cancel_adapter.observe(target.clone()).await;
    let fresh_snap = fresh_obs.snapshot_id.unwrap();
    let err = cancel_adapter
        .clear_taint(DEVICE, &fresh_snap)
        .await
        .expect_err(
            "replacement daemon must not be accepted as TouchCancel confirmation for old instance",
        );
    assert!(
        matches!(err, PhoneError::TaintedSession { .. }),
        "expected TaintedSession when original daemon cannot confirm cancel, got {err:?}"
    );
    assert!(
        srv2.state.live_input_calls.lock().unwrap().is_empty(),
        "replacement daemon must never receive a TouchCancel bound to the old daemon instance"
    );

    // 4) Fake sidecar advertising atomicSwipeSecureScreening: true enforces trajectory screening at dispatch.
    let srv_screen = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: true,
            atomic_swipe_secure_screening: true,
            background_observe: true,
        },
        true,
    );
    let screen_adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv_screen.sock);
    assert_eq!(
        screen_adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    srv_screen
        .state
        .include_secure_box
        .store(true, Ordering::SeqCst);
    let screen_refused = screen_adapter
        .swipe_with_options(
            target,
            SwipeRequest {
                start_x: 20.0,
                start_y: 70.0,
                end_x: 220.0,
                end_y: 70.0,
                duration_ms: 200,
                motion: SwipeMotion::Place,
                edge: DigitizerEdge::Bottom,
            },
        )
        .await;
    assert_eq!(screen_refused.verdict, CommandVerdict::Refused);
    assert_eq!(screen_refused.error_code.as_deref(), Some("policy_denied"));
    assert!(screen_refused.nothing_sent);
}

#[tokio::test]
async fn r5_mid_gesture_peer_pinning_batch_swap_fallback_and_live_segment_screening() {
    let target = CommandTarget::with_epoch(DEVICE, 7);

    // 1) R5-P1-2 (fast path): Replacing the daemon mid-gesture MUST fail closed on the next
    //    TouchMove without sending any event to the replacement daemon, and keep release-gated taint.
    {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("mid-gesture-fast.sock");
        let srv1 = spawn_fake_sidecar_at(
            sock.clone(),
            None,
            FakeCaps {
                fg_binding: true,
                dispatch_security_guard: true,
                atomic_swipe: false,
                atomic_swipe_secure_screening: true,
                background_observe: true,
            },
            true,
        );
        srv1.state.block_touch_move.store(true, Ordering::SeqCst);
        let adapter = Arc::new(Goat2PhoneAdapter::with_sidecar_socket(&sock));
        assert_eq!(
            adapter.observe(target.clone()).await.verdict,
            CommandVerdict::Confirmed
        );

        let move_notified = srv1.state.touch_move_notify.notified();
        let swipe_adapter = Arc::clone(&adapter);
        let swipe_target = target.clone();
        let swipe_task = tokio::spawn(async move {
            swipe_adapter
                .swipe_with_options(
                    swipe_target,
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
                .await
        });

        tokio::time::timeout(Duration::from_secs(2), move_notified)
            .await
            .expect("timed out waiting for first TouchMove on srv1");

        // Replace socket with srv2 BEFORE unblocking move #1 so move #2 sees the replacement peer.
        let _ = std::fs::remove_file(&sock);
        let srv2 = spawn_fake_sidecar_at(
            sock.clone(),
            None,
            FakeCaps {
                fg_binding: true,
                dispatch_security_guard: true,
                atomic_swipe: false,
                atomic_swipe_secure_screening: true,
                background_observe: true,
            },
            true,
        );
        srv1.state.block_touch_move.store(false, Ordering::SeqCst);
        srv1.state.unblock_touch_move.notify_waiters();

        let receipt = tokio::time::timeout(Duration::from_secs(3), swipe_task)
            .await
            .expect("swipe task timed out after mid-gesture swap")
            .unwrap();
        assert_eq!(receipt.verdict, CommandVerdict::Unverifiable);
        assert_eq!(receipt.error_code.as_deref(), Some("swipe_effect_unknown"));
        assert!(adapter.is_tainted(DEVICE).await.unwrap());
        assert!(
            srv2.state.live_input_calls.lock().unwrap().is_empty(),
            "replacement daemon must receive zero live_input events from a gesture begun on srv1"
        );
        // Release cannot be confirmed against srv2; taint stays locked.
        let fresh_snap = adapter.observe(target.clone()).await.snapshot_id.unwrap();
        let err = adapter
            .clear_taint(DEVICE, &fresh_snap)
            .await
            .expect_err("srv2 must not confirm release for srv1's contact");
        assert!(matches!(err, PhoneError::TaintedSession { .. }));
        drop(srv1);
    }

    // 2) R5-P1-2 (fallback path without dispatchSecurityGuard): Same mid-gesture peer pinning.
    {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("mid-gesture-fallback.sock");
        let srv1 = spawn_fake_sidecar_at(
            sock.clone(),
            None,
            FakeCaps {
                fg_binding: true,
                dispatch_security_guard: false,
                atomic_swipe: false,
                atomic_swipe_secure_screening: false,
                background_observe: true,
            },
            true,
        );
        srv1.state.block_touch_move.store(true, Ordering::SeqCst);
        let adapter = Arc::new(Goat2PhoneAdapter::with_sidecar_socket(&sock));
        assert_eq!(
            adapter.observe(target.clone()).await.verdict,
            CommandVerdict::Confirmed
        );

        let move_notified = srv1.state.touch_move_notify.notified();
        let swipe_adapter = Arc::clone(&adapter);
        let swipe_target = target.clone();
        let swipe_task = tokio::spawn(async move {
            swipe_adapter
                .swipe_with_options(
                    swipe_target,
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
                .await
        });

        tokio::time::timeout(Duration::from_secs(2), move_notified)
            .await
            .expect("timed out waiting for first fallback TouchMove on srv1");

        let _ = std::fs::remove_file(&sock);
        let srv2 = spawn_fake_sidecar_at(
            sock.clone(),
            None,
            FakeCaps {
                fg_binding: true,
                dispatch_security_guard: false,
                atomic_swipe: false,
                atomic_swipe_secure_screening: false,
                background_observe: true,
            },
            true,
        );
        srv1.state.block_touch_move.store(false, Ordering::SeqCst);
        srv1.state.unblock_touch_move.notify_waiters();

        let receipt = tokio::time::timeout(Duration::from_secs(3), swipe_task)
            .await
            .expect("fallback swipe task timed out after mid-gesture swap")
            .unwrap();
        assert_eq!(receipt.verdict, CommandVerdict::Unverifiable);
        assert!(adapter.is_tainted(DEVICE).await.unwrap());
        assert!(
            srv2.state.live_input_calls.lock().unwrap().is_empty(),
            "replacement daemon must receive zero fallback live_input events from srv1's gesture"
        );
        drop(srv1);
    }

    // 3) R5-P1-1: Daemon A advertising atomicSwipeSecureScreening is replaced by Daemon B without
    //    it BETWEEN the batch capability check and foreground verification. Batch MUST fall back
    //    to stepwise screening instead of dispatching the raw batch to Daemon B!
    {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("batch-swap.sock");
        let mut srv1 = spawn_fake_sidecar_at(
            sock.clone(),
            None,
            FakeCaps {
                fg_binding: true,
                dispatch_security_guard: true,
                atomic_swipe: true,
                atomic_swipe_secure_screening: true,
                background_observe: true,
            },
            true,
        );
        let adapter = Arc::new(Goat2PhoneAdapter::with_sidecar_socket(&sock));
        assert_eq!(
            adapter.observe(target.clone()).await.verdict,
            CommandVerdict::Confirmed
        );

        // Hold per-device recovery lock so act_batch finishes its initial swipe_atomic_peer
        // capability probe on srv1 and then pauses right before verify_sidecar_mutation_foreground.
        let lock = adapter.device_recovery_lock(DEVICE);
        let held_guard = lock.lock().await;

        let batch_adapter = Arc::clone(&adapter);
        let batch_target = target.clone();
        let batch_task = tokio::spawn(async move {
            batch_adapter
                .act_batch(
                    batch_target,
                    crate::BatchActionRequest::new(vec![
                        PhoneCommand::PressKey {
                            key: "Return".to_owned(),
                        },
                        PhoneCommand::Swipe {
                            start_x: 20,
                            start_y: 70,
                            end_x: 220,
                            end_y: 70,
                            duration_ms: 200,
                            motion: SwipeMotion::Place,
                            edge: DigitizerEdge::Bottom,
                        },
                    ]),
                )
                .await
        });

        // Wait deterministically until act_batch's initial capability probe finishes on srv1
        // and populates `sidecar_caps` before parking on `device_recovery_lock`.
        tokio::time::timeout(Duration::from_secs(2), srv1.status_rx.recv())
            .await
            .expect("timed out waiting for act_batch capability probe on srv1")
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while !adapter.has_cached_sidecar_caps() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("timed out waiting for srv1 capabilities to be cached by act_batch");

        // Replace srv1 with srv2 (no atomicSwipeSecureScreening, active secure box at 50..170,50..90).
        drop(srv1);
        let _ = std::fs::remove_file(&sock);
        let srv2 = spawn_fake_sidecar_at(
            sock.clone(),
            None,
            FakeCaps {
                fg_binding: true,
                dispatch_security_guard: true,
                atomic_swipe: true,
                atomic_swipe_secure_screening: false,
                background_observe: true,
            },
            true,
        );
        srv2.state.include_secure_box.store(true, Ordering::SeqCst);

        // Release the lock: act_batch sees peer mismatch vs swipe_atomic_peer and falls back stepwise.
        drop(held_guard);
        let batch_res = tokio::time::timeout(Duration::from_secs(3), batch_task)
            .await
            .expect("act_batch task timed out")
            .unwrap();
        assert_eq!(batch_res.final_verdict, CommandVerdict::Refused);
        assert_eq!(batch_res.total_steps, 2);
        assert_eq!(batch_res.completed_steps, 1);
        assert_eq!(batch_res.receipts.len(), 2);
        assert_eq!(
            batch_res.receipts[1].error_code.as_deref(),
            Some("policy_denied")
        );
        assert!(
            srv2.state.batch_calls.lock().unwrap().is_empty(),
            "daemon B without atomicSwipeSecureScreening must never receive an unscreened raw batch"
        );
        assert!(
            !srv2
                .state
                .act_calls
                .lock()
                .unwrap()
                .iter()
                .any(|a| a["command"]["type"] == "swipe"),
            "stepwise fallback must block crossing swipe before hitting daemon B"
        );
    }

    // 4) Fake sidecar live_input segment screening: send a direct TouchBegin at (20,70) and a
    //    single TouchMove to (220,70). BOTH wire endpoints lie strictly outside secure box
    //    (50..170, 50..90), yet the segment crosses it and MUST be denied at dispatch.
    {
        let srv_live = spawn_fake_sidecar(
            FakeCaps {
                fg_binding: true,
                dispatch_security_guard: true,
                atomic_swipe: false,
                atomic_swipe_secure_screening: true,
                background_observe: true,
            },
            true,
        );
        let live_adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv_live.sock);
        assert_eq!(
            live_adapter.observe(target.clone()).await.verdict,
            CommandVerdict::Confirmed
        );
        srv_live
            .state
            .include_secure_box
            .store(true, Ordering::SeqCst);
        let begin_effect = live_adapter
            .send_live_input(
                DEVICE,
                7,
                crate::LiveInputEvent::TouchBegin {
                    contact_id: 1,
                    x: 20.0,
                    y: 70.0,
                    edge: DigitizerEdge::None,
                },
            )
            .await
            .expect("TouchBegin outside secure box should succeed");
        assert_eq!(begin_effect, ActionEffect::Done);

        let move_err = live_adapter
            .send_live_input(
                DEVICE,
                7,
                crate::LiveInputEvent::TouchMove {
                    contact_id: 1,
                    x: 220.0,
                    y: 70.0,
                },
            )
            .await
            .expect_err("single TouchMove crossing secure box with outside endpoints must fail");
        assert!(
            move_err.to_string().contains("secure box"),
            "expected segment secure-box denial in live_input, got {move_err:?}"
        );

        let calls = srv_live.state.live_input_calls.lock().unwrap();
        assert_eq!(calls.len(), 2, "expected exact begin + single move on wire");
        assert_eq!(calls[0]["event"]["type"], "touchBegin");
        assert_eq!(calls[0]["event"]["x"], 20.0);
        assert_eq!(calls[0]["event"]["y"], 70.0);
        assert_eq!(calls[1]["event"]["type"], "touchMove");
        assert_eq!(calls[1]["event"]["x"], 220.0);
        assert_eq!(calls[1]["event"]["y"], 70.0);
    }
}

/// A secure box from the caller's last observation stops screening swipes once a fresh probe shows
/// a complete element tree without it, on the default flick and the atomic place paths alike. A
/// probe without an element tree cannot prove the box is gone and keeps it, a box that comes back
/// is caught again, and after an app switch the refusal names the switch, not the old box.
#[tokio::test]
async fn a_cleared_probe_drops_a_stale_secure_box_and_an_incomplete_probe_keeps_it() {
    let target = CommandTarget::with_epoch(DEVICE, 7);
    let crossing = |motion, edge| SwipeRequest {
        start_x: 20.0,
        start_y: 70.0,
        end_x: 220.0,
        end_y: 70.0,
        duration_ms: 200,
        motion,
        edge,
    };
    let srv = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: true,
            atomic_swipe_secure_screening: false,
            background_observe: true,
        },
        true,
    );
    srv.state.include_secure_box.store(true, Ordering::SeqCst);
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv.sock);
    assert_eq!(
        adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );

    // The password screen is gone, but the probe carries no element tree: the box stays.
    srv.state.include_secure_box.store(false, Ordering::SeqCst);
    srv.state.omit_bg_elements.store(true, Ordering::SeqCst);
    let kept = adapter
        .swipe_with_options(
            target.clone(),
            crossing(SwipeMotion::Flick, DigitizerEdge::None),
        )
        .await;
    assert_eq!(
        kept.error_code.as_deref(),
        Some("policy_denied"),
        "{kept:?}"
    );
    assert!(kept.nothing_sent);

    // A complete probe without a secure element clears the stale box.
    srv.state.omit_bg_elements.store(false, Ordering::SeqCst);
    for (motion, edge) in [
        (SwipeMotion::Flick, DigitizerEdge::None),
        (SwipeMotion::Place, DigitizerEdge::Bottom),
    ] {
        let sent = adapter
            .swipe_with_options(target.clone(), crossing(motion, edge))
            .await;
        assert_eq!(
            sent.verdict,
            CommandVerdict::Confirmed,
            "{motion:?} swipe after a cleared probe: {sent:?}"
        );
    }
    assert_eq!(srv.state.act_calls.lock().unwrap().len(), 2);

    // The box comes back without a new observe(): the next probe screens it again.
    srv.state.include_secure_box.store(true, Ordering::SeqCst);
    let again = adapter
        .swipe_with_options(
            target.clone(),
            crossing(SwipeMotion::Flick, DigitizerEdge::None),
        )
        .await;
    assert_eq!(
        again.error_code.as_deref(),
        Some("policy_denied"),
        "{again:?}"
    );
    assert_eq!(srv.state.act_calls.lock().unwrap().len(), 2);

    // Another app comes to the front: the swipe is refused for the switch, so the agent re-observes.
    srv.state.include_secure_box.store(false, Ordering::SeqCst);
    *srv.state.live_bundle.lock().unwrap() = Some("com.example.mail".to_owned());
    let switched = adapter
        .swipe_with_options(
            target.clone(),
            crossing(SwipeMotion::Flick, DigitizerEdge::None),
        )
        .await;
    assert_eq!(
        switched.error_code.as_deref(),
        Some("foreground_changed"),
        "{switched:?}"
    );
    assert_eq!(srv.state.act_calls.lock().unwrap().len(), 2);
}

/// Completeness flags must be explicit booleans: a string or null `truncated` /
/// `elementsMalformed`, or an element whose `isSecure` is null or missing, cannot prove that no
/// secure element is hidden. A tree with explicit `false` flags and boolean `isSecure` is complete.
#[test]
fn secure_box_completeness_needs_explicit_boolean_flags() {
    use crate::swipe::parse_cached_observation;
    let receipt = |detail: Value| crate::CommandReceipt {
        verdict: CommandVerdict::Confirmed,
        effect: ActionEffect::Done,
        snapshot_id: None,
        error_code: None,
        nothing_sent: false,
        detail,
    };
    let field = |is_secure: Value| {
        let mut el = json!({ "role": "text_field", "label": "Name",
            "bounds": { "x": 0.0, "y": 0.0, "width": 10.0, "height": 10.0 } });
        if !is_secure.is_null() {
            el["isSecure"] = is_secure;
        }
        el
    };
    let complete = |detail: Value| parse_cached_observation(&receipt(detail)).secure_boxes_complete;

    assert!(complete(
        json!({ "elements": [field(json!(false))], "truncated": false })
    ));
    assert!(complete(json!({ "elements": [field(json!(true))] })));
    for (name, detail) in [
        (
            "truncated string",
            json!({ "elements": [field(json!(false))], "truncated": "true" }),
        ),
        (
            "truncated null",
            json!({ "elements": [field(json!(false))], "truncated": null }),
        ),
        (
            "malformed string",
            json!({ "elements": [field(json!(false))], "elementsMalformed": "yes" }),
        ),
        (
            "isSecure null",
            json!({ "elements": [{ "role": "text_field", "isSecure": null,
            "bounds": { "x": 0.0, "y": 0.0, "width": 10.0, "height": 10.0 } }] }),
        ),
        (
            "isSecure missing",
            json!({ "elements": [field(Value::Null)] }),
        ),
    ] {
        assert!(
            !complete(detail),
            "{name} must not count as a complete tree"
        );
    }
}

/// A swipe that needs fresh secure boxes is refused when the probe cannot account for every
/// element (no tree, a null entry, a malformed isSecure flag, a truncated tree): an unread
/// element could be a password field that just appeared. Nothing is sent, crossing or not.
#[tokio::test]
async fn an_incomplete_probe_refuses_swipes_and_never_clears_a_known_secure_box() {
    let target = CommandTarget::with_epoch(DEVICE, 7);
    let swipe = |start_y: f64| SwipeRequest {
        start_x: 20.0,
        start_y,
        end_x: 220.0,
        end_y: start_y,
        duration_ms: 200,
        motion: SwipeMotion::Flick,
        edge: DigitizerEdge::None,
    };
    let srv = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: true,
            atomic_swipe_secure_screening: false,
            background_observe: true,
        },
        true,
    );
    srv.state.include_secure_box.store(true, Ordering::SeqCst);
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv.sock);
    assert_eq!(
        adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    srv.state.include_secure_box.store(false, Ordering::SeqCst);

    let null_entry = json!([null]);
    let bad_flag = json!([{
        "elementRef": { "snapshotId": "bg", "refId": "@e1" },
        "role": "secure_text_field", "label": "Password", "isSecure": "yes",
        "bounds": { "x": 50.0, "y": 50.0, "width": 120.0, "height": 40.0 }
    }]);
    let null_flag = json!([{
        "elementRef": { "snapshotId": "bg", "refId": "@e1" },
        "role": "secure_text_field", "label": "Password", "isSecure": null,
        "bounds": { "x": 50.0, "y": 50.0, "width": 120.0, "height": 40.0 }
    }]);
    let no_flag = json!([{
        "elementRef": { "snapshotId": "bg", "refId": "@e1" },
        "role": "secure_text_field", "label": "Password",
        "bounds": { "x": 50.0, "y": 50.0, "width": 120.0, "height": 40.0 }
    }]);
    let cases: [(&str, Option<Value>, bool); 5] = [
        ("null entry", Some(null_entry), false),
        ("malformed isSecure", Some(bad_flag), false),
        ("null isSecure", Some(null_flag), false),
        ("missing isSecure", Some(no_flag), false),
        ("truncated", None, true),
    ];
    for (name, elements, truncated) in cases {
        *srv.state.bg_elements_override.lock().unwrap() = elements;
        srv.state.bg_truncated.store(truncated, Ordering::SeqCst);
        // y = 70 crosses the box observed earlier; y = 300 crosses nothing known.
        for y in [70.0, 300.0] {
            let refused = adapter.swipe_with_options(target.clone(), swipe(y)).await;
            assert_eq!(
                refused.error_code.as_deref(),
                Some("policy_denied"),
                "{name}, y {y}: {refused:?}"
            );
            assert!(refused.nothing_sent, "{name}");
        }
    }
    assert!(srv.state.act_calls.lock().unwrap().is_empty());

    // A complete probe afterwards still sees the earlier box was never cleared by those probes:
    // only now, with the whole tree read and no secure element on it, the crossing swipe goes.
    *srv.state.bg_elements_override.lock().unwrap() = None;
    srv.state.bg_truncated.store(false, Ordering::SeqCst);
    let sent = adapter
        .swipe_with_options(target.clone(), swipe(70.0))
        .await;
    assert_eq!(sent.verdict, CommandVerdict::Confirmed, "{sent:?}");
    assert_eq!(srv.state.act_calls.lock().unwrap().len(), 1);
}
