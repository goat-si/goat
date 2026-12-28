use serde_json::json;

use super::*;

const CLAUDE: &str = "claudeAgent";
const CODEX: &str = "codex";
const ANTIGRAVITY: &str = "antigravity";
const KYC02: &str = "bitkyc02@gmail.com";
const KYC09: &str = "bitkyc09@gmail.com";

fn auth_of(value: serde_json::Value) -> ServerProviderAuth {
    serde_json::from_value(value).unwrap()
}

fn matched(id: &str) -> AccountMatchOutcome {
    AccountMatchOutcome::Matched {
        instance_id: id.into(),
    }
}

#[test]
fn accounts_are_the_same_by_email_and_workspace_only() {
    let auth = |email: Option<&str>, workspace: Option<&str>| -> ServerProviderAuth {
        serde_json::from_value(json!({"status": "authenticated"}))
            .map(|mut a: ServerProviderAuth| {
                a.email = email.map(str::to_owned);
                a.workspace_id = workspace.map(str::to_owned);
                a
            })
            .unwrap()
    };
    let same = |driver: &str, a: &ServerProviderAuth, b: &ServerProviderAuth| {
        let sign_in = |auth| SignIn {
            auth,
            account_id: None,
        };
        same_account(driver, sign_in(a), sign_in(b))
    };
    let one = auth(Some("Me@Example.com "), Some("w1"));
    for driver in ["claudeAgent", "codex"] {
        assert!(same(
            driver,
            &one,
            &auth(Some("me@example.com"), Some("w1"))
        ));
        assert!(!same(
            driver,
            &one,
            &auth(Some("me@example.com"), Some("w2"))
        ));
        assert!(!same(driver, &auth(None, None), &auth(None, None)));
        let mut custom = one.clone();
        custom.endpoint = Some("http://127.0.0.1:1".into());
        assert!(!same(driver, &one, &custom));
    }
}

/// One email, a personal account and a Team workspace: only the account id tells them apart.
#[test]
fn codex_accounts_of_one_email_are_the_same_only_by_account_id() {
    let auth: ServerProviderAuth =
        serde_json::from_value(json!({"status": "authenticated", "email": "me@example.com"}))
            .unwrap();
    let same = |driver, a, b| {
        let sign_in = |account_id| SignIn {
            auth: &auth,
            account_id,
        };
        same_account(driver, sign_in(a), sign_in(b))
    };
    assert!(!same("codex", Some("personal"), Some("team")));
    assert!(!same("codex", None, None), "not known yet");
    assert!(!same("codex", Some("personal"), None));
    assert!(same("codex", Some("team"), Some(" team ")));
    assert!(same("claudeAgent", None, None));
}

#[test]
fn a_masked_address_is_nobodys_address() {
    let auth: ServerProviderAuth = serde_json::from_value(
        json!({"status": "authenticated", "email": "b\u{2022}\u{2022}\u{2022}@gmail.com"}),
    )
    .unwrap();
    let own = SignIn {
        auth: &auth,
        account_id: Some("acct"),
    };
    for driver in ["claudeAgent", "codex", "antigravity"] {
        assert!(!same_account(driver, own, own), "{driver}");
    }
}

#[test]
fn accounts_that_look_alike_masked_are_told_apart_by_their_full_address() {
    let label = |email| {
        goat2_contracts::usage_account_identity(ANTIGRAVITY, Some(email), None)
            .unwrap()
            .label
    };
    assert_eq!(label(KYC02), label(KYC09), "people see one label for both");
    let auth = auth_of(json!({"status": "authenticated", "email": " BitKyc02@Gmail.com "}));
    let sign_in = SignIn {
        auth: &auth,
        account_id: None,
    };
    let compare = |email| {
        let expected = AccountExpectation::new(email, None).unwrap();
        match_account(ANTIGRAVITY, "antigravity-2", &expected, sign_in)
    };
    assert_eq!(compare(KYC02), matched("antigravity-2"));
    let other = AccountMatchOutcome::Mismatch {
        instance_id: Some("antigravity-2".into()),
    };
    assert_eq!(compare(KYC09), other);
    assert_eq!(other.refusal().unwrap().0, "account_mismatch");
}

#[test]
fn an_expectation_needs_a_full_address_and_shows_none() {
    for text in [
        "b\u{2022}\u{2022}\u{2022}@gmail.com",
        "b***@gmail.com",
        "bitkyc\u{2026}@gmail.com",
        "bitkyc02",
        "@gmail.com",
        "bitkyc02@",
        "bit kyc@gmail.com",
        "",
    ] {
        assert_eq!(AccountExpectation::new(text, None), None, "{text}");
    }
    let expected = AccountExpectation::new(KYC02, Some("acct-secret")).unwrap();
    let shown = format!("{expected:?}");
    assert!(
        !shown.contains("kyc") && !shown.contains("gmail") && !shown.contains("secret"),
        "{shown}"
    );
}

#[test]
fn an_entry_that_names_no_account_is_unconfirmed_and_never_another_one() {
    use UnconfirmedReason as U;
    let masked = "b\u{2022}\u{2022}\u{2022}@gmail.com";
    for (auth, why) in [
        (json!({"status": "unknown"}), U::NotChecked),
        (json!({"status": "unauthenticated"}), U::NotSignedIn),
        (json!({"status": "authenticated"}), U::NoAddress),
        (
            json!({"status": "authenticated", "type": "apiKey"}),
            U::NoAddress,
        ),
        (
            json!({"status": "authenticated", "email": masked}),
            U::NoAddress,
        ),
        (
            json!({"status": "authenticated", "email": KYC02, "endpoint": "http://127.0.0.1:1"}),
            U::CustomEndpoint,
        ),
    ] {
        let auth = auth_of(auth);
        let sign_in = SignIn {
            auth: &auth,
            account_id: None,
        };
        let expected = AccountExpectation::new(KYC02, None).unwrap();
        let outcome = match_account(ANTIGRAVITY, "antigravity-2", &expected, sign_in);
        let unconfirmed = AccountMatchOutcome::IdentityUnconfirmed {
            instance_id: "antigravity-2".into(),
            reason: why,
        };
        assert_eq!(outcome, unconfirmed);
        let (code, text) = outcome.refusal().unwrap();
        assert_eq!(code, "identity_unconfirmed");
        assert!(
            text.contains("antigravity-2") && !text.contains('@'),
            "{text}"
        );
    }
}

#[test]
fn an_expected_account_id_has_to_be_read_and_equal() {
    let auth = auth_of(json!({"status": "authenticated", "email": KYC02}));
    let compare = |driver, wanted, read| {
        let expected = AccountExpectation::new(KYC02, Some(wanted)).unwrap();
        let sign_in = SignIn {
            auth: &auth,
            account_id: read,
        };
        match_account(driver, "work", &expected, sign_in)
    };
    assert_eq!(compare(CODEX, "team", Some(" team ")), matched("work"));
    let other = AccountMatchOutcome::Mismatch {
        instance_id: Some("work".into()),
    };
    assert_eq!(compare(CODEX, "team", Some("personal")), other);
    for (driver, read) in [(CODEX, None), (CLAUDE, Some("team"))] {
        let unconfirmed = AccountMatchOutcome::IdentityUnconfirmed {
            instance_id: "work".into(),
            reason: UnconfirmedReason::NoAccountId,
        };
        assert_eq!(compare(driver, "team", read), unconfirmed, "{driver}");
    }
}
