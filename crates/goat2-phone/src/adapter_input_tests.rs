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
    live_input_busy: AtomicBool,
    live_input_busy_dispatched: Mutex<Option<bool>>,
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
            live_input_busy: AtomicBool::new(false),
            live_input_busy_dispatched: Mutex::new(None),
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
                                    "atomicSurfaceLeakGuard": c.dispatch_security_guard && c.atomic_swipe_secure_screening,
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
                        if st.caps.lock().unwrap().dispatch_security_guard
                            && st.caps.lock().unwrap().atomic_swipe_secure_screening
                        {
                            detail["surfaceAttested"] = Value::Bool(true);
                        }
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
                            if st.live_input_busy.swap(false, Ordering::SeqCst) {
                                let mut error = json!({
                                    "code": " Accessibility_Busy ", "message": "occupied"
                                });
                                if let Some(sent) = *st.live_input_busy_dispatched.lock().unwrap() {
                                    error["dispatched"] = json!(sent);
                                }
                                json!({"id": id, "ok": false, "error": error})
                            } else if ev_type == "touchBegin"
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

#[path = "adapter_input_tests_part2.rs"]
mod part2;
#[path = "adapter_input_tests_part3.rs"]
mod part3;
#[path = "adapter_input_tests_part4.rs"]
mod part4;
