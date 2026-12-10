//! Tests for Tier-A default sensitive-app denylist (`DenylistPolicyGuard`) and two-phase `0600`
//! UDS secret fill (`prepare_fill_secret` -> resolve -> `commit_fill_secret`).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

use crate::{
    ActionEffect, CommandTarget, CommandVerdict, DenylistPolicyGuard, FillSecretMode,
    Goat2PhoneAdapter, PhoneCommand, PhoneError, Platform, PolicyContext, PolicyDecision,
    PolicyGuard, SecretAccessScope, SecretAliasMeta, SecretHandle, SecretProvider, SecretValue,
};

const DEVICE: &str = "ios-secret-01";
const CANARY: &str = "CANARY-PHONE-UDS-9911";

#[test]
fn default_denylist_blocks_passwords_passbook_wallet_and_allows_settings() {
    let guard = DenylistPolicyGuard::default_sensitive();
    for denied in [
        "com.apple.Passwords",
        "com.apple.Passbook",
        "com.apple.wallet",
        "com.apple.keychainaccess",
        "com.apple.AuthKitUI",
        "com.agilebits.onepassword7",
        "com.1password.1password",
        "com.bitwarden.desktop",
        "com.google.android.apps.walletnfcrel",
    ] {
        assert!(guard.is_denied(denied), "expected {denied} to be denied");
        for is_mutating in [false, true] {
            let decision = guard.evaluate(&PolicyContext {
                device_id: DEVICE.to_owned(),
                platform: Platform::PhysicalIos,
                foreground_bundle: Some(denied.to_owned()),
                allow_control: true,
                method: if is_mutating {
                    "phone.tap"
                } else {
                    "phone.observe"
                }
                .to_owned(),
                is_mutating,
                secret_handle: None,
            });
            assert!(
                matches!(decision, PolicyDecision::Deny { ref code, .. } if code == "hard_denied_app"),
                "expected hard_denied_app for {denied} (mutating={is_mutating}), got {decision:?}"
            );
        }
    }
    for allowed in [
        "com.apple.Preferences",
        "com.apple.MobileSMS",
        "com.apple.springboard",
        "com.example.shop",
    ] {
        assert!(
            !guard.is_denied(allowed),
            "expected {allowed} to be allowed"
        );
        let decision = guard.evaluate(&PolicyContext {
            device_id: DEVICE.to_owned(),
            platform: Platform::PhysicalIos,
            foreground_bundle: Some(allowed.to_owned()),
            allow_control: true,
            method: "phone.tap".to_owned(),
            is_mutating: true,
            secret_handle: None,
        });
        assert_eq!(decision, PolicyDecision::Allow);
    }
}

struct CountingProvider {
    resolves: Arc<AtomicUsize>,
    value: String,
}

#[async_trait]
impl SecretProvider for CountingProvider {
    fn provider_id(&self) -> &'static str {
        "counting_test"
    }

    async fn list_aliases(&self) -> Result<Vec<SecretAliasMeta>, PhoneError> {
        Ok(Vec::new())
    }

    async fn resolve(
        &self,
        _handle: &SecretHandle,
        _scope: &SecretAccessScope,
    ) -> Result<SecretValue, PhoneError> {
        self.resolves.fetch_add(1, Ordering::SeqCst);
        Ok(SecretValue::new(self.value.clone()))
    }
}

struct MockUdsDaemon {
    _dir: tempfile::TempDir,
    sock: std::path::PathBuf,
    seen: Arc<Mutex<Vec<(String, Value)>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for MockUdsDaemon {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn spawn_secret_daemon(
    prepare_mode: &'static str,
    observe_bundle: &'static str,
    echo_secret_in_detail: bool,
) -> MockUdsDaemon {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("agent-iphone.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_t = Arc::clone(&seen);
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
            seen_t
                .lock()
                .unwrap()
                .push((method.clone(), params.clone()));
            let resp = match method.as_str() {
                "observe" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "verdict": "confirmed",
                        "effect": "done",
                        "snapshotId": "snap_sec_1",
                        "errorCode": null,
                        "nothingSent": false,
                        "detail": {
                            "method": "phone.observe",
                            "deviceId": DEVICE,
                            "foregroundBundle": observe_bundle,
                            "locked": false,
                            "secureScreenDetected": false,
                            "privacyCurtainActive": false,
                            "elements": []
                        }
                    }
                }),
                "prepare_fill_secret" => match prepare_mode {
                    "ok" => json!({
                        "id": id,
                        "ok": true,
                        "result": {
                            "prepared": true,
                            "prepareToken": "prep_tok_123",
                            "expiresAtMs": 9_999_999_999_u64,
                            "observedSnapshotId": "snap_sec_1",
                            "controlEpoch": 2
                        }
                    }),
                    "unimplemented" => json!({
                        "id": id,
                        "ok": false,
                        "error": {
                            "code": "method_not_found",
                            "message": "unknown method prepare_fill_secret"
                        }
                    }),
                    _ => json!({
                        "id": id,
                        "ok": false,
                        "error": {
                            "code": "stale_snapshot",
                            "message": "snapshot expired"
                        }
                    }),
                },
                "commit_fill_secret" => {
                    let detail = if echo_secret_in_detail {
                        json!({
                            "method": "fill_secret",
                            "leaked": params["text"].clone(),
                        })
                    } else {
                        json!({ "method": "fill_secret", "ok": true })
                    };
                    json!({
                        "id": id,
                        "ok": true,
                        "result": {
                            "verdict": "confirmed",
                            "effect": "done",
                            "snapshotId": "snap_sec_1",
                            "errorCode": null,
                            "nothingSent": false,
                            "detail": detail
                        }
                    })
                }
                _ => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "verdict": "confirmed",
                        "effect": "done",
                        "snapshotId": null,
                        "errorCode": null,
                        "nothingSent": false,
                        "detail": {}
                    }
                }),
            };
            let mut bytes = serde_json::to_vec(&resp).unwrap();
            bytes.push(b'\n');
            let _ = write_half.write_all(&bytes).await;
        }
    });
    MockUdsDaemon {
        _dir: dir,
        sock,
        seen,
        task,
    }
}

fn fill_cmd() -> PhoneCommand {
    PhoneCommand::FillSecret {
        handle: SecretHandle::new("secret-ref:0123456789abcdef0123456789abcdef").unwrap(),
        mode: FillSecretMode::Text,
        snapshot_id: None,
        ref_id: Some("@e2".to_owned()),
    }
}

#[tokio::test]
async fn two_phase_uds_fill_secret_prepares_before_resolving_and_scrubs_receipt() {
    // 1) Prepare refusal: secret provider must NEVER be resolved; nothing_sent = true.
    let d_refuse = spawn_secret_daemon("stale", "com.example.login", false);
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&d_refuse.sock);
    let target = CommandTarget::with_epoch(DEVICE, 2);
    let obs = adapter.observe(target.clone()).await;
    assert_eq!(obs.verdict, CommandVerdict::Confirmed);
    let resolves = Arc::new(AtomicUsize::new(0));
    let provider = Arc::new(CountingProvider {
        resolves: Arc::clone(&resolves),
        value: CANARY.to_owned(),
    });
    let receipt = adapter
        .act_with_secret_provider(target.clone(), fill_cmd(), provider)
        .await;
    assert_eq!(receipt.verdict, CommandVerdict::Refused);
    assert_eq!(receipt.effect, ActionEffect::NotSent);
    assert!(receipt.nothing_sent);
    assert_eq!(
        resolves.load(Ordering::SeqCst),
        0,
        "secret must never resolve when prepare_fill_secret refuses"
    );

    // 2) Older sidecar (`method_not_found`): returns secret_fill_unsupported, nothing_sent = true.
    let d_old = spawn_secret_daemon("unimplemented", "com.example.login", false);
    let adapter_old = Goat2PhoneAdapter::with_sidecar_socket(&d_old.sock);
    assert_eq!(
        adapter_old.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    let resolves_old = Arc::new(AtomicUsize::new(0));
    let r_old = adapter_old
        .act_with_secret_provider(
            target.clone(),
            fill_cmd(),
            Arc::new(CountingProvider {
                resolves: Arc::clone(&resolves_old),
                value: CANARY.to_owned(),
            }),
        )
        .await;
    assert_eq!(r_old.verdict, CommandVerdict::Refused);
    assert_eq!(r_old.error_code.as_deref(), Some("secret_fill_unsupported"));
    assert!(r_old.nothing_sent);
    assert_eq!(resolves_old.load(Ordering::SeqCst), 0);

    // 3) Happy path with hostile echo: prepare -> resolve once -> commit -> scrub receipt detail.
    let d_ok = spawn_secret_daemon("ok", "com.example.login", true);
    let adapter_ok = Goat2PhoneAdapter::with_sidecar_socket(&d_ok.sock);
    assert_eq!(
        adapter_ok.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    let resolves_ok = Arc::new(AtomicUsize::new(0));
    let r_ok = adapter_ok
        .act_with_secret_provider(
            target.clone(),
            fill_cmd(),
            Arc::new(CountingProvider {
                resolves: Arc::clone(&resolves_ok),
                value: CANARY.to_owned(),
            }),
        )
        .await;
    assert_eq!(r_ok.verdict, CommandVerdict::Confirmed);
    assert_eq!(r_ok.effect, ActionEffect::Done);
    assert_eq!(resolves_ok.load(Ordering::SeqCst), 1);
    assert!(
        !serde_json::to_string(&r_ok.detail)
            .unwrap()
            .contains(CANARY),
        "secret canary must be scrubbed from receipt detail"
    );
    // Happy path with fresh foreground verification:
    // observe -> verify_sidecar_mutation_foreground(observe) -> prepare_fill_secret -> commit_fill_secret.
    let seen = d_ok.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 4);
    assert_eq!(seen[2].0, "prepare_fill_secret");
    assert_eq!(seen[2].1["observedSnapshotId"], json!("snap_sec_1"));
    assert_eq!(seen[2].1["refId"], json!("@e2"));
    assert_eq!(
        seen[2].1["expectedForegroundBundle"],
        json!("com.example.login")
    );
    assert_eq!(seen[3].0, "commit_fill_secret");
    assert_eq!(seen[3].1["prepareToken"], json!("prep_tok_123"));
    assert_eq!(seen[3].1["text"], json!(CANARY));
}

#[tokio::test]
async fn sidecar_observe_and_open_app_enforce_default_denylist() {
    let daemon = spawn_secret_daemon("ok", "com.apple.Passwords", false);
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&daemon.sock);
    let target = CommandTarget::with_epoch(DEVICE, 2);

    // Observe on com.apple.Passwords refuses with hard_denied_app and strips elements.
    let obs = adapter.observe(target.clone()).await;
    assert_eq!(obs.verdict, CommandVerdict::Refused);
    assert_eq!(obs.error_code.as_deref(), Some("hard_denied_app"));
    assert_eq!(obs.detail["elements"], json!([]));

    // OpenApp targeting com.apple.Passbook refuses before touching the sidecar socket.
    let before_calls = daemon.seen.lock().unwrap().len();
    let open = adapter
        .act(
            target,
            PhoneCommand::OpenApp {
                bundle_id: "com.apple.Passbook".to_owned(),
            },
        )
        .await;
    assert_eq!(open.verdict, CommandVerdict::Refused);
    assert_eq!(open.error_code.as_deref(), Some("hard_denied_app"));
    assert!(open.nothing_sent);
    assert_eq!(daemon.seen.lock().unwrap().len(), before_calls);
}

#[tokio::test]
async fn p1_3_stale_foreground_switch_to_denied_app_and_unknown_bundle_refuse_mutating_actions() {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("agent-iphone-fg.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let live_bundle: Arc<Mutex<Option<String>>> =
        Arc::new(Mutex::new(Some("com.example.shop".to_owned())));
    let seen_acts: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
    let (bundle_t, acts_t) = (Arc::clone(&live_bundle), Arc::clone(&seen_acts));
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
                    let fg = bundle_t.lock().unwrap().clone();
                    let mut detail = json!({
                        "method": "phone.observe",
                        "deviceId": DEVICE,
                        "locked": false,
                        "secureScreenDetected": false,
                        "privacyCurtainActive": false,
                        "elements": []
                    });
                    if let Some(b) = fg {
                        detail["foregroundBundle"] = Value::String(b);
                    }
                    json!({
                        "id": id,
                        "ok": true,
                        "result": {
                            "verdict": "confirmed",
                            "effect": "done",
                            "snapshotId": "snap_fg_1",
                            "errorCode": null,
                            "nothingSent": false,
                            "detail": detail
                        }
                    })
                }
                _ => {
                    acts_t.lock().unwrap().push((method, params));
                    json!({
                        "id": id,
                        "ok": true,
                        "result": {
                            "verdict": "confirmed",
                            "effect": "done",
                            "snapshotId": null,
                            "errorCode": null,
                            "nothingSent": false,
                            "detail": {}
                        }
                    })
                }
            };
            let mut bytes = serde_json::to_vec(&resp).unwrap();
            bytes.push(b'\n');
            let _ = write_half.write_all(&bytes).await;
        }
    });

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    let target = CommandTarget::with_epoch(DEVICE, 2);

    // 1) Observe benign app first.
    let obs = adapter.observe(target.clone()).await;
    assert_eq!(obs.verdict, CommandVerdict::Confirmed);

    // 2) User switches to denied app (com.apple.Passwords); coordinate/key action MUST refuse
    //    with hard_denied_app and NEVER send act to the sidecar.
    *live_bundle.lock().unwrap() = Some("com.apple.Passwords".to_owned());
    let key_res = adapter
        .act(
            target.clone(),
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(key_res.verdict, CommandVerdict::Refused);
    assert_eq!(key_res.error_code.as_deref(), Some("hard_denied_app"));
    assert!(key_res.nothing_sent);
    assert!(
        seen_acts.lock().unwrap().is_empty(),
        "denied app switch must block act before sidecar dispatch"
    );

    // 3) Unknown / missing foregroundBundle MUST fail closed with foreground_app_unknown.
    *live_bundle.lock().unwrap() = None;
    let unknown_res = adapter
        .act(
            target.clone(),
            PhoneCommand::Button {
                button: "home".to_owned(),
            },
        )
        .await;
    assert_eq!(unknown_res.verdict, CommandVerdict::Refused);
    assert_eq!(
        unknown_res.error_code.as_deref(),
        Some("foreground_app_unknown")
    );
    assert!(unknown_res.nothing_sent);
    assert!(seen_acts.lock().unwrap().is_empty());

    // 4) Switch from observed benign app A to another benign app B fails closed with foreground_changed.
    *live_bundle.lock().unwrap() = Some("com.example.shop".to_owned());
    assert_eq!(
        adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    *live_bundle.lock().unwrap() = Some("com.example.notes".to_owned());
    let switched_res = adapter
        .act(
            target.clone(),
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(switched_res.verdict, CommandVerdict::Refused);
    assert_eq!(
        switched_res.error_code.as_deref(),
        Some("foreground_changed")
    );
    assert!(switched_res.nothing_sent);
    assert!(seen_acts.lock().unwrap().is_empty());

    // 5) Stable benign app succeeds and passes expectedForegroundBundle to the sidecar.
    assert_eq!(
        adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    let ok_res = adapter
        .act(
            target,
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(ok_res.verdict, CommandVerdict::Confirmed);
    let sent = seen_acts.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, "act");
    assert_eq!(
        sent[0].1["expectedForegroundBundle"],
        json!("com.example.notes")
    );

    task.abort();
}
