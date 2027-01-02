use std::sync::{Arc, Mutex};

use base64::Engine as _;
use goat2_contracts::screen_relay::{ScreenRelayValue, ScreenTabOutcome, ScreenTabRequest};
use goat2_contracts::{EngineConfig, ModelSelection, RunId, RuntimeMode, ThreadKind};
use image::{GrayImage, ImageFormat, Luma};
use qrcode::QrCode;
use serde_json::json;

use crate::api::Caller;
use crate::control::tests::secret_fetch::{person_run, vault_call};
use crate::control::tests::{err_parts, ok_val};
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::screen::relay::fake::FakeDesktop;
use crate::secrets::{ManagedSecretsVault, system_clock};
use crate::stall::StallRecorder;
use crate::store::{LaneAStore, ThreadStore};

fn render_qr_png(payload: &str) -> Vec<u8> {
    let code = QrCode::new(payload.as_bytes()).unwrap();
    let modules = code.width();
    let quiet = 4usize;
    let scale = 6usize;
    let dim = (modules + quiet * 2) * scale;
    let mut img = GrayImage::from_pixel(dim as u32, dim as u32, Luma([255u8]));
    for y in 0..modules {
        for x in 0..modules {
            if code[(x, y)] == qrcode::Color::Dark {
                for dy in 0..scale {
                    for dx in 0..scale {
                        img.put_pixel(
                            ((x + quiet) * scale + dx) as u32,
                            ((y + quiet) * scale + dy) as u32,
                            Luma([0u8]),
                        );
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), ImageFormat::Png)
        .unwrap();
    out
}

#[tokio::test]
async fn agent_vault_update_enforces_bound_site_immutability_zk_generation_rollback_and_custom_fields()
 {
    let (host, _dir, _person, caller) = person_run(RuntimeMode::FullAccess).await;

    // 1. Zero-knowledge login creation with generated password and generated PIN custom field.
    let created = ok_val(
        vault_call(
            &host,
            &caller,
            "secret.create",
            json!({
                "name": "Example Account",
                "kind": "login",
                "site": "https://login.example.com",
                "username": "alice@example.com",
                "generate": {
                    "password_rules": "minlength: 16; maxlength: 24; required: upper; required: lower; required: digit;",
                    "length": 20
                },
                "customFields": [
                    { "label": "PIN", "generate": { "length": 6, "include": ["digit"] } }
                ],
                "clientRequestId": "zk-create-1"
            }),
        )
        .await,
    );
    assert_eq!(created["status"], "created");
    assert_eq!(created["generated"], true);
    assert_eq!(created["generatedLength"], 20);
    assert_eq!(created["customFieldLabels"], json!(["PIN"]));
    let item_id = created["id"].as_str().unwrap().to_owned();

    // 2. Bound-site immutability: reject any attempt to add, remove, or modify origins/urls/site/domain.
    for (label, bad_patch) in [
        (
            "origins",
            json!({"id": &item_id, "origins": ["https://evil.example"], "generate": {"length": 18}, "clientRequestId": "imm-1"}),
        ),
        (
            "urls",
            json!({"id": &item_id, "urls": [], "generate": {"length": 18}, "clientRequestId": "imm-2"}),
        ),
        (
            "site",
            json!({"id": &item_id, "site": "https://other.example", "generate": {"length": 18}, "clientRequestId": "imm-3"}),
        ),
        (
            "domain",
            json!({"id": &item_id, "domain": null, "generate": {"length": 18}, "clientRequestId": "imm-4"}),
        ),
    ] {
        let res = vault_call(&host, &caller, "secret.update", bad_patch).await;
        assert_eq!(err_parts(res).1, "site_binding_immutable", "{label}");
    }

    // 3. Rotate password via declarative generate (zero plaintext in reply).
    let rotated = ok_val(
        vault_call(
            &host,
            &caller,
            "secret.update",
            json!({
                "id": &item_id,
                "generate": { "length": 24, "symbols": "!@#" },
                "clientRequestId": "zk-rot-1"
            }),
        )
        .await,
    );
    assert_eq!(rotated["status"], "rotated");
    assert_eq!(rotated["generated"], true);
    assert_eq!(rotated["generatedLength"], 24);
    assert_eq!(rotated["hasPreviousPassword"], true);

    // 4. Prepare agent-safe fills for `previous-password` and custom secondary field `PIN`.
    let prev_ref = ok_val(
        vault_call(
            &host,
            &caller,
            "secret.prepare_fill",
            json!({
                "id": &item_id,
                "origin": "https://login.example.com",
                "field": "previous-password",
                "clientRequestId": "fill-prev-1"
            }),
        )
        .await,
    );
    assert!(
        prev_ref["secretRef"]
            .as_str()
            .unwrap()
            .starts_with("secret-ref:")
    );
    assert_eq!(prev_ref["field"], "previous-password");

    let pin_ref = ok_val(
        vault_call(
            &host,
            &caller,
            "secret.prepare_fill",
            json!({
                "id": &item_id,
                "origin": "https://login.example.com",
                "field": "custom:PIN",
                "clientRequestId": "fill-pin-1"
            }),
        )
        .await,
    );
    assert!(
        pin_ref["secretRef"]
            .as_str()
            .unwrap()
            .starts_with("secret-ref:")
    );
    assert_eq!(pin_ref["field"], "custom:PIN");

    // Wrong origin is refused.
    let bad_origin = vault_call(
        &host,
        &caller,
        "secret.prepare_fill",
        json!({
            "id": &item_id,
            "origin": "https://attacker.example",
            "field": "previous-password",
            "clientRequestId": "fill-bad-1"
        }),
    )
    .await;
    assert_eq!(err_parts(bad_origin).1, "site_mismatch");

    // 5. Roll back to previous password cleanly.
    let restored = ok_val(
        vault_call(
            &host,
            &caller,
            "secret.restore_previous_password",
            json!({
                "id": &item_id,
                "clientRequestId": "restore-1"
            }),
        )
        .await,
    );
    assert_eq!(restored["status"], "restored");
    assert_eq!(restored["hasPreviousPassword"], true);
}

#[tokio::test]
async fn viewport_qr_totp_enrollment_seals_without_exposing_seed_and_requires_replace() {
    let seed1 = "JBSWY3DPEHPK3PXP";
    let seed2 = "GEZDGNBVGY3TQOJQ";
    let qr1 = base64::engine::general_purpose::STANDARD.encode(render_qr_png(&format!(
        "otpauth://totp/Acme:alice?secret={seed1}&algorithm=SHA1&digits=6&period=30"
    )));
    let qr2 = base64::engine::general_purpose::STANDARD.encode(render_qr_png(&format!(
        "otpauth://totp/Acme:alice?secret={seed2}&algorithm=SHA256&digits=8&period=60"
    )));
    let tab_url = Arc::new(Mutex::new("https://acme.example/settings/2fa".to_owned()));
    let tab_png = Arc::new(Mutex::new(qr1));

    let dir = tempfile::tempdir().unwrap();
    let host_dir = dir.path().join("host-data");
    std::fs::create_dir_all(&host_dir).unwrap();
    let store: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(&host_dir).unwrap().0);
    let opts = HostOptions::new(
        host_dir.clone(),
        1,
        "tok".into(),
        dir.path().display().to_string(),
    );
    let fake = Arc::new(FakeEngine::new(FakeScript::default()));
    let stall = StallRecorder::open(&host_dir).unwrap();
    let host = Host::open(opts, store, fake, stall).unwrap();
    host.screen_state().screen_relay().serve_for_tests();

    let url_cb = Arc::clone(&tab_url);
    let png_cb = Arc::clone(&tab_png);
    let _desktop = FakeDesktop::attach(host.screen_state().screen_relay(), move |req| match req {
        ScreenTabRequest::ListTabs {} => Some(ScreenTabOutcome::Ok {
            tab_ref: None,
            value: ScreenRelayValue::new(json!({
                "tabs": [{ "tabId": "tab-1", "generation": 1 }]
            })),
            truncated: false,
            receipt: None,
        }),
        ScreenTabRequest::Status { .. } => {
            let url = url_cb.lock().unwrap().clone();
            Some(ScreenTabOutcome::Ok {
                tab_ref: None,
                value: ScreenRelayValue::new(json!({ "url": url })),
                truncated: false,
                receipt: None,
            })
        }
        ScreenTabRequest::Screenshot { .. } => {
            let b64 = png_cb.lock().unwrap().clone();
            Some(ScreenTabOutcome::Ok {
                tab_ref: None,
                value: ScreenRelayValue::new(json!({ "mimeType": "image/png", "base64": b64 })),
                truncated: false,
                receipt: None,
            })
        }
        _ => None,
    });

    let card = crate::core::commands::create_thread(
        &host,
        None,
        crate::core::commands::NewThread {
            project_id: None,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "qr-totp-thread".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: EngineConfig {
                additional_workspace_roots: None,
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-5.3-codex".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::FullAccess,
                cwd: dir.path().display().to_string(),
                interaction_mode: None,
            },
            bot_work_kind: None,
        },
    )
    .unwrap();
    let run_id = RunId::new("run-qr-totp-1");
    host.runtime_update(&card.id, |rt| {
        rt.kind = Some(ThreadKind::User);
        rt.active_run = Some(run_id.clone());
        rt.session_alive = true;
        rt.process_generation = 1;
    });
    let caller = Caller {
        thread_id: card.id,
        run_id,
        kind: ThreadKind::User,
        process_generation: 1,
    };

    let created = ok_val(
        vault_call(
            &host,
            &caller,
            "secret.create",
            json!({
                "name": "Acme",
                "kind": "login",
                "site": "https://acme.example",
                "username": "alice",
                "generate": { "length": 20 },
                "clientRequestId": "totp-login-1"
            }),
        )
        .await,
    );
    let item_id = created["id"].as_str().unwrap().to_owned();

    // First enrollment succeeds and never echoes the QR image or base32 seed.
    let enrolled = ok_val(
        vault_call(
            &host,
            &caller,
            "secret.enroll_totp",
            json!({
                "tabId": "tab-1",
                "id": &item_id,
                "clientRequestId": "enroll-1"
            }),
        )
        .await,
    );
    let rendered = enrolled.to_string();
    assert!(!rendered.contains(seed1));
    assert!(!rendered.contains("otpauth://"));
    assert_eq!(enrolled["status"], "enrolled");
    assert_eq!(enrolled["hasTotp"], true);
    assert_eq!(enrolled["replaced"], false);
    assert_eq!(enrolled["digits"], 6);

    // Second enrollment without replace: true is refused.
    *tab_png.lock().unwrap() = qr2;
    let conflict = vault_call(
        &host,
        &caller,
        "secret.enroll_totp",
        json!({
            "tabId": "tab-1",
            "id": &item_id,
            "clientRequestId": "enroll-2"
        }),
    )
    .await;
    assert_eq!(err_parts(conflict).1, "totp_already_configured");

    // Wrong tab origin is refused even with replace: true.
    *tab_url.lock().unwrap() = "https://evil.example/fake-qr".to_owned();
    let wrong_site = vault_call(
        &host,
        &caller,
        "secret.enroll_totp",
        json!({
            "tabId": "tab-1",
            "id": &item_id,
            "replace": true,
            "clientRequestId": "enroll-wrong-site"
        }),
    )
    .await;
    assert_eq!(err_parts(wrong_site).1, "site_mismatch");

    // Back on matching site with replace: true overwrites TOTP cleanly.
    *tab_url.lock().unwrap() = "https://acme.example/settings/2fa".to_owned();
    let replaced = ok_val(
        vault_call(
            &host,
            &caller,
            "secret.enroll_totp",
            json!({
                "tabId": "tab-1",
                "id": &item_id,
                "replace": true,
                "clientRequestId": "enroll-3"
            }),
        )
        .await,
    );
    let rendered2 = replaced.to_string();
    assert!(!rendered2.contains(seed2));
    assert!(!rendered2.contains("otpauth://"));
    assert_eq!(replaced["status"], "replaced");
    assert_eq!(replaced["replaced"], true);
    assert_eq!(replaced["digits"], 8);

    // Confirm vault generates an 8-digit TOTP code for the enrolled login.
    let vault =
        ManagedSecretsVault::open(host.options().data_dir.join("secrets"), system_clock()).unwrap();
    let (code, _) = vault.current_code(&item_id).unwrap();
    assert_eq!(code.as_str().len(), 8);
}
