//! Sidecar-path tests for waits and batches that contain a wait: the adapter must poll observe
//! itself and never hand a wait to the daemon inside one batch call.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

use crate::{BatchActionRequest, CommandTarget, CommandVerdict, Goat2PhoneAdapter, PhoneCommand};

const DEVICE: &str = "ios-wait-01";

struct FakeDaemon {
    /// Every method the daemon received, in order; "act:<button>" for act calls.
    seen: Arc<Mutex<Vec<String>>>,
    observes: Arc<AtomicUsize>,
    /// The `background` flag of every observe, in order.
    background: Arc<Mutex<Vec<bool>>>,
    _dir: tempfile::TempDir,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for FakeDaemon {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Observations show "Loading" for the first two calls and "Done" afterwards. Act answers
/// unverifiable for button "boom" and confirmed otherwise.
fn spawn_daemon() -> (FakeDaemon, std::path::PathBuf) {
    spawn_daemon_with(|n| {
        let label = if n < 2 { "Loading" } else { "Done" };
        json!([{ "elementRef": { "snapshotId": format!("snap_w_{n}"), "refId": "@e1" },
                 "role": "text", "label": label, "isSecure": false }])
    })
}

/// Like [spawn_daemon], with the elements of the n-th observation chosen by elements_for. A
/// release_hid act or batch gets no reply (the connection drops), like a daemon that died
/// mid-release.
fn spawn_daemon_with(elements_for: fn(usize) -> Value) -> (FakeDaemon, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("agent-iphone.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let observes = Arc::new(AtomicUsize::new(0));
    let background = Arc::new(Mutex::new(Vec::new()));
    let (seen_t, observes_t, background_t) = (
        Arc::clone(&seen),
        Arc::clone(&observes),
        Arc::clone(&background),
    );
    let task = tokio::spawn(async move {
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
            let resp = match method.as_str() {
                "observe" => {
                    seen_t.lock().unwrap().push("observe".to_owned());
                    background_t
                        .lock()
                        .unwrap()
                        .push(params["background"] == json!(true));
                    let n = observes_t.fetch_add(1, Ordering::SeqCst);
                    json!({ "id": id, "ok": true, "result": {
                        "verdict": "confirmed", "effect": "done", "snapshotId": format!("snap_w_{n}"),
                        "errorCode": null, "nothingSent": false,
                        "detail": {
                            "method": "phone.observe", "deviceId": DEVICE,
                            "foregroundBundle": "com.example.app",
                            "locked": false, "secureScreenDetected": false, "privacyCurtainActive": false,
                            "elements": elements_for(n),
                        },
                    }})
                }
                "batch"
                    if params["batch"]["steps"]
                        .as_array()
                        .is_some_and(|steps| steps.iter().any(|s| s["type"] == "release_hid")) =>
                {
                    seen_t.lock().unwrap().push("batch:release_hid".to_owned());
                    continue;
                }
                "act" if params["command"]["type"] == "release_hid" => {
                    seen_t.lock().unwrap().push("act:release_hid".to_owned());
                    continue;
                }
                // The pinned agent-iphone v0.1.0-alpha.14 answers a waitStable act with this detail
                // and no security flags (`agent-iphone act --mock`), so it proves nothing about the
                // screen it waited on.
                "act" if params["command"]["type"] == "wait_stable" => {
                    seen_t.lock().unwrap().push("act:wait_stable".to_owned());
                    json!({ "id": id, "ok": true, "result": {
                        "verdict": "confirmed", "effect": "done", "snapshotId": null,
                        "errorCode": null, "nothingSent": false,
                        "detail": {
                            "method": "phone.waitStable",
                            "stableMs": params["command"]["stableMs"],
                            "timeoutMs": params["command"]["timeoutMs"],
                        },
                    }})
                }
                "act" if params["command"]["type"] == "tap" => {
                    let snap = params["command"]["snapshotId"]
                        .as_str()
                        .unwrap_or("")
                        .to_owned();
                    seen_t.lock().unwrap().push(format!("act:tap:{snap}"));
                    json!({ "id": id, "ok": true, "result": {
                        "verdict": "confirmed", "effect": "done", "snapshotId": snap,
                        "errorCode": null, "nothingSent": false,
                        "detail": { "method": "phone.tap" },
                    }})
                }
                "act" => {
                    let button = params["command"]["button"]
                        .as_str()
                        .unwrap_or("")
                        .to_owned();
                    seen_t.lock().unwrap().push(format!("act:{button}"));
                    let (verdict, effect) = if button == "boom" {
                        ("unverifiable", "unknown")
                    } else {
                        ("confirmed", "done")
                    };
                    json!({ "id": id, "ok": true, "result": {
                        "verdict": verdict, "effect": effect, "snapshotId": null,
                        "errorCode": if button == "boom" { json!("unknown_outcome") } else { Value::Null },
                        "nothingSent": false, "detail": { "method": "phone.button" },
                    }})
                }
                other => {
                    seen_t.lock().unwrap().push(other.to_owned());
                    json!({ "id": id, "ok": false, "error": { "code": "method_not_found", "message": "unknown" } })
                }
            };
            let mut out = serde_json::to_vec(&resp).unwrap();
            out.push(b'\n');
            let _ = write_half.write_all(&out).await;
            let _ = write_half.flush().await;
        }
    });
    (
        FakeDaemon {
            seen,
            observes,
            background,
            _dir: dir,
            task,
        },
        sock,
    )
}

fn target() -> CommandTarget {
    CommandTarget::with_epoch(DEVICE, 7)
}

fn button(name: &str) -> PhoneCommand {
    PhoneCommand::Button {
        button: name.to_owned(),
    }
}

fn wait_for(text: &str, timeout_ms: u64) -> PhoneCommand {
    PhoneCommand::WaitFor {
        text: text.to_owned(),
        timeout_ms,
    }
}

#[tokio::test]
async fn sidecar_wait_for_polls_observe_until_the_text_shows() {
    let (daemon, sock) = spawn_daemon();
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    let out = adapter.act(target(), wait_for("done", 5_000)).await;
    assert_eq!(out.verdict, CommandVerdict::Confirmed, "{out:?}");
    assert_eq!(out.detail["refId"], json!("@e1"));
    assert_eq!(daemon.observes.load(Ordering::SeqCst), 3);
    assert!(!daemon.seen.lock().unwrap().iter().any(|m| m == "act"));
}

/// waitStable on a sidecar device settles from the adapter's own observations, each with explicit
/// clear flags, as the text waits do. Handing it to the daemon got back a reply without security
/// flags (the pinned agent-iphone's), which the fail-closed check refused as a privacy curtain on
/// every unlocked screen.
#[tokio::test]
async fn sidecar_wait_stable_settles_from_clear_observations_not_the_daemon_reply() {
    let (daemon, sock) = spawn_daemon_with(|_| {
        json!([{ "elementRef": { "snapshotId": "snap_s", "refId": "@e1" },
                 "role": "text", "label": "Inbox", "isSecure": false }])
    });
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    let out = adapter
        .act(
            target(),
            PhoneCommand::WaitStable {
                stable_ms: 100,
                timeout_ms: 2_000,
                ignore: Default::default(),
            },
        )
        .await;
    assert_eq!(out.verdict, CommandVerdict::Confirmed, "{out:?}");
    assert_eq!(out.detail["settled"], json!(true));
    assert_eq!(out.detail["locked"], json!(false));
    assert_eq!(out.detail["secureScreenDetected"], json!(false));
    assert_eq!(out.detail["privacyCurtainActive"], json!(false));
    assert!(daemon.observes.load(Ordering::SeqCst) >= 2);
    let seen = daemon.seen.lock().unwrap().clone();
    assert!(
        seen.iter().all(|m| m == "observe"),
        "only observations reach the daemon: {seen:?}"
    );
}

/// waitStable samples frames the caller never sees (it reports no elements), so none of them may
/// become the snapshot a bare `@eN` action binds to: before any observe a ref tap still has no
/// snapshot, and after one it still targets the snapshot that observe showed.
#[tokio::test]
async fn sidecar_wait_stable_frames_never_become_the_callers_snapshot() {
    let (daemon, sock) = spawn_daemon_with(|_| {
        json!([{ "elementRef": { "snapshotId": "snap_s", "refId": "@e1" },
                 "role": "text", "label": "Inbox", "isSecure": false }])
    });
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    let wait_stable = || PhoneCommand::WaitStable {
        stable_ms: 100,
        timeout_ms: 2_000,
        ignore: Default::default(),
    };
    let tap = || PhoneCommand::Tap {
        ref_id: "@e1".to_owned(),
        snapshot_id: None,
    };

    let waited = adapter.act(target(), wait_stable()).await;
    assert_eq!(waited.verdict, CommandVerdict::Confirmed, "{waited:?}");
    assert_eq!(waited.snapshot_id, None);
    assert_eq!(waited.detail.get("snapshotId"), None);
    assert_eq!(adapter.cached_snapshot_id(DEVICE), None);
    let blind = adapter.act(target(), tap()).await;
    assert_eq!(blind.verdict, CommandVerdict::Refused, "{blind:?}");
    assert!(blind.nothing_sent);

    let seen_obs = adapter.observe(target()).await;
    let seen_snap = seen_obs.snapshot_id.expect("observe snapshot");
    let waited = adapter.act(target(), wait_stable()).await;
    assert_eq!(waited.verdict, CommandVerdict::Confirmed, "{waited:?}");
    assert_eq!(
        adapter.cached_snapshot_id(DEVICE).as_ref(),
        Some(&seen_snap)
    );
    let aimed = adapter.act(target(), tap()).await;
    assert_eq!(aimed.verdict, CommandVerdict::Confirmed, "{aimed:?}");
    let seen = daemon.seen.lock().unwrap().clone();
    let taps: Vec<_> = seen.iter().filter(|m| m.starts_with("act:tap:")).collect();
    assert_eq!(
        taps,
        [&format!("act:tap:{}", seen_snap.as_str())],
        "{seen:?}"
    );
    let background = daemon.background.lock().unwrap().clone();
    let interactive = background.iter().filter(|bg| !**bg).count();
    assert_eq!(
        interactive, 1,
        "only the caller's observe is interactive: {background:?}"
    );
}

#[tokio::test]
async fn sidecar_batch_with_a_wait_runs_steps_through_the_adapter_in_order() {
    let (daemon, sock) = spawn_daemon();
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    let out = adapter
        .act_batch(
            target(),
            BatchActionRequest::new(vec![wait_for("done", 5_000), button("home")]),
        )
        .await;
    assert_eq!(out.final_verdict, CommandVerdict::Confirmed, "{out:?}");
    assert_eq!(
        (out.completed_steps, out.total_steps, out.halted),
        (2, 2, false)
    );
    let seen = daemon.seen.lock().unwrap().clone();
    assert_eq!(
        seen,
        vec![
            "observe", "observe", "observe", "status", "ping", "observe", "act:home"
        ],
        "3 wait polls + 1 cached capability probe (status/ping) + 1 pre-mutation foreground check; the daemon never gets a batch call"
    );
}

#[tokio::test]
async fn sidecar_batch_wait_timeout_follows_stop_on_failure() {
    // stop_on_failure = true: the timed-out wait halts the batch; the button is never sent.
    let (daemon, sock) = spawn_daemon();
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    let out = adapter
        .act_batch(
            target(),
            BatchActionRequest::new(vec![wait_for("never", 600), button("home")]),
        )
        .await;
    assert_eq!(
        (
            out.halted,
            out.final_verdict,
            out.completed_steps,
            out.receipts.len()
        ),
        (true, CommandVerdict::Refused, 0, 1)
    );
    assert_eq!(out.receipts[0].error_code.as_deref(), Some("wait_timeout"));
    assert!(
        !daemon
            .seen
            .lock()
            .unwrap()
            .iter()
            .any(|m| m.starts_with("act"))
    );

    // stop_on_failure = false: the batch goes on, stays refused, and is not halted.
    let (daemon, sock) = spawn_daemon();
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    let mut request = BatchActionRequest::new(vec![wait_for("never", 600), button("home")]);
    request.stop_on_failure = false;
    let out = adapter.act_batch(target(), request).await;
    assert_eq!(
        (
            out.halted,
            out.final_verdict,
            out.completed_steps,
            out.receipts.len()
        ),
        (false, CommandVerdict::Refused, 1, 2)
    );
    assert!(daemon.seen.lock().unwrap().iter().any(|m| m == "act:home"));
}

#[tokio::test]
async fn sidecar_batch_unverifiable_step_halts_and_taints() {
    let (daemon, sock) = spawn_daemon();
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    let mut request = BatchActionRequest::new(vec![button("boom"), wait_for("done", 5_000)]);
    request.stop_on_failure = false;
    let out = adapter.act_batch(target(), request).await;
    assert_eq!(
        (
            out.halted,
            out.final_verdict,
            out.completed_steps,
            out.receipts.len()
        ),
        (true, CommandVerdict::Unverifiable, 0, 1)
    );
    assert_eq!(
        daemon.observes.load(Ordering::SeqCst),
        1,
        "only the pre-mutation foreground check ran; the wait after it never ran"
    );
    let after = adapter.act(target(), button("home")).await;
    assert_eq!(after.error_code.as_deref(), Some("tainted_session"));
}

#[tokio::test]
async fn sidecar_wait_gone_with_malformed_elements_is_inconclusive() {
    let (daemon, sock) = spawn_daemon_with(|_| json!([null, { "role": "image" }]));
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    let out = adapter
        .act(
            target(),
            PhoneCommand::WaitGone {
                text: "loading".to_owned(),
                timeout_ms: 700,
            },
        )
        .await;
    assert_eq!(out.verdict, CommandVerdict::Refused, "{out:?}");
    assert_eq!(out.error_code.as_deref(), Some("wait_inconclusive"));
    assert!(daemon.observes.load(Ordering::SeqCst) >= 2);
}

#[tokio::test]
async fn sidecar_release_hid_lost_mid_call_is_unknown_and_taints() {
    let (daemon, sock) = spawn_daemon();
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    let out = adapter.act(target(), PhoneCommand::ReleaseHid).await;
    assert_eq!(out.verdict, CommandVerdict::Unverifiable, "{out:?}");
    assert!(!out.nothing_sent);
    assert!(
        daemon
            .seen
            .lock()
            .unwrap()
            .iter()
            .any(|m| m == "act:release_hid")
    );
    let after = adapter.act(target(), button("home")).await;
    assert_eq!(after.error_code.as_deref(), Some("tainted_session"));
}

#[tokio::test]
async fn sidecar_release_only_batch_lost_mid_call_is_unknown_and_taints() {
    let (daemon, sock) = spawn_daemon();
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    let out = adapter
        .act_batch(
            target(),
            BatchActionRequest::new(vec![PhoneCommand::ReleaseHid]),
        )
        .await;
    assert_eq!(out.final_verdict, CommandVerdict::Unverifiable, "{out:?}");
    assert!(out.halted);
    assert!(
        daemon
            .seen
            .lock()
            .unwrap()
            .iter()
            .any(|m| m == "batch:release_hid")
    );
    let after = adapter.act(target(), button("home")).await;
    assert_eq!(after.error_code.as_deref(), Some("tainted_session"));
}

#[tokio::test]
async fn sidecar_wait_stable_fails_closed_on_curtained_receipt_or_host_curtain() {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("wait-stable-curtain.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let detail_mode = Arc::new(Mutex::new("secure"));
    let mode_t = Arc::clone(&detail_mode);
    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read_half)
                .read_line(&mut line)
                .await
                .unwrap_or(0)
                == 0
            {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let id = req["id"].clone();
            let mode = *mode_t.lock().unwrap();
            let detail = match mode {
                "secure" => json!({
                    "method": "phone.waitStable",
                    "settled": true,
                    "locked": false,
                    "secureScreenDetected": true,
                    "privacyCurtainActive": false
                }),
                "locked" => json!({
                    "method": "phone.waitStable",
                    "settled": true,
                    "locked": true,
                    "secureScreenDetected": false,
                    "privacyCurtainActive": false
                }),
                "flagless" => json!({
                    "method": "phone.waitStable",
                    "settled": true
                }),
                _ => json!({
                    "method": "phone.waitStable",
                    "settled": true,
                    "locked": false,
                    "secureScreenDetected": false,
                    "privacyCurtainActive": false,
                    // waitStable compares elements; a frame without any proves nothing (#5244).
                    "elements": [{ "role": "button", "label": "Continue",
                                   "bounds": { "x": 20, "y": 600, "width": 350, "height": 44 } }]
                }),
            };
            let resp = json!({
                "id": id,
                "ok": true,
                "result": {
                    "verdict": "confirmed",
                    "effect": "done",
                    "snapshotId": null,
                    "errorCode": null,
                    "nothingSent": false,
                    "detail": detail
                }
            });
            let mut out = serde_json::to_vec(&resp).unwrap();
            out.push(b'\n');
            let _ = write_half.write_all(&out).await;
        }
    });

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    let cmd = || PhoneCommand::WaitStable {
        stable_ms: 100,
        timeout_ms: 1_000,
        ignore: Default::default(),
    };

    let r_secure = adapter.act(target(), cmd()).await;
    assert_eq!(r_secure.verdict, CommandVerdict::Refused, "{r_secure:?}");
    assert_eq!(
        r_secure.error_code.as_deref(),
        Some("privacy_curtain_active")
    );
    assert!(r_secure.nothing_sent);

    *detail_mode.lock().unwrap() = "locked";
    let r_locked = adapter.act(target(), cmd()).await;
    assert_eq!(r_locked.verdict, CommandVerdict::Refused, "{r_locked:?}");
    assert_eq!(
        r_locked.error_code.as_deref(),
        Some("privacy_curtain_active")
    );

    *detail_mode.lock().unwrap() = "flagless";
    let r_flagless = adapter.act(target(), cmd()).await;
    assert_eq!(
        r_flagless.verdict,
        CommandVerdict::Refused,
        "flagless waitStable receipt without explicit clear evidence must fail closed: {r_flagless:?}"
    );
    assert_eq!(
        r_flagless.error_code.as_deref(),
        Some("privacy_curtain_active")
    );

    *detail_mode.lock().unwrap() = "clear";
    adapter.privacy_curtain().set_device_curtain(DEVICE, true);
    let r_curtain = adapter.act(target(), cmd()).await;
    assert_eq!(
        r_curtain.error_code.as_deref(),
        Some("privacy_curtain_active")
    );
    adapter.privacy_curtain().set_device_curtain(DEVICE, false);

    let r_ok = adapter.act(target(), cmd()).await;
    assert_eq!(r_ok.verdict, CommandVerdict::Confirmed, "{r_ok:?}");
    server.abort();
}
