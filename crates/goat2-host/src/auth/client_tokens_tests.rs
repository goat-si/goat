use std::fs;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};

use super::client_token_store::{ClientTokensFile, inspect_tokens_file, write_tokens_file_atomic};
use super::*;
use crate::diagnostics::{HostLogLevel, HostLogWriter};

#[test]
fn create_verify_and_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let store = ClientTokenStore::new(dir.path());

    let created = store
        .create(CreateClientTokenRequest {
            label: "  Claude Desktop  ".to_owned(),
            mode: None,
            scopes: None,
            ttl_secs: None,
        })
        .unwrap();

    assert!(created.token.starts_with(CLIENT_TOKEN_PREFIX));
    assert_eq!(created.token.len(), CLIENT_TOKEN_PREFIX.len() + 43);
    assert_eq!(created.summary.label, "Claude Desktop");
    assert_eq!(created.summary.mode, ClientTokenMode::ApprovalRequired);
    assert_eq!(
        created.summary.scopes,
        vec![
            SCOPE_ORCHESTRATION_READ.to_owned(),
            SCOPE_ORCHESTRATION_OPERATE.to_owned(),
        ]
    );
    assert!(created.summary.revoked_at.is_none());
    assert!(created.summary.last_used_at.is_none());

    // Default expiry is ~90 days.
    let created_dt = DateTime::parse_from_rfc3339(&created.summary.created_at)
        .unwrap()
        .with_timezone(&Utc);
    let expires_dt = DateTime::parse_from_rfc3339(created.summary.expires_at.as_ref().unwrap())
        .unwrap()
        .with_timezone(&Utc);
    let diff_secs = (expires_dt - created_dt).num_seconds();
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
    assert!(store.verify("not-a-goat-token").is_none());
    assert!(store.verify("goat_mcp_wrongtokenvalue").is_none());
    assert!(
        store
            .verify(&format!("{CLIENT_TOKEN_PREFIX}{}", "a".repeat(300)))
            .is_none()
    );
}

#[test]
fn list_never_exposes_token_salt_or_hash() {
    let dir = tempfile::tempdir().unwrap();
    let store = ClientTokenStore::new(dir.path());

    let created = store
        .create(CreateClientTokenRequest {
            label: "Audit Client".to_owned(),
            mode: Some(ClientTokenMode::ReadOnly),
            scopes: None,
            ttl_secs: Some(3600),
        })
        .unwrap();

    let disk_json = fs::read_to_string(store.tokens_path()).unwrap();
    assert!(!disk_json.contains(&created.token));
    let disk_val: serde_json::Value = serde_json::from_str(&disk_json).unwrap();
    let stored_salt = disk_val["tokens"][0]["salt"].as_str().unwrap();
    let stored_hash = disk_val["tokens"][0]["tokenHash"].as_str().unwrap();

    let listed = store.list().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, created.summary.id);
    assert_eq!(listed[0].label, "Audit Client");
    assert_eq!(listed[0].mode, ClientTokenMode::ReadOnly);
    assert_eq!(listed[0].created_at, created.summary.created_at);
    assert_eq!(listed[0].expires_at, created.summary.expires_at);
    assert_eq!(listed[0].last_used_at, None);

    let listed_json = serde_json::to_string(&listed).unwrap();
    assert!(!listed_json.contains(&created.token));
    assert!(!listed_json.contains(stored_salt));
    assert!(!listed_json.contains(stored_hash));
    assert!(!listed_json.contains("tokenHash"));
    assert!(!listed_json.contains("salt"));
}

#[test]
fn revoke_invalidates_token_and_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let store = ClientTokenStore::new(dir.path());

    let created = store
        .create(CreateClientTokenRequest {
            label: "Revocable".to_owned(),
            mode: None,
            scopes: None,
            ttl_secs: None,
        })
        .unwrap();

    assert!(store.verify(&created.token).is_some());
    assert_eq!(store.list().unwrap().len(), 1);

    assert!(store.revoke(&created.summary.id).unwrap());
    assert!(store.verify(&created.token).is_none());
    assert!(!store.is_active(&created.summary.id));
    assert!(store.list().unwrap().is_empty());

    // Second revoke returns Ok(false).
    assert!(!store.revoke(&created.summary.id).unwrap());
    assert!(!store.revoke("nonexistent-id").unwrap());
}

#[test]
fn expired_token_fails_verify_and_disappears_from_list() {
    let dir = tempfile::tempdir().unwrap();
    let store = ClientTokenStore::new(dir.path());

    let created = store
        .create(CreateClientTokenRequest {
            label: "Expiring".to_owned(),
            mode: None,
            scopes: None,
            ttl_secs: Some(60),
        })
        .unwrap();

    // Rewrite expiresAt to the past using an atomic replacement so file permissions stay 0600.
    let mut parsed: ClientTokensFile =
        serde_json::from_slice(&fs::read(store.tokens_path()).unwrap()).unwrap();
    parsed.tokens[0].expires_at = Some("2020-01-01T00:00:00.000Z".to_owned());
    write_tokens_file_atomic(store.tokens_path(), &parsed).unwrap();

    assert!(store.verify(&created.token).is_none());
    assert!(!store.is_active(&created.summary.id));
    assert!(store.list().unwrap().is_empty());
    assert!(!store.revoke(&created.summary.id).unwrap());
}

#[test]
fn restart_persistence_across_new_store_instances() {
    let dir = tempfile::tempdir().unwrap();
    let store1 = ClientTokenStore::new(dir.path());

    let active = store1
        .create(CreateClientTokenRequest {
            label: "Keep".to_owned(),
            mode: Some(ClientTokenMode::Auto),
            scopes: None,
            ttl_secs: None,
        })
        .unwrap();
    let revoked = store1
        .create(CreateClientTokenRequest {
            label: "Drop".to_owned(),
            mode: None,
            scopes: None,
            ttl_secs: None,
        })
        .unwrap();
    assert!(store1.revoke(&revoked.summary.id).unwrap());

    // Fresh store simulates process restart.
    let store2 = ClientTokenStore::new(dir.path());
    let grant = store2.verify(&active.token).expect("persisted token works");
    assert_eq!(grant.token_id, active.summary.id);
    assert_eq!(grant.mode, ClientTokenMode::Auto);
    assert!(store2.verify(&revoked.token).is_none());
    assert_eq!(store2.list().unwrap().len(), 1);
}

#[test]
fn cross_instance_live_reload_without_restart() {
    let dir = tempfile::tempdir().unwrap();
    let store_a = ClientTokenStore::new(dir.path());
    let store_b = ClientTokenStore::new(dir.path());

    let t1 = store_a
        .create(CreateClientTokenRequest {
            label: "From A".to_owned(),
            mode: None,
            scopes: None,
            ttl_secs: None,
        })
        .unwrap();
    assert!(store_a.verify(&t1.token).is_some());
    assert!(store_b.verify(&t1.token).is_some());

    // Instance B creates a new token; instance A immediately verifies it without restart.
    let t2 = store_b
        .create(CreateClientTokenRequest {
            label: "From B".to_owned(),
            mode: Some(ClientTokenMode::ReadOnly),
            scopes: None,
            ttl_secs: None,
        })
        .unwrap();
    let grant_b = store_a.verify(&t2.token).expect("live reload sees create");
    assert_eq!(grant_b.token_id, t2.summary.id);
    assert!(grant_b.is_read_only());
    assert_eq!(grant_b.runtime_mode_ceiling(), None);

    // Instance B revokes t1; instance A immediately rejects it without restart.
    assert!(store_b.revoke(&t1.summary.id).unwrap());
    assert!(store_a.verify(&t1.token).is_none());
    assert!(!store_a.is_active(&t1.summary.id));
}

#[cfg(unix)]
#[test]
fn unix_permissions_and_symlink_fail_closed() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let dir = tempfile::tempdir().unwrap();
    let store = ClientTokenStore::new(dir.path());

    let created = store
        .create(CreateClientTokenRequest {
            label: "Perm Check".to_owned(),
            mode: None,
            scopes: None,
            ttl_secs: None,
        })
        .unwrap();

    let mode = fs::symlink_metadata(store.tokens_path())
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
    assert!(store.verify(&created.token).is_some());

    // Loosening permissions to 0644 fails closed even after cache warm-up.
    fs::set_permissions(store.tokens_path(), fs::Permissions::from_mode(0o644)).unwrap();
    assert!(store.verify(&created.token).is_none());
    assert!(!store.is_active(&created.summary.id));

    // Restoring 0600 restores verification.
    fs::set_permissions(store.tokens_path(), fs::Permissions::from_mode(0o600)).unwrap();
    assert!(store.verify(&created.token).is_some());

    // Replacing client-tokens.json with a symlink fails closed.
    let real_copy = dir.path().join("real-client-tokens.json");
    fs::rename(store.tokens_path(), &real_copy).unwrap();
    symlink(&real_copy, store.tokens_path()).unwrap();
    assert!(store.verify(&created.token).is_none());
    assert!(!store.is_active(&created.summary.id));
}

#[test]
fn mark_used_sets_timestamp_and_throttles_within_interval() {
    let dir = tempfile::tempdir().unwrap();
    let store = ClientTokenStore::new(dir.path());

    let created = store
        .create(CreateClientTokenRequest {
            label: "Usage Tracking".to_owned(),
            mode: None,
            scopes: None,
            ttl_secs: None,
        })
        .unwrap();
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
fn debug_and_redaction_scrub_raw_tokens_including_host_log() {
    let dir = tempfile::tempdir().unwrap();
    let store = ClientTokenStore::new(dir.path());

    let created = store
        .create(CreateClientTokenRequest {
            label: "Redaction Test".to_owned(),
            mode: None,
            scopes: None,
            ttl_secs: None,
        })
        .unwrap();

    // Debug never exposes the raw token.
    let dbg = format!("{created:?}");
    assert!(!dbg.contains(&created.token));
    assert!(dbg.contains("[REDACTED]"));

    // Direct text redaction scrubs bare tokens.
    let msg = format!(
        "Authorization: Bearer {} and second {}",
        created.token, created.token
    );
    let scrubbed = redact_client_tokens(&msg);
    assert!(!scrubbed.contains(&created.token));
    assert_eq!(
        scrubbed,
        "Authorization: Bearer [REDACTED] and second [REDACTED]"
    );

    // Recursive JSON value redaction scrubs strings, nested arrays/objects, and keys.
    let mut val = serde_json::json!({
        "header": format!("Bearer {}", created.token),
        "nested": {
            "list": [created.token, "safe-value"],
            created.token.clone(): "key-secret"
        }
    });
    redact_client_tokens_value(&mut val);
    let serialized = serde_json::to_string(&val).unwrap();
    assert!(!serialized.contains(&created.token));
    assert!(serialized.contains("[REDACTED]"));
    assert!(serialized.contains("safe-value"));

    // HostLogWriter::record scrubs bare goat_mcp_... tokens from both message and fields.
    let writer = HostLogWriter::open(dir.path()).unwrap();
    writer.record(
        HostLogLevel::Warn,
        "mcp.auth",
        format!("rejected client token {}", created.token),
        Some(serde_json::json!({
            "presented": created.token,
            "nested": [format!("prefix {} suffix", created.token)]
        })),
    );

    let recent = writer.recent(10, None, None);
    assert_eq!(recent.len(), 1);
    assert!(!recent[0].message.contains(&created.token));
    assert!(recent[0].message.contains("[REDACTED]"));
    let recent_fields = serde_json::to_string(&recent[0].fields).unwrap();
    assert!(!recent_fields.contains(&created.token));
    assert!(recent_fields.contains("[REDACTED]"));

    let on_disk = fs::read_to_string(writer.path()).unwrap();
    assert!(!on_disk.contains(&created.token));
    assert!(on_disk.contains("[REDACTED]"));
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
