//! Tests for `crate::wait::wait_until_stable`: how the stability window fits inside `timeoutMs`,
//! and which frames can prove a screen stopped changing.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::Instant;

use crate::wait::wait_until_stable;
use crate::{ActionEffect, CommandReceipt, CommandVerdict, PrivacyCurtainGate, SnapshotId};

/// A confirmed, explicitly clear observation carrying `elements`.
fn frame(elements: Value) -> CommandReceipt {
    CommandReceipt {
        verdict: CommandVerdict::Confirmed,
        effect: ActionEffect::Done,
        snapshot_id: Some(SnapshotId::new("snap-s1").unwrap()),
        error_code: None,
        nothing_sent: false,
        detail: json!({
            "method": "phone.observe",
            "foregroundBundle": "com.example.app",
            "orientation": "portrait",
            "locked": false,
            "secureScreenDetected": false,
            "privacyCurtainActive": false,
            "elements": elements,
        }),
    }
}

fn labelled(label: &str) -> Value {
    json!([{
        "elementRef": { "snapshotId": "snap-s1", "refId": "@e1" },
        "role": "text",
        "label": label,
        "bounds": { "x": 10.0, "y": 10.0, "width": 100.0, "height": 40.0 },
    }])
}

fn curtain() -> Arc<PrivacyCurtainGate> {
    Arc::new(PrivacyCurtainGate::new())
}

/// An observation that takes `latency` (paused clock) and then returns `receipt`.
async fn slow(latency: Duration, receipt: CommandReceipt) -> CommandReceipt {
    // discipline-allow: test-fixed-sleep the sleep is the simulated observation latency on a paused clock; no child or file is read back
    tokio::time::sleep(latency).await;
    receipt
}

/// `stableMs == timeoutMs` asks for a screen that holds for the whole wait. An unchanging screen
/// settles, with instant observations and with observations that take real time.
#[tokio::test(start_paused = true)]
async fn a_stable_window_equal_to_the_timeout_settles_on_an_unchanging_screen() {
    for latency_ms in [0_u64, 40, 180] {
        let gate = curtain();
        let started = Instant::now();
        let out = wait_until_stable(
            "phone.waitStable",
            1_000,
            1_000,
            || {
                slow(
                    Duration::from_millis(latency_ms),
                    frame(labelled("Settings")),
                )
            },
            || gate.snapshot("d1"),
        )
        .await;
        assert_eq!(
            out.verdict,
            CommandVerdict::Confirmed,
            "latency {latency_ms} ms: {out:?}"
        );
        assert_eq!(out.detail["settled"], json!(true));
        assert!(started.elapsed() <= Duration::from_millis(1_000));
    }
}

/// A window a little shorter than the timeout must also fit when each observation is slow: the
/// first frame counts from the moment its observation began.
#[tokio::test(start_paused = true)]
async fn a_stable_window_close_to_the_timeout_absorbs_observation_latency() {
    let gate = curtain();
    let out = wait_until_stable(
        "phone.waitStable",
        900,
        1_000,
        || slow(Duration::from_millis(150), frame(labelled("Settings"))),
        || gate.snapshot("d1"),
    )
    .await;
    assert_eq!(out.verdict, CommandVerdict::Confirmed, "{out:?}");
}

/// The whole-window settle never covers a change: a screen that changed inside the window times out.
#[tokio::test(start_paused = true)]
async fn a_change_inside_a_whole_window_wait_times_out() {
    let gate = curtain();
    let started = Instant::now();
    let out = wait_until_stable(
        "phone.waitStable",
        1_000,
        1_000,
        || {
            let label = if started.elapsed() < Duration::from_millis(500) {
                "Loading"
            } else {
                "Settings"
            };
            slow(Duration::from_millis(20), frame(labelled(label)))
        },
        || gate.snapshot("d1"),
    )
    .await;
    assert_eq!(out.error_code.as_deref(), Some("wait_timeout"), "{out:?}");
}

/// One slow observation cannot vouch for a later hung one: the frame before the hang came back at
/// once, so a hang that leaves the end of the window unseen times out.
#[tokio::test(start_paused = true)]
async fn an_earlier_slow_observation_does_not_excuse_a_hang_at_the_deadline() {
    let gate = curtain();
    let calls = AtomicUsize::new(0);
    let out = wait_until_stable(
        "phone.waitStable",
        1_000,
        1_000,
        || {
            let n = calls.fetch_add(1, Ordering::SeqCst);
            async move {
                match n {
                    0 => slow(Duration::from_millis(700), frame(labelled("Settings"))).await,
                    1 => frame(labelled("Settings")),
                    _ => std::future::pending().await,
                }
            }
        },
        || gate.snapshot("d1"),
    )
    .await;
    assert_eq!(out.error_code.as_deref(), Some("wait_timeout"), "{out:?}");
}

/// A switch or slider whose value keeps changing is not a settled screen.
#[tokio::test(start_paused = true)]
async fn a_changing_element_value_never_settles() {
    let gate = curtain();
    let calls = AtomicUsize::new(0);
    let out = wait_until_stable(
        "phone.waitStable",
        200,
        1_000,
        || {
            let n = calls.fetch_add(1, Ordering::SeqCst);
            let elements = json!([{
                "role": "switch",
                "label": "Wi-Fi",
                "value": if n.is_multiple_of(2) { "1" } else { "0" },
                "bounds": { "x": 300, "y": 200, "width": 51, "height": 31 },
            }]);
            let r = frame(elements);
            async move { r }
        },
        || gate.snapshot("d1"),
    )
    .await;
    assert_eq!(out.error_code.as_deref(), Some("wait_timeout"), "{out:?}");
}

/// The last frame must be fresh at the deadline: an observation that hangs after a few matching
/// frames leaves the end of the window unseen, so the wait times out.
#[tokio::test(start_paused = true)]
async fn a_hung_observation_at_the_end_of_the_window_never_settles() {
    let gate = curtain();
    let calls = AtomicUsize::new(0);
    let out = wait_until_stable(
        "phone.waitStable",
        1_000,
        1_000,
        || {
            let n = calls.fetch_add(1, Ordering::SeqCst);
            async move {
                if n >= 3 {
                    std::future::pending::<()>().await;
                }
                slow(Duration::from_millis(20), frame(labelled("Settings"))).await
            }
        },
        || gate.snapshot("d1"),
    )
    .await;
    assert_eq!(out.error_code.as_deref(), Some("wait_timeout"), "{out:?}");
}

/// Frames with nothing to compare (no elements, only chrome such as a status bar and a spinner, or
/// a malformed tree) cannot prove the screen stopped changing: two different loading screens look
/// the same there.
#[tokio::test(start_paused = true)]
async fn frames_without_comparable_elements_never_settle() {
    let chrome_only = json!([
        { "role": "status_bar", "label": "9:41", "bounds": { "x": 0, "y": 0, "width": 390, "height": 44 } },
        { "role": "activity_indicator", "label": "Loading", "bounds": { "x": 180, "y": 400, "width": 30, "height": 30 } },
    ]);
    let mut malformed = frame(json!([]));
    malformed.detail["elementsMalformed"] = json!(true);
    let mut missing = frame(json!([]));
    missing.detail.as_object_mut().unwrap().remove("elements");
    for (name, receipt) in [
        ("empty", frame(json!([]))),
        ("chrome only", frame(chrome_only)),
        ("malformed", malformed),
        ("missing", missing),
    ] {
        let gate = curtain();
        let out = wait_until_stable(
            "phone.waitStable",
            200,
            1_000,
            || {
                let r = receipt.clone();
                async move { r }
            },
            || gate.snapshot("d1"),
        )
        .await;
        assert_eq!(out.verdict, CommandVerdict::Refused, "{name}: {out:?}");
        assert_eq!(out.error_code.as_deref(), Some("wait_timeout"), "{name}");
    }
}

/// A splash without elements followed by a real screen settles, and its window starts at the
/// first frame that showed elements.
#[tokio::test(start_paused = true)]
async fn a_screen_after_an_elementless_splash_settles_from_its_own_first_frame() {
    let gate = curtain();
    let started = Instant::now();
    let out = wait_until_stable(
        "phone.waitStable",
        300,
        2_000,
        || {
            let elements = if started.elapsed() < Duration::from_millis(600) {
                json!([])
            } else {
                labelled("Inbox")
            };
            slow(Duration::from_millis(20), frame(elements))
        },
        || gate.snapshot("d1"),
    )
    .await;
    assert_eq!(out.verdict, CommandVerdict::Confirmed, "{out:?}");
    assert!(
        started.elapsed() >= Duration::from_millis(900),
        "settled at {:?}, before 300 ms of the screen with elements",
        started.elapsed()
    );
}

/// Elements that carry their text in `text` (no `label`) are compared by that text.
#[tokio::test(start_paused = true)]
async fn text_only_elements_that_keep_changing_never_settle() {
    let gate = curtain();
    let calls = AtomicUsize::new(0);
    let out = wait_until_stable(
        "phone.waitStable",
        200,
        1_000,
        || {
            let n = calls.fetch_add(1, Ordering::SeqCst);
            let elements = json!([{
                "role": "text",
                "text": format!("Downloading {n}%"),
                "bounds": { "x": 10, "y": 10, "width": 200, "height": 40 },
            }]);
            let r = frame(elements);
            async move { r }
        },
        || gate.snapshot("d1"),
    )
    .await;
    assert_eq!(out.error_code.as_deref(), Some("wait_timeout"), "{out:?}");
}
