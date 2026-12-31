//! GOAT app links through both the native resolver and older drivers without one (#7409).

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

use crate::adapter::Goat2PhoneAdapter;
use crate::device_tools::{PhoneDeviceTools, PhoneToolCall, PhoneToolError, PhoneToolRequest};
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

/// The host's tools, with a fixed answer to who registers a scheme.
struct Tools(Option<Vec<String>>);

#[async_trait::async_trait]
impl PhoneDeviceTools for Tools {
    async fn run(&self, _: PhoneToolCall, _: PhoneToolRequest) -> Result<Value, PhoneToolError> {
        Err(PhoneToolError::UNSUPPORTED)
    }

    async fn link_apps(&self, device_id: &str, link: &str) -> Option<Vec<String>> {
        assert_eq!((device_id, link), ("sim-1", PAIR));
        self.0.clone()
    }
}

fn apps(ids: &[&str]) -> Option<Vec<String>> {
    Some(ids.iter().map(|id| (*id).to_owned()).collect())
}

/// A sidecar with fixed answers to the handler question and the open itself.
fn phone(resolver: Value, apps: Option<Vec<String>>, act: Value) -> Phone {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("s.sock");
    let mut listener = UnixListener::bind(&sock).unwrap();
    let opened: Arc<Mutex<Vec<Value>>> = Arc::default();
    let seen = Arc::clone(&opened);
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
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
                "resolve_url_handler" => {
                    if resolver["restart"] == true {
                        let new = sock.with_extension("new");
                        listener = UnixListener::bind(&new).unwrap();
                        std::fs::rename(new, &sock).unwrap();
                    }
                    resolver.clone()
                }
                // An app that is there is not proof that it gets the link.
                "list_apps" => {
                    json!({ "ok": true, "result": { "apps": [{ "bundleId": DEV_APP, "name": "GOAT" }] } })
                }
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
    adapter.set_device_tools(Arc::new(Tools(apps)));
    Phone {
        adapter,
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
        assert!(self.opened.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn a_pairing_link_opens_when_a_single_goat_app_registers_its_scheme() {
    let phone = phone(method_not_found(), apps(&[DEV_APP]), done());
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
    assert!(!receipt.detail.to_string().contains("SECRET"));
}

#[tokio::test]
async fn a_goat_link_is_refused_when_another_app_could_get_it() {
    for registered in [
        // Nobody, somebody else, or somebody else beside the GOAT app: then the phone picks one.
        apps(&[]),
        apps(&["com.evil.goat"]),
        apps(&[DEV_APP, "com.evil.goat"]),
        apps(&[DEV_APP, "si.goat.goat2.native.dev"]),
        // A GOAT app that no build in this repository registers for this scheme.
        apps(&["si.goat.goat2.mobile"]),
        apps(&["SI.GOAT.GOAT2.MOBILE.DEV"]),
        // Nobody can tell.
        None,
    ] {
        let phone = phone(method_not_found(), registered, done());
        phone.refused(PAIR, None, "url_handler_blocked").await;
    }
}

#[tokio::test]
async fn a_goat_link_never_goes_to_another_app() {
    let named = |id: &str| json!({ "ok": true, "result": { "handlerBundleId": id } });
    // A driver that can name the handler is believed, also when a GOAT app is installed.
    let other = phone(named("com.evil.goat"), apps(&[DEV_APP]), done());
    other.refused(PAIR, None, "url_handler_blocked").await;
    let goat = phone(named(DEV_APP), None, done());
    assert_eq!(
        goat.open(PAIR, None).await.verdict,
        CommandVerdict::Confirmed
    );
    let mut restarted = named(DEV_APP);
    restarted["restart"] = json!(true);
    phone(restarted, None, done())
        .refused(PAIR, None, "url_handler_blocked")
        .await;
    // An answer other than "no such method" is no permission to look elsewhere.
    let failed = json!({ "ok": false, "error": { "code": "app_not_found", "message": "none" } });
    for resolver in [failed, json!({ "ok": true, "result": {} })] {
        let phone = phone(resolver, apps(&[DEV_APP]), done());
        phone.refused(PAIR, None, "url_handler_blocked").await;
    }
    for ids in [
        json!([DEV_APP, "si.goat.goat2.native.dev"]),
        json!([DEV_APP, "com.example.other"]),
        json!([DEV_APP, null]),
        json!([DEV_APP]),
        json!([DEV_APP, DEV_APP]),
    ] {
        let reply = json!({"ok":false,"error":{
            "code":"url_handler_ambiguous","message":"several","dispatched":false,"detail":{"candidates":ids}
        }});
        phone(reply, apps(&[DEV_APP]), done())
            .refused(PAIR, None, "url_handler_blocked")
            .await;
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

/// Only GOAT's own links are answered by the host.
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
    // Whole, only the token, escaped, as a key, and as a code.
    let refused = |detail: Value, code: &str| {
        json!({ "ok": true, "result": {
            "verdict": "refused", "effect": "not_sent", "nothingSent": true, "errorCode": code,
            "detail": detail
        } })
    };
    for act in [
        refused(
            json!({ "reason": format!("simctl openurl {PAIR} failed"), "code": "command_failed" }),
            "command_failed",
        ),
        refused(
            json!({ "reason": "bad invite SECRET-invite_123" }),
            "command_failed",
        ),
        refused(
            json!({ "reason": "goat2-dev%3A%2F%2Fpair%3Fpen%3DSECRET-invite_123" }),
            "command_failed",
        ),
        refused(
            json!({ PAIR: { "SECRET-invite_123": true } }),
            "command_failed",
        ),
        refused(json!({ "code": "SECRET-invite_123" }), "SECRET-invite_123"),
        json!({ "ok": true, "result": {
            "verdict": "confirmed", "effect": "done", "nothingSent": false, "snapshotId": PAIR, "detail": {}
        } }),
        json!({ "ok": false, "error": { "code": "command_failed", "message": format!("could not open {PAIR}") } }),
        json!({ "ok": false, "error": { "code": "SECRET-invite_123", "message": "SECRET" } }),
    ] {
        let phone = phone(method_not_found(), apps(&[DEV_APP]), act);
        let receipt = phone.open(PAIR, None).await;
        assert_eq!(phone.opened.lock().unwrap().len(), 1);
        let all = format!("{receipt:?}");
        assert!(!all.contains("SECRET"), "{all}");
    }
}
