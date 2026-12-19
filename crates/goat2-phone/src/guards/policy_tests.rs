use std::sync::Arc;

use super::*;
use crate::{
    ActionEffect, ClipboardAction, ClipboardCapabilityScope, CommandTarget, CommandVerdict,
    Goat2PhoneAdapter, MockPhoneDriver, PhoneCommand, Platform,
};

#[test]
fn sensitive_android_packages_and_ios_bundles_refuse_reads_and_writes() {
    let guard = DenylistPolicyGuard::default_sensitive();
    let mut missed = Vec::new();
    for (android, ios) in [
        ("viva.republica.toss", "com.vivarepublica.cash"),
        ("com.kakaobank.channel", "com.kakaobank.channel"),
        ("com.kakaopay.app", "com.kakaopay.payapp.store"),
        ("com.naverfin.payapp", "com.naverfin.payapp"),
        ("com.kbstar.kbbank", "com.kbstar.kbbank"),
        ("com.shinhan.sbanking", "com.shinhan.sbank"),
        ("com.wooribank.smart.npib", "com.wooribank.smart.npib"),
        ("com.hanabank.oqf", "com.hanabank.oqf"),
        ("com.kebhana.hanapush", "com.kebhana.hanapush"),
        ("com.nonghyup.nhallonebank", "com.nonghyup.nhallonebank"),
        ("com.kbankwith.smartbank", "com.kbankwith.smartbank"),
        ("com.sktelecom.tauth", "com.sktelecom.tauth"),
        ("com.kt.ktauth", "com.kt.ktauth"),
        ("com.lguplus.smartotp", "com.lguplus.auth.ios"),
        ("com.dunamu.exchange", "com.dunamu.upbit"),
        ("com.btckorea.bithumb", "com.btckorea.bithumb"),
        ("coinone.co.kr.official", "kr.co.coinone.officialapp"),
        ("com.korbit.exchange", "com.korbit.exchange"),
        ("io.metamask", "io.metamask.MetaMask"),
        ("app.phantom", "app.phantom"),
        ("com.coinbase.android", "com.vilcsak.bitcoin2"),
        ("org.toshi", "org.toshi.distribution"),
        ("com.binance.dev", "com.czzhao.binance"),
        ("com.onepassword.android", "com.1password.1password"),
        ("com.x8bit.bitwarden", "com.8bit.bitwarden"),
        ("com.android.keychain", "com.apple.KeychainAccess"),
        (
            "com.google.android.apps.authenticator2",
            "com.google.Authenticator",
        ),
        (
            "com.azure.authenticator",
            "com.microsoft.azureauthenticator",
        ),
        ("com.authy.authy", "com.authy"),
        ("com.duosecurity.duomobile", "com.duosecurity.DuoMobile"),
        ("com.bitwarden.authenticator", "com.bitwarden.authenticator"),
    ] {
        for (platform, id) in [
            (Platform::PhysicalAndroid, android),
            (Platform::PhysicalIos, ios),
        ] {
            for is_mutating in [false, true] {
                let decision = guard.evaluate(&PolicyContext {
                    device_id: "test".into(),
                    platform,
                    foreground_bundle: Some(format!(" {} ", id.to_ascii_uppercase())),
                    allow_control: true,
                    method: if is_mutating {
                        "phone.tap"
                    } else {
                        "phone.observe"
                    }
                    .into(),
                    is_mutating,
                    secret_handle: None,
                });
                if !matches!(decision, PolicyDecision::Deny { ref code, .. } if code == "hard_denied_app")
                {
                    missed.push((platform, id, is_mutating));
                }
            }
        }
    }
    assert!(missed.is_empty(), "missing policy denials: {missed:?}");
}

#[test]
fn chinese_payment_and_banking_apps_are_hard_denied_by_default() {
    let guard = DenylistPolicyGuard::default_sensitive();
    let mut missed = Vec::new();
    for (android, ios) in [
        ("com.eg.android.AlipayGphone", "com.alipay.iphoneclient"),
        ("hk.alipay.wallet", "com.alipay.hk"),
        ("com.unionpay", "com.unionpay.chsp"),
        ("com.webank.wemoney", "com.tencent.webank"),
        ("com.tencent.wmpay", "com.tenpay.android"),
        ("com.tencent.lct", "com.tencent.qqpay"),
        ("com.icbc", "com.icbc.iphoneclient"),
        ("com.chinamworld.main", "com.ccb.ccbmobilebank"),
        ("com.android.bankabc", "com.bankabc.iphoneclient"),
        ("com.chinamworld.bocmbci", "com.boc.bocmbci"),
        ("com.bankcomm.bankcomm", "com.bankcomm.bocom"),
        ("com.yitong.mbank.psbc", "com.psbc.mbank"),
        ("cmb.pb", "com.cmbchina.mpb"),
        ("com.pingan.paces.ccms", "com.pingan.pocketbank"),
        ("com.ecitic.bank.mobile", "com.citicbank.mobilebank"),
        ("cn.com.spdb.mobilebank.per", "com.spdb.mobilebank"),
        ("com.cib.cibmb", "com.cib.mbank"),
        ("com.cebbank.mobile.cemb", "com.cebbank.mbank"),
        ("cn.com.cmbc.newmbank", "com.cmbc.mbank"),
        ("com.cgbchina.xpt", "com.cgbchina.mobilebank"),
        ("com.jd.jrapp", "com.jd.jinrong"),
        ("cn.gov.pbc.dcep", "cn.gov.pbc.dcep"),
        ("com.mybank.android.phone", "com.mybank.iphone"),
    ] {
        for (platform, id) in [
            (Platform::PhysicalAndroid, android),
            (Platform::PhysicalIos, ios),
        ] {
            for is_mutating in [false, true] {
                let decision = guard.evaluate(&PolicyContext {
                    device_id: "cn-test".into(),
                    platform,
                    foreground_bundle: Some(format!(" {} ", id.to_ascii_uppercase())),
                    allow_control: true,
                    method: if is_mutating {
                        "phone.tap"
                    } else {
                        "phone.observe"
                    }
                    .into(),
                    is_mutating,
                    secret_handle: None,
                });
                if !matches!(decision, PolicyDecision::Deny { ref code, .. } if code == "hard_denied_app")
                {
                    missed.push((platform, id, is_mutating));
                }
            }
        }
    }
    assert!(
        missed.is_empty(),
        "missing Chinese financial app denials: {missed:?}"
    );
}

#[test]
fn exact_identifiers_leave_unrelated_apps_accessible() {
    let guard = DenylistPolicyGuard::default_sensitive();
    for allowed in [
        "com.apple.Preferences",
        "com.kakao.talk",
        "com.tencent.mm",
        "com.nhn.android.search",
        "com.kt.ktmyr",
        "app.phantomatic",
        "org.example.toss",
        "io.metamaskdemo",
    ] {
        assert!(!guard.is_denied(allowed), "{allowed}");
    }
}

#[test]
fn owner_custom_protected_apps_enforce_additions_exclusions_and_immutable_floor() {
    let mut cfg = ProtectedAppsConfig::default();
    assert!(cfg.add_protected(" Com.Acme.Vault "));
    assert!(!cfg.add_protected("*"));
    assert!(!cfg.add_protected("no_dot"));
    // Non-immutable banking default can be excluded by the owner.
    assert!(cfg.exclude_default("com.eg.android.AlipayGphone"));
    // Immutable Tier-0 security floor cannot be excluded.
    assert!(!cfg.exclude_default("com.apple.KeychainAccess"));
    assert!(!cfg.exclude_default("com.1password.1password"));
    assert!(!cfg.exclude_default("com.8bit.bitwarden"));

    // Even if raw deserialized config tries to exclude immutable apps or both add & exclude,
    // normalization fails closed.
    cfg.excluded.insert("com.apple.passwords".to_owned());
    cfg.excluded.insert("com.1password.enterprise".to_owned());
    cfg.excluded.insert("com.acme.vault".to_owned());

    let guard = DenylistPolicyGuard::with_owner_config(cfg);
    assert!(guard.is_denied("com.acme.vault"));
    assert!(!guard.is_denied("com.eg.android.AlipayGphone"));
    assert!(guard.is_denied("com.unionpay"));
    assert!(guard.is_denied("com.apple.passwords"));
    assert!(guard.is_denied("com.apple.keychainaccess"));
    assert!(guard.is_denied("com.1password.enterprise"));
    assert!(guard.is_denied("com.8bit.bitwarden"));
}

#[test]
fn one_time_protected_apps_migration_is_idempotent_and_fail_closed() {
    let legacy = LegacyProtectedAppsV1 {
        blocked_bundles: vec![
            "Com.Custom.Bank ".into(),
            "com.eg.android.AlipayGphone".into(),
            "*".into(),
            "bad id with space".into(),
        ],
    };
    let first = migrate_protected_apps_once(None, Some(&legacy));
    assert!(first.migrated);
    assert_eq!(first.imported_added_count, 1);
    assert_eq!(first.skipped_invalid_count, 2);
    assert!(first.config.migrated_v1);
    assert_eq!(first.config.schema_version, PROTECTED_APPS_SCHEMA_VERSION);
    assert!(first.config.added.contains("com.custom.bank"));

    // Owner later removes the migrated custom app; re-running migration must NOT resurrect it.
    let mut edited = first.config.clone();
    edited.added.remove("com.custom.bank");
    let second = migrate_protected_apps_once(Some(edited), Some(&legacy));
    assert!(!second.migrated);
    assert_eq!(second.imported_added_count, 0);
    assert!(!second.config.added.contains("com.custom.bank"));

    // Calling migrate_protected_apps_once(None, None) before legacy config loads must NOT
    // prematurely mark `migrated_v1 = true`, so a later legacy payload still migrates once.
    let no_legacy = migrate_protected_apps_once(None, None);
    assert!(!no_legacy.migrated);
    assert!(!no_legacy.config.migrated_v1);
    let later = migrate_protected_apps_once(Some(no_legacy.config), Some(&legacy));
    assert!(later.migrated);
    assert!(later.config.migrated_v1);
    assert!(later.config.added.contains("com.custom.bank"));
}

#[test]
fn url_open_policy_allows_safe_http_https_and_rejects_dangerous_schemes() {
    let policy = UrlOpenPolicy::default();
    assert_eq!(
        validate_open_url("HTTPS://Example.COM/path?a=1", &policy)
            .expect("https allowed")
            .normalized,
        "https://Example.COM/path?a=1"
    );
    assert_eq!(
        validate_open_url("http://localhost:3000/test", &policy)
            .expect("http allowed")
            .host
            .as_deref(),
        Some("localhost")
    );

    for blocked in [
        "file:///etc/passwd",
        "javascript:alert(1)",
        "data:text/html,<script>alert(1)</script>",
        "intent://scan/#Intent;scheme=zxing;end",
        "tel:+15551234567",
        "sms:12345",
        "mailto:user@example.com",
        "prefs:root=WIFI",
        "alipays://platformapi/startapp",
        "weixin://dl/business/",
        "vbscript:msgbox(1)",
        "about:blank",
        "ssh://host",
    ] {
        let err = validate_open_url(blocked, &policy).expect_err(blocked);
        assert_eq!(err.code(), "blocked_url_scheme", "for {blocked}");
    }

    for invalid in [
        "",
        "   ",
        " https://example.com/leading-space",
        "https://example.com/trailing-space ",
        "\r\nhttps://example.com/crlf",
        "https://pay.alipay.com\u{200B}/checkout",
        "https://example.com/\u{202E}evil",
        "https://\u{FEFF}example.com",
        "https://[]",
        "https://[::1]junk/path",
        "https://[not-ipv6]/path",
        "https://example.com:notaport",
        "https://example.com:80:443",
        "https://example.com:0/path",
        "https://",
        "https:///no-host",
        "https://user:pass@example.com",
        "https://example.com/a b",
        "https://example.com/\r\nInjected",
        "https://evil.com\\@example.com",
    ] {
        let err = validate_open_url(invalid, &policy).expect_err(invalid);
        assert_eq!(err.code(), "invalid_url", "for {invalid:?}");
    }
    assert_eq!(
        validate_open_url("https://[::1]:8443/ok", &policy)
            .expect("valid IPv6 with port allowed")
            .host
            .as_deref(),
        Some("[::1]")
    );

    // Hard-blocked schemes can NEVER be whitelisted via with_vetted_scheme.
    let custom = UrlOpenPolicy::default()
        .with_vetted_scheme("javascript")
        .with_vetted_scheme("file")
        .with_vetted_scheme("intent")
        .with_vetted_scheme("myapp-safe");
    assert!(validate_open_url("javascript:alert(1)", &custom).is_err());
    assert!(validate_open_url("file:///tmp/x", &custom).is_err());
    assert!(validate_open_url("intent://x", &custom).is_err());
    assert!(validate_open_url("myapp-safe://open/item", &custom).is_ok());
}

#[tokio::test]
async fn open_url_and_clipboard_enforce_fail_closed_security_fences() {
    let driver = Arc::new(MockPhoneDriver::new("mock-sec-1"));
    driver.set_locked(false);
    driver.set_foreground_bundle(Some("com.example.browser".into()));
    driver.set_clipboard_text("hello-clipboard");
    driver.register_url_handler("https://pay.alipay.com", "com.eg.android.AlipayGphone");
    driver.register_url_handler("https://example.com", "com.example.browser");

    let adapter = Goat2PhoneAdapter::with_mock(Arc::clone(&driver));
    adapter.guard_toggles().set_block_sensitive_apps(true); // Tier A is opt-in (blockSensitiveApps).
    let lease = adapter
        .claim_control("mock-sec-1", "test-owner")
        .await
        .expect("claim");
    let target = CommandTarget::with_epoch("mock-sec-1", lease.control_epoch);

    // Observe first so foreground is established.
    let obs = adapter.observe(target.clone()).await;
    assert_eq!(obs.verdict, CommandVerdict::Confirmed);

    // 1. OpenUrl rejects dangerous scheme before touching driver.
    let bad_scheme = adapter
        .act(
            target.clone(),
            PhoneCommand::OpenUrl {
                url: "javascript:alert(1)".into(),
                target_bundle_id: None,
            },
        )
        .await;
    assert_eq!(bad_scheme.verdict, CommandVerdict::Refused);
    assert_eq!(bad_scheme.error_code.as_deref(), Some("blocked_url_scheme"));
    assert!(bad_scheme.nothing_sent);

    // 2. OpenUrl fails closed when resolved handler is a protected banking/payment app.
    let protected_handler = adapter
        .act(
            target.clone(),
            PhoneCommand::OpenUrl {
                url: "https://pay.alipay.com/checkout".into(),
                target_bundle_id: None,
            },
        )
        .await;
    assert_eq!(protected_handler.verdict, CommandVerdict::Refused);
    assert_eq!(
        protected_handler.error_code.as_deref(),
        Some("hard_denied_app")
    );
    assert!(protected_handler.nothing_sent);
    assert!(driver.opened_urls().is_empty());

    // 3. OpenUrl fails closed when screen is locked or curtained.
    driver.set_locked(true);
    let locked_open = adapter
        .act(
            target.clone(),
            PhoneCommand::OpenUrl {
                url: "https://example.com/ok".into(),
                target_bundle_id: None,
            },
        )
        .await;
    assert_eq!(locked_open.verdict, CommandVerdict::Refused);
    assert_eq!(locked_open.error_code.as_deref(), Some("device_locked"));
    driver.set_locked(false);

    adapter
        .privacy_curtain()
        .set_device_curtain("mock-sec-1", true);
    let curtained_open = adapter
        .act(
            target.clone(),
            PhoneCommand::OpenUrl {
                url: "https://example.com/ok".into(),
                target_bundle_id: None,
            },
        )
        .await;
    assert_eq!(curtained_open.verdict, CommandVerdict::Refused);
    assert_eq!(
        curtained_open.error_code.as_deref(),
        Some("privacy_curtain_active")
    );
    adapter
        .privacy_curtain()
        .set_device_curtain("mock-sec-1", false);

    // 4. OpenUrl succeeds on unlocked, uncurtained device with safe URL and allowed handler.
    let ok_open = adapter
        .act(
            target.clone(),
            PhoneCommand::OpenUrl {
                url: "https://example.com/ok".into(),
                target_bundle_id: None,
            },
        )
        .await;
    assert_eq!(ok_open.verdict, CommandVerdict::Confirmed);
    assert_eq!(ok_open.effect, ActionEffect::Done);
    assert_eq!(driver.opened_urls(), vec!["https://example.com/ok"]);

    // 5. Clipboard defaults to fail-closed (None) even if caller requests ReadWrite!
    let denied_read = adapter
        .act(
            target.clone(),
            PhoneCommand::Clipboard {
                action: ClipboardAction::Read,
                text: None,
                scope: Some(ClipboardCapabilityScope::ReadWrite),
            },
        )
        .await;
    assert_eq!(denied_read.verdict, CommandVerdict::Refused);
    assert_eq!(
        denied_read.error_code.as_deref(),
        Some("clipboard_scope_denied")
    );

    // 6. Explicit ReadOnly allows read and refuses write.
    adapter.set_clipboard_scope(ClipboardCapabilityScope::ReadOnly);
    let ok_read = adapter
        .act(
            target.clone(),
            PhoneCommand::Clipboard {
                action: ClipboardAction::Read,
                text: None,
                scope: None,
            },
        )
        .await;
    assert_eq!(ok_read.verdict, CommandVerdict::Confirmed);
    assert_eq!(ok_read.detail["text"], "hello-clipboard");

    let denied_write = adapter
        .act(
            target.clone(),
            PhoneCommand::Clipboard {
                action: ClipboardAction::Write,
                text: Some("new-value".into()),
                scope: Some(ClipboardCapabilityScope::ReadWrite),
            },
        )
        .await;
    assert_eq!(denied_write.verdict, CommandVerdict::Refused);
    assert_eq!(
        denied_write.error_code.as_deref(),
        Some("clipboard_scope_denied")
    );

    // 7. Explicit ReadWrite allows write (never echoing plaintext in detail) and still refuses on
    //    locked, curtained, secure screen, or protected foreground app.
    adapter.set_clipboard_scope(ClipboardCapabilityScope::ReadWrite);
    let ok_write = adapter
        .act(
            target.clone(),
            PhoneCommand::Clipboard {
                action: ClipboardAction::Write,
                text: Some("super-secret-token".into()),
                scope: None,
            },
        )
        .await;
    assert_eq!(ok_write.verdict, CommandVerdict::Confirmed);
    assert!(ok_write.detail.get("text").is_none());
    assert!(!ok_write.detail.to_string().contains("super-secret-token"));
    assert_eq!(driver.clipboard_writes(), vec!["super-secret-token"]);

    // Protected foreground app refuses clipboard read!
    driver.set_foreground_bundle(Some("com.icbc".into()));
    let _ = adapter.observe(target.clone()).await;
    let protected_clip = adapter
        .act(
            target.clone(),
            PhoneCommand::Clipboard {
                action: ClipboardAction::Read,
                text: None,
                scope: None,
            },
        )
        .await;
    assert_eq!(protected_clip.verdict, CommandVerdict::Refused);
    assert_eq!(
        protected_clip.error_code.as_deref(),
        Some("hard_denied_app")
    );
}
