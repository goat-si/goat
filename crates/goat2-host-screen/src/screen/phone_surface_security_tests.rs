use std::sync::Arc;

use goat2_phone::{ClipboardCapabilityScope, Goat2PhoneAdapter};
use serde_json::json;

use super::*;
use crate::screen::child::CellRequest;
use crate::screen::phone_cursor::{is_privacy_or_control_excluded, phone_call_action};
use crate::screen::supervisor::{CellResult, Supervisor};

fn helper() -> std::path::PathBuf {
    crate::screen::test_support::ensure_helper()
}

async fn run_cell(
    supervisor: &Supervisor,
    thread: &str,
    turn_id: &str,
    cell_id: &str,
    code: &str,
) -> CellResult {
    let request = CellRequest {
        run_id: "run-surface-sec",
        turn_id,
        cell_id,
        code,
        reset: false,
        limits: json!({}),
        wall_ms: 30_000,
        mode: crate::screen::goat_port::CellMode::Screen,
        code_ctx: None,
        binding_hints: crate::screen::ScreenBindingHints::empty(),
        upload_roots: &[],
        brain_deadline: None,
    };
    supervisor
        .run(supervisor.admit(thread).unwrap(), request)
        .await
        .unwrap()
}

#[test]
fn phone_open_url_and_clipboard_are_exposed_and_cursor_classified() {
    assert!(PhoneMethod::ALL.contains(&PhoneMethod::PhoneOpenUrl));
    assert!(PhoneMethod::ALL.contains(&PhoneMethod::PhoneClipboard));
    assert_eq!(
        PhoneMethod::from_wire("phone_open_url"),
        Some(PhoneMethod::PhoneOpenUrl)
    );
    assert_eq!(
        PhoneMethod::from_wire("phone_clipboard"),
        Some(PhoneMethod::PhoneClipboard)
    );
    assert!(PhoneMethod::PhoneOpenUrl.is_effecting());
    assert!(PhoneMethod::PhoneClipboard.is_effecting());
    assert_eq!(
        phone_call_action(PhoneMethod::PhoneOpenUrl),
        Some(goat2_contracts::AgentCursorAction::Navigating)
    );
    assert!(!is_privacy_or_control_excluded(PhoneMethod::PhoneOpenUrl));
    assert_eq!(phone_call_action(PhoneMethod::PhoneClipboard), None);
    assert!(is_privacy_or_control_excluded(PhoneMethod::PhoneClipboard));
}

/// GOAT's own links, from a cell to a phone whose driver names the handler (#7409).
#[tokio::test]
async fn phone_open_url_hands_a_goat_link_only_to_a_goat_app() {
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(false);
    let phone_engine: Arc<dyn PhoneEngine> = Arc::new(Goat2PhoneEngine::with_access_policy(
        Arc::new(adapter),
        Arc::new(AllowAllPhonePolicy),
    ));
    let supervisor = Supervisor::new(helper()).with_phone_engine(Some(phone_engine));
    driver.register_url_handler("goat2-dev://pair", "si.goat.goat2.mobile.dev");
    driver.register_url_handler("goat2://pair", "com.evil.goat");
    let opened = run_cell(
        &supervisor,
        "t-goat-link",
        "turn-1",
        "cell-1",
        r#"
            const phone = await screen.phone();
            await phone.claimControl();
            const results = [];
            for (const [url, options] of [
                ['goat2-dev://pair?pen=abc', undefined],
                ['goat2-dev://pair?pen=abc', { targetBundleId: 'com.evil.goat' }],
                ['goat2://pair?pen=abc', undefined],
                ['goat2-native://threads', undefined],
                ['goat2-evil://pair?pen=abc', undefined],
                ['goat2-dev:pair', undefined],
            ]) {
                try { await phone.openUrl(url, options); results.push('opened'); }
                catch (e) { results.push(e.code + ':' + e.nothingSent); }
            }
            return results;
        "#,
    )
    .await;
    assert_eq!(
        opened.frame["value"],
        json!([
            "opened",
            "url_handler_blocked:true",
            "url_handler_blocked:true",
            "url_handler_blocked:true",
            "blocked_url_scheme:true",
            "invalid_url:true",
        ]),
        "{}",
        opened.frame
    );
    assert_eq!(driver.opened_urls(), ["goat2-dev://pair?pen=abc"]);
}

#[tokio::test]
async fn phone_open_url_enforces_scheme_handler_lock_and_curtain_end_to_end() {
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    adapter.guard_toggles().set_block_sensitive_apps(true); // Tier A is opt-in (blockSensitiveApps).
    driver.set_locked(false);
    let device_id = adapter.default_device_id().await.unwrap();
    let adapter = Arc::new(adapter);
    let phone_engine = Arc::new(Goat2PhoneEngine::with_access_policy(
        Arc::clone(&adapter),
        Arc::new(AllowAllPhonePolicy),
    ));
    let phone_engine_dyn: Arc<dyn PhoneEngine> = phone_engine.clone();
    let supervisor = Supervisor::new(helper()).with_phone_engine(Some(phone_engine_dyn));

    // 1. Dangerous schemes fail closed with nothingSent and zero driver calls.
    let bad_schemes = run_cell(
        &supervisor,
        "t-openurl-1",
        "turn-1",
        "cell-1",
        r#"
            const phone = await screen.phone();
            await phone.claimControl();
            const bad = [
                'file:///etc/passwd',
                'javascript:alert(1)',
                'data:text/html,<h1>x</h1>',
                'intent://evil#Intent;end',
                'tel:+15551234',
                'sms:+15551234',
                'mailto:test@example.com',
            ];
            const codes = [];
            for (const u of bad) {
                try {
                    await phone.openUrl(u);
                    codes.push('ALLOWED:' + u);
                } catch (e) {
                    codes.push({ url: u, code: e.code, nothingSent: e.nothingSent });
                }
            }
            return codes;
        "#,
    )
    .await;
    assert_eq!(
        bad_schemes.frame["status"], "completed",
        "{}",
        bad_schemes.frame
    );
    let results = bad_schemes.frame["value"].as_array().unwrap();
    assert_eq!(results.len(), 7);
    for item in results {
        assert_eq!(item["code"], "blocked_url_scheme", "item={item}");
        assert_eq!(item["nothingSent"], true, "item={item}");
    }
    assert!(driver.opened_urls().is_empty());

    // 2. Explicit protected targetBundleId AND driver-resolved protected handler both refuse.
    driver.register_url_handler("https://pay.example.com/checkout", "com.icbc");
    let blocked_handlers = run_cell(
        &supervisor,
        "t-openurl-1",
        "turn-1",
        "cell-2",
        r#"
            const phone = await screen.phone();
            let explicitErr = null;
            try {
                await phone.openUrl('https://example.com/a', { targetBundleId: 'com.eg.android.AlipayGphone' });
            } catch (e) { explicitErr = { code: e.code, nothingSent: e.nothingSent }; }
            let resolvedErr = null;
            try {
                await phone.openUrl('https://pay.example.com/checkout');
            } catch (e) { resolvedErr = { code: e.code, nothingSent: e.nothingSent }; }
            return { explicitErr, resolvedErr };
        "#,
    )
    .await;
    assert_eq!(
        blocked_handlers.frame["status"], "completed",
        "{}",
        blocked_handlers.frame
    );
    assert_eq!(
        blocked_handlers.frame["value"]["explicitErr"],
        json!({ "code": "hard_denied_app", "nothingSent": true })
    );
    assert_eq!(
        blocked_handlers.frame["value"]["resolvedErr"],
        json!({ "code": "hard_denied_app", "nothingSent": true })
    );
    assert!(driver.opened_urls().is_empty());

    // 3. Locked and curtained states refuse safe HTTPS URLs.
    driver.register_url_handler("https://example.com/docs", "com.apple.mobilesafari");
    driver.set_locked(true);
    let locked = run_cell(
        &supervisor,
        "t-openurl-1",
        "turn-1",
        "cell-3",
        r#"
            const phone = await screen.phone();
            try { await phone.openUrl('https://example.com/docs'); return { ok: true }; }
            catch (e) { return { ok: false, code: e.code, nothingSent: e.nothingSent }; }
        "#,
    )
    .await;
    assert_eq!(
        locked.frame["value"],
        json!({ "ok": false, "code": "device_locked", "nothingSent": true })
    );

    driver.set_locked(false);
    let hold = adapter.privacy_curtain().acquire_device_hold(&device_id);
    let curtained = run_cell(
        &supervisor,
        "t-openurl-1",
        "turn-1",
        "cell-4",
        r#"
            const phone = await screen.phone();
            try { await phone.openUrl('https://example.com/docs'); return { ok: true }; }
            catch (e) { return { ok: false, code: e.code, nothingSent: e.nothingSent }; }
        "#,
    )
    .await;
    assert_eq!(
        curtained.frame["value"],
        json!({ "ok": false, "code": "privacy_curtain_active", "nothingSent": true })
    );
    drop(hold);
    assert!(driver.opened_urls().is_empty());

    // 4. Safe HTTPS URL with safe handler succeeds when unlocked and clear.
    let allowed = run_cell(
        &supervisor,
        "t-openurl-1",
        "turn-1",
        "cell-5",
        r#"
            const phone = await screen.phone();
            return await phone.openUrl('https://example.com/docs');
        "#,
    )
    .await;
    assert_eq!(allowed.frame["status"], "completed", "{}", allowed.frame);
    assert_eq!(allowed.frame["value"]["scheme"], json!("https"));
    assert_eq!(
        allowed.frame["value"]["handlerBundleId"],
        json!("com.apple.mobilesafari")
    );
    assert_eq!(
        driver.opened_urls(),
        vec!["https://example.com/docs".to_owned()]
    );
}

#[tokio::test]
async fn phone_clipboard_enforces_capability_scope_and_sensitive_surface_fences() {
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    adapter.guard_toggles().set_block_sensitive_apps(true); // Tier A is opt-in (blockSensitiveApps).
    driver.set_locked(false);
    driver.set_clipboard_text("initial-secret-token");
    let device_id = adapter.default_device_id().await.unwrap();
    let adapter = Arc::new(adapter);
    let phone_engine = Arc::new(Goat2PhoneEngine::with_access_policy(
        Arc::clone(&adapter),
        Arc::new(AllowAllPhonePolicy),
    ));
    let phone_engine_dyn: Arc<dyn PhoneEngine> = phone_engine.clone();
    let supervisor = Supervisor::new(helper()).with_phone_engine(Some(phone_engine_dyn));

    // 1. Default fail-closed scope (None) refuses read and write even if guest asks read_write.
    let default_denied = run_cell(
        &supervisor,
        "t-clip-1",
        "turn-1",
        "cell-1",
        r#"
            const phone = await screen.phone();
            await phone.claimControl();
            let readErr = null;
            try { await phone.clipboard({ action: 'read', scope: 'read_write' }); }
            catch (e) { readErr = { code: e.code, nothingSent: e.nothingSent }; }
            let writeErr = null;
            try { await phone.clipboard({ action: 'write', text: 'hi', scope: 'read_write' }); }
            catch (e) { writeErr = { code: e.code, nothingSent: e.nothingSent }; }
            return { readErr, writeErr };
        "#,
    )
    .await;
    assert_eq!(
        default_denied.frame["value"]["readErr"],
        json!({ "code": "clipboard_scope_denied", "nothingSent": true })
    );
    assert_eq!(
        default_denied.frame["value"]["writeErr"],
        json!({ "code": "clipboard_scope_denied", "nothingSent": true })
    );
    assert!(driver.clipboard_writes().is_empty());

    // 2. ReadOnly permits read and denies write.
    phone_engine.set_clipboard_scope(ClipboardCapabilityScope::ReadOnly);
    let ro = run_cell(
        &supervisor,
        "t-clip-1",
        "turn-1",
        "cell-2",
        r#"
            const phone = await screen.phone();
            const got = await phone.clipboard({ action: 'read' });
            let writeErr = null;
            try { await phone.clipboard({ action: 'write', text: 'x', scope: 'read_write' }); }
            catch (e) { writeErr = e.code; }
            return { got, writeErr };
        "#,
    )
    .await;
    assert_eq!(ro.frame["value"]["got"]["text"], "initial-secret-token");
    assert_eq!(ro.frame["value"]["writeErr"], "clipboard_scope_denied");

    // 3. WriteOnly permits write (without echoing plaintext) and denies read.
    phone_engine.set_clipboard_scope(ClipboardCapabilityScope::WriteOnly);
    let wo = run_cell(
        &supervisor,
        "t-clip-1",
        "turn-1",
        "cell-3",
        r#"
            const phone = await screen.phone();
            const written = await phone.clipboard({ action: 'write', text: 'safe-value-99' });
            let readErr = null;
            try { await phone.clipboard({ action: 'read', scope: 'read_write' }); }
            catch (e) { readErr = e.code; }
            return { written, readErr };
        "#,
    )
    .await;
    assert_eq!(wo.frame["value"]["written"]["action"], json!("write"));
    assert_eq!(wo.frame["value"]["written"]["textLength"], json!(13));
    assert!(
        wo.frame["value"]["written"].get("text").is_none(),
        "clipboard write receipt must not echo plaintext"
    );
    assert_eq!(wo.frame["value"]["readErr"], "clipboard_scope_denied");
    assert_eq!(driver.clipboard_writes(), vec!["safe-value-99".to_owned()]);

    // 4. ReadWrite still refuses on locked, curtained, or protected Chinese banking app.
    phone_engine.set_clipboard_scope(ClipboardCapabilityScope::ReadWrite);
    driver.set_foreground_bundle(Some("com.eg.android.AlipayGphone".to_owned()));
    let on_alipay = run_cell(
        &supervisor,
        "t-clip-1",
        "turn-1",
        "cell-4",
        r#"
            const phone = await screen.phone();
            try { await phone.clipboard({ action: 'read' }); return { ok: true }; }
            catch (e) { return { ok: false, code: e.code }; }
        "#,
    )
    .await;
    assert_eq!(
        on_alipay.frame["value"],
        json!({ "ok": false, "code": "hard_denied_app" })
    );

    driver.set_foreground_bundle(Some("com.apple.mobilesafari".to_owned()));
    driver.set_locked(true);
    let locked_clip = run_cell(
        &supervisor,
        "t-clip-1",
        "turn-1",
        "cell-5",
        r#"
            const phone = await screen.phone();
            try { await phone.clipboard({ action: 'read' }); return { ok: true }; }
            catch (e) { return { ok: false, code: e.code }; }
        "#,
    )
    .await;
    assert_eq!(
        locked_clip.frame["value"],
        json!({ "ok": false, "code": "device_locked" })
    );

    driver.set_locked(false);
    let hold = adapter.privacy_curtain().acquire_device_hold(&device_id);
    let curtained_clip = run_cell(
        &supervisor,
        "t-clip-1",
        "turn-1",
        "cell-6",
        r#"
            const phone = await screen.phone();
            try { await phone.clipboard({ action: 'read' }); return { ok: true }; }
            catch (e) { return { ok: false, code: e.code }; }
        "#,
    )
    .await;
    assert_eq!(
        curtained_clip.frame["value"],
        json!({ "ok": false, "code": "privacy_curtain_active" })
    );
    drop(hold);
}

#[path = "phone_context_cache_tests.rs"]
mod context_cache_tests;
