//! GOAT app links through the sidecar (#7409). The pinned sidecar has no resolve_url_handler (it
//! answers method_not_found), so GOAT checks the installed apps itself, for its own links only.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

use crate::adapter::Goat2PhoneAdapter;
use crate::protocol::{ActionEffect, CommandReceipt, CommandTarget, CommandVerdict, PhoneCommand};

const PAIR: &str = "goat2-dev://pair?pen=SECRET-invite_123";
const DEV_APP: &str = "si.goat.goat2.mobile.dev";

struct Phone {
    adapter: Goat2PhoneAdapter,
    opened: Arc<Mutex<Vec<Value>>>,
    server: tokio::task::JoinHandle<()>,
    _dir: tempfile::TempDir,
}

impl Drop for Phone {
    fn drop(&mut self) {
        self.server.abort();
    }
}

fn method_not_found() -> Value {
    json!({ "ok": false, "error": { "code": "method_not_found", "message": "unknown UDS method", "dispatched": false } })
}

fn apps(ids: &[&str]) -> Value {
    let apps: Vec<Value> = ids
        .iter()
        .map(|id| json!({ "bundleId": id, "name": id }))
        .collect();
    json!({ "ok": true, "result": { "apps": apps } })
}

/// A sidecar with fixed answers to the handler question, the app list and the open itself.
fn phone(resolver: Value, apps: Value, act: Value) -> Phone {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("s.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let opened: Arc<Mutex<Vec<Value>>> = Arc::default();
    let seen = Arc::clone(&opened);
    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read, mut write) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read).read_line(&mut line).await.unwrap_or(0) == 0 {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let mut out = match req["method"].as_str().unwrap_or_default() {
                "observe" => json!({ "ok": true, "result": {
                    "verdict": "confirmed", "effect": "done", "snapshotId": "s1", "nothingSent": false,
                    "detail": {
                        "platform": "ios_simulator", "locked": false, "secureScreenDetected": false,
                        "privacyCurtainActive": false, "hasPasswordField": false,
                        "foregroundBundle": "com.apple.springboard", "surfaceAttested": true, "elements": [],
                    }
                } }),
                "resolve_url_handler" => resolver.clone(),
                "list_apps" => apps.clone(),
                "act" => {
                    seen.lock().unwrap().push(req["params"].clone());
                    act.clone()
                }
                _ => method_not_found(),
            };
            out["id"] = req["id"].clone();
            let _ = write.write_all(format!("{out}\n").as_bytes()).await;
        }
    });
    Phone {
        adapter: Goat2PhoneAdapter::with_sidecar_socket(&sock),
        opened,
        server,
        _dir: dir,
    }
}

fn done() -> Value {
    json!({ "ok": true, "result": {
        "verdict": "confirmed", "effect": "done", "nothingSent": false,
        "detail": { "method": "phone.openUrl", "url": PAIR }
    } })
}

impl Phone {
    async fn open(&self, url: &str, target: Option<&str>) -> CommandReceipt {
        let command = PhoneCommand::OpenUrl {
            url: url.to_owned(),
            target_bundle_id: target.map(str::to_owned),
        };
        self.adapter
            .act(CommandTarget::with_epoch("sim-1", 1), command)
            .await
    }

    async fn refused(&self, url: &str, target: Option<&str>, code: &str) {
        let receipt = self.open(url, target).await;
        assert_eq!(receipt.verdict, CommandVerdict::Refused, "{receipt:?}");
        assert_eq!(receipt.error_code.as_deref(), Some(code), "{receipt:?}");
        assert!(receipt.nothing_sent);
        assert!(
            self.opened.lock().unwrap().is_empty(),
            "nothing may be sent"
        );
    }
}

#[tokio::test]
async fn a_pairing_link_opens_when_a_goat_app_that_takes_it_is_installed() {
    let phone = phone(
        method_not_found(),
        apps(&["com.apple.mobilesafari", DEV_APP]),
        done(),
    );
    let receipt = phone.open(PAIR, None).await;
    assert_eq!(receipt.verdict, CommandVerdict::Confirmed, "{receipt:?}");
    assert_eq!(receipt.effect, ActionEffect::Done);
    {
        let opened = phone.opened.lock().unwrap();
        assert_eq!(opened.len(), 1);
        assert_eq!(opened[0]["command"]["url"], PAIR);
        assert_eq!(
            opened[0]["expectedForegroundBundle"],
            "com.apple.springboard"
        );
    }
    // The invite lets a phone in, so it stays out of what is stored about the call.
    assert!(
        !receipt.detail.to_string().contains("SECRET"),
        "{}",
        receipt.detail
    );
}

#[tokio::test]
async fn a_goat_link_needs_an_installed_goat_app_the_phone_can_name() {
    // Nothing that takes the link, or only GOAT apps that register another scheme.
    for ids in [
        &["com.apple.mobilesafari", "com.evil.goat"][..],
        &["si.goat.goat2.mobile", "si.goat.goat2.native"],
    ] {
        let phone = phone(method_not_found(), apps(ids), done());
        phone.refused(PAIR, None, "url_handler_blocked").await;
    }
    // The phone cannot say what is installed.
    let phone = phone(method_not_found(), method_not_found(), done());
    phone.refused(PAIR, None, "url_handler_blocked").await;
}

#[tokio::test]
async fn a_goat_link_never_goes_to_another_app() {
    let named = |id: &str| json!({ "ok": true, "result": { "handlerBundleId": id } });
    // A driver that can name the handler is believed, also when a GOAT app is installed.
    let other = phone(named("com.evil.goat"), apps(&[DEV_APP]), done());
    other.refused(PAIR, None, "url_handler_blocked").await;
    let goat = phone(named(DEV_APP), method_not_found(), done());
    assert_eq!(
        goat.open(PAIR, None).await.verdict,
        CommandVerdict::Confirmed
    );
    // An answer other than "no such method" is no permission to look elsewhere.
    let failed = json!({ "ok": false, "error": { "code": "app_not_found", "message": "none" } });
    for resolver in [failed, json!({ "ok": true, "result": {} })] {
        let phone = phone(resolver, apps(&[DEV_APP]), done());
        phone.refused(PAIR, None, "url_handler_blocked").await;
    }
    // The caller cannot steer the link to another app either.
    let phone = phone(method_not_found(), apps(&[DEV_APP]), done());
    phone
        .refused(PAIR, Some("com.evil.goat"), "url_handler_blocked")
        .await;
    assert_eq!(
        phone.open(PAIR, Some(DEV_APP)).await.verdict,
        CommandVerdict::Confirmed
    );
}

/// Only GOAT's own links are answered from the app list. A web link can be claimed by any app.
#[tokio::test]
async fn a_web_link_still_needs_a_driver_that_names_its_handler() {
    let phone = phone(method_not_found(), apps(&[DEV_APP]), done());
    for url in ["https://example.com/a", "http://127.0.0.1:8080/"] {
        phone.refused(url, None, "url_handler_blocked").await;
    }
    phone
        .refused("evilapp://pair?pen=x", None, "blocked_url_scheme")
        .await;
}

#[tokio::test]
async fn an_error_text_of_the_driver_does_not_carry_the_invite() {
    let refused = json!({ "ok": true, "result": {
        "verdict": "refused", "effect": "not_sent", "nothingSent": true, "errorCode": "command_failed",
        "detail": { "reason": format!("simctl openurl {PAIR} failed"), "code": "command_failed" }
    } });
    let failed = json!({ "ok": false, "error": { "code": "command_failed", "message": format!("could not open {PAIR}") } });
    for act in [refused, failed] {
        let phone = phone(method_not_found(), apps(&[DEV_APP]), act);
        let receipt = phone.open(PAIR, None).await;
        assert_ne!(receipt.verdict, CommandVerdict::Confirmed);
        let all = format!("{receipt:?}");
        assert!(!all.contains("SECRET"), "{all}");
    }
}
