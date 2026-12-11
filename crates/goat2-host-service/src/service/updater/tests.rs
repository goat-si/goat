use super::*;
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};

#[cfg(unix)]
#[test]
fn health_check_accepts_a_tagged_target_version() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let binary = dir.path().join("host");
    fs::write(
        &binary,
        "#!/bin/sh\nprintf '%s\\n' '{\"version\":\"2.1.0\"}'\n",
    )
    .unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(cli::default_binary_health_check(&binary, "2.1.0").is_ok());
    assert!(cli::default_binary_health_check(&binary, "2.1.1").is_err());
    assert!(cli::default_binary_health_check(&binary, "goat2-v2.1.0").is_ok());
}

fn generate_test_key(key_id: &str) -> (Ed25519KeyPair, TrustedSigningKey) {
    let rng = SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
    let mut pub_bytes = [0u8; ED25519_PUBLIC_KEY_LEN];
    pub_bytes.copy_from_slice(pair.public_key().as_ref());
    let trusted = TrustedSigningKey {
        key_id: key_id.to_owned(),
        public_key: pub_bytes,
    };
    (pair, trusted)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest: [u8; 32] = Sha256::digest(bytes).into();
    encode_lowercase_hex(&digest)
}

fn sign_manifest(
    version: &str,
    target_triple: &str,
    payload: &[u8],
    key_id: &str,
    pair: &Ed25519KeyPair,
) -> UpdateManifest {
    let mut manifest = UpdateManifest {
        version: version.to_owned(),
        target_triple: target_triple.to_owned(),
        size_bytes: payload.len() as u64,
        sha256: sha256_hex(payload),
        key_id: key_id.to_owned(),
        signature_ed25519: String::new(),
    };
    let sig = pair.sign(&manifest.canonical_signing_bytes());
    manifest.signature_ed25519 = STANDARD.encode(sig.as_ref());
    manifest
}

#[test]
fn valid_signed_update_replaces_target_atomically_and_returns_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("goat2-host");
    let candidate = dir.path().join("goat2-host.new");
    let old_bytes = b"old-host-binary-v1";
    let new_bytes = b"new-host-binary-v2-verified";
    fs::write(&target, old_bytes).unwrap();
    fs::write(&candidate, new_bytes).unwrap();

    let (pair, trusted) = generate_test_key("release-key-2026");
    let keyring = TrustedKeyring::new([trusted]).unwrap();
    let manifest = sign_manifest(
        "2.1.0",
        "aarch64-apple-darwin",
        new_bytes,
        "release-key-2026",
        &pair,
    );

    let receipt = AtomicBinaryUpdater::new()
        .stage_and_apply(
            &target,
            &candidate,
            &manifest,
            &keyring,
            "2.0.0",
            "aarch64-apple-darwin",
            |installed| {
                assert_eq!(fs::read(installed).unwrap(), new_bytes);
                Ok(())
            },
        )
        .unwrap();

    assert_eq!(receipt.version, "2.1.0");
    assert_eq!(receipt.sha256, manifest.sha256);
    assert_eq!(receipt.size_bytes, new_bytes.len() as u64);
    assert_eq!(receipt.key_id, "release-key-2026");
    assert_eq!(fs::read(&target).unwrap(), new_bytes);

    // No temporary staged or rollback files left behind.
    let leftovers: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.contains(".stage.") || name.contains(".rollback.")
        })
        .collect();
    assert!(leftovers.is_empty());
}

#[test]
fn sha256_mismatch_fails_closed_leaving_target_untouched_and_staging_cleaned() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("goat2-host");
    let candidate = dir.path().join("goat2-host.new");
    let old_bytes = b"original-binary-contents";
    let signed_bytes = b"expected-signed-payload!";
    let tampered_bytes = b"TAMPERED-signed-payload!"; // same length, different hash
    assert_eq!(signed_bytes.len(), tampered_bytes.len());

    fs::write(&target, old_bytes).unwrap();
    fs::write(&candidate, tampered_bytes).unwrap();

    let (pair, trusted) = generate_test_key("key-1");
    let keyring = TrustedKeyring::new([trusted]).unwrap();
    let manifest = sign_manifest(
        "2.1.1",
        "x86_64-unknown-linux-gnu",
        signed_bytes,
        "key-1",
        &pair,
    );

    let err = AtomicBinaryUpdater::new()
        .stage_and_apply(
            &target,
            &candidate,
            &manifest,
            &keyring,
            "2.1.0",
            "x86_64-unknown-linux-gnu",
            |_| Ok(()),
        )
        .unwrap_err();
    assert!(matches!(err, UpdaterError::Sha256Mismatch { .. }));
    assert_eq!(fs::read(&target).unwrap(), old_bytes);

    // Staged temp file cleaned up.
    let staged_leftovers = fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().contains(".stage."))
        .count();
    assert_eq!(staged_leftovers, 0);
}

#[test]
fn size_mismatch_fails_closed_leaving_target_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("goat2-host");
    let candidate = dir.path().join("goat2-host.new");
    let old_bytes = b"original-binary";
    let signed_bytes = b"expected-payload";
    let short_bytes = b"short";

    fs::write(&target, old_bytes).unwrap();
    fs::write(&candidate, short_bytes).unwrap();

    let (pair, trusted) = generate_test_key("key-1");
    let keyring = TrustedKeyring::new([trusted]).unwrap();
    let manifest = sign_manifest(
        "2.1.2",
        "aarch64-apple-darwin",
        signed_bytes,
        "key-1",
        &pair,
    );

    let err = AtomicBinaryUpdater::new()
        .stage_and_apply(
            &target,
            &candidate,
            &manifest,
            &keyring,
            "2.1.1",
            "aarch64-apple-darwin",
            |_| Ok(()),
        )
        .unwrap_err();
    assert!(matches!(err, UpdaterError::SizeMismatch { .. }));
    assert_eq!(fs::read(&target).unwrap(), old_bytes);
}

#[test]
fn invalid_signature_and_tampered_metadata_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("goat2-host");
    let candidate = dir.path().join("goat2-host.new");
    let old_bytes = b"old-binary";
    let new_bytes = b"new-binary";
    fs::write(&target, old_bytes).unwrap();
    fs::write(&candidate, new_bytes).unwrap();

    let (pair, trusted) = generate_test_key("key-1");
    let (other_pair, _) = generate_test_key("key-1");
    let keyring = TrustedKeyring::new([trusted]).unwrap();

    // Wrong signing key produces invalid signature.
    let bad_sig_manifest = sign_manifest(
        "2.2.0",
        "aarch64-apple-darwin",
        new_bytes,
        "key-1",
        &other_pair,
    );
    let err = AtomicBinaryUpdater::new()
        .stage_and_apply(
            &target,
            &candidate,
            &bad_sig_manifest,
            &keyring,
            "2.1.0",
            "aarch64-apple-darwin",
            |_| Ok(()),
        )
        .unwrap_err();
    assert!(matches!(err, UpdaterError::InvalidSignature));
    assert_eq!(fs::read(&target).unwrap(), old_bytes);

    // Tampered version after signing fails closed.
    let mut tampered_version =
        sign_manifest("2.2.0", "aarch64-apple-darwin", new_bytes, "key-1", &pair);
    tampered_version.version = "2.2.1".to_owned();
    assert!(matches!(
        verify_manifest_signature(&tampered_version, &keyring).unwrap_err(),
        UpdaterError::InvalidSignature
    ));

    // Tampered target_triple after signing fails closed.
    let mut tampered_triple =
        sign_manifest("2.2.0", "aarch64-apple-darwin", new_bytes, "key-1", &pair);
    tampered_triple.target_triple = "x86_64-unknown-linux-gnu".to_owned();
    assert!(matches!(
        verify_manifest_signature(&tampered_triple, &keyring).unwrap_err(),
        UpdaterError::InvalidSignature
    ));
}

#[test]
fn unknown_key_id_empty_keyring_and_zero_pubkey_fail_closed() {
    // Empty keyring rejected.
    assert!(matches!(
        TrustedKeyring::new(Vec::<TrustedSigningKey>::new()).unwrap_err(),
        UpdaterError::InvalidKeyring(_)
    ));

    // All-zero public key rejected.
    assert!(matches!(
        TrustedKeyring::new([TrustedSigningKey {
            key_id: "zero".to_owned(),
            public_key: [0u8; ED25519_PUBLIC_KEY_LEN],
        }])
        .unwrap_err(),
        UpdaterError::InvalidKeyring(_)
    ));

    // Duplicate key_id rejected.
    let (pair, trusted1) = generate_test_key("dup");
    let (_, trusted2) = generate_test_key("dup");
    assert!(matches!(
        TrustedKeyring::new([trusted1.clone(), trusted2]).unwrap_err(),
        UpdaterError::InvalidKeyring(_)
    ));

    // Unknown key_id in manifest rejected fail-closed.
    let keyring = TrustedKeyring::new([trusted1]).unwrap();
    let manifest = sign_manifest(
        "2.3.0",
        "aarch64-apple-darwin",
        b"payload",
        "other-key",
        &pair,
    );
    assert!(matches!(
        verify_manifest_signature(&manifest, &keyring).unwrap_err(),
        UpdaterError::UnknownKeyId(id) if id == "other-key"
    ));
}

#[cfg(unix)]
#[test]
fn symlink_target_and_symlink_candidate_are_rejected() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let real_target = dir.path().join("real-target");
    let symlink_target = dir.path().join("link-target");
    let real_candidate = dir.path().join("real-candidate");
    let symlink_candidate = dir.path().join("link-candidate");

    let old_bytes = b"real-old-bytes";
    let new_bytes = b"real-new-bytes";
    fs::write(&real_target, old_bytes).unwrap();
    fs::write(&real_candidate, new_bytes).unwrap();
    symlink(&real_target, &symlink_target).unwrap();
    symlink(&real_candidate, &symlink_candidate).unwrap();

    let (pair, trusted) = generate_test_key("k1");
    let keyring = TrustedKeyring::new([trusted]).unwrap();
    let manifest = sign_manifest("2.4.0", "aarch64-apple-darwin", new_bytes, "k1", &pair);

    // Symlink target refused.
    let err = AtomicBinaryUpdater::new()
        .stage_and_apply(
            &symlink_target,
            &real_candidate,
            &manifest,
            &keyring,
            "2.3.0",
            "aarch64-apple-darwin",
            |_| Ok(()),
        )
        .unwrap_err();
    assert!(matches!(err, UpdaterError::UnsafePath { .. }));
    assert_eq!(fs::read(&real_target).unwrap(), old_bytes);

    // Symlink candidate refused.
    let err = AtomicBinaryUpdater::new()
        .stage_and_apply(
            &real_target,
            &symlink_candidate,
            &manifest,
            &keyring,
            "2.3.0",
            "aarch64-apple-darwin",
            |_| Ok(()),
        )
        .unwrap_err();
    assert!(matches!(err, UpdaterError::UnsafePath { .. }));
    assert_eq!(fs::read(&real_target).unwrap(), old_bytes);

    // Direct verify_file_sha256 refuses symlink candidate too.
    let err =
        verify_file_sha256(&symlink_candidate, &manifest.sha256, manifest.size_bytes).unwrap_err();
    assert!(matches!(err, UpdaterError::UnsafePath { .. }));
}

#[test]
fn health_check_failure_triggers_automatic_rollback() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("goat2-host");
    let candidate = dir.path().join("goat2-host.new");
    let old_bytes = b"known-good-previous-binary";
    let new_bytes = b"broken-post-swap-binary";
    fs::write(&target, old_bytes).unwrap();
    fs::write(&candidate, new_bytes).unwrap();

    let (pair, trusted) = generate_test_key("k-roll");
    let keyring = TrustedKeyring::new([trusted]).unwrap();
    let manifest = sign_manifest("2.5.0", "aarch64-apple-darwin", new_bytes, "k-roll", &pair);

    let err = AtomicBinaryUpdater::new()
        .stage_and_apply(
            &target,
            &candidate,
            &manifest,
            &keyring,
            "2.4.0",
            "aarch64-apple-darwin",
            |installed| {
                // Confirm the swap did happen before health check ran.
                assert_eq!(fs::read(installed).unwrap(), new_bytes);
                Err("self-check exited with code 2".to_owned())
            },
        )
        .unwrap_err();

    assert!(matches!(
        err,
        UpdaterError::HealthCheckFailedRolledBack { ref reason }
            if reason == "self-check exited with code 2"
    ));
    // Exact original binary bytes restored.
    assert_eq!(fs::read(&target).unwrap(), old_bytes);
}

#[test]
fn dropped_uncommitted_rollback_guard_restores_original_binary() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("goat2-host");
    let backup = dir.path().join(".goat2-host.rollback.test");
    let staged = dir.path().join(".goat2-host.stage.test");

    let original_bytes = b"exact-original-bytes-before-panic";
    let swapped_bytes = b"swapped-bytes-that-panicked";

    fs::write(&backup, original_bytes).unwrap();
    fs::write(&target, swapped_bytes).unwrap();
    fs::write(&staged, b"leftover").unwrap();

    {
        let _guard = UpdateRollbackGuard::new(
            target.clone(),
            Some(backup.clone()),
            Some(staged.clone()),
            true,
        );
        // Guard dropped without calling commit().
    }

    assert_eq!(fs::read(&target).unwrap(), original_bytes);
    assert!(!backup.exists());
    assert!(!staged.exists());
}

#[test]
fn manifest_deny_unknown_fields_and_signature_encodings() {
    let (pair, trusted) = generate_test_key("enc-key");
    let keyring = TrustedKeyring::new([trusted]).unwrap();
    let payload = b"binary-bytes";

    let mut manifest = sign_manifest("2.6.0", "aarch64-apple-darwin", payload, "enc-key", &pair);
    // Hex-encoded 64-byte signature works.
    let sig = pair.sign(&manifest.canonical_signing_bytes());
    manifest.signature_ed25519 = encode_lowercase_hex(sig.as_ref());
    assert!(verify_manifest_signature(&manifest, &keyring).is_ok());

    // URL-safe no-pad base64 signature works.
    manifest.signature_ed25519 = URL_SAFE_NO_PAD.encode(sig.as_ref());
    assert!(verify_manifest_signature(&manifest, &keyring).is_ok());

    // Unknown JSON field rejected by deny_unknown_fields.
    let mut json = serde_json::to_value(&manifest).unwrap();
    json["extra_untrusted"] = serde_json::json!(true);
    assert!(serde_json::from_value::<UpdateManifest>(json).is_err());
}

#[test]
fn downgrade_replay_and_cross_platform_manifests_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("goat2-host");
    let candidate = dir.path().join("goat2-host.new");
    let old_bytes = b"current-host-binary";
    let new_bytes = b"signed-candidate-binary";
    fs::write(&target, old_bytes).unwrap();
    fs::write(&candidate, new_bytes).unwrap();

    let (pair, trusted) = generate_test_key("k-ver");
    let keyring = TrustedKeyring::new([trusted]).unwrap();

    // 1. Downgrade (2.5.0 -> 2.4.9) fails closed before touching target.
    let downgrade = sign_manifest("2.4.9", "aarch64-apple-darwin", new_bytes, "k-ver", &pair);
    let err = AtomicBinaryUpdater::new()
        .stage_and_apply(
            &target,
            &candidate,
            &downgrade,
            &keyring,
            "2.5.0",
            "aarch64-apple-darwin",
            |_| Ok(()),
        )
        .unwrap_err();
    assert!(matches!(
        err,
        UpdaterError::DowngradeOrReplayRejected { .. }
    ));
    assert_eq!(fs::read(&target).unwrap(), old_bytes);

    // 2. Same-version replay (2.5.0 -> 2.5.0) fails closed.
    let replay = sign_manifest("2.5.0", "aarch64-apple-darwin", new_bytes, "k-ver", &pair);
    let err = AtomicBinaryUpdater::new()
        .stage_and_apply(
            &target,
            &candidate,
            &replay,
            &keyring,
            "2.5.0",
            "aarch64-apple-darwin",
            |_| Ok(()),
        )
        .unwrap_err();
    assert!(matches!(
        err,
        UpdaterError::DowngradeOrReplayRejected { .. }
    ));

    // 3. Prerelease downgrade (2.5.0 -> 2.5.0-rc.1) rejected; upgrade (2.5.0-rc.1 -> 2.5.0) allowed.
    let pre_down = sign_manifest(
        "2.5.0-rc.1",
        "aarch64-apple-darwin",
        new_bytes,
        "k-ver",
        &pair,
    );
    assert!(matches!(
        AtomicBinaryUpdater::new()
            .stage_and_apply(
                &target,
                &candidate,
                &pre_down,
                &keyring,
                "2.5.0",
                "aarch64-apple-darwin",
                |_| Ok(()),
            )
            .unwrap_err(),
        UpdaterError::DowngradeOrReplayRejected { .. }
    ));
    assert!(ensure_strict_upgrade("2.5.0-rc.1", "2.5.0").is_ok());
    assert!(ensure_strict_upgrade("2.5.0-rc.2", "2.5.0-rc.10").is_ok());

    // 4. Cross-platform target triple mismatch fails closed before touching disk.
    let linux_manifest = sign_manifest(
        "2.6.0",
        "x86_64-unknown-linux-gnu",
        new_bytes,
        "k-ver",
        &pair,
    );
    let err = AtomicBinaryUpdater::new()
        .stage_and_apply(
            &target,
            &candidate,
            &linux_manifest,
            &keyring,
            "2.5.0",
            "aarch64-apple-darwin",
            |_| Ok(()),
        )
        .unwrap_err();
    assert!(matches!(
        err,
        UpdaterError::TargetTripleMismatch { ref expected, ref actual }
            if expected == "aarch64-apple-darwin" && actual == "x86_64-unknown-linux-gnu"
    ));
    assert_eq!(fs::read(&target).unwrap(), old_bytes);
}

#[test]
fn rename_aside_swap_replaces_target_and_cleans_old_when_unlocked() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("goat2-host.exe");
    let staged = dir.path().join(".goat2-host.exe.stage.1");
    let old = stale_old_binary_path(&target).unwrap();
    assert_eq!(old, dir.path().join("goat2-host.exe.old"));

    // Pre-seed a stale `.old` file from an earlier run to ensure it gets cleaned before swap.
    fs::write(&old, b"very-old-v0").unwrap();
    fs::write(&target, b"active-v1").unwrap();
    fs::write(&staged, b"new-v2").unwrap();

    replace_active_executable_via_rename_aside(&staged, &target, &old).unwrap();

    assert_eq!(fs::read(&target).unwrap(), b"new-v2");
    assert!(!staged.exists());
    assert!(!old.exists(), "unlocked .old should be removed after swap");
}

#[test]
fn rename_aside_swap_restores_old_binary_when_staged_move_fails() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("goat2-host.exe");
    let missing_staged = dir.path().join(".goat2-host.exe.stage.missing");
    let old = stale_old_binary_path(&target).unwrap();

    fs::write(&target, b"precious-v1-binary").unwrap();

    let err =
        replace_active_executable_via_rename_aside(&missing_staged, &target, &old).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
    assert_eq!(
        fs::read(&target).unwrap(),
        b"precious-v1-binary",
        "original binary must be restored when moving staged file fails"
    );
    assert!(!old.exists());
}

#[test]
fn cleanup_stale_old_binary_removes_regular_file_handles_absent_and_refuses_symlink() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("goat2-host.exe");
    let old = stale_old_binary_path(&target).unwrap();

    // Absent `.old` succeeds with Ok(false).
    assert!(!cleanup_stale_old_binary(&target).unwrap());

    // Existing regular `.old` file is removed cleanly and returns Ok(true).
    fs::write(&old, b"stale-binary").unwrap();
    assert!(cleanup_stale_old_binary(&target).unwrap());
    assert!(!old.exists());

    // Symlink `.old` is refused fail-closed without touching its target.
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let victim = dir.path().join("do-not-delete");
        fs::write(&victim, b"keep-me").unwrap();
        symlink(&victim, &old).unwrap();

        let err = cleanup_stale_old_binary(&target).unwrap_err();
        assert!(matches!(err, UpdaterError::UnsafePath { .. }));
        assert_eq!(fs::read(&victim).unwrap(), b"keep-me");
    }
}

#[test]
fn locked_old_binary_during_rollback_uses_unique_sibling_and_cleans_up_on_next_boot() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("goat2-host.exe");
    let backup = dir.path().join(".goat2-host.exe.rollback.1");
    let old = stale_old_binary_path(&target).unwrap();

    // Simulate post-swap state on Windows where the original running `.exe` is still locked
    // at `goat2-host.exe.old`, the broken new binary sits at `goat2-host.exe`, and we are
    // rolling back from `backup` onto `target`.
    fs::write(&old, b"original-running-v1-locked").unwrap();
    fs::write(&target, b"broken-v2-binary").unwrap();
    fs::write(&backup, b"original-good-v1-backup").unwrap();

    replace_active_executable_via_rename_aside_with_remover(&backup, &target, &old, |path| {
        if path == old {
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "simulated Windows ERROR_SHARING_VIOLATION on locked .old",
            ))
        } else {
            // Keep the fallback aside path on disk as if locked too, so we can assert
            // cleanup_stale_old_binary sweeps BOTH `.old` and `.old.<pid>-<nonce>`.
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "simulated lock on fallback aside path",
            ))
        }
    })
    .unwrap();

    // Original good binary is restored to `<target>`.
    assert_eq!(fs::read(&target).unwrap(), b"original-good-v1-backup");
    assert!(!backup.exists());
    // Locked `<target>.old` is untouched.
    assert_eq!(fs::read(&old).unwrap(), b"original-running-v1-locked");

    // Broken binary was moved aside to a sibling `<filename>.old.<pid>-<nonce>`.
    let fallback_prefix = format!("goat2-host.exe.old.{}-", std::process::id());
    let fallback_entries: Vec<PathBuf> = fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(&fallback_prefix))
        })
        .collect();
    assert_eq!(
        fallback_entries.len(),
        1,
        "expected unique fallback .old.<pid>-<nonce> sibling"
    );
    assert_eq!(fs::read(&fallback_entries[0]).unwrap(), b"broken-v2-binary");

    // On next boot, `cleanup_stale_old_binary` sweeps BOTH `.old` and `.old.<pid>-<nonce>`.
    assert!(cleanup_stale_old_binary(&target).unwrap());
    assert!(!old.exists());
    assert!(!fallback_entries[0].exists());
    assert!(!cleanup_stale_old_binary(&target).unwrap());
}

#[test]
fn signed_cli_update_end_to_end_verifies_ed25519_and_replaces_binary() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("goat2-host");
    let candidate = dir.path().join("goat2-host.new");
    let manifest_path = dir.path().join("manifest.json");
    let keyring_path = default_trusted_keyring_path(dir.path());

    let old_bytes = b"#!/bin/sh\necho '{\"version\":\"2.0.0\"}'\n";
    let new_bytes = b"#!/bin/sh\necho '{\"version\":\"2.1.0\"}'\n";
    fs::write(&target, old_bytes).unwrap();
    fs::write(&candidate, new_bytes).unwrap();

    let (pair, trusted) = generate_test_key("cli-key-2026");
    let triple = current_target_triple();
    let manifest = sign_manifest("2.1.0", &triple, new_bytes, "cli-key-2026", &pair);
    fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    fs::write(
        &keyring_path,
        serde_json::to_vec(&serde_json::json!([
            {
                "key_id": trusted.key_id,
                "public_key": encode_lowercase_hex(&trusted.public_key),
            }
        ]))
        .unwrap(),
    )
    .unwrap();
    // Owner-only on every OS: a temp folder may let other accounts write (Windows ACL inheritance).
    goat2_engine_api::private_fs::restrict_file(&keyring_path).unwrap();

    let args = vec![
        "--data-dir".into(),
        dir.path().to_string_lossy().into_owned(),
        "--manifest".into(),
        manifest_path.to_string_lossy().into_owned(),
        "--candidate".into(),
        candidate.to_string_lossy().into_owned(),
        "--target".into(),
        target.to_string_lossy().into_owned(),
        "--current-version".into(),
        "2.0.0".into(),
        "--target-triple".into(),
        triple,
    ];
    // R4-UPDATE-MLDSA: the manifest carries Ed25519 only, so a host set to require refuses it
    // through the real entry point and leaves the target untouched.
    let mut required = args.clone();
    required.extend(["--mldsa65-policy".to_owned(), "require".to_owned()]);
    let required = parse_signed_update_args_with_policy(required, false).unwrap();
    assert!(matches!(
        run_signed_cli_update_with_health_check(&required, |_| Ok(())),
        Err(UpdaterError::MlDsaRequired)
    ));
    #[cfg(unix)]
    assert!(matches!(
        run_signed_cli_update(&required),
        Err(UpdaterError::MlDsaRequired)
    ));
    assert_eq!(fs::read(&target).unwrap(), old_bytes);
    let mut bad = args.clone();
    bad.extend(["--mldsa65-policy".to_owned(), "off".to_owned()]);
    assert!(parse_signed_update_args_with_policy(bad, false).is_err());

    let opts = parse_signed_update_args_with_policy(args, false).unwrap();

    #[cfg(unix)]
    let receipt = run_signed_cli_update(&opts).unwrap();
    #[cfg(not(unix))]
    let receipt = run_signed_cli_update_with_health_check(&opts, |_| Ok(())).unwrap();

    assert_eq!(receipt.version, "2.1.0");
    assert_eq!(receipt.key_id, "cli-key-2026");
    assert_eq!(fs::read(&target).unwrap(), new_bytes);
}

/// R4-UPDATE-MLDSA: stable builds never take an Ed25519-only signed manifest, and cannot be
/// lowered to prefer; nightly and local builds take it under prefer only.
#[test]
fn signed_manifest_updates_follow_the_ml_dsa_policy() {
    use crate::update::pq::Policy;
    use crate::update::release_source::Channel;
    assert!(matches!(
        signed_manifest_mldsa_gate(Some(Channel::Stable), None),
        Err(UpdaterError::MlDsaRequired)
    ));
    assert!(matches!(
        signed_manifest_mldsa_gate(Some(Channel::Stable), Some(Policy::Prefer)),
        Err(UpdaterError::MlDsaPolicy(_))
    ));
    for channel in [Some(Channel::Nightly), None] {
        assert!(signed_manifest_mldsa_gate(channel, None).is_ok());
        assert!(signed_manifest_mldsa_gate(channel, Some(Policy::Prefer)).is_ok());
        assert!(matches!(
            signed_manifest_mldsa_gate(channel, Some(Policy::Require)),
            Err(UpdaterError::MlDsaRequired)
        ));
    }
}

#[test]
fn signed_cli_pins_trusted_keyring_and_validates_permissions_and_target() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("goat2-host");
    let candidate = dir.path().join("goat2-host.new");
    let manifest_path = dir.path().join("manifest.json");
    let keyring_path = default_trusted_keyring_path(dir.path());
    let arbitrary_keyring = dir.path().join("attacker-keyring.json");

    let old_bytes = b"old-v2.0.0";
    let new_bytes = b"new-v2.1.0";
    fs::write(&target, old_bytes).unwrap();
    fs::write(&candidate, new_bytes).unwrap();

    let (pair, trusted) = generate_test_key("pinned-2026");
    let triple = current_target_triple();
    let manifest = sign_manifest("2.1.0", &triple, new_bytes, "pinned-2026", &pair);
    fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    let keyring_json = serde_json::to_vec(&serde_json::json!([
        {
            "key_id": trusted.key_id,
            "public_key": encode_lowercase_hex(&trusted.public_key),
        }
    ]))
    .unwrap();
    fs::write(&keyring_path, &keyring_json).unwrap();
    fs::write(&arbitrary_keyring, &keyring_json).unwrap();

    // 1. Inline --public-key is refused by default (production policy).
    let err = parse_signed_update_args_with_policy(
        vec![
            "--data-dir".into(),
            dir.path().to_string_lossy().into_owned(),
            "--manifest".into(),
            manifest_path.to_string_lossy().into_owned(),
            "--candidate".into(),
            candidate.to_string_lossy().into_owned(),
            "--target".into(),
            target.to_string_lossy().into_owned(),
            "--public-key".into(),
            format!("pinned-2026={}", encode_lowercase_hex(&trusted.public_key)),
        ],
        false,
    )
    .unwrap_err();
    assert!(err.contains("--public-key"), "unexpected err: {err}");

    // 2. Arbitrary --keyring outside `<data_dir>/release-keyring.json` is refused by default.
    let err = parse_signed_update_args_with_policy(
        vec![
            "--data-dir".into(),
            dir.path().to_string_lossy().into_owned(),
            "--manifest".into(),
            manifest_path.to_string_lossy().into_owned(),
            "--candidate".into(),
            candidate.to_string_lossy().into_owned(),
            "--target".into(),
            target.to_string_lossy().into_owned(),
            "--keyring".into(),
            arbitrary_keyring.to_string_lossy().into_owned(),
        ],
        false,
    )
    .unwrap_err();
    assert!(
        err.contains("pinned trusted keyring"),
        "unexpected err: {err}"
    );

    // 3. Group/world-writable keyring file and symlink keyring file are rejected on Unix.
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};

        fs::set_permissions(&keyring_path, fs::Permissions::from_mode(0o664)).unwrap();
        assert!(matches!(
            load_keyring_from_file(&keyring_path),
            Err(UpdaterError::UnsafePath { .. })
        ));
        fs::set_permissions(&keyring_path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(load_keyring_from_file(&keyring_path).is_ok());

        let link_keyring = dir.path().join("link-keyring.json");
        symlink(&keyring_path, &link_keyring).unwrap();
        assert!(matches!(
            load_keyring_from_file(&link_keyring),
            Err(UpdaterError::UnsafePath { .. })
        ));

        // 4. Symlink target, non-existent target, and protected system target are rejected.
        let link_target = dir.path().join("link-target");
        symlink(&target, &link_target).unwrap();
        assert!(matches!(
            validate_cli_target_path(&link_target, dir.path()),
            Err(UpdaterError::UnsafePath { .. })
        ));

        let missing_target = dir.path().join("does-not-exist");
        assert!(matches!(
            validate_cli_target_path(&missing_target, dir.path()),
            Err(UpdaterError::Io { .. })
        ));

        if Path::new("/etc/hosts").is_file() {
            assert!(matches!(
                validate_cli_target_path(Path::new("/etc/hosts"), dir.path()),
                Err(UpdaterError::UnsafePath { .. })
            ));
        }
    }

    // 5. Explicit dev/test opt-in (`allow_untrusted_keys = true`) permits inline `--public-key`.
    let dev_opts = parse_signed_update_args_with_policy(
        vec![
            "--data-dir".into(),
            dir.path().to_string_lossy().into_owned(),
            "--manifest".into(),
            manifest_path.to_string_lossy().into_owned(),
            "--candidate".into(),
            candidate.to_string_lossy().into_owned(),
            "--target".into(),
            target.to_string_lossy().into_owned(),
            "--public-key".into(),
            format!("pinned-2026={}", encode_lowercase_hex(&trusted.public_key)),
            "--current-version".into(),
            "2.0.0".into(),
            "--target-triple".into(),
            triple,
        ],
        true,
    )
    .unwrap();
    let receipt = run_signed_cli_update_with_health_check(&dev_opts, |_| Ok(())).unwrap();
    assert_eq!(receipt.version, "2.1.0");
}

#[test]
fn signed_and_archive_update_arg_classification_disambiguates_public_key() {
    let s = |items: &[&str]| -> Vec<String> { items.iter().map(|i| (*i).to_owned()).collect() };

    // Archive update with --public-key classifies as archive, not signed.
    let archive_with_pub = s(&[
        "--archive",
        "/tmp/pkg.tar.gz",
        "--public-key",
        "/tmp/pub.key",
    ]);
    assert!(has_archive_update_args(&archive_with_pub));
    assert!(!has_signed_update_args(&archive_with_pub));

    // Base-url archive update with --public-key classifies as archive, not signed.
    let base_url_with_pub = s(&[
        "--base-url",
        "https://releases.example.com",
        "--public-key",
        "/tmp/pub.key",
    ]);
    assert!(has_archive_update_args(&base_url_with_pub));
    assert!(!has_signed_update_args(&base_url_with_pub));

    // Signed update with --manifest and --public-key classifies as signed.
    let signed_with_pub = s(&[
        "--manifest",
        "/tmp/m.json",
        "--public-key",
        "release-2026=AAAA",
    ]);
    assert!(!has_archive_update_args(&signed_with_pub));
    assert!(has_signed_update_args(&signed_with_pub));

    // Standalone --public-key without archive flags still classifies as signed (fails closed).
    let pub_only = s(&["--public-key", "release-2026=AAAA"]);
    assert!(!has_archive_update_args(&pub_only));
    assert!(has_signed_update_args(&pub_only));

    // Mixing --archive and --manifest triggers both detectors so dispatch rejects it.
    let mixed = s(&["--archive", "/tmp/pkg.tar.gz", "--manifest", "/tmp/m.json"]);
    assert!(has_archive_update_args(&mixed));
    assert!(has_signed_update_args(&mixed));
}

/// #4763: a swap that fails after the running binary moved aside, and whose restore fails too, must say
/// so; before, the restore error was dropped and only the swap error was reported.
#[test]
fn rename_aside_reports_a_failed_restore() {
    let dir = tempfile::tempdir().unwrap();
    let (from, to) = (
        dir.path().join("staged.exe"),
        dir.path().join("goat2-host.exe"),
    );
    let old = dir.path().join("goat2-host.exe.old");
    fs::write(&from, b"new").unwrap();
    fs::write(&to, b"running").unwrap();
    let mut calls = 0;
    let err = replace_active_executable_via_rename_aside_with_ops(
        &from,
        &to,
        &old,
        |p| fs::remove_file(p),
        |a, b| {
            calls += 1;
            match calls {
                1 => fs::rename(a, b),
                2 => Err(std::io::Error::other("swap refused")),
                _ => Err(std::io::Error::other("restore refused")),
            }
        },
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("swap refused"), "{err}");
    assert!(err.contains("restore refused"), "{err}");
    assert!(err.contains(&old.display().to_string()), "{err}");
}
