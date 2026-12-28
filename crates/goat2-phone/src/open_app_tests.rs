//! #6349: an `openApp` whose daemon call fails with a transport error settles as done when the
//! requested app is in front of an unlocked device, and keeps its unknown outcome (and taint)
//! otherwise; a launch that answered done reports `activationMs`.

use std::sync::{Arc, Mutex as StdMutex};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

use crate::{ActionEffect, CommandTarget, CommandVerdict, Goat2PhoneAdapter, PhoneCommand};

const DEVICE: &str = "00008130-OPENAPP";
const BUNDLE: &str = "si.goat.goat2.mobile";

#[derive(Clone)]
struct FakeState {
    /// The `act` for openApp fails with an unknown daemon error (a transport error to the host).
    open_fails: bool,
    /// What `probe_foreground` names after the launch.
    foreground: &'static str,
    /// The lock flag `probe_foreground` reports.
    locked: Option<bool>,
}

fn spawn(
    state: FakeState,
) -> (
    Goat2PhoneAdapter,
    tokio::task::JoinHandle<()>,
    Arc<StdMutex<Vec<String>>>,
    tempfile::TempDir,
) {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("open-app.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let methods = Arc::new(StdMutex::new(Vec::new()));
    let methods_t = Arc::clone(&methods);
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
            let method = req["method"].as_str().unwrap_or("").to_owned();
            let kind = req["params"]["command"]["type"]
                .as_str()
                .unwrap_or("")
                .to_owned();
            methods_t.lock().unwrap().push(format!("{method}:{kind}"));
            let ok = |result: Value| json!({ "id": id, "ok": true, "result": result });
            let resp = match method.as_str() {
                "status" => ok(json!({ "capabilities": { "probeForeground": true } })),
                "probe_foreground" => ok(json!({
                    "foregroundBundle": state.foreground,
                    "locked": state.locked,
                    "secureScreenDetected": false,
                    "privacyCurtainActive": false,
                })),
                "act" if state.open_fails => json!({
                    "id": id,
                    "ok": false,
                    "error": { "code": "launch_watchdog_expired", "message": "timed out after 10s" }
                }),
                "act" => ok(json!({
                    "verdict": "confirmed",
                    "effect": "done",
                    "snapshotId": null,
                    "errorCode": null,
                    "nothingSent": false,
                    "detail": { "method": "phone.openApp" }
                })),
                _ => ok(json!({})),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });
    (
        Goat2PhoneAdapter::with_sidecar_socket(&sock),
        server,
        methods,
        dir,
    )
}

fn target() -> CommandTarget {
    CommandTarget::with_epoch(DEVICE, 3)
}

fn open_app() -> PhoneCommand {
    PhoneCommand::OpenApp {
        bundle_id: BUNDLE.to_owned(),
    }
}

/// Whether the session is tainted, seen the way an agent sees it: the next input refuses.
async fn next_input_refused_tainted(adapter: &Goat2PhoneAdapter) -> bool {
    let next = adapter
        .act(
            target(),
            PhoneCommand::PressKey {
                key: "enter".to_owned(),
            },
        )
        .await;
    next.error_code.as_deref() == Some("tainted_session")
}

#[tokio::test]
async fn open_app_transport_error_settles_done_when_the_app_is_in_front() {
    let (adapter, server, _methods, _dir) = spawn(FakeState {
        open_fails: true,
        foreground: BUNDLE,
        locked: Some(false),
    });
    let r = adapter.act(target(), open_app()).await;
    assert_eq!(r.verdict, CommandVerdict::Confirmed, "{r:?}");
    assert_eq!(r.effect, ActionEffect::Done);
    assert_eq!(r.detail["foregroundBundle"], json!(BUNDLE));
    assert_eq!(r.detail["recoveredFrom"], json!("transport_error"));
    assert!(r.detail["activationMs"].is_u64(), "{r:?}");
    assert!(
        !next_input_refused_tainted(&adapter).await,
        "a launch proven by the foreground must not taint the session"
    );
    server.abort();
}

#[tokio::test]
async fn open_app_transport_error_stays_unknown_when_another_app_is_in_front() {
    let (adapter, server, _methods, _dir) = spawn(FakeState {
        open_fails: true,
        foreground: "com.apple.springboard",
        locked: Some(false),
    });
    let r = adapter.act(target(), open_app()).await;
    assert_eq!(r.effect, ActionEffect::Unknown, "{r:?}");
    assert!(next_input_refused_tainted(&adapter).await);
    server.abort();
}

#[tokio::test]
async fn confirmed_open_app_reports_activation_ms() {
    let (adapter, server, methods, _dir) = spawn(FakeState {
        open_fails: false,
        foreground: BUNDLE,
        locked: Some(false),
    });
    let r = adapter.act(target(), open_app()).await;
    assert_eq!(r.verdict, CommandVerdict::Confirmed, "{r:?}");
    assert!(r.detail["activationMs"].is_u64(), "{r:?}");
    let mut order = methods.lock().unwrap().clone();
    order.retain(|m| !m.starts_with("status"));
    assert_eq!(
        order,
        ["probe_foreground:", "act:open_app"],
        "one look for a lock before the launch, and no foreground read after a confirmed one"
    );
    server.abort();
}

/// Review P1: without an explicit unlocked answer the launch stays uncertain.
#[tokio::test]
async fn open_app_transport_error_stays_unknown_without_an_unlocked_answer() {
    let (adapter, server, _methods, _dir) = spawn(FakeState {
        open_fails: true,
        foreground: BUNDLE,
        locked: None,
    });
    let r = adapter.act(target(), open_app()).await;
    assert_eq!(r.effect, ActionEffect::Unknown, "{r:?}");
    assert!(next_input_refused_tainted(&adapter).await);
    server.abort();
}

/// A display name matches no protected-app entry, so it must never reach the sidecar, which
/// might resolve it to the protected app.
#[tokio::test]
async fn open_app_refuses_anything_but_a_bundle_id_before_the_sidecar() {
    let (adapter, server, methods, _dir) = spawn(FakeState {
        open_fails: false,
        foreground: BUNDLE,
        locked: Some(false),
    });
    adapter.guard_toggles().set_block_sensitive_apps(true);
    let open = |name: &str| PhoneCommand::OpenApp {
        bundle_id: name.to_owned(),
    };
    for name in [
        "Passwords",
        "1Password 8",
        "Google Authenticator",
        "비밀번호",
        "com.1password.android/.MainActivity",
        " com.example.notes",
        "com.example.*",
        "",
    ] {
        let r = adapter.act(target(), open(name)).await;
        assert_eq!(r.verdict, CommandVerdict::Refused, "{name:?}: {r:?}");
        assert_eq!(r.effect, ActionEffect::NotSent, "{name:?}");
        assert!(r.nothing_sent, "{name:?}");
        assert_eq!(
            r.error_code.as_deref(),
            Some("invalid_argument"),
            "{name:?}"
        );
        let batch = adapter
            .act_batch(
                target(),
                crate::BatchActionRequest::new(vec![open(BUNDLE), open(name)]),
            )
            .await;
        assert_eq!(batch.final_verdict, CommandVerdict::Refused, "{name:?}");
        assert_eq!(batch.completed_steps, 0, "{name:?}");
    }
    // The bundle ID of a protected app is still refused by the denylist.
    let denied = adapter.act(target(), open("com.1password.android")).await;
    assert_eq!(denied.error_code.as_deref(), Some("hard_denied_app"));
    assert!(
        !methods
            .lock()
            .unwrap()
            .iter()
            .any(|m| m.starts_with("act") || m.starts_with("batch")),
        "nothing may reach the sidecar: {:?}",
        methods.lock().unwrap()
    );
    let ok = adapter.act(target(), open(BUNDLE)).await;
    assert_eq!(ok.verdict, CommandVerdict::Confirmed, "{ok:?}");
    server.abort();
}

/// The in-process engine applies the same rule as the sidecar path.
#[tokio::test]
async fn the_in_process_engine_refuses_a_display_name_too() {
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(false);
    let device = adapter.default_device_id().await.unwrap();
    let lease = adapter.claim_control(&device, "op").await.unwrap();
    for command in [
        PhoneCommand::OpenApp {
            bundle_id: "1Password 8".to_owned(),
        },
        PhoneCommand::OpenUrl {
            url: "https://example.com/docs".to_owned(),
            target_bundle_id: Some("1Password 8".to_owned()),
        },
    ] {
        let r = adapter
            .act(
                CommandTarget::with_epoch(&device, lease.control_epoch),
                command,
            )
            .await;
        assert_eq!(r.verdict, CommandVerdict::Refused, "{r:?}");
        assert_eq!(r.error_code.as_deref(), Some("invalid_argument"), "{r:?}");
        assert!(r.nothing_sent);
    }
}
