use super::*;
use serde_json::json;

fn probe(auth: serde_json::Value) -> ProviderProbeResult {
    serde_json::from_value(json!({
        "installed": true, "version": "1.0.0", "status": "ready", "auth": auth,
        "models": [], "checkedAt": "2026-12-05T00:00:00Z"
    }))
    .unwrap()
}

fn signed_in(email: &str) -> ProviderProbeResult {
    probe(json!({"status": "authenticated", "email": email}))
}

#[test]
fn codex_is_keyed_by_email_and_its_chatgpt_account() {
    let id = identity(
        [(1, Some("acct-1"))],
        "codex",
        &signed_in("Dev@Example.com"),
    )
    .unwrap();
    let expected =
        goat2_contracts::usage_account_identity("codex", Some("dev@example.com"), Some("acct-1"))
            .unwrap();
    assert_eq!(id, expected);
    assert_eq!(id.label, "d\u{2022}\u{2022}\u{2022}@example.com");
}

#[test]
fn codex_without_an_account_id_has_no_key_yet() {
    assert_eq!(
        identity([(1, None)], "codex", &signed_in("dev@example.com")),
        None
    );
    assert_eq!(identity([], "codex", &signed_in("dev@example.com")), None);
}

/// A newer reading without an id (an unavailable read) keeps the key the instance already had.
#[test]
fn the_newest_reported_account_id_stays_while_readings_lack_one() {
    let probe = signed_in("dev@example.com");
    let before = identity([(1, Some("acct-1"))], "codex", &probe).unwrap();
    let after = identity([(1, Some("acct-1")), (2, None)], "codex", &probe).unwrap();
    assert_eq!(before, after);
    let moved = identity([(1, Some("acct-1")), (3, Some("acct-2"))], "codex", &probe).unwrap();
    assert_ne!(moved, before);
}

#[test]
fn claude_is_keyed_by_email_and_organization_when_reported() {
    let plain = identity([], "claudeAgent", &signed_in("dev@example.com")).unwrap();
    let org = identity(
        [],
        "claudeAgent",
        &probe(
            json!({"status": "authenticated", "email": "dev@example.com", "workspaceId": "org-1"}),
        ),
    )
    .unwrap();
    assert_ne!(plain.key, org.key);
}

#[test]
fn no_key_when_the_login_is_unknown_or_routed_elsewhere() {
    for auth in [
        json!({"status": "unauthenticated", "email": "dev@example.com"}),
        json!({"status": "unknown", "email": "dev@example.com"}),
        json!({"status": "authenticated"}),
        json!({"status": "authenticated", "email": "dev@example.com", "endpoint": "https://proxy.example"}),
    ] {
        assert_eq!(
            identity([(1, Some("acct-1"))], "claudeAgent", &probe(auth.clone())),
            None,
            "{auth}"
        );
    }
}
