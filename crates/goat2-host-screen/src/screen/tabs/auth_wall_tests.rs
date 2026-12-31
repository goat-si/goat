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
    for (url, want) in [
        (
            "https://accounts.google.com/v3/signin/identifier",
            Some(SignIn),
        ),
        (
            "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
            Some(SignIn),
        ),
        ("https://acme.okta.com/app/x/sso/saml", Some(SignIn)),
        ("https://github.com/login", Some(SignIn)),
        (
            "https://github.com/login/oauth/authorize?client_id=x",
            Some(SignIn),
        ),
        ("https://github.com/example/repo", None),
        (
            "https://sso.example.com/authorize?response_type=code&client_id=abc&redirect_uri=x",
            Some(SignIn),
        ),
        ("https://idp.example.com/sso?SAMLRequest=abc", Some(SignIn)),
        (
            "https://fs.example.com/adfs/ls/?wa=wsignin1.0",
            Some(SignIn),
        ),
        ("https://example.com/search?response_type=list", None),
        (
            "https://challenges.cloudflare.com/cdn-cgi/challenge-platform/h/b",
            Some(BotChallenge),
        ),
        (
            "https://shop.example.com/cdn-cgi/challenge-platform/h/g/orchestrate",
            Some(BotChallenge),
        ),
        ("https://shop.example.com/?__cf_chl_rt_tk=abc", None),
        (
            "https://www.google.com/sorry/index?continue=x",
            Some(BotChallenge),
        ),
        (
            "https://www.google.com/recaptcha/api2/anchor?k=x",
            Some(BotChallenge),
        ),
        ("https://www.google.com/recaptcha/admin", None),
        ("https://www.google.com/search?q=sorry", None),
        (
            "https://newassets.hcaptcha.com/captcha/v1",
            Some(BotChallenge),
        ),
        ("https://dashboard.hcaptcha.com/", None),
        ("https://checkout.stripe.com/c/pay/cs_test", Some(Payment)),
        ("https://www.paypal.com/checkoutnow", Some(Payment)),
        ("https://docs.stripe.com/payments", None),
        ("https://developer.paypal.com/api/rest/", None),
        ("https://auth0.com/docs/get-started", None),
        ("https://developer.okta.com/docs/", None),
        ("https://example.com/", None),
        ("http://localhost:3000/login", None),
        (
            "http://localhost:8080/realms/x/protocol/openid-connect/auth?response_type=code&client_id=dev",
            None,
        ),
        (
            "http://192.168.1.10:8080/authorize?response_type=code&client_id=dev",
            None,
        ),
        ("http://app.test/cdn-cgi/challenge-platform/h/b", None),
        ("about:blank", None),
        ("not a url", None),
    ] {
        assert_eq!(classify(url), want, "{url}");
    }
}

#[test]
fn refuses_calls_that_act_on_the_page_and_annotates_replies() {
    let idp = Some("https://accounts.google.com/v3/signin/identifier");
    for method in [
        TabMethod::Click,
        TabMethod::RightClick,
        TabMethod::TypeText,
        TabMethod::PressKey,
        TabMethod::SetValue,
        TabMethod::Select,
        TabMethod::Drag,
        TabMethod::Upload,
        TabMethod::Dialog,
        TabMethod::Evaluate,
        TabMethod::WaitForFunction,
        TabMethod::Route,
        TabMethod::ClearStorage,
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
        TabMethod::Observe,
        TabMethod::Screenshot,
        TabMethod::Status,
        TabMethod::Navigate,
        TabMethod::Back,
        TabMethod::Close,
        TabMethod::WaitFor,
        TabMethod::Hover,
        TabMethod::ReadPage,
    ] {
        assert_eq!(refusal(method, idp), None, "{method:?} stays allowed");
        assert!(
            !needs_current_page(method, idp),
            "{method:?} needs no status first"
        );
    }
    assert!(needs_current_page(
        TabMethod::Observe,
        Some("https://vault.bitwarden.com/")
    ));
    assert_eq!(
        refusal(TabMethod::Click, Some("https://example.com/")),
        None
    );
    assert_eq!(refusal(TabMethod::Click, None), None);
    assert_eq!(
        refusal(
            TabMethod::Click,
            Some("https://checkout.stripe.com/c/pay/x")
        )
        .expect("payment page refused")["error"]["code"],
        "read_only_origin"
    );

    let mut reply =
        json!({"url": "https://challenges.cloudflare.com/cdn-cgi/challenge-platform/h/b"});
    annotate(TabMethod::Observe, &mut reply);
    assert_eq!(reply["authWall"]["kind"], "bot_challenge");
    assert_eq!(reply["authWall"]["needsHuman"], true);
    let mut fetched = json!({"url": "https://accounts.google.com/"});
    annotate(TabMethod::Fetch, &mut fetched);
    assert!(
        fetched.get("authWall").is_none(),
        "a fetch reply names the resource, not the tab"
    );
    let mut plain = json!({"url": "https://example.com/"});
    annotate(TabMethod::Observe, &mut plain);
    assert!(plain.get("authWall").is_none());
}

#[test]
fn captcha_handoff_includes_lan_shared_ip_cascade_warning_without_bypass() {
    let challenge = "https://challenges.cloudflare.com/cdn-cgi/challenge-platform/h/b";
    let blocked = refusal(TabMethod::Click, Some(challenge)).expect("CAPTCHA click refused");
    assert_eq!(blocked["error"]["code"], "auth_wall");
    assert_eq!(blocked["error"]["needsHuman"], true);
    assert_eq!(blocked["error"]["nothingSent"], true);
    assert_eq!(blocked["error"]["effectStarted"], false);

    let warning = blocked["error"]["warning"]
        .as_str()
        .expect("CAPTCHA refusal must carry warning field");
    assert!(
        warning.contains("LAN") && warning.contains("IP") && warning.contains("cascade"),
        "expected LAN/shared-IP cascade warning, got: {warning}"
    );
    let next_step = blocked["error"]["nextStep"]
        .as_str()
        .expect("CAPTCHA refusal nextStep");
    assert!(
        next_step.contains("Never try to solve or get around it"),
        "must preserve anti-bypass instruction: {next_step}"
    );
    assert!(
        next_step.contains("LAN") || next_step.contains("shared-IP") || next_step.contains("IP"),
        "nextStep should also surface LAN/shared-IP cascade notice: {next_step}"
    );

    let mut observed = json!({"url": challenge});
    annotate(TabMethod::Observe, &mut observed);
    let obs_warning = observed["authWall"]["warning"]
        .as_str()
        .expect("CAPTCHA authWall annotation must carry warning field");
    assert_eq!(obs_warning, warning);

    // Non-CAPTCHA auth walls (sign-in / payment) must NOT emit the CAPTCHA cascade warning.
    let sign_in = refusal(
        TabMethod::Click,
        Some("https://accounts.google.com/v3/signin/identifier"),
    )
    .expect("sign-in refused");
    assert!(sign_in["error"].get("warning").is_none());
    let payment = refusal(
        TabMethod::Click,
        Some("https://checkout.stripe.com/c/pay/cs_test"),
    )
    .expect("payment refused");
    assert!(payment["error"].get("warning").is_none());
}

#[test]
fn saved_login_handoff_guard_requires_recent_fill_login_or_explicit_reason() {
    let login = Some(VaultItemKind::Login);
    for (domain, kind, origin, matches) in [
        (
            Some("acme.example.com"),
            login.clone(),
            "https://acme.example.com/login",
            true,
        ),
        (
            Some("https://[::1]:8443"),
            login.clone(),
            "https://[::1]:8443/login",
            true,
        ),
        (
            Some("http://localhost:3000"),
            login.clone(),
            "http://localhost:3000",
            true,
        ),
        // Exactly the site: tab.fillLogin fills nowhere else.
        (
            Some("acme.example.com"),
            login.clone(),
            "https://sso.acme.example.com",
            false,
        ),
        (
            Some("acme.example.com"),
            login.clone(),
            "https://acme.example.com:8443",
            false,
        ),
        (
            Some("acme.example.com"),
            login.clone(),
            "https://evil-acme.example.com",
            false,
        ),
        (
            Some("*.acme.example.com"),
            login.clone(),
            "https://sso.acme.example.com",
            false,
        ),
        (None, login.clone(), "https://acme.example.com", false),
        // Agents never fill there, so the person has to sign in.
        (Some("github.com"), login, "https://github.com", false),
        // Only a login signs in.
        (
            Some("acme.example.com"),
            Some(VaultItemKind::ApiKey),
            "https://acme.example.com",
            false,
        ),
        (
            Some("acme.example.com"),
            None,
            "https://acme.example.com",
            false,
        ),
    ] {
        let found = entries_have_matching_saved_login(&[saved(domain, kind.clone())], origin);
        assert_eq!(found, matches, "{kind:?} for {domain:?} at {origin}");
    }

    // When no matching saved login exists, raw login handoff is allowed even with brief reason.
    assert!(
        evaluate_login_handoff_guard(&LoginHandoffGuardInput {
            origin: "https://other.example.org",
            has_matching_saved_login: false,
            has_recent_fill_login_attempt: false,
            reason: Some("login"),
        })
        .is_ok()
    );

    // When a matching saved login exists, missing/blank/boilerplate/punctuation-only reasons
    // without recent fill_login attempt must fail closed.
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
        let err = evaluate_login_handoff_guard(&LoginHandoffGuardInput {
            origin: "https://acme.example.com",
            has_matching_saved_login: true,
            has_recent_fill_login_attempt: false,
            reason: weak_reason,
        })
        .expect_err("must refuse raw login handoff when saved login exists");
        assert_eq!(err.code, SAVED_LOGIN_HANDOFF_BLOCKED_CODE);
        assert!(err.message.contains("fillLogin") || err.message.contains("fill_login"));
    }

    // Recent fill_login attempt unlocks raw login handoff even with brief reason.
    assert!(
        evaluate_login_handoff_guard(&LoginHandoffGuardInput {
            origin: "https://acme.example.com",
            has_matching_saved_login: true,
            has_recent_fill_login_attempt: true,
            reason: Some("login"),
        })
        .is_ok()
    );

    // Explicit substantive reason unlocks raw login handoff without prior fill_login.
    assert!(
        evaluate_login_handoff_guard(&LoginHandoffGuardInput {
            origin: "https://acme.example.com",
            has_matching_saved_login: true,
            has_recent_fill_login_attempt: false,
            reason: Some("Saved login uses old account; need admin credentials for staging org."),
        })
        .is_ok()
    );
}

#[test]
fn recent_fill_login_attempt_tracker_scopes_by_thread_origin_and_window() {
    let base_ms: i64 = 1_700_000_000_000;
    let thread_a = "thr-saved-login-test-a";
    let thread_b = "thr-saved-login-test-b";
    let origin = "https://tracker-test.example.com";

    record_fill_login_attempt_at(thread_a, "https://tracker-test.example.com/login", base_ms);

    assert!(has_recent_fill_login_attempt_at(
        thread_a,
        origin,
        base_ms + 1_000
    ));
    // Different thread or different origin must NOT inherit the attempt.
    assert!(!has_recent_fill_login_attempt_at(
        thread_b,
        origin,
        base_ms + 1_000
    ));
    assert!(!has_recent_fill_login_attempt_at(
        thread_a,
        "https://other.example.com",
        base_ms + 1_000
    ));
    // Expired outside the window must return false.
    assert!(!has_recent_fill_login_attempt_at(
        thread_a,
        origin,
        base_ms + RECENT_FILL_LOGIN_WINDOW_MS + 1
    ));
}

/// Typing can submit a form (Enter in the text, a field that submits itself), so the page is asked for again.
#[test]
fn typing_and_setting_a_value_may_navigate() {
    for method in [
        TabMethod::TypeText,
        TabMethod::SetValue,
        TabMethod::PressKey,
    ] {
        assert!(may_navigate(method), "{method:?}");
    }
    assert!(!may_navigate(TabMethod::Observe));
}
