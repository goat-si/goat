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
    // The statement is part of what a person agrees to, so the print moves with it.
    let paid_print = after.fingerprint.clone().unwrap();
    assert_ne!(paid_print, print);
    assert_eq!(
        attest(&keyed(KEY), &print, false),
        Err(TransferCommandError::FingerprintStale)
    );
    attest(&keyed(KEY), &paid_print, false).unwrap();
    let withdrawn = state(&keyed(KEY));
    assert_eq!(withdrawn.policy, Policy::FreeGeminiBlocked);
    assert_eq!(withdrawn.fingerprint.as_deref(), Some(print.as_str()));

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

fn connect(
    store: &TransferConsentStore,
    in_use: &[&GoogleAiTransferPolicyState],
    set_up: &[&GoogleAiTransferPolicyState],
) -> Option<&'static str> {
    let owned = |states: &[&GoogleAiTransferPolicyState]| -> Vec<_> {
        states.iter().map(|state| (*state).clone()).collect()
    };
    let data = WorkspaceSet::from(["gmail".to_owned()]);
    connect_refusal(&data, &owned(in_use), &owned(set_up), store).map(|refusal| refusal.code())
}

#[test]
fn connecting_a_google_app_needs_an_agreement_for_an_ai_in_use() {
    let (_dir, store) = store();
    let of =
        |instance: &str, facts: &TransferFacts| state_of(instance, None, facts, &digest, &store);
    let codex = of("codex", &facts("codex", "chatgpt", Some("pro"), Some("a")));
    let other = of("codex", &facts("codex", "chatgpt", Some("pro"), Some("b")));
    let gemini = of("antigravity", &keyed(KEY));
    let local = GoogleAiTransferPolicyState {
        policy: Policy::LocalOnly,
        ..codex.clone()
    };
    let agree = |state: &GoogleAiTransferPolicyState| {
        let print = state.fingerprint.as_deref().unwrap();
        store.set_consent("gmail", "codex", print, true, 1).unwrap();
    };

    assert_eq!(
        connect(&store, &[], &[]),
        Some("google_ai_transfer_unavailable")
    );
    assert_eq!(
        connect(&store, &[&codex], &[]),
        Some("google_ai_transfer_consent_required")
    );
    assert_eq!(
        connect(&store, &[&gemini], &[&gemini]),
        Some("google_ai_transfer_blocked")
    );
    assert_eq!(connect(&store, &[&local], &[]), None);
    assert_eq!(
        connect(&store, &[&codex], &[&local]),
        Some("google_ai_transfer_consent_required"),
        "a local model nobody uses opens nothing"
    );

    agree(&codex);
    assert_eq!(connect(&store, &[&codex], &[]), None);
    // A bot on another provider does not close the app for the one the person agreed to.
    assert_eq!(connect(&store, &[&gemini, &codex], &[]), None);
    assert_eq!(connect(&store, &[&gemini], &[&codex]), None);
    assert_eq!(
        connect(&store, &[&other], &[]),
        Some("google_ai_transfer_fingerprint_stale")
    );
    let drive = WorkspaceSet::from(["gmail".to_owned(), "google-drive".to_owned()]);
    assert_eq!(
        connect_refusal(&drive, &[gemini], &[], &store).map(|r| r.code()),
        Some("google_ai_transfer_blocked")
    );
}

#[test]
fn a_disconnect_forgets_the_agreements_of_that_app_only() {
    let (dir, store) = store();
    for app in ["gmail", "google-drive"] {
        store.set_consent(app, "codex", "print", true, 1).unwrap();
        store
            .set_consent(app, "claudeAgent", "print-2", true, 1)
            .unwrap();
    }
    store
        .forget_consents(&WorkspaceSet::from(["gmail".to_owned()]))
        .unwrap();
    for store in [&store, &TransferConsentStore::open(dir.path()).unwrap()] {
        assert!(!store.has_consent("gmail", "print") && !store.has_consent("gmail", "print-2"));
        assert!(store.has_consent("google-drive", "print"));
    }
}

/// The web app reads both sentences back: workspaceRefusal.test.ts has the same two.
#[test]
fn a_refusal_names_the_apps_and_the_ai_account() {
    let about = |connectors: &[&str], receiver: &str| TransferAbout {
        connectors: connectors.iter().map(|c| (*c).to_owned()).collect(),
        receiver: receiver.into(),
        provider_instance_id: "one".into(),
    };
    let blocked = TransferRefusal::Blocked {
        reason: Some("unverified_provider_training_policy".into()),
        about: about(&["google-drive", "gmail"], "Grok"),
    };
    assert_eq!(
        blocked.message(),
        "This chat holds Google Workspace data (Gmail, Google Drive), and Grok cannot receive it. Choose another AI account for this chat."
    );
    assert_eq!(
        blocked.details(),
        json!({
            "googleAiTransfer": "google_ai_transfer_blocked",
            "reason": "unverified_provider_training_policy",
            "connectors": ["gmail", "google-drive"],
            "receiver": "Grok",
            "providerInstanceId": "one"
        })
    );
    let consent = TransferRefusal::ConsentRequired {
        about: about(&["google-sheets"], "Work Claude"),
    };
    assert_eq!(
        consent.message(),
        "This chat holds Google Workspace data (Google Sheets), and Work Claude needs your permission to receive it. Allow it, then try again."
    );
    // Connecting an app is about no chat.
    let connecting = TransferRefusal::ConsentRequired {
        about: TransferAbout::default(),
    };
    assert!(!connecting.message().contains("This chat"));
    assert_eq!(
        connecting.details(),
        json!({ "googleAiTransfer": "google_ai_transfer_consent_required" })
    );
}
