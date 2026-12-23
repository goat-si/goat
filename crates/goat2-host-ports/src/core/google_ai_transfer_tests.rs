use goat2_contracts::GoogleAiTransferPolicy as Policy;
use sha2::Digest as _;

use super::*;

const KEY: &str = "AIza-test-key-one";

fn digest(value: &Value) -> Option<String> {
    let mut hasher = sha2::Sha256::new();
    hasher.update(b"salt");
    hasher.update(value.to_string().as_bytes());
    Some(format!("{:x}", hasher.finalize()))
}

fn facts(driver: &str, kind: &str, plan: Option<&str>, account: Option<&str>) -> TransferFacts {
    TransferFacts {
        driver: driver.into(),
        vendor: None,
        auth_kind: Some(kind.into()),
        plan: plan.map(str::to_owned),
        custom_endpoint: false,
        key_override: false,
        gemini_key: GeminiKey::None,
        identity: account.map(|a| vec!["account".into(), a.into()]),
    }
}

fn keyed(key: &str) -> TransferFacts {
    TransferFacts {
        gemini_key: GeminiKey::Exact(key.into()),
        identity: Some(vec!["key".into(), key.into()]),
        ..facts("antigravity", "gemini-api-key", None, None)
    }
}

fn store() -> (tempfile::TempDir, TransferConsentStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = TransferConsentStore::open(dir.path()).unwrap();
    (dir, store)
}

#[test]
fn the_fingerprint_follows_instance_account_and_plan() {
    let (_dir, store) = store();
    let print = |instance: &str, plan: &str, account: &str| {
        let facts = facts("codex", "chatgpt", Some(plan), Some(account));
        state_of(instance, None, &facts, &digest, &store)
            .fingerprint
            .unwrap()
    };
    let base = print("codex", "pro", "a");
    assert_eq!(base, print("codex", "pro", "a"));
    assert_ne!(base, print("codex-2", "pro", "a"));
    assert_ne!(base, print("codex", "business", "a"));
    assert_ne!(base, print("codex", "pro", "b"));
}

#[test]
fn an_unknown_account_or_key_store_gives_nothing_to_consent_to() {
    let (_dir, store) = store();
    let unknown = facts("codex", "chatgpt", Some("pro"), None);
    let state = state_of("codex", None, &unknown, &digest, &store);
    assert!(state.account_id.is_none() && state.fingerprint.is_none());

    let no_keys = |_: &Value| None;
    let state = state_of("antigravity", None, &keyed(KEY), &no_keys, &store);
    assert_eq!(state.policy, Policy::FreeGeminiBlocked);
    assert!(state.fingerprint.is_none() && state.can_attest_paid_gemini_key.is_none());
}

#[test]
fn a_paid_attestation_covers_one_exact_key_and_still_needs_consent() {
    let (_dir, store) = store();
    let state = |facts: &TransferFacts| state_of("antigravity", None, facts, &digest, &store);
    let before = state(&keyed(KEY));
    assert_eq!(before.policy, Policy::FreeGeminiBlocked);
    assert_eq!(before.can_attest_paid_gemini_key, Some(true));
    let print = before.fingerprint.unwrap();

    let attest = |facts: &TransferFacts, print: &str, on: bool| {
        set_paid_key("antigravity", facts, &digest, &store, print, on, 1)
    };
    assert_eq!(
        attest(&keyed("another-key"), &print, true),
        Err(TransferCommandError::FingerprintStale),
        "the key changed after the person saw it"
    );
    attest(&keyed(KEY), &print, true).unwrap();
    let after = state(&keyed(KEY));
    assert_eq!(after.policy, Policy::CommercialOrApiConfirm);
    assert_eq!(after.paid_gemini_key_attested, Some(true));
    assert!(!store.has_consent("gmail", after.fingerprint.as_deref().unwrap()));

    assert_eq!(
        state(&keyed("another-key")).policy,
        Policy::FreeGeminiBlocked
    );
    attest(&keyed(KEY), &print, false).unwrap();
    assert_eq!(state(&keyed(KEY)).policy, Policy::FreeGeminiBlocked);

    let unreadable = TransferFacts {
        gemini_key: GeminiKey::Unreadable,
        ..facts("pi", "", None, Some("a"))
    };
    assert_eq!(
        set_paid_key("pi", &unreadable, &digest, &store, "x", true, 1),
        Err(TransferCommandError::KeyNotAttestable)
    );
}

#[test]
fn consent_needs_the_current_fingerprint_and_an_open_sign_in() {
    let (_dir, store) = store();
    let of = |instance: &str, facts: &TransferFacts| {
        BTreeMap::from([(
            instance.to_owned(),
            state_of(instance, None, facts, &digest, &store),
        )])
    };
    let old = of("codex", &facts("codex", "chatgpt", Some("pro"), Some("a")));
    let new = of("codex", &facts("codex", "chatgpt", Some("pro"), Some("b")));
    let print = |states: &BTreeMap<String, GoogleAiTransferPolicyState>| {
        states.values().next().unwrap().fingerprint.clone().unwrap()
    };
    set_consent(&old, &store, "gmail", &print(&old), true, 1).unwrap();
    assert!(store.has_consent("gmail", &print(&old)));
    assert!(!store.has_consent("gmail", &print(&new)));
    for stale in [print(&old), String::new()] {
        assert_eq!(
            set_consent(&new, &store, "gmail", &stale, true, 1),
            Err(TransferCommandError::FingerprintStale)
        );
    }
    assert_eq!(
        set_consent(&new, &store, "notion", &print(&new), true, 1),
        Err(TransferCommandError::InvalidConnector)
    );
    let blocked = of("cursor", &facts("cursor", "browser", None, Some("a")));
    assert!(matches!(
        set_consent(&blocked, &store, "gmail", &print(&blocked), true, 1),
        Err(TransferCommandError::Blocked(Some(_)))
    ));
}

#[test]
fn the_state_never_carries_a_key_or_an_account_name() {
    let (_dir, store) = store();
    let mut named = facts("claudeAgent", "claude.ai", Some("max"), None);
    named.identity = Some(vec!["email".into(), "person@example.com".into()]);
    for facts in [keyed(KEY), named] {
        let sent = serde_json::to_string(&state_of("x", None, &facts, &digest, &store)).unwrap();
        assert!(!sent.contains(KEY) && !sent.contains("person@example.com"));
    }
}
