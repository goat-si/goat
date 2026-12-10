//! W6 credential and status checks.
#![cfg(unix)]
use super::{
    GitLabBackend,
    cli_auth::{self, Glab},
    testkit,
};
use crate::forge::credentials::{CredentialMetadata, CredentialSnapshot};
use crate::secrets::SecretValue;
use std::{fs, os::unix::fs::PermissionsExt};

fn fake_glab(dir: &std::path::Path, token: &str) -> std::path::PathBuf {
    let path = dir.join("glab");
    fs::write(&path, format!("#!/bin/sh\nif [ \"$1\" = '--version' ]; then printf 'glab version 9.9.9\\n'; else printf '%s\\n' '{token}'; fi\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[test]
fn account_validation_rejects_mismatch_token_and_invalid_names() {
    let token = SecretValue::new("synthetic-token");
    assert!(cli_auth::valid_account("alice-1", &token, Some("alice-1")));
    for account in ["", ".alice", "alice bad", "synthetic-token", "x/y"] {
        assert!(!cli_auth::valid_account(account, &token, None));
    }
    assert!(!cli_auth::valid_account("bob", &token, Some("alice")));
}

#[tokio::test]
async fn cli_materialization_rejects_a_changed_fingerprint() {
    let dir = tempfile::tempdir().unwrap();
    let path = fake_glab(dir.path(), "synthetic-token");
    let backend = GitLabBackend::for_tests(Glab::at(path));
    let binary = backend.shared.glab.resolve().await.unwrap();
    let fp = cli_auth::fingerprint(
        &binary,
        "gitlab.example.test",
        &SecretValue::new("synthetic-token"),
    )
    .unwrap();
    let snapshot = CredentialSnapshot::gitlab_cli(
        CredentialMetadata {
            provider: "gitlab".into(),
            origin: "https://gitlab.example.test".into(),
            account: Some("alice".into()),
            secret_kind: None,
        },
        fp,
    )
    .unwrap();
    assert_eq!(
        cli_auth::materialize(&backend.shared, snapshot.identity())
            .await
            .unwrap()
            .expose(),
        "synthetic-token"
    );
    fake_glab(dir.path(), "synthetic-changed");
    assert!(
        cli_auth::materialize(&backend.shared, snapshot.identity())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn recorded_status_contracts() {
    let dir = tempfile::tempdir().unwrap();
    let glab = Glab::at(fake_glab(dir.path(), "synthetic-token-1"));
    for name in [
        "status-ok",
        "status-unauthorized",
        "status-limited",
        "status-forbidden",
        "status-not-found",
        "status-server-error",
        "status-malformed",
        "status-missing-user",
        "status-wrong-account",
    ] {
        testkit::run_with(name, glab.clone())
            .await
            .unwrap_or_else(|e| panic!("{e}"));
    }
}
