//! `scroll_until_visible` outcomes on the sidecar path: a miss is a normal result, everything
//! uncertain stays fail closed, and the observe-and-swipe fallback only matches what it can see.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

use super::*;
use crate::protocol::ScrollUntilVisibleOptions;

const DEVICE: &str = "dev-1";

struct Sidecar {
    adapter: Goat2PhoneAdapter,
    _dir: tempfile::TempDir,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Sidecar {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// A fake sidecar answering every RPC with `handler`, and an adapter attached to it.
fn sidecar(handler: impl Fn(&str, &Value) -> Value + Send + Sync + 'static) -> Sidecar {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("daemon.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let handler = Arc::new(handler);
    let task = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let handler = Arc::clone(&handler);
            tokio::spawn(async move {
                let (read_half, mut write_half) = stream.into_split();
                let mut line = String::new();
                if BufReader::new(read_half)
                    .read_line(&mut line)
                    .await
                    .unwrap_or(0)
                    == 0
                {
                    return;
                }
                let req: Value = serde_json::from_str(&line).unwrap();
                let mut resp = handler(req["method"].as_str().unwrap_or(""), &req["params"]);
                resp["id"] = req["id"].clone();
                let mut out = resp.to_string();
                out.push('\n');
                let _ = write_half.write_all(out.as_bytes()).await;
            });
        }
    });
    Sidecar {
        adapter: Goat2PhoneAdapter::with_sidecar_socket(&sock),
        _dir: dir,
        task,
    }
}

fn receipt(
    verdict: &str,
    effect: &str,
    snapshot: Option<&str>,
    code: Option<&str>,
    detail: Value,
) -> Value {
    json!({ "ok": true, "result": {
        "verdict": verdict,
        "effect": effect,
        "snapshotId": snapshot,
        "errorCode": code,
        "nothingSent": effect == "not_sent",
        "detail": detail,
    }})
}

fn unknown_method() -> Value {
    json!({ "ok": false, "error": { "code": "method_not_found", "message": "unknown" } })
}

fn screen(snapshot: &str, elements: Value) -> Value {
    receipt(
        "confirmed",
        "done",
        Some(snapshot),
        None,
        json!({
            "deviceId": DEVICE,
            "foregroundBundle": "com.example.feed",
            "locked": false,
            "secureScreenDetected": false,
            "privacyCurtainActive": false,
            "surfaceAttested": true,
            "viewportWidth": 400.0,
            "viewportHeight": 800.0,
            "elements": elements,
        }),
    )
}

fn row(ref_id: &str, label: &str, y: f64) -> Value {
    json!({
        "elementRef": { "refId": ref_id },
        "role": "button",
        "label": label,
        "bounds": { "x": 0.0, "y": y, "width": 400.0, "height": 40.0 },
    })
}

fn status() -> Value {
    json!({ "ok": true, "result": { "capabilities": {
        "foregroundBinding": true,
        "backgroundObserve": true,
    } } })
}

fn scroll(options: ScrollUntilVisibleOptions) -> PhoneCommand {
    PhoneCommand::ScrollUntilVisible { options }
}

fn for_text(text: &str, max_swipes: u32) -> ScrollUntilVisibleOptions {
    ScrollUntilVisibleOptions {
        target_text: Some(text.to_owned()),
        max_swipes,
        ..ScrollUntilVisibleOptions::default()
    }
}

/// Runs one scroll against a sidecar whose native RPC answers `native`.
async fn native_scroll(native: Value) -> (Sidecar, CommandReceipt) {
    let side = sidecar(move |method, _| match method {
        "status" => status(),
        "observe" => screen("snap_1", json!([])),
        "scroll_until_visible" => native.clone(),
        _ => unknown_method(),
    });
    let got = side
        .adapter
        .act(
            CommandTarget::with_epoch(DEVICE, 1),
            scroll(for_text("Bottom", 4)),
        )
        .await;
    (side, got)
}

#[tokio::test]
async fn native_scroll_miss_is_a_normal_not_found_result() {
    for code in [
        "scroll_not_found",
        "scroll_max_swipes_reached",
        "scroll_at_edge",
    ] {
        for effect in ["done", "not_sent"] {
            let (side, got) = native_scroll(receipt(
                "refused",
                effect,
                Some("snap_after"),
                Some(code),
                json!({ "swipesPerformed": 4, "reason": "row 'Private label' is missing" }),
            ))
            .await;
            assert_eq!(got.verdict, CommandVerdict::Confirmed, "{code}/{effect}");
            assert_eq!(got.effect, ActionEffect::Done, "{code}/{effect}");
            assert_eq!(got.error_code, None, "{code}/{effect}");
            assert!(!got.nothing_sent, "{code}/{effect}");
            assert_eq!(got.detail["found"], json!(false), "{code}/{effect}");
            assert_eq!(got.detail["reason"], json!(code), "{code}/{effect}");
            assert_eq!(got.detail["swipesPerformed"], json!(4));
            assert!(
                !got.detail.to_string().contains("Private label"),
                "free text of the sidecar never reaches the result"
            );
            assert!(!side.adapter.is_adapter_tainted(DEVICE));
        }
    }
}

#[tokio::test]
async fn native_scroll_out_of_time_after_confirmed_swipes_is_a_normal_result() {
    let (_side, got) = native_scroll(receipt(
        "refused",
        "done",
        None,
        Some("deadline_exceeded"),
        json!({ "swipesPerformed": 2 }),
    ))
    .await;
    assert_eq!(got.verdict, CommandVerdict::Confirmed);
    assert_eq!(got.effect, ActionEffect::Done);
    assert_eq!(got.detail["found"], json!(false));
    assert_eq!(got.detail["reason"], json!("deadline_exceeded"));
}

#[tokio::test]
async fn native_scroll_uncertain_and_guard_outcomes_stay_fail_closed() {
    // An unknown effect never becomes a miss, whatever its code says.
    let (side, got) = native_scroll(receipt(
        "refused",
        "unknown",
        None,
        Some("scroll_not_found"),
        json!({ "swipesPerformed": 1 }),
    ))
    .await;
    assert_eq!(got.effect, ActionEffect::Unknown);
    assert_ne!(got.verdict, CommandVerdict::Confirmed);
    assert!(side.adapter.is_adapter_tainted(DEVICE));

    // Curtain, secure screen and lock stops are refusals before and after a swipe.
    for code in [
        "privacy_curtain_active",
        "secure_screen_detected",
        "device_locked",
    ] {
        for effect in ["done", "not_sent"] {
            let (_side, got) =
                native_scroll(receipt("refused", effect, None, Some(code), json!({}))).await;
            assert_eq!(got.verdict, CommandVerdict::Refused, "{code}/{effect}");
            assert_eq!(got.error_code.as_deref(), Some(code), "{code}/{effect}");
        }
    }

    // Out of time before any swipe is still an unsent refusal.
    let (_side, got) = native_scroll(receipt(
        "refused",
        "not_sent",
        None,
        Some("deadline_exceeded"),
        json!({}),
    ))
    .await;
    assert_eq!(got.verdict, CommandVerdict::Refused);
    assert_eq!(got.effect, ActionEffect::NotSent);

    // An error reply does not say whether swipes landed.
    let (side, got) = native_scroll(
        json!({ "ok": false, "error": { "code": "scroll_failed", "message": "lost" } }),
    )
    .await;
    assert_eq!(got.effect, ActionEffect::Unknown);
    assert!(side.adapter.is_adapter_tainted(DEVICE));
}

/// A sidecar without the native RPC. `screens` are the elements of each caller-visible observe
/// (the last one repeats); swipes are counted.
fn fallback_sidecar(
    screens: Vec<Value>,
    swipe: impl Fn() -> Value + Send + Sync + 'static,
) -> (Sidecar, Arc<AtomicUsize>) {
    let swipes = Arc::new(AtomicUsize::new(0));
    let swiped = Arc::clone(&swipes);
    let side = sidecar(move |method, params| match method {
        "status" => status(),
        "observe" => {
            let n = swiped.load(Ordering::SeqCst);
            let snapshot = if params["background"] == json!(true) {
                "snap_background".to_owned()
            } else {
                format!("snap_{n}")
            };
            screen(&snapshot, screens[n.min(screens.len() - 1)].clone())
        }
        "act" => {
            swiped.fetch_add(1, Ordering::SeqCst);
            swipe()
        }
        _ => unknown_method(),
    });
    (side, swipes)
}

fn landed() -> Value {
    receipt("confirmed", "done", None, None, json!({}))
}

#[tokio::test]
async fn fallback_scroll_miss_is_a_normal_not_found_result() {
    let (side, swipes) = fallback_sidecar(vec![json!([])], landed);
    let got = side
        .adapter
        .act(
            CommandTarget::with_epoch(DEVICE, 1),
            scroll(for_text("Bottom", 2)),
        )
        .await;
    assert_eq!(got.verdict, CommandVerdict::Confirmed);
    assert_eq!(got.effect, ActionEffect::Done);
    assert_eq!(got.error_code, None);
    assert_eq!(got.detail["found"], json!(false));
    assert_eq!(got.detail["reason"], json!("scroll_max_swipes_reached"));
    assert_eq!(got.detail["swipesPerformed"], json!(2));
    assert_eq!(swipes.load(Ordering::SeqCst), 2);
    assert!(!side.adapter.is_adapter_tainted(DEVICE));
}

#[tokio::test]
async fn fallback_scroll_out_of_time_after_confirmed_swipes_is_a_normal_result() {
    let min_remaining = Duration::from_secs(2);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let too_late = deadline.into_std() - min_remaining + Duration::from_millis(1);
    // The first swipe uses up the spare cell time, so no second one may start.
    let (side, swipes) = fallback_sidecar(vec![json!([])], move || {
        let left = too_late.saturating_duration_since(std::time::Instant::now());
        // discipline-allow: test-fixed-sleep the slow swipe is the case under test, and it ends at the cell's own cutoff
        std::thread::sleep(left);
        landed()
    });
    let budget = crate::input_budget::InputBudget {
        deadline,
        min_remaining,
    };
    let got = crate::input_budget::scope_input_budget(
        budget,
        side.adapter.act(
            CommandTarget::with_epoch(DEVICE, 1),
            scroll(for_text("Bottom", 5)),
        ),
    )
    .await;
    assert_eq!(swipes.load(Ordering::SeqCst), 1);
    assert_eq!(got.verdict, CommandVerdict::Confirmed);
    assert_eq!(got.effect, ActionEffect::Done);
    assert_eq!(got.detail["found"], json!(false));
    assert_eq!(got.detail["reason"], json!("deadline_exceeded"));
    assert_eq!(got.detail["swipesPerformed"], json!(1));
}

#[tokio::test]
async fn fallback_scroll_unknown_swipe_stays_unknown_and_taints() {
    let (side, _) = fallback_sidecar(vec![json!([])], || {
        receipt("unverifiable", "unknown", None, None, json!({}))
    });
    let got = side
        .adapter
        .act(
            CommandTarget::with_epoch(DEVICE, 1),
            scroll(for_text("Bottom", 2)),
        )
        .await;
    assert_eq!(got.effect, ActionEffect::Unknown);
    assert_ne!(got.verdict, CommandVerdict::Confirmed);
    assert!(side.adapter.is_adapter_tainted(DEVICE));
}

#[tokio::test]
async fn fallback_scroll_refuses_a_ref_only_target_unsent() {
    // @e1 names whatever is first in every new snapshot, so following it could pick any row.
    let (side, swipes) =
        fallback_sidecar(vec![json!([row("@e1", "Delete account", 100.0)])], landed);
    let got = side
        .adapter
        .act(
            CommandTarget::with_epoch(DEVICE, 1),
            scroll(ScrollUntilVisibleOptions {
                target_ref_id: Some("@e1".to_owned()),
                ..ScrollUntilVisibleOptions::default()
            }),
        )
        .await;
    assert_eq!(got.verdict, CommandVerdict::Refused);
    assert_eq!(got.effect, ActionEffect::NotSent);
    assert!(got.nothing_sent);
    assert_eq!(got.error_code.as_deref(), Some("scroll_ref_unsupported"));
    assert_eq!(swipes.load(Ordering::SeqCst), 0);
}

#[test]
fn scroll_reads_the_screen_size_wherever_it_is_reported_and_never_guesses_it() {
    let low = |size: Value| {
        let mut detail = json!({ "elements": [row("@e1", "Bottom", 1_200.0)] });
        for (key, value) in size.as_object().unwrap() {
            detail[key] = value.clone();
        }
        super::find_matching_element_ref(
            &detail,
            &for_text("Bottom", 5),
            super::extract_viewport_dims(&detail),
        )
    };
    let hit = Some("@e1".to_owned());
    // An iPad screen, taller than a phone.
    for size in [
        json!({ "viewportWidth": 1032.0, "viewportHeight": 1376.0 }),
        json!({ "viewport": { "width": 1032.0, "height": 1376.0 } }),
        json!({ "geometry": { "pointWidth": 1032.0, "pointHeight": 1376.0, "width": 2064.0, "height": 2752.0 } }),
        json!({}),
    ] {
        assert_eq!(low(size.clone()), hit, "{size}");
    }
    assert_eq!(
        low(json!({ "viewport": { "width": 390.0, "height": 844.0 } })),
        None
    );
}

#[tokio::test]
async fn fallback_scroll_matches_only_an_element_inside_the_viewport() {
    // The list reports the row below the fold, then clipped to a sliver, then in view.
    let (side, swipes) = fallback_sidecar(
        vec![
            json!([row("@e1", "Bottom", 1_200.0)]),
            json!([row("@e2", "Bottom", 790.0)]),
            json!([
                row("@e3", "Bottom", -500.0),
                { "elementRef": { "refId": "@e4" }, "role": "button", "label": "Bottom" },
                row("@e5", "Bottom", 400.0),
            ]),
        ],
        landed,
    );
    let got = side
        .adapter
        .act(
            CommandTarget::with_epoch(DEVICE, 1),
            scroll(for_text("Bottom", 5)),
        )
        .await;
    assert_eq!(got.detail["found"], json!(true), "{:?}", got.detail);
    assert_eq!(got.detail["matchedRef"], json!("@e5"));
    assert_eq!(got.detail["swipesPerformed"], json!(2));
    assert_eq!(swipes.load(Ordering::SeqCst), 2);
    assert_eq!(
        got.snapshot_id.as_ref().map(SnapshotId::as_str),
        Some("snap_2")
    );
}

#[tokio::test]
async fn native_scroll_marks_the_earlier_observation_as_outdated() {
    let observes = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&observes);
    let side = sidecar(move |method, params| match method {
        "status" => status(),
        "observe" => {
            seen.lock()
                .unwrap()
                .push(params["background"] == json!(true));
            screen("snap_1", json!([row("@e1", "Top", 100.0)]))
        }
        "scroll_until_visible" => receipt(
            "confirmed",
            "done",
            Some("snap_scroll"),
            None,
            json!({ "found": true, "matchedRef": "@e7", "swipesPerformed": 2 }),
        ),
        "act" => landed(),
        _ => unknown_method(),
    });
    let target = || CommandTarget::with_epoch(DEVICE, 1);
    side.adapter.observe(target()).await;
    let got = side.adapter.act(target(), scroll(for_text("Row", 4))).await;
    assert_eq!(got.verdict, CommandVerdict::Confirmed);
    let before = observes.lock().unwrap().len();
    side.adapter
        .act(
            target(),
            PhoneCommand::Button {
                button: "volume_up".to_owned(),
            },
        )
        .await;
    assert_eq!(
        observes.lock().unwrap()[before..],
        [true],
        "the next input re-reads the live foreground instead of trusting the pre-scroll screen"
    );
}

#[tokio::test]
async fn fallback_scroll_that_ends_on_a_protected_screen_is_no_normal_miss() {
    for (flag, code) in [
        ("secureScreenDetected", "secure_screen_detected"),
        ("privacyCurtainActive", "privacy_curtain_active"),
        ("locked", "device_locked"),
    ] {
        let swipes = Arc::new(AtomicUsize::new(0));
        let swiped = Arc::clone(&swipes);
        let side = sidecar(move |method, _| match method {
            "status" => status(),
            "observe" => {
                let mut shown = screen("snap_1", json!([]));
                if swiped.load(Ordering::SeqCst) > 0 {
                    shown["result"]["detail"][flag] = json!(true);
                }
                shown
            }
            "act" => {
                swiped.fetch_add(1, Ordering::SeqCst);
                landed()
            }
            _ => unknown_method(),
        });
        let got = side
            .adapter
            .act(
                CommandTarget::with_epoch(DEVICE, 1),
                scroll(for_text("Bottom", 1)),
            )
            .await;
        assert_eq!(swipes.load(Ordering::SeqCst), 1, "{flag}");
        assert_eq!(got.verdict, CommandVerdict::Refused, "{flag}");
        assert_eq!(got.effect, ActionEffect::Unknown, "{flag}");
        assert_eq!(got.error_code.as_deref(), Some(code), "{flag}");
    }
}
