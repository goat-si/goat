use super::fake::FakeApp;
use super::*;
use serde_json::json;
use std::collections::BTreeSet;
use std::time::Duration;

fn ctx(call_id: u64) -> AppCallCtx {
    AppCallCtx {
        binding_hints: crate::screen::ScreenBindingHints::default(),
        thread: ThreadId::new("t"),
        run_id: RunId::new("r"),
        turn_id: "turn".into(),
        cell_id: "cell".into(),
        call_id,
        binding: Some(AppBinding {
            pid: 42,
            window_id: 7,
        }),
        target_ref: None,
        limits: AppLimits::default(),
        secret_requests: None,
        deadline: tokio::time::Instant::now() + Duration::from_secs(5),
    }
}

/// Every app method the prelude exports has a variant, every variant is exported, and every
/// other exported method is a known tab method, so a new prelude method fails here.
#[test]
fn methods_match_the_prelude_export_list() {
    let prelude = include_str!("../../../../goat2-screen-cell/src/prelude.js");
    let start = prelude
        .find("...Object.fromEntries([")
        .expect("prelude export list");
    let end = start + prelude[start..].find("].map(").expect("end of export list");
    let exported: BTreeSet<&str> = prelude[start..end].split('\'').skip(1).step_by(2).collect();
    // phone_fill_login is checked on the host but has no phone method in the prelude yet.
    let host_only_pending_prelude = ["phone_fill_login"];
    for method in AppMethod::ALL {
        assert!(
            exported.contains(method.wire_name())
                || host_only_pending_prelude.contains(&method.wire_name()),
            "{method:?} not exported"
        );
        let json = serde_json::to_value(method).unwrap();
        assert_eq!(json, json!(method.wire_name()));
        assert_eq!(serde_json::from_value::<AppMethod>(json).unwrap(), method);
        assert_eq!(AppMethod::from_wire(method.wire_name()), Some(method));
    }
    let tab_only = [
        "list_tabs",
        "select_tab",
        "open_tab",
        "claim_tab",
        "claim_external_tab",
        "keep_tab",
        "navigate_tab",
        "reload_tab",
        "back_tab",
        "forward_tab",
        "close_tab",
        "observe",
        "tab_status",
        "read_page",
        "select",
        "fetch_tab",
        "tab_logs",
        "tab_evaluate",
        "tab_dialog",
        "tab_paste",
        "tab_upload",
        "tab_fill_secret",
        "tab_fill_login",
        "tab_fill_card",
        "tab_fill_one_time_code",
        "tab_emulate",
        "tab_network",
        "tab_ws_frames",
        "tab_analyze",
        "tab_wait_for_function",
        "tab_dom_settle",
        "tab_pdf",
        "tab_export_har",
        "tab_route",
        "tab_unroute",
        "tab_clear_storage",
        "tab_batch",
        "read_site_note",
        "write_site_note",
    ];
    for name in &exported {
        assert!(
            !host_only_pending_prelude.contains(name),
            "{name} is now exported in prelude.js; remove it from host_only_pending_prelude"
        );
        assert!(
            AppMethod::from_wire(name).is_some()
                || crate::screen::phone_port::PhoneMethod::from_wire(name).is_some()
                || tab_only.contains(name),
            "prelude exports {name}, which is neither an AppMethod, PhoneMethod, nor a known tab method"
        );
    }
    assert_eq!(
        exported.len() + host_only_pending_prelude.len(),
        AppMethod::ALL.len() + tab_only.len() + crate::screen::phone_port::PhoneMethod::ALL.len()
    );
}

#[test]
fn binding_serializes_as_the_cell_sees_it() {
    assert_eq!(
        serde_json::to_value(AppBinding {
            pid: 42,
            window_id: 7
        })
        .unwrap(),
        json!({"pid": 42, "windowId": 7})
    );
}

#[test]
fn only_not_sent_is_nothing_sent() {
    for (effect, nothing_sent) in [
        (Effect::NotSent, true),
        (Effect::Started, false),
        (Effect::Unknown, false),
    ] {
        assert_eq!(AppError::new("x", "m", effect).nothing_sent(), nothing_sent);
        assert_eq!(effect.may_have_landed(), !nothing_sent);
    }
}

#[tokio::test]
async fn fake_app_answers_each_effect_and_not_ready() {
    let app = FakeApp::new();
    let thread = ThreadId::new("t");
    assert_eq!(app.readiness(&thread).await, AppReadiness::Ready);

    app.reply(AppMethod::Click, json!({"ok": true}), Effect::Started);
    app.fail(AppMethod::Click, "app_busy", Effect::NotSent);
    app.fail(AppMethod::Click, "lost", Effect::Unknown);
    app.fail(AppMethod::Click, "half", Effect::Started);
    let ok = app.call(ctx(1), AppMethod::Click, json!({})).await.unwrap();
    assert_eq!(ok.effect, Effect::Started);
    assert!(
        app.call(ctx(2), AppMethod::Click, json!({}))
            .await
            .unwrap_err()
            .nothing_sent()
    );
    let unknown = app
        .call(ctx(3), AppMethod::Click, json!({}))
        .await
        .unwrap_err();
    assert_eq!(unknown.effect(), Effect::Unknown);
    assert!(!unknown.nothing_sent());
    assert!(
        !app.call(ctx(4), AppMethod::Click, json!({}))
            .await
            .unwrap_err()
            .nothing_sent()
    );

    let read = app
        .call(ctx(5), AppMethod::ListApps, json!({}))
        .await
        .unwrap();
    assert_eq!(read.effect, Effect::NotSent);
    let args = json!({"text": "x", "baseObservationId": "obs-1", "delivery": "background"});
    let input = app
        .call(ctx(6), AppMethod::TypeText, args.clone())
        .await
        .unwrap();
    assert_eq!(input.effect, Effect::Started);
    let calls = app.calls();
    assert_eq!(calls.len(), 6);
    assert_eq!(calls[5].args, args, "args reach the engine untouched");
    assert_eq!(
        calls[5].ctx.binding,
        Some(AppBinding {
            pid: 42,
            window_id: 7
        })
    );

    app.set_not_ready("computer_use_permission_missing", "Grant Accessibility");
    assert!(matches!(
        app.readiness(&thread).await,
        AppReadiness::NotReady { .. }
    ));
    let error = app
        .call(ctx(7), AppMethod::Click, json!({}))
        .await
        .unwrap_err();
    assert_eq!(error.code(), "computer_use_permission_missing");
    assert!(error.nothing_sent());
    assert_eq!(error.next_step(), Some("Grant Accessibility"));
    assert_eq!(
        app.calls().len(),
        6,
        "a not-ready call never reaches the app"
    );
    app.set_ready();
    assert_eq!(app.readiness(&thread).await, AppReadiness::Ready);
}

#[test]
fn safe_refusal_code_rejects_pii_and_non_token_strings() {
    for valid in [
        "future_unknown_code_xyz",
        "window_not_key",
        "a1",
        "x_0_9_z",
        &"a".repeat(64),
    ] {
        let parsed = SafeRefusalCode::parse(valid).expect("valid token");
        assert_eq!(parsed.as_str(), valid);
        assert_eq!(SafeRefusalCode::parse_or_unknown(valid).as_str(), valid);
    }
    for invalid in [
        "",
        "a",
        &"a".repeat(65),
        "my secret password",
        "KakaoTalk - 홍길동",
        "비밀번호",
        "MySecretCode",
        "POINTER_BUSY",
        "1leading_digit",
        "_leading_underscore",
        "has-hyphen",
        "has.dot",
        "has:colon",
        "has/slash",
        "line1\nline2",
        "tab\tchar",
    ] {
        assert_eq!(
            SafeRefusalCode::parse(invalid),
            None,
            "must reject PII/invalid token: {invalid:?}"
        );
        assert_eq!(
            SafeRefusalCode::parse_or_unknown(invalid).as_str(),
            SafeRefusalCode::UNKNOWN,
            "must normalize invalid token to driver_refused_unknown: {invalid:?}"
        );
    }
}

/// #5726: OS Permissions takes a `screen.app()` snapshot's message only when it says why the app engine is unavailable,
/// never when it only says the permission check is still pending.
#[test]
fn the_settings_diagnostic_never_repeats_a_pending_permission_check() {
    let not_ready = |code, next_step| {
        AppAvailabilityDiagnostic::from_readiness(&AppReadiness::NotReady { code, next_step })
    };
    let pending = not_ready(
        "computer_use_permission_pending",
        "Computer use permissions are still being checked.",
    );
    assert_eq!(pending.reason, AppAvailabilityReason::PermissionMissing);
    assert_eq!(pending.settings_diagnostic(), None);
    for (code, step) in [
        (
            "computer_use_permission_missing",
            "Grant Accessibility to GOAT 2 Computer Use.",
        ),
        (
            "computer_use_emergency_stopped",
            "Resume computer use first.",
        ),
        ("computer_use_helper_unreachable", "Quit and reopen GOAT 2."),
    ] {
        assert_eq!(
            not_ready(code, step).settings_diagnostic().as_deref(),
            Some(step),
            "{code}"
        );
    }
    assert_eq!(
        AppAvailabilityDiagnostic::from_readiness(&AppReadiness::Ready).settings_diagnostic(),
        None
    );
    assert_eq!(
        not_ready("computer_use_permission_missing", "").settings_diagnostic(),
        None
    );
}
