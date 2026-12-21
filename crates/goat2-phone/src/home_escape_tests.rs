//! #6367: a single `press('home')` leaves an app whose accessibility reads time out, when the
//! daemon's own lock state says unlocked; everything else stays refused with nothing sent, and
//! the refusal names a slow app (`app_unresponsive`) instead of an unknown one.

use std::sync::{Arc, Mutex as StdMutex};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

use crate::{BatchActionRequest, CommandTarget, CommandVerdict, Goat2PhoneAdapter, PhoneCommand};

const DEVICE: &str = "00008130-HUNGAPP";

#[derive(Clone)]
struct FakeState {
    /// What `probe_foreground` answers: `None` is a `probe_error` error, `Some(v)` the result.
    probe: Option<Value>,
    probe_error: &'static str,
    /// `lock_state` answer; `None` is `method_not_found`.
    lock_state: Option<&'static str>,
    observed_bundle: Option<&'static str>,
    /// Advertise `probeForeground`; without it the host reads the foreground with a background
    /// observe.
    probe_cap: bool,
    /// Background observes fail with `ax_timeout`.
    background_fails: bool,
    /// The `privacyCurtainActive` a background read reports.
    observed_curtain: bool,
}

struct Fake {
    state: Arc<StdMutex<FakeState>>,
    acts: Arc<StdMutex<Vec<Value>>>,
    server: tokio::task::JoinHandle<()>,
    adapter: Goat2PhoneAdapter,
    _dir: tempfile::TempDir,
}

fn spawn(state: FakeState) -> Fake {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("hung-app.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let state = Arc::new(StdMutex::new(state));
    let acts = Arc::new(StdMutex::new(Vec::new()));
    let (state_t, acts_t) = (Arc::clone(&state), Arc::clone(&acts));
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
            let st = state_t.lock().unwrap().clone();
            let ok = |result: Value| json!({ "id": id, "ok": true, "result": result });
            let err = |code: &str| json!({ "id": id, "ok": false, "error": { "code": code, "message": code } });
            let resp = match req["method"].as_str().unwrap_or("") {
                "status" => ok(json!({
                    "capabilities": { "probeForeground": st.probe_cap, "foregroundBinding": true }
                })),
                "observe" if req["params"]["background"] == true && st.background_fails => {
                    err("ax_timeout")
                }
                "observe" => ok(json!({
                    "verdict": "confirmed",
                    "effect": "done",
                    "snapshotId": "snap_hung_1",
                    "errorCode": null,
                    "nothingSent": false,
                    "detail": {
                        "method": "phone.observe",
                        "deviceId": DEVICE,
                        "platform": "physical_ios",
                        "foregroundBundle": st.observed_bundle,
                        "locked": false,
                        "secureScreenDetected": false,
                        "privacyCurtainActive": st.observed_curtain,
                        "elements": []
                    }
                })),
                "probe_foreground" => match st.probe {
                    Some(result) => ok(result),
                    // Free-form text that mentions a timeout must not make a typed refusal look like one.
                    None => json!({
                        "id": id, "ok": false,
                        "error": { "code": st.probe_error, "message": "timeout while reading the app" }
                    }),
                },
                "lock_state" => match st.lock_state {
                    Some(lock) => ok(json!({ "lockState": lock })),
                    None => err("method_not_found"),
                },
                "act" | "batch" => {
                    acts_t.lock().unwrap().push(req["params"].clone());
                    ok(json!({
                        "verdict": "confirmed",
                        "effect": "done",
                        "snapshotId": null,
                        "errorCode": null,
                        "nothingSent": false,
                        "detail": { "method": "phone.press" }
                    }))
                }
                _ => ok(json!({})),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    Fake {
        state,
        acts,
        server,
        adapter,
        _dir: dir,
    }
}

fn target() -> CommandTarget {
    CommandTarget::with_epoch(DEVICE, 5)
}

fn button(name: &str) -> PhoneCommand {
    PhoneCommand::Button {
        button: name.to_owned(),
    }
}

fn hung(lock_state: Option<&'static str>) -> FakeState {
    FakeState {
        probe: None,
        probe_error: "ax_timeout",
        lock_state,
        observed_bundle: Some("si.goat.goat2.mobile"),
        probe_cap: true,
        background_fails: false,
        observed_curtain: false,
    }
}

#[tokio::test]
async fn home_leaves_a_hung_app_when_the_daemon_confirms_unlocked() {
    let fake = spawn(hung(Some("unlocked")));
    let observed = fake.adapter.observe(target()).await;
    assert_eq!(observed.verdict, CommandVerdict::Confirmed, "{observed:?}");

    let home = fake.adapter.act(target(), button("home")).await;
    assert_eq!(home.verdict, CommandVerdict::Confirmed, "{home:?}");
    let acts = fake.acts.lock().unwrap().clone();
    assert_eq!(acts.len(), 1, "{acts:?}");
    assert!(
        acts[0].get("expectedForegroundBundle").is_none(),
        "an unread foreground must not be bound: {acts:?}"
    );
    fake.server.abort();
}

#[tokio::test]
async fn home_escape_also_covers_a_probe_that_names_no_app() {
    let fake = spawn(FakeState {
        probe: Some(json!({
            "foregroundBundle": null, "locked": false, "privacyCurtainActive": false
        })),
        ..hung(Some("unlocked"))
    });
    let home = fake.adapter.act(target(), button("home")).await;
    assert_eq!(home.verdict, CommandVerdict::Confirmed, "{home:?}");
    assert_eq!(fake.acts.lock().unwrap().len(), 1);
    fake.server.abort();

    // A probe that does not clear the curtain explicitly is no ground for the escape.
    let silent = spawn(FakeState {
        probe: Some(json!({ "foregroundBundle": null, "locked": false })),
        ..hung(Some("unlocked"))
    });
    let home = silent.adapter.act(target(), button("home")).await;
    assert_eq!(home.verdict, CommandVerdict::Refused, "{home:?}");
    assert!(silent.acts.lock().unwrap().is_empty());
    silent.server.abort();
}

#[tokio::test]
async fn other_input_on_a_hung_app_refuses_app_unresponsive_with_nothing_sent() {
    let fake = spawn(FakeState {
        background_fails: true,
        ..hung(Some("unlocked"))
    });
    for cmd in [
        button("back"),
        PhoneCommand::PressKey {
            key: "enter".to_owned(),
        },
    ] {
        let r = fake.adapter.act(target(), cmd).await;
        assert_eq!(r.verdict, CommandVerdict::Refused, "{r:?}");
        assert_eq!(r.error_code.as_deref(), Some("app_unresponsive"), "{r:?}");
        assert!(r.nothing_sent);
        assert!(r.detail["foregroundReadMs"].is_u64(), "{r:?}");
    }
    let batch = fake
        .adapter
        .act_batch(target(), BatchActionRequest::new(vec![button("home")]))
        .await;
    assert_eq!(batch.final_verdict, CommandVerdict::Refused, "{batch:?}");
    assert!(fake.acts.lock().unwrap().is_empty());
    fake.server.abort();
}

#[tokio::test]
async fn home_on_a_hung_app_stays_refused_when_locked_unknown_or_denied() {
    let fake = spawn(hung(Some("locked")));
    let locked = fake.adapter.act(target(), button("home")).await;
    assert_eq!(
        locked.error_code.as_deref(),
        Some("device_locked"),
        "{locked:?}"
    );

    fake.state.lock().unwrap().lock_state = None;
    let unknown = fake.adapter.act(target(), button("home")).await;
    assert_eq!(
        unknown.error_code.as_deref(),
        Some("app_unresponsive"),
        "{unknown:?}"
    );

    fake.state.lock().unwrap().lock_state = Some("unknown");
    let unknown = fake.adapter.act(target(), button("home")).await;
    assert_eq!(unknown.verdict, CommandVerdict::Refused, "{unknown:?}");
    for r in [&locked, &unknown] {
        assert!(r.nothing_sent, "{r:?}");
    }
    assert!(fake.acts.lock().unwrap().is_empty());
    fake.server.abort();
}

#[tokio::test]
async fn home_escape_keeps_refusing_an_app_last_seen_as_denied() {
    // No probeForeground: the host reads the foreground with background observes. The first one
    // sees 1Password (refused, and remembered); the next one times out.
    let fake = spawn(FakeState {
        probe_cap: false,
        observed_bundle: Some("com.1password.1password"),
        ..hung(Some("unlocked"))
    });
    fake.adapter.guard_toggles().set_block_sensitive_apps(true);
    let first = fake.adapter.act(target(), button("home")).await;
    assert_eq!(
        first.error_code.as_deref(),
        Some("hard_denied_app"),
        "{first:?}"
    );

    fake.state.lock().unwrap().background_fails = true;
    let hung_denied = fake.adapter.act(target(), button("home")).await;
    assert_eq!(
        hung_denied.error_code.as_deref(),
        Some("hard_denied_app"),
        "{hung_denied:?}"
    );
    assert!(hung_denied.nothing_sent);

    // The same timeout on an allowed app escapes through the background-observe path too.
    let allowed = spawn(FakeState {
        probe_cap: false,
        background_fails: true,
        ..hung(Some("unlocked"))
    });
    let home = allowed.adapter.act(target(), button("home")).await;
    assert_eq!(home.verdict, CommandVerdict::Confirmed, "{home:?}");
    assert!(fake.acts.lock().unwrap().is_empty());
    assert_eq!(allowed.acts.lock().unwrap().len(), 1);
    fake.server.abort();
    allowed.server.abort();
}

/// Review P1: a typed daemon refusal of the foreground read is an answer, not a hung app.
#[tokio::test]
async fn home_never_escapes_a_typed_daemon_refusal() {
    for code in [
        "hard_denied_app",
        "privacy_curtain_active",
        "sensitive_window_visible",
        "secure_screen_detected",
        "control_locked",
        "device_busy",
    ] {
        let fake = spawn(FakeState {
            probe_error: code,
            ..hung(Some("unlocked"))
        });
        let home = fake.adapter.act(target(), button("home")).await;
        assert_eq!(home.verdict, CommandVerdict::Refused, "{code}: {home:?}");
        assert!(home.nothing_sent, "{code}");
        assert!(fake.acts.lock().unwrap().is_empty(), "{code}");
        fake.server.abort();
    }
}

/// Review P1: a background read that names no app must not erase the denied app seen before it.
#[tokio::test]
async fn a_read_naming_no_app_keeps_the_denied_app_seen_before() {
    let fake = spawn(FakeState {
        probe_cap: false,
        observed_bundle: Some("com.1password.1password"),
        ..hung(Some("unlocked"))
    });
    fake.adapter.guard_toggles().set_block_sensitive_apps(true);
    let first = fake.adapter.act(target(), button("home")).await;
    assert_eq!(
        first.error_code.as_deref(),
        Some("hard_denied_app"),
        "{first:?}"
    );

    fake.state.lock().unwrap().observed_bundle = None;
    let home = fake.adapter.act(target(), button("home")).await;
    assert_eq!(
        home.error_code.as_deref(),
        Some("hard_denied_app"),
        "{home:?}"
    );
    assert!(home.nothing_sent);
    // Review round 2: the bundle-less read must not clear the cache for the next press either.
    let again = fake.adapter.act(target(), button("home")).await;
    assert_eq!(
        again.error_code.as_deref(),
        Some("hard_denied_app"),
        "{again:?}"
    );
    assert!(fake.acts.lock().unwrap().is_empty());
    fake.server.abort();
}

/// Review round 2: a read that names no app but reports the curtain up never escapes.
#[tokio::test]
async fn home_never_escapes_a_read_that_reports_the_curtain() {
    let fake = spawn(FakeState {
        probe_cap: false,
        observed_bundle: None,
        observed_curtain: true,
        ..hung(Some("unlocked"))
    });
    let home = fake.adapter.act(target(), button("home")).await;
    assert_eq!(
        home.error_code.as_deref(),
        Some("privacy_curtain_active"),
        "{home:?}"
    );
    assert!(home.nothing_sent);
    assert!(fake.acts.lock().unwrap().is_empty());
    fake.server.abort();
}
