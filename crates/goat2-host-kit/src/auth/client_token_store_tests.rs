use std::fs;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};

use super::client_token_store::{
    ClientTokensFile, StoredClientToken, inspect_tokens_file, write_tokens_file_atomic,
};
use super::*;

const ASIDE: Option<ClientTokenMode> = Some(ClientTokenMode::AsideConnection);

fn open() -> (tempfile::TempDir, ClientTokenStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = ClientTokenStore::new(dir.path());
    (dir, store)
}

/// A token without scopes of its own.
fn create(
    store: &ClientTokenStore,
    label: &str,
    mode: Option<ClientTokenMode>,
    ttl_secs: Option<u64>,
) -> CreatedClientToken {
    let label = label.to_owned();
    let request = CreateClientTokenRequest {
        label,
        mode,
        scopes: None,
        ttl_secs,
    };
    store.create(request).unwrap()
}

/// Whether a token signs in, which has to be the same as whether it is active.
fn signs_in(store: &ClientTokenStore, created: &CreatedClientToken) -> bool {
    let is_active = store.is_active(&created.summary.id);
    assert_eq!(store.verify(&created.token).is_some(), is_active);
    is_active
}

/// Changes the last token in the file, whose permissions stay 0600.
fn change_last(store: &ClientTokenStore, change: impl FnOnce(&mut StoredClientToken)) {
    let saved = fs::read(store.tokens_path()).unwrap();
    let mut file: ClientTokensFile = serde_json::from_slice(&saved).unwrap();
    change(file.tokens.last_mut().unwrap());
    write_tokens_file_atomic(store.tokens_path(), &file).unwrap();
}

#[test]
fn create_verify_and_defaults() {
    let (_dir, store) = open();
    let created = create(&store, "  Claude Desktop  ", None, None);

    assert!(created.token.starts_with(CLIENT_TOKEN_PREFIX));
    assert_eq!(created.token.len(), CLIENT_TOKEN_PREFIX.len() + 43);
    assert_eq!(created.summary.label, "Claude Desktop");
    assert_eq!(created.summary.mode, ClientTokenMode::ApprovalRequired);
    assert_eq!(
        created.summary.scopes,
        [SCOPE_ORCHESTRATION_READ, SCOPE_ORCHESTRATION_OPERATE]
    );
    assert!(created.summary.revoked_at.is_none());
    assert!(created.summary.last_used_at.is_none());

    // Default expiry is ~90 days.
    let time = |text: &str| DateTime::parse_from_rfc3339(text).unwrap();
    let expires_at = time(created.summary.expires_at.as_ref().unwrap());
    let diff_secs = (expires_at - time(&created.summary.created_at)).num_seconds();
    assert_eq!(diff_secs, (DEFAULT_CLIENT_TOKEN_TTL_DAYS * 86_400) as i64);

    let grant = store.verify(&created.token).expect("valid token verifies");
    assert_eq!(grant.token_id, created.summary.id);
    assert_eq!(grant.label, "Claude Desktop");
    assert_eq!(grant.mode, ClientTokenMode::ApprovalRequired);
    assert!(grant.has_scope(SCOPE_ORCHESTRATION_READ));
    assert!(grant.has_scope(SCOPE_ORCHESTRATION_OPERATE));
    assert!(!grant.has_scope(SCOPE_SETTINGS_WRITE));
    assert!(!grant.is_read_only());
    assert_eq!(
        grant.runtime_mode_ceiling(),
        Some(goat2_contracts::RuntimeMode::ApprovalRequired)
    );
    assert!(store.is_active(&created.summary.id));

    // Unknown / malformed tokens fail closed.
    let long = format!("{CLIENT_TOKEN_PREFIX}{}", "a".repeat(300));
    for wrong in ["not-a-goat-token", "goat_mcp_wrongtokenvalue", &long] {
        assert!(store.verify(wrong).is_none());
    }
}

#[test]
fn list_never_exposes_token_salt_or_hash() {
    let (_dir, store) = open();
    let created = create(
        &store,
        "Audit Client",
        Some(ClientTokenMode::ReadOnly),
        Some(3600),
    );

    let disk_json = fs::read_to_string(store.tokens_path()).unwrap();
    assert!(!disk_json.contains(&created.token));
    let disk_val: serde_json::Value = serde_json::from_str(&disk_json).unwrap();
    let stored_salt = disk_val["tokens"][0]["salt"].as_str().unwrap();
    let stored_hash = disk_val["tokens"][0]["tokenHash"].as_str().unwrap();

    let listed = store.list().unwrap();
    assert_eq!(listed, [created.summary]);
    assert_eq!(listed[0].last_used_at, None);
    let listed_json = serde_json::to_string(&listed).unwrap();
    for secret in [
        &created.token,
        stored_salt,
        stored_hash,
        "tokenHash",
        "salt",
    ] {
        assert!(!listed_json.contains(secret));
    }
}

#[test]
fn revoke_invalidates_token_and_is_idempotent() {
    let (_dir, store) = open();
    let created = create(&store, "Revocable", None, None);

    assert!(store.verify(&created.token).is_some());
    assert_eq!(store.list().unwrap().len(), 1);

    assert!(store.revoke(&created.summary.id).unwrap());
    assert!(!signs_in(&store, &created));
    assert!(store.list().unwrap().is_empty());

    // Second revoke returns Ok(false).
    assert!(!store.revoke(&created.summary.id).unwrap());
    assert!(!store.revoke("nonexistent-id").unwrap());
}

#[test]
fn expired_token_fails_verify_and_disappears_from_list() {
    let (_dir, store) = open();
    let created = create(&store, "Expiring", None, Some(60));

    let past = "2020-01-01T00:00:00.000Z".to_owned();
    change_last(&store, |token| token.expires_at = Some(past));

    assert!(!signs_in(&store, &created));
    assert!(store.list().unwrap().is_empty());
    assert!(!store.revoke(&created.summary.id).unwrap());
}

#[test]
fn restart_persistence_across_new_store_instances() {
    let dir = tempfile::tempdir().unwrap();
    let store1 = ClientTokenStore::new(dir.path());

    let active = create(&store1, "Keep", Some(ClientTokenMode::Auto), None);
    let revoked = create(&store1, "Drop", None, None);
    assert!(store1.revoke(&revoked.summary.id).unwrap());

    // Fresh store simulates process restart.
    let store2 = ClientTokenStore::new(dir.path());
    let grant = store2.verify(&active.token).expect("persisted token works");
    assert_eq!(grant.token_id, active.summary.id);
    assert_eq!(grant.mode, ClientTokenMode::Auto);
    assert!(store2.verify(&revoked.token).is_none());
    assert_eq!(store2.list().unwrap().len(), 1);

    // Aside's connection is saved as a token that an older GOAT, which does not know its kind, gives nothing.
    let aside = create(&store2, "Aside", ASIDE, None);
    let grant = store1.verify(&aside.token).unwrap();
    assert!(grant.is_aside_connection() && grant.scopes.is_empty());
    // All may be made in one millisecond, and the newest still comes first.
    change_last(&store2, |last| {
        last.created_at = active.summary.created_at.clone()
    });
    let saved = std::fs::read_to_string(store2.tokens_path()).unwrap();
    let file: serde_json::Value = serde_json::from_str(&saved).unwrap();
    let last = file["tokens"].as_array().unwrap().last().unwrap();
    assert_eq!(
        (&last["mode"], &last["scopes"]),
        (&"read-only".into(), &serde_json::json!([]))
    );
    // The next key ends an unused one, and Aside is told apart from others when it comes with an old key.
    let next = create(&store2, "Aside", ASIDE, None);
    // Both may be made in one millisecond.
    change_last(&store2, |last| {
        last.created_at = aside.summary.created_at.clone()
    });
    assert!(store2.sign_in("goat_mcp_unknown").is_none() && !store2.is_aside_key_refused(None));
    assert!(store2.sign_in(&aside.token).is_none() && store2.is_aside_key_refused(None));
    assert!(store2.sign_in(&next.token).is_some() && !store2.is_aside_key_refused(None));
    // An older entry that comes again and again beside it asks for nothing.
    assert!(store2.sign_in(&aside.token).is_none() && !store2.is_aside_key_refused(None));
    // Cancel ends no key in use, and one of the two comes first when both come at once.
    assert!(!store2.cancel_aside_key(&next.summary.id).unwrap() && signs_in(&store2, &next));
    assert!(!store2.cancel_aside_key(&active.summary.id).unwrap());
    for _ in 0..40 {
        let key = create(&store2, "Aside", ASIDE, None);
        let start = std::sync::Barrier::new(2);
        let (let_in, is_cancelled) = std::thread::scope(|scope| {
            let first = scope.spawn(|| {
                start.wait();
                store2.sign_in(&key.token).is_some()
            });
            start.wait();
            let is_cancelled = store2.cancel_aside_key(&key.summary.id).unwrap();
            (first.join().unwrap(), is_cancelled)
        });
        assert!(let_in != is_cancelled && signs_in(&store2, &key) == let_in);
    }
    let next = create(&store2, "Aside", ASIDE, None);
    // One that ends soon works until the key made in its place is used.
    assert!(store2.sign_in(&next.token).is_some() && !store2.is_aside_key_ending(None));
    let soon = (Utc::now() + chrono::Duration::days(13)).to_rfc3339();
    change_last(&store2, |last| last.expires_at = Some(soon));
    let renewed = create(&store2, "Aside", ASIDE, None);
    assert!(store2.is_aside_key_ending(None) && signs_in(&store2, &next));
    assert!(store2.sign_in(&renewed.token).is_some() && !store2.is_aside_key_ending(None));
    assert!(!signs_in(&store2, &next));
    // A use counts as a sign of an entry for ten minutes, and not after the key was revoked.
    for key in store2.aside_keys() {
        assert!(store2.is_aside_key_in_use(None) && store2.revoke(&key.id).unwrap());
    }
    assert!(!store2.is_aside_key_in_use(None));
    let renewed = create(&store2, "Aside", ASIDE, None);
    // Unused for ten minutes it ends by itself, and once used it stays.
    for (is_used, age, stays) in [
        (true, 11, true),
        (false, 11, false),
        (false, 9, true),
        (false, -5, false),
    ] {
        change_last(&store2, |last| {
            last.created_at = (Utc::now() - chrono::Duration::minutes(age)).to_rfc3339();
            last.last_used_at = is_used.then(|| last.created_at.clone());
        });
        assert_eq!(signs_in(&store2, &renewed), stays);
        assert!(!store2.is_aside_key_in_use(None));
        assert_eq!(
            store2
                .aside_keys()
                .iter()
                .any(|key| key.id == renewed.summary.id),
            stays
        );
    }
    write_tokens_file_atomic(store2.tokens_path(), &serde_json::from_str(&saved).unwrap()).unwrap();
    // A kind of a newer GOAT signs in nowhere, can be revoked, and is still there after another token was made.
    for newer in [r#"{"name":1}"#, "\"made-later\""] {
        let newer = saved.replace("\"aside-connection\"", newer);
        fs::write(store2.tokens_path(), newer).unwrap();
        assert!(store2.verify(&aside.token).is_none() && store2.verify(&active.token).is_some());
        assert_eq!(store2.list().unwrap()[0].mode, ClientTokenMode::Unknown);
    }
    assert!(store2.revoke(&active.summary.id).unwrap());
    assert!(
        std::fs::read_to_string(store2.tokens_path())
            .unwrap()
            .contains("made-later")
    );
}

#[test]
fn an_account_of_another_shape_stops_no_token() {
    let (_dir, store) = open();
    let full = create(&store, "Full", Some(ClientTokenMode::FullAccess), None);
    let aside = store.create_aside_key(Some("u1")).unwrap();
    for shape in [serde_json::json!(7), serde_json::json!(["u1"])] {
        let saved = fs::read(store.tokens_path()).unwrap();
        let mut file: serde_json::Value = serde_json::from_slice(&saved).unwrap();
        file["tokens"][1]["account"] = shape.clone();
        file["tokens"][1]["replaces"] = shape;
        fs::write(store.tokens_path(), file.to_string()).unwrap();
        assert!(signs_in(&store, &full) && signs_in(&store, &aside));
        assert_eq!(store.aside_keys()[0].account, None);
    }
    // Only another key of Aside ends with the first use of a new one.
    for id in [&full.summary.id, &aside.summary.id] {
        change_last(&store, |aside| aside.replaces = Some(id.as_str().into()));
        let store = ClientTokenStore::new(store.data_dir());
        assert!(store.sign_in(&aside.token).is_some() && signs_in(&store, &aside));
        assert!(signs_in(&store, &full));
    }
}

/// What happens to the key of one Aside account changes nothing for another, whichever came first.
#[test]
fn keys_of_an_aside_account_leave_those_of_another_alone() {
    for (mine, other) in [
        (Some("u0"), Some("u1")),
        (Some("u1"), Some("u0")),
        (Some("u1"), None),
    ] {
        let (_dir, store) = open();
        let theirs = store.create_aside_key(other).unwrap();
        let first = store.create_aside_key(mine).unwrap();
        assert_eq!(first.summary.account.as_deref(), mine);
        let second = store.create_aside_key(mine).unwrap();
        assert!(signs_in(&store, &theirs) && !signs_in(&store, &first));
        assert!(store.sign_in(&theirs.token).is_some() && store.sign_in(&second.token).is_some());
        // A newer key of one account does not hide that Aside brings an ended one in the other.
        assert!(!store.is_aside_key_refused(other) && store.revoke(&theirs.summary.id).unwrap());
        assert!(store.is_aside_key_refused(other) && !store.is_aside_key_refused(mine));
        let newest = store.create_aside_key(mine).unwrap();
        assert!(store.sign_in(&theirs.token).is_none() && store.sign_in(&newest.token).is_some());
        assert!(store.is_aside_key_refused(other) && !store.is_aside_key_refused(mine));
        let renewed = store.create_aside_key(other).unwrap();
        assert!(store.sign_in(&renewed.token).is_some() && !store.is_aside_key_refused(other));
        assert!(signs_in(&store, &second) && signs_in(&store, &newest));
        // The same for a use, and for a new key in place of one that ends soon.
        let soon = (Utc::now() + chrono::Duration::days(13)).to_rfc3339();
        change_last(&store, |last| last.expires_at = Some(soon));
        assert!(store.is_aside_key_ending(other) && !store.is_aside_key_ending(mine));
        let third = store.create_aside_key(mine).unwrap();
        assert!(store.sign_in(&third.token).is_some() && signs_in(&store, &renewed));
        assert!(store.is_aside_key_in_use(other) && store.revoke(&renewed.summary.id).unwrap());
        assert!(!store.is_aside_key_in_use(other) && store.is_aside_key_in_use(mine));
    }
}

#[test]
fn cross_instance_live_reload_without_restart() {
    let dir = tempfile::tempdir().unwrap();
    let store_a = ClientTokenStore::new(dir.path());
    let store_b = ClientTokenStore::new(dir.path());

    let t1 = create(&store_a, "From A", None, None);
    assert!(store_a.verify(&t1.token).is_some());
    assert!(store_b.verify(&t1.token).is_some());

    // Instance B creates a new token; instance A immediately verifies it without restart.
    let t2 = create(&store_b, "From B", Some(ClientTokenMode::ReadOnly), None);
    let grant_b = store_a.verify(&t2.token).expect("live reload sees create");
    assert_eq!(grant_b.token_id, t2.summary.id);
    assert!(grant_b.is_read_only());
    assert_eq!(grant_b.runtime_mode_ceiling(), None);

    // Instance B revokes t1; instance A immediately rejects it without restart.
    assert!(store_b.revoke(&t1.summary.id).unwrap());
    assert!(!signs_in(&store_a, &t1));
}

#[cfg(unix)]
#[test]
fn unix_permissions_and_symlink_fail_closed() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let (dir, store) = open();
    let created = create(&store, "Perm Check", None, None);

    let file = fs::symlink_metadata(store.tokens_path()).unwrap();
    assert_eq!(file.permissions().mode() & 0o777, 0o600);
    assert!(store.verify(&created.token).is_some());

    // Loosening permissions to 0644 fails closed even after cache warm-up.
    fs::set_permissions(store.tokens_path(), fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!signs_in(&store, &created));

    // Restoring 0600 restores verification.
    fs::set_permissions(store.tokens_path(), fs::Permissions::from_mode(0o600)).unwrap();
    assert!(store.verify(&created.token).is_some());

    // Replacing client-tokens.json with a symlink fails closed.
    let real_copy = dir.path().join("real-client-tokens.json");
    fs::rename(store.tokens_path(), &real_copy).unwrap();
    symlink(&real_copy, store.tokens_path()).unwrap();
    assert!(!signs_in(&store, &created));
}

#[test]
fn mark_used_sets_timestamp_and_throttles_within_interval() {
    let (_dir, store) = open();
    let created = create(&store, "Usage Tracking", None, None);
    assert!(store.list().unwrap()[0].last_used_at.is_none());

    let t0 = Instant::now();
    store.mark_used_at(&created.summary.id, t0);

    let first_used = store.list().unwrap()[0]
        .last_used_at
        .clone()
        .expect("first mark_used persists lastUsedAt");
    let stamp_after_first = inspect_tokens_file(store.tokens_path()).unwrap().unwrap();

    // Within 60s throttle window: no disk write occurs.
    store.mark_used_at(&created.summary.id, t0 + Duration::from_secs(30));
    let stamp_after_throttled = inspect_tokens_file(store.tokens_path()).unwrap().unwrap();
    assert_eq!(stamp_after_first, stamp_after_throttled);
    assert_eq!(
        store.list().unwrap()[0].last_used_at.as_deref(),
        Some(first_used.as_str())
    );

    // Once 60s has elapsed, the next mark_used persists again.
    store.mark_used_at(
        &created.summary.id,
        t0 + Duration::from_millis(MARK_USED_INTERVAL_MS),
    );
    let stamp_after_second = inspect_tokens_file(store.tokens_path()).unwrap().unwrap();
    #[cfg(unix)]
    assert_ne!(stamp_after_first.ino, stamp_after_second.ino);
    #[cfg(not(unix))]
    let _ = stamp_after_second;
    assert!(store.list().unwrap()[0].last_used_at.is_some());
}

#[test]
fn mode_and_scope_validation_rules() {
    // Default mode & scopes.
    let (mode, scopes) = resolve_mode_and_scopes(None, None).unwrap();
    assert_eq!(mode, ClientTokenMode::ApprovalRequired);
    assert_eq!(
        scopes,
        vec![
            SCOPE_ORCHESTRATION_READ.to_owned(),
            SCOPE_ORCHESTRATION_OPERATE.to_owned(),
        ]
    );

    // FullAccess defaults to all 18 AUTH_STANDARD_CLIENT_SCOPES.
    let (mode, scopes) = resolve_mode_and_scopes(Some(ClientTokenMode::FullAccess), None).unwrap();
    assert_eq!(mode, ClientTokenMode::FullAccess);
    assert_eq!(scopes.len(), 18);
    assert_eq!(scopes.len(), AUTH_STANDARD_CLIENT_SCOPES.len());
    assert!(!scopes.iter().any(|s| s == SCOPE_ORCHESTRATION_APPROVE));

    // orchestration:approve without orchestration:operate is rejected with exact v1 message.
    let err = resolve_mode_and_scopes(
        None,
        Some(&[
            SCOPE_ORCHESTRATION_READ.to_owned(),
            SCOPE_ORCHESTRATION_APPROVE.to_owned(),
        ]),
    )
    .unwrap_err();
    assert!(
        err.to_string()
            .contains("orchestration:approve needs orchestration:operate."),
        "unexpected error: {err}"
    );

    // orchestration:approve WITH orchestration:operate succeeds.
    let (mode, scopes) = resolve_mode_and_scopes(
        None,
        Some(&[
            SCOPE_ORCHESTRATION_OPERATE.to_owned(),
            SCOPE_ORCHESTRATION_APPROVE.to_owned(),
            SCOPE_ORCHESTRATION_OPERATE.to_owned(),
        ]),
    )
    .unwrap();
    assert_eq!(mode, ClientTokenMode::ApprovalRequired);
    assert_eq!(
        scopes,
        vec![
            SCOPE_ORCHESTRATION_OPERATE.to_owned(),
            SCOPE_ORCHESTRATION_APPROVE.to_owned(),
        ]
    );

    // ReadOnly with write scopes is rejected.
    let err = resolve_mode_and_scopes(
        Some(ClientTokenMode::ReadOnly),
        Some(&[
            SCOPE_ORCHESTRATION_READ.to_owned(),
            SCOPE_FILESYSTEM_WRITE.to_owned(),
        ]),
    )
    .unwrap_err();
    assert!(matches!(err, ClientTokenError::InvalidMode(_)));

    // ReadOnly with read scopes succeeds.
    let (mode, scopes) = resolve_mode_and_scopes(
        Some(ClientTokenMode::ReadOnly),
        Some(&[
            SCOPE_ORCHESTRATION_READ.to_owned(),
            SCOPE_DIAGNOSTICS_READ.to_owned(),
        ]),
    )
    .unwrap();
    assert_eq!(mode, ClientTokenMode::ReadOnly);
    assert_eq!(
        scopes,
        vec![
            SCOPE_ORCHESTRATION_READ.to_owned(),
            SCOPE_DIAGNOSTICS_READ.to_owned(),
        ]
    );

    // Explicit scopes without mode and without orchestration:operate resolve to ReadOnly.
    let (mode, scopes) =
        resolve_mode_and_scopes(None, Some(&[SCOPE_ORCHESTRATION_READ.to_owned()])).unwrap();
    assert_eq!(mode, ClientTokenMode::ReadOnly);
    assert_eq!(scopes, vec![SCOPE_ORCHESTRATION_READ.to_owned()]);

    // Non-read-only explicit mode without orchestration:operate is rejected.
    let err = resolve_mode_and_scopes(
        Some(ClientTokenMode::Auto),
        Some(&[SCOPE_ORCHESTRATION_READ.to_owned()]),
    )
    .unwrap_err();
    assert!(matches!(err, ClientTokenError::InvalidMode(_)));

    // Unknown scope is rejected.
    let err = resolve_mode_and_scopes(None, Some(&["admin:root".to_owned()])).unwrap_err();
    assert!(matches!(err, ClientTokenError::InvalidScope(_)));
}

#[test]
fn label_and_ttl_validation() {
    let dir = tempfile::tempdir().unwrap();
    let store = ClientTokenStore::new(dir.path());

    assert!(matches!(
        store.create(CreateClientTokenRequest {
            label: "   ".to_owned(),
            mode: None,
            scopes: None,
            ttl_secs: None,
        }),
        Err(ClientTokenError::InvalidLabel(_))
    ));
    assert!(matches!(
        store.create(CreateClientTokenRequest {
            label: "a".repeat(MAX_LABEL_CHARS + 1),
            mode: None,
            scopes: None,
            ttl_secs: None,
        }),
        Err(ClientTokenError::InvalidLabel(_))
    ));
    assert!(matches!(
        store.create(CreateClientTokenRequest {
            label: "line1\nline2".to_owned(),
            mode: None,
            scopes: None,
            ttl_secs: None,
        }),
        Err(ClientTokenError::InvalidLabel(_))
    ));
    assert!(matches!(
        store.create(CreateClientTokenRequest {
            label: "Zero TTL".to_owned(),
            mode: None,
            scopes: None,
            ttl_secs: Some(0),
        }),
        Err(ClientTokenError::InvalidTtl(_))
    ));
    assert!(matches!(
        store.create(CreateClientTokenRequest {
            label: "Huge TTL".to_owned(),
            mode: None,
            scopes: None,
            ttl_secs: Some(MAX_CLIENT_TOKEN_TTL_SECS + 1),
        }),
        Err(ClientTokenError::InvalidTtl(_))
    ));
}

#[tokio::test]
async fn task_local_active_outside_client_scoping() {
    assert!(active_outside_client().is_none());

    let grant = ClientTokenGrant {
        token_id: "tok-1".to_owned(),
        label: "Outside".to_owned(),
        mode: ClientTokenMode::ReadOnly,
        scopes: vec![SCOPE_ORCHESTRATION_READ.to_owned()],
    };

    let observed = ACTIVE_OUTSIDE_CLIENT
        .scope(Some(grant.clone()), async { active_outside_client() })
        .await;
    assert_eq!(observed, Some(grant));
    assert!(active_outside_client().is_none());
}
