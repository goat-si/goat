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

fn with_org(email: &str, org: &str) -> ProviderProbeResult {
    probe(json!({"status": "authenticated", "email": email, "workspaceId": org}))
}

/// Keys a probe the way the providers list does: through the epoch's recorded scope.
fn claude_key(scopes: &mut HashMap<String, Scope>, probe: &ProviderProbeResult) -> Option<String> {
    let _ = note_scope(scopes, "claude", probe);
    identity(
        [],
        "claudeAgent",
        probe,
        workspace(scopes.get("claude"), probe),
    )
    .map(|id| id.key)
}

#[test]
fn codex_is_keyed_by_email_and_its_chatgpt_account() {
    let id = identity(
        [(1, Some("acct-1"))],
        "codex",
        &signed_in("Dev@Example.com"),
        None,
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
    let probe = signed_in("dev@example.com");
    assert_eq!(identity([(1, None)], "codex", &probe, None), None);
    assert_eq!(identity([], "codex", &probe, None), None);
    // A blank or whitespace id is no account id (never an email-only key).
    assert_eq!(identity([(1, Some(""))], "codex", &probe, None), None);
    assert_eq!(identity([(1, Some("   "))], "codex", &probe, None), None);
    // ...and never hides a real one recorded before it.
    let real = identity([(1, Some("acct-1"))], "codex", &probe, None).unwrap();
    assert_eq!(
        identity([(1, Some("acct-1")), (2, Some(" "))], "codex", &probe, None),
        Some(real)
    );
}

/// A newer reading without an id (an unavailable read) keeps the key the instance already had.
#[test]
fn the_newest_reported_account_id_stays_while_readings_lack_one() {
    let probe = signed_in("dev@example.com");
    let before = identity([(1, Some("acct-1"))], "codex", &probe, None).unwrap();
    let after = identity([(1, Some("acct-1")), (2, None)], "codex", &probe, None).unwrap();
    assert_eq!(before, after);
    let moved = identity(
        [(1, Some("acct-1")), (3, Some("acct-2"))],
        "codex",
        &probe,
        None,
    )
    .unwrap();
    assert_ne!(moved, before);
}

#[test]
fn claude_is_keyed_by_email_and_organization_when_reported() {
    let plain = identity([], "claudeAgent", &signed_in("dev@example.com"), None).unwrap();
    let org = identity(
        [],
        "claudeAgent",
        &with_org("dev@example.com", "org-1"),
        Some("org-1"),
    )
    .unwrap();
    assert_ne!(plain.key, org.key);
}

/// Review r1 P1: a probe that omits (or adds) the organization never re-keys the row within one
/// usage epoch; only a new epoch (the account may have changed) or another email starts over.
#[test]
fn the_first_probe_fixes_the_workspace_for_the_epoch() {
    let mut scopes = HashMap::new();
    let with = claude_key(&mut scopes, &with_org("dev@example.com", "org-1")).unwrap();
    assert_eq!(
        claude_key(&mut scopes, &signed_in("dev@example.com")),
        Some(with.clone())
    );
    assert_eq!(
        claude_key(&mut scopes, &with_org("Dev@Example.com", "org-2")),
        Some(with.clone())
    );

    // Epoch boundary (forget_usage removes the entry): a first probe without one keys email-only,
    // and a later probe adding the organization keeps that.
    scopes.remove("claude");
    let without = claude_key(&mut scopes, &signed_in("dev@example.com")).unwrap();
    assert_ne!(without, with);
    assert_eq!(
        claude_key(&mut scopes, &with_org("dev@example.com", "org-1")),
        Some(without)
    );

    // Another email starts over with its own first probe.
    let other = claude_key(&mut scopes, &with_org("ops@example.com", "org-1")).unwrap();
    assert_eq!(
        claude_key(&mut scopes, &signed_in("ops@example.com")),
        Some(other)
    );

    // A signed-out probe records nothing.
    scopes.clear();
    let signed_out = probe(
        json!({"status": "unauthenticated", "email": "dev@example.com", "workspaceId": "org-1"}),
    );
    assert!(!note_scope(&mut scopes, "claude", &signed_out));
    assert!(scopes.is_empty());
}

/// Review r2 P1: a login that changes outside GOAT (another email in an applied probe) is
/// reported, so the host forgets the previous account's limits before keying with the new email;
/// the first email, the same email again and a probe without an email are no change.
#[test]
fn another_email_in_a_probe_is_an_account_change() {
    let mut scopes = HashMap::new();
    assert!(!note_scope(
        &mut scopes,
        "codex",
        &signed_in("dev@example.com")
    ));
    assert!(!note_scope(
        &mut scopes,
        "codex",
        &signed_in(" DEV@example.com")
    ));
    assert!(!note_scope(
        &mut scopes,
        "codex",
        &probe(json!({"status": "authenticated"}))
    ));
    assert!(note_scope(
        &mut scopes,
        "codex",
        &signed_in("ops@example.com")
    ));
    assert!(!note_scope(
        &mut scopes,
        "codex",
        &signed_in("ops@example.com")
    ));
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
            identity(
                [(1, Some("acct-1"))],
                "claudeAgent",
                &probe(auth.clone()),
                None
            ),
            None,
            "{auth}"
        );
    }
}

/// Track C-2: the route follows the probe's endpoint whatever the sign-in state (OpenCodex reports
/// "unknown"), and only a plan-shaped label goes out: never an email or a blank one.
#[test]
fn route_and_plan_come_from_the_probe_and_never_carry_an_email() {
    let cases = [
        (json!({"status": "unknown", "endpoint": "http://127.0.0.1:10100"}), ProviderUsageRoute::Custom, None),
        (json!({"status": "authenticated", "label": " ChatGPT Pro "}), ProviderUsageRoute::Native, Some("ChatGPT Pro")),
        (json!({"status": "authenticated", "endpoint": "  ", "label": "dev@example.com"}), ProviderUsageRoute::Native, None),
        (json!({"status": "authenticated", "label": "   "}), ProviderUsageRoute::Native, None),
    ];
    for (auth, route, plan) in cases {
        assert_eq!(
            route_and_plan(&probe(auth.clone())),
            (route, plan.map(str::to_owned)),
            "{auth}"
        );
    }
}
