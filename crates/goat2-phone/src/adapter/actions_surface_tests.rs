//! Sidecar security parity tests for `phone.openUrl` and `phone.clipboard` (P0-1 / P0-2).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

use crate::adapter::Goat2PhoneAdapter;
use crate::protocol::{
    ActionEffect, ClipboardAction, ClipboardCapabilityScope, CommandTarget, CommandVerdict,
    PhoneCommand,
};

#[tokio::test]
async fn sidecar_open_url_and_clipboard_enforce_fail_closed_security_parity() {
    let tmp = tempfile::tempdir().unwrap();
    let sock_path = tmp.path().join("surface-parity.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();

    // 0 = normal unlocked Safari, 1 = locked: null (unknown), 2 = Tier-B password field,
    // 3 = protected Alipay foreground.
    let obs_mode = Arc::new(AtomicU8::new(0));
    // 0 = resolve_url_handler unsupported, 1 = returns protected com.icbc, 2 = returns Safari.
    let handler_mode = Arc::new(AtomicU8::new(0));
    let act_dispatches = Arc::new(AtomicUsize::new(0));
    let flip_curtain_on_read = Arc::new(AtomicBool::new(false));
    let adapter = Arc::new(Goat2PhoneAdapter::with_sidecar_socket(&sock_path));
    adapter.guard_toggles().set_block_sensitive_apps(true); // Tier A is opt-in (blockSensitiveApps).
    let curtain_srv = adapter.privacy_curtain();

    let obs_mode_srv = Arc::clone(&obs_mode);
    let handler_mode_srv = Arc::clone(&handler_mode);
    let act_dispatches_srv = Arc::clone(&act_dispatches);
    let flip_curtain_srv = Arc::clone(&flip_curtain_on_read);

    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let mut line = String::new();
            if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let id = req["id"].clone();
            let method = req["method"].as_str().unwrap_or("");
            let resp = match method {
                "observe" => {
                    let detail = match obs_mode_srv.load(Ordering::SeqCst) {
                        1 => json!({
                            "snapshotId": "snap-unknown-lock",
                            "locked": null,
                            "secureScreenDetected": false,
                            "privacyCurtainActive": false,
                            "hasPasswordField": false,
                            "foregroundBundle": "com.apple.mobilesafari",
                            "elements": [],
                        }),
                        2 => json!({
                            "snapshotId": "snap-pw",
                            "locked": false,
                            "secureScreenDetected": false,
                            "privacyCurtainActive": false,
                            "hasPasswordField": true,
                            "foregroundBundle": "com.apple.mobilesafari",
                            "elements": [{
                                "elementRef": { "snapshotId": "snap-pw", "refId": "@e1" },
                                "role": "secure_text_field",
                                "label": "Password",
                                "isSecure": true
                            }],
                        }),
                        3 => json!({
                            "snapshotId": "snap-alipay",
                            "locked": false,
                            "secureScreenDetected": false,
                            "privacyCurtainActive": false,
                            "hasPasswordField": false,
                            "foregroundBundle": "com.eg.android.AlipayGphone",
                            "elements": [],
                        }),
                        _ => json!({
                            "snapshotId": "snap-ok",
                            "locked": false,
                            "secureScreenDetected": false,
                            "privacyCurtainActive": false,
                            "hasPasswordField": false,
                            "foregroundBundle": "com.apple.mobilesafari",
                            "elements": [],
                        }),
                    };
                    json!({
                        "id": id,
                        "ok": true,
                        "result": {
                            "verdict": "confirmed",
                            "effect": "done",
                            "snapshotId": detail["snapshotId"],
                            "nothingSent": false,
                            "detail": detail,
                        }
                    })
                }
                "resolve_url_handler" => match handler_mode_srv.load(Ordering::SeqCst) {
                    1 => json!({
                        "id": id,
                        "ok": true,
                        "result": { "handlerBundleId": "com.icbc" }
                    }),
                    2 => json!({
                        "id": id,
                        "ok": true,
                        "result": { "handlerBundleId": "com.apple.mobilesafari" }
                    }),
                    _ => json!({
                        "id": id,
                        "ok": false,
                        "error": { "code": "method_not_found", "message": "unsupported" }
                    }),
                },
                "act" => {
                    act_dispatches_srv.fetch_add(1, Ordering::SeqCst);
                    let cmd = &req["params"]["command"];
                    if cmd["type"] == "clipboard" && cmd["action"] == "read" {
                        if flip_curtain_srv.swap(false, Ordering::SeqCst) {
                            curtain_srv.set_device_curtain("ios-sidecar-1", true);
                        }
                        json!({
                            "id": id,
                            "ok": true,
                            "result": {
                                "verdict": "confirmed",
                                "effect": "done",
                                "nothingSent": false,
                                "detail": { "method": "phone.clipboard", "action": "read", "text": "sidecar-secret" }
                            }
                        })
                    } else if cmd["type"] == "clipboard" && cmd["action"] == "write" {
                        // Intentionally echo plaintext from sidecar to prove host scrubs it.
                        json!({
                            "id": id,
                            "ok": true,
                            "result": {
                                "verdict": "confirmed",
                                "effect": "done",
                                "nothingSent": false,
                                "detail": { "method": "phone.clipboard", "action": "write", "text": cmd["text"] }
                            }
                        })
                    } else {
                        json!({
                            "id": id,
                            "ok": true,
                            "result": {
                                "verdict": "confirmed",
                                "effect": "done",
                                "nothingSent": false,
                                "detail": { "method": "phone.openUrl", "scheme": "https" }
                            }
                        })
                    }
                }
                _ => json!({
                    "id": id,
                    "ok": false,
                    "error": { "code": "method_not_found", "message": method }
                }),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let target = CommandTarget::with_epoch("ios-sidecar-1", 1);

    // 1. OpenUrl fails closed when resolve_url_handler is unsupported or returns protected app.
    let unsupported = adapter
        .act(
            target.clone(),
            PhoneCommand::OpenUrl {
                url: "https://pay.alipay.com/checkout".into(),
                target_bundle_id: None,
            },
        )
        .await;
    assert_eq!(unsupported.verdict, CommandVerdict::Refused);
    assert_eq!(
        unsupported.error_code.as_deref(),
        Some("url_handler_blocked")
    );

    handler_mode.store(1, Ordering::SeqCst);
    let protected_handler = adapter
        .act(
            target.clone(),
            PhoneCommand::OpenUrl {
                url: "https://pay.icbc.com.cn/checkout".into(),
                target_bundle_id: None,
            },
        )
        .await;
    assert_eq!(protected_handler.verdict, CommandVerdict::Refused);
    assert_eq!(
        protected_handler.error_code.as_deref(),
        Some("hard_denied_app")
    );

    // A target app named by its display name matches no protected-app entry, so it is refused.
    let named_target = adapter
        .act(
            target.clone(),
            PhoneCommand::OpenUrl {
                url: "https://example.com/docs".into(),
                target_bundle_id: Some("1Password 8".into()),
            },
        )
        .await;
    assert_eq!(named_target.verdict, CommandVerdict::Refused);
    assert_eq!(named_target.error_code.as_deref(), Some("invalid_argument"));
    assert!(named_target.nothing_sent);

    // 2. OpenUrl refuses when locked is null (unknown lock state).
    handler_mode.store(2, Ordering::SeqCst);
    obs_mode.store(1, Ordering::SeqCst);
    let unknown_lock = adapter
        .act(
            target.clone(),
            PhoneCommand::OpenUrl {
                url: "https://example.com/docs".into(),
                target_bundle_id: None,
            },
        )
        .await;
    assert_eq!(unknown_lock.verdict, CommandVerdict::Refused);
    assert_eq!(unknown_lock.error_code.as_deref(), Some("device_locked"));
    assert_eq!(act_dispatches.load(Ordering::SeqCst), 0);

    // 3. Clipboard refuses Tier-B password screen & unknown lock on BOTH read and write.
    adapter.set_clipboard_scope(ClipboardCapabilityScope::ReadWrite);
    obs_mode.store(2, Ordering::SeqCst);
    let pw_read = adapter
        .act(
            target.clone(),
            PhoneCommand::Clipboard {
                action: ClipboardAction::Read,
                text: None,
                scope: None,
            },
        )
        .await;
    assert_eq!(pw_read.verdict, CommandVerdict::Refused);
    assert_eq!(
        pw_read.error_code.as_deref(),
        Some("secure_screen_detected")
    );

    let pw_write = adapter
        .act(
            target.clone(),
            PhoneCommand::Clipboard {
                action: ClipboardAction::Write,
                text: Some("secret-payload".into()),
                scope: None,
            },
        )
        .await;
    assert_eq!(pw_write.verdict, CommandVerdict::Refused);
    assert_eq!(
        pw_write.error_code.as_deref(),
        Some("secure_screen_detected")
    );
    assert_eq!(act_dispatches.load(Ordering::SeqCst), 0);

    // 4. Clipboard write scrubs any plaintext echoed by the sidecar.
    obs_mode.store(0, Ordering::SeqCst);
    let write_ok = adapter
        .act(
            target.clone(),
            PhoneCommand::Clipboard {
                action: ClipboardAction::Write,
                text: Some("top-secret-clipboard-val".into()),
                scope: None,
            },
        )
        .await;
    assert_eq!(write_ok.verdict, CommandVerdict::Confirmed);
    assert_eq!(write_ok.effect, ActionEffect::Done);
    assert!(
        !write_ok
            .detail
            .to_string()
            .contains("top-secret-clipboard-val")
    );
    assert_eq!(write_ok.detail["textLength"], json!(24));

    // 5. Post-read TOCTOU curtain activation refuses without releasing plaintext.
    flip_curtain_on_read.store(true, Ordering::SeqCst);
    let toctou_read = adapter
        .act(
            target.clone(),
            PhoneCommand::Clipboard {
                action: ClipboardAction::Read,
                text: None,
                scope: None,
            },
        )
        .await;
    assert_eq!(toctou_read.verdict, CommandVerdict::Refused);
    assert_eq!(
        toctou_read.error_code.as_deref(),
        Some("privacy_curtain_active")
    );
    assert!(!toctou_read.detail.to_string().contains("sidecar-secret"));
    adapter
        .privacy_curtain()
        .set_device_curtain("ios-sidecar-1", false);

    // 6. Tainted session refuses clipboard read on sidecar.
    adapter.mark_adapter_tainted("ios-sidecar-1");
    let tainted_read = adapter
        .act(
            target,
            PhoneCommand::Clipboard {
                action: ClipboardAction::Read,
                text: None,
                scope: None,
            },
        )
        .await;
    assert_eq!(tainted_read.verdict, CommandVerdict::Refused);
    assert_eq!(tainted_read.error_code.as_deref(), Some("tainted_session"));

    server.abort();
}
