use super::*;
use crate::screen::login_handoff_guard::{
    LoginHandoffGuardInput, RECENT_FILL_LOGIN_WINDOW_MS, SAVED_LOGIN_HANDOFF_BLOCKED_CODE,
    entries_have_matching_saved_login, evaluate_login_handoff_guard,
    has_recent_fill_login_attempt_at, record_fill_login_attempt_at,
};
use goat2_contracts::{
    ManagedSecretEntry, SecretScope, SecretSourceKind, VaultItemKind, VaultItemMetadataSummary,
};

fn saved(domain: Option<&str>, kind: Option<VaultItemKind>) -> ManagedSecretEntry {
    ManagedSecretEntry {
        id: "sec_1".to_owned(),
        name: "Saved".to_owned(),
        scope: SecretScope::Global,
        domain: domain.map(str::to_owned),
        project_title: None,
        description: None,
        source: SecretSourceKind::LocalVault,
        provider_hint: None,
        created_at: "2026-12-19T00:00:00Z".to_owned(),
        rotated_at: None,
        last_used_at: None,
        allow_cross_machine_auto_transfer: false,
        vault: kind.map(|kind| VaultItemMetadataSummary {
            item_kind: Some(kind),
            ..Default::default()
        }),
    }
}

#[test]
fn classifies_sign_in_challenge_and_payment_pages() {
    use HumanOnlyPage::*;
    for (want, urls) in [
        (
            Some(SignIn),
            &[
                "https://accounts.google.com/v3/signin/identifier",
                "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
                "https://acme.okta.com/app/x/sso/saml",
                "https://github.com/login",
                "https://github.com/login/oauth/authorize?client_id=x",
                "https://sso.example.com/authorize?response_type=code&client_id=abc&redirect_uri=x",
                "https://idp.example.com/sso?SAMLRequest=abc",
                "https://fs.example.com/adfs/ls/?wa=wsignin1.0",
            ][..],
        ),
        (
            None,
            &[
                "https://github.com/example/repo",
                "https://example.com/search?response_type=list",
                "https://shop.example.com/?__cf_chl_rt_tk=abc",
                "https://www.google.com/recaptcha/admin",
                "https://www.google.com/search?q=sorry",
                "https://dashboard.hcaptcha.com/",
                "https://docs.stripe.com/payments",
                "https://developer.paypal.com/api/rest/",
                "https://auth0.com/docs/get-started",
                "https://developer.okta.com/docs/",
                "https://example.com/",
                "http://localhost:3000/login",
                "http://localhost:8080/realms/x/protocol/openid-connect/auth?response_type=code&client_id=dev",
                "http://192.168.1.10:8080/authorize?response_type=code&client_id=dev",
                "http://app.test/cdn-cgi/challenge-platform/h/b",
                "about:blank",
                "not a url",
            ][..],
        ),
        (
            Some(BotChallenge),
            &[
                "https://challenges.cloudflare.com/cdn-cgi/challenge-platform/h/b",
                "https://shop.example.com/cdn-cgi/challenge-platform/h/g/orchestrate",
                "https://www.google.com/sorry/index?continue=x",
                "https://www.google.com/recaptcha/api2/anchor?k=x",
                "https://newassets.hcaptcha.com/captcha/v1",
            ][..],
        ),
        (
            Some(Payment),
            &[
                "https://checkout.stripe.com/c/pay/cs_test",
                "https://www.paypal.com/checkoutnow",
            ][..],
        ),
    ] {
        for url in urls {
            assert_eq!(classify(url), want, "{url}");
        }
    }
}

#[test]
fn refuses_calls_that_act_on_the_page_and_annotates_replies() {
    use TabMethod::*;
    let idp = Some("https://accounts.google.com/v3/signin/identifier");
    for method in [
        Click,
        RightClick,
        TypeText,
        PressKey,
        SetValue,
        Select,
        Drag,
        Upload,
        Dialog,
        Evaluate,
        WaitForFunction,
        Route,
        ClearStorage,
    ] {
        let refusal = refusal(method, idp).expect("acting on a sign-in page is refused");
        assert_eq!(refusal["error"]["code"], "auth_wall", "{method:?}");
        assert_eq!(refusal["error"]["nothingSent"], true);
        assert_eq!(refusal["error"]["needsHuman"], true);
        assert!(
            needs_current_page(method, None),
            "{method:?} checks the current page first"
        );
    }
    for method in [
        Observe, Screenshot, Status, Navigate, Back, Close, WaitFor, ReadPage,
    ] {
        assert_eq!(refusal(method, idp), None, "{method:?} stays allowed");
        assert!(
            !needs_current_page(method, idp),
            "{method:?} needs no status first"
        );
    }
    let captcha = "https://challenges.cloudflare.com/cdn-cgi/challenge-platform/h/b";
    for method in [Hover, Scroll, SelectText, Emulate] {
        assert_eq!(refusal(method, idp), None, "{method:?} stays allowed");
        assert!(refusal(method, Some(captcha)).is_some(), "{method:?}");
        assert!(needs_current_page(method, None), "{method:?}");
    }
    assert_eq!(refusal(Observe, Some(captcha)), None);
    let vault = "https://vault.bitwarden.com/";
    assert!(needs_current_page(TabMethod::Observe, Some(vault)));
    let click = |url| refusal(TabMethod::Click, url);
    assert_eq!(click(Some("https://example.com/")), None);
    assert_eq!(click(None), None);
    let payment = click(Some("https://checkout.stripe.com/c/pay/x")).unwrap();
    assert_eq!(payment["error"]["code"], "read_only_origin");

    let note = |method, url: &str| {
        let mut reply = json!({"url": url, "challenge": false});
        annotate(method, &mut reply);
        assert!(method == TabMethod::Fetch || reply.get("challenge").is_none());
        reply["authWall"].take()
    };
    let wall = note(Observe, captcha);
    assert!(wall["kind"] == "bot_challenge" && wall["needsHuman"] == true);
    // A fetch reply names the resource, not the tab.
    assert!(note(TabMethod::Fetch, "https://accounts.google.com/").is_null());
    assert!(note(TabMethod::Observe, "https://example.com/").is_null());
}

#[test]
fn a_challenge_goes_to_the_person_with_the_lan_warning_whatever_the_page_address() {
    let challenge = "https://challenges.cloudflare.com/cdn-cgi/challenge-platform/h/b";
    let by_address = refusal(TabMethod::Click, Some(challenge)).expect("CAPTCHA click refused");
    // The browser found one inside an ordinary page.
    let outcome = json!({"kind": "refused", "reason": "bot_challenge"});
    let outcome = serde_json::from_value(outcome).unwrap();
    let refused = relay_send::unwrap_tab_outcome(outcome, true).err();
    assert_eq!(refused, Some((by_address.clone(), false)));
    let error = &by_address["error"];
    assert_eq!(error["code"], "auth_wall");
    assert!(error["needsHuman"] == true && error["nothingSent"] == true);
    assert_eq!(error["effectStarted"], false);
    let warning = error["warning"].as_str().unwrap();
    let next_step = error["nextStep"].as_str().unwrap();
    assert!(warning.contains("LAN") && warning.contains("IP") && warning.contains("cascade"));
    assert!(next_step.contains("Never try to solve or get around it") && next_step.contains("IP"));

    let shown = json!({"vendor": "hcaptcha", "kind": "widget"});
    let mut observed = json!({"url": "https://example.com/", "challenge": shown});
    annotate(TabMethod::Observe, &mut observed);
    assert_eq!(observed["authWall"]["kind"], "bot_challenge");
    assert_eq!(observed["authWall"]["warning"], error["warning"]);

    // Other pages for the person carry no CAPTCHA warning.
    for page in ["github.com/login", "www.paypal.com/checkoutnow"] {
        let refused = refusal(TabMethod::Click, Some(&format!("https://{page}"))).unwrap();
        assert!(refused["error"].get("warning").is_none(), "{page}");
    }
}

#[test]
fn saved_login_handoff_guard_requires_recent_fill_login_or_explicit_reason() {
    let login = || Some(VaultItemKind::Login);
    let fills =
        |domain, kind, origin| entries_have_matching_saved_login(&[saved(domain, kind)], origin);
    for (domain, origin, matches) in [
        ("acme.example.com", "https://acme.example.com/login", true),
        ("https://[::1]:8443", "https://[::1]:8443/login", true),
        ("http://localhost:3000", "http://localhost:3000", true),
        // Exactly the site: tab.fillLogin fills nowhere else.
        ("acme.example.com", "https://sso.acme.example.com", false),
        ("acme.example.com", "https://acme.example.com:8443", false),
        ("acme.example.com", "https://evil-acme.example.com", false),
        ("*.acme.example.com", "https://sso.acme.example.com", false),
        // Agents never fill there, so the person has to sign in.
        ("github.com", "https://github.com", false),
    ] {
        let found = fills(Some(domain), login(), origin);
        assert_eq!(found, matches, "{domain} at {origin}");
    }
    let site = "https://acme.example.com";
    assert!(!fills(None, login(), site));
    // Only a login signs in.
    for kind in [Some(VaultItemKind::ApiKey), None] {
        assert!(!fills(Some("acme.example.com"), kind, site));
    }

    let guard = |has_matching_saved_login, has_recent_fill_login_attempt, reason| {
        evaluate_login_handoff_guard(&LoginHandoffGuardInput {
            origin: "https://acme.example.com",
            has_matching_saved_login,
            has_recent_fill_login_attempt,
            reason,
        })
    };
    // A brief reason is enough without a matching saved login, or after a recent fill_login attempt.
    assert!(guard(false, false, Some("login")).is_ok());
    assert!(guard(true, true, Some("login")).is_ok());
    // Without an attempt, a matching saved login needs a substantive reason.
    let explicit = "Saved login uses old account; need admin credentials for staging org.";
    assert!(guard(true, false, Some(explicit)).is_ok());
    for weak_reason in [
        None,
        Some(""),
        Some("   "),
        Some("login"),
        Some("Sign in"),
        Some("sign-in"),
        Some("need login"),
        Some("login required"),
        Some("please sign in"),
        Some("please sign in now"),
        Some("credentials"),
        Some("............"),
        Some("!@#$%^&*()_+"),
    ] {
        let err = guard(true, false, weak_reason).expect_err("a saved login exists");
        assert_eq!(err.code, SAVED_LOGIN_HANDOFF_BLOCKED_CODE);
        assert!(err.message.contains("fillLogin") || err.message.contains("fill_login"));
    }
}

#[test]
fn recent_fill_login_attempt_tracker_scopes_by_thread_origin_and_window() {
    let base_ms: i64 = 1_700_000_000_000;
    let (thread, site) = ("thr-saved-login-test-a", "https://tracker-test.example.com");
    record_fill_login_attempt_at(thread, "https://tracker-test.example.com/login", base_ms);
    let window = RECENT_FILL_LOGIN_WINDOW_MS;
    for (thread, origin, after_ms, recent) in [
        (thread, site, 1_000, true),
        ("thr-saved-login-test-b", site, 1_000, false),
        (thread, "https://other.example.com", 1_000, false),
        (thread, site, window + 1, false),
    ] {
        let found = has_recent_fill_login_attempt_at(thread, origin, base_ms + after_ms);
        assert_eq!(found, recent, "{thread} at {origin} after {after_ms}");
    }
}

/// Typing can submit a form (Enter in the text, a field that submits itself), so the page is asked for again.
#[test]
fn typing_and_setting_a_value_may_navigate() {
    use TabMethod::*;
    assert!([TypeText, SetValue, PressKey].into_iter().all(may_navigate));
    assert!(!may_navigate(Observe));
}

#[test]
fn webauthn_ceremony_emits_needs_human_with_origin_metadata_and_zero_credential_leakage() {
    use crate::direct_cdp::webauthn::{
        WebAuthnCeremonySignal, WebAuthnOperation, encode_refusal_reason,
    };

    for (op, op_str) in [
        (WebAuthnOperation::Assertion, "assertion"),
        (WebAuthnOperation::Registration, "registration"),
    ] {
        let signal = WebAuthnCeremonySignal::sanitized(
            op,
            Some("https://evil.example"),
            Some("https://app.example.com:443/login?token=CANARY_QUERY_SECRET#frag"),
            Some("example.com"),
        )
        .unwrap();
        let outcome = serde_json::from_value(
            json!({"kind": "refused", "reason": encode_refusal_reason(&signal)}),
        )
        .unwrap();
        let (body, landed) = relay_send::unwrap_tab_outcome(outcome, true).err().unwrap();
        assert!(!landed && body["error"]["code"] == "webauthn_required");
        assert!(body["error"]["needsHuman"] == true && body["error"]["nothingSent"] == true);
        assert_eq!(body["error"]["detail"]["operation"], op_str);
        assert_eq!(body["error"]["detail"]["origin"], "https://app.example.com");
        assert_eq!(body["error"]["detail"]["rpId"], "example.com");
        assert!(!body.to_string().contains("CANARY") && !body.to_string().contains("evil.example"));
    }

    let bare =
        serde_json::from_value(json!({"kind": "refused", "reason": "webauthn_required"})).unwrap();
    let (bare_body, _) = relay_send::unwrap_tab_outcome(bare, true).err().unwrap();
    assert!(
        bare_body["error"]["code"] == "webauthn_required"
            && bare_body["error"]["needsHuman"] == true
    );

    let mut reply = json!({
        "url": "https://app.example.com/signin?session=CANARY_SESSION",
        "webauthn": {
            "operation": "assertion",
            "origin": "https://spoofed.example",
            "rpId": "example.com",
            "challenge": "CANARY_CHALLENGE",
            "credentialId": "CANARY_CRED_ID",
            "signature": "CANARY_SIGNATURE"
        }
    });
    annotate(TabMethod::Observe, &mut reply);
    assert!(reply.get("webauthn").is_none());
    assert_eq!(reply["authWall"]["kind"], "webauthn_required");
    assert_eq!(reply["authWall"]["needsHuman"], true);
    assert_eq!(reply["authWall"]["origin"], "https://app.example.com");
    assert_eq!(reply["authWall"]["rpId"], "example.com");
    assert!(!reply["authWall"].to_string().contains("CANARY"));

    let mut fetch = json!({"url": "https://app.example.com/api", "webauthn": {"operation": "assertion", "origin": "https://app.example.com"}});
    annotate(TabMethod::Fetch, &mut fetch);
    assert!(fetch.get("authWall").is_none());
}
