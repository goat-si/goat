//! Cross-handle, authoritative-store, forwarding-proxy, policy-binding, namespace/marker-isolation,
//! and hardened marker-file / directory-trust regression tests (`M1-B` Rounds 2–5).

use crate::cloud_auth_ffi::marker::{marker_path_for, read_state_record};
use crate::cloud_auth_ffi::tests::{MockDpopBridge, MockSecretBridge, SENTINEL_ACCESS, test_env};
use crate::cloud_auth_ffi::{
    CloudAuthManagerHandle, FfiCloudAuthError, FfiCloudSessionState, FfiCloudTokensInput,
    FfiRefreshStartOutcome, FfiRefreshTicket, default_cloud_auth_config,
};
use crate::dpop_signer_ffi::DpopSignerBridge;
use crate::secret_store_ffi::{FfiSecretStoreError, SecretStoreBridge};
use goat2_client_core::cloud_auth::TokenVault;
use std::sync::{Arc, Mutex};

/// Distinct wrapper type allocating a separate `Arc<dyn SecretStoreBridge>` proxy pointing at the
/// same underlying backing store (modeling UniFFI 0.33 per-lift proxy allocations).
struct ForwardingProxyStore {
    inner: Arc<MockSecretBridge>,
}

impl SecretStoreBridge for ForwardingProxyStore {
    fn get_secret(&self, key: String) -> Result<Option<String>, FfiSecretStoreError> {
        self.inner.get_secret(key)
    }

    fn set_secret(&self, key: String, value: String) -> Result<(), FfiSecretStoreError> {
        self.inner.set_secret(key, value)
    }

    fn delete_secret(&self, key: String) -> Result<(), FfiSecretStoreError> {
        self.inner.delete_secret(key)
    }
}

#[test]
fn two_managers_same_vault_share_session_refresh_and_revocation() {
    let env = test_env("test.shared_two_managers");
    let store = Arc::new(MockSecretBridge::default());
    let signer = Arc::new(MockDpopBridge::default());

    let mgr_a = CloudAuthManagerHandle::new(
        Arc::clone(&store) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        env.config.clone(),
    )
    .unwrap();
    let mgr_b = CloudAuthManagerHandle::new(
        Arc::clone(&store) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        env.config.clone(),
    )
    .unwrap();

    let jkt = mgr_a.public_key_thumbprint().unwrap();
    mgr_a
        .sign_in(
            FfiCloudTokensInput::new(
                "acct-shared".into(),
                SENTINEL_ACCESS.into(),
                None,
                100_000,
                Some(jkt.clone()),
            ),
            10_000,
        )
        .unwrap();

    assert_eq!(
        mgr_b.session_state(10_001).unwrap(),
        FfiCloudSessionState::Authenticated
    );
    let ticket = match mgr_a.begin_refresh(50_000, false).unwrap() {
        FfiRefreshStartOutcome::Proceed {
            session_generation,
            refresh_epoch,
        } => FfiRefreshTicket {
            session_generation,
            refresh_epoch,
        },
        other => panic!("expected Proceed, got {other:?}"),
    };

    mgr_b.mark_revoked().unwrap();
    assert_eq!(
        mgr_a.session_state(50_001).unwrap(),
        FfiCloudSessionState::Revoked
    );
    assert!(matches!(
        mgr_a.mint_dpop_proof(
            "GET".into(),
            "https://relay.trygoat.ai/v1/machines".into(),
            None,
            1_700_000_000,
            true,
        ),
        Err(FfiCloudAuthError::SignedOut)
    ));
    assert!(matches!(
        mgr_a.commit_refresh(
            ticket,
            FfiCloudTokensInput::new(
                "acct-shared".into(),
                "goat_at_revoked_resurrection".into(),
                None,
                300_000,
                Some(jkt),
            ),
            50_002,
        ),
        Err(FfiCloudAuthError::Conflict { .. })
    ));

    let mgr_c = CloudAuthManagerHandle::new(
        Arc::clone(&store) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        env.config.clone(),
    )
    .unwrap();
    assert!(matches!(
        mgr_c.restore_session(50_003),
        Err(FfiCloudAuthError::Conflict { .. })
    ));

    // Empty restore invalidates any stale in-memory credentials.
    let env_empty = test_env("test.empty_restore_invalidation");
    let store2 = Arc::new(MockSecretBridge::default());
    let mgr_empty = CloudAuthManagerHandle::new(
        Arc::clone(&store2) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        env_empty.config.clone(),
    )
    .unwrap();
    mgr_empty
        .sign_in(
            FfiCloudTokensInput::new("acct-e".into(), SENTINEL_ACCESS.into(), None, 200_000, None),
            1_000,
        )
        .unwrap();
    store2.entries.lock().unwrap().clear();
    assert!(mgr_empty.restore_session(2_000).unwrap().is_none());
    assert_eq!(
        mgr_empty.session_state(2_001).unwrap(),
        FfiCloudSessionState::SignedOut
    );
}

#[test]
fn two_handles_same_namespace_bind_one_authoritative_store_across_distinct_stores() {
    let env = test_env("test.authoritative_store_binding");
    let store_1 = Arc::new(MockSecretBridge::default());
    let store_2_empty = Arc::new(MockSecretBridge::default());
    let signer = Arc::new(MockDpopBridge::default());

    let mgr_a = CloudAuthManagerHandle::new(
        Arc::clone(&store_1) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        env.config.clone(),
    )
    .unwrap();
    mgr_a
        .sign_in(
            FfiCloudTokensInput::new(
                "acct-auth-1".into(),
                SENTINEL_ACCESS.into(),
                None,
                200_000,
                None,
            ),
            1_000,
        )
        .unwrap();
    let key = TokenVault::tokens_key("test.authoritative_store_binding");
    assert!(store_1.entries.lock().unwrap().contains_key(&key));

    let mgr_b = CloudAuthManagerHandle::new(
        Arc::clone(&store_2_empty) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        env.config.clone(),
    )
    .unwrap();
    mgr_b.mark_revoked().unwrap();
    assert!(
        !store_1.entries.lock().unwrap().contains_key(&key),
        "revocation via Handle B must wipe the vault's authoritative store_1"
    );
    assert_eq!(
        mgr_a.session_state(2_000).unwrap(),
        FfiCloudSessionState::Revoked
    );
}

#[test]
fn distinct_forwarding_proxies_coordinate_via_stable_vault_namespace() {
    let env = test_env("test.distinct_proxies");
    let shared_backing = Arc::new(MockSecretBridge::default());
    let proxy_a: Arc<dyn SecretStoreBridge> = Arc::new(ForwardingProxyStore {
        inner: Arc::clone(&shared_backing),
    });
    let proxy_b: Arc<dyn SecretStoreBridge> = Arc::new(ForwardingProxyStore {
        inner: Arc::clone(&shared_backing),
    });
    assert_ne!(
        Arc::as_ptr(&proxy_a) as *const () as usize,
        Arc::as_ptr(&proxy_b) as *const () as usize
    );

    let signer = Arc::new(MockDpopBridge::default());
    let mgr_a = CloudAuthManagerHandle::new(
        proxy_a,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        env.config.clone(),
    )
    .unwrap();
    let mgr_b = CloudAuthManagerHandle::new(
        proxy_b,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        env.config.clone(),
    )
    .unwrap();

    mgr_a
        .sign_in(
            FfiCloudTokensInput::new("acct-p".into(), SENTINEL_ACCESS.into(), None, 200_000, None),
            1_000,
        )
        .unwrap();

    let reentrant = Arc::new(Mutex::new(None));
    let mgr_b_clone = Arc::clone(&mgr_b);
    let slot = Arc::clone(&reentrant);
    *shared_backing.on_delete.lock().unwrap() = Some(Box::new(move || {
        *slot.lock().unwrap() = Some(mgr_b_clone.restore_session(2_000));
    }));

    mgr_a.mark_revoked().unwrap();
    assert!(matches!(
        reentrant.lock().unwrap().take(),
        Some(Err(FfiCloudAuthError::Conflict { .. }))
    ));
    assert_eq!(
        mgr_b.session_state(2_001).unwrap(),
        FfiCloudSessionState::Revoked
    );
}

#[test]
fn conflicting_security_policy_and_state_dir_on_same_namespace_fail_closed() {
    let env = test_env("test.immutable_policy");
    let dir_other = tempfile::tempdir().expect("tempdir");
    let store = Arc::new(MockSecretBridge::default());
    let signer = Arc::new(MockDpopBridge::default());

    let mut dev_cfg = env.config.clone();
    dev_cfg.allow_loopback_http = true;
    let dev_mgr = CloudAuthManagerHandle::new(
        Arc::clone(&store) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        dev_cfg.clone(),
    )
    .unwrap();
    drop(dev_mgr);

    let mut strict_cfg = env.config.clone();
    strict_cfg.allow_loopback_http = false;
    assert!(matches!(
        CloudAuthManagerHandle::new(
            Arc::clone(&store) as Arc<dyn SecretStoreBridge>,
            Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
            strict_cfg,
        ),
        Err(FfiCloudAuthError::Conflict { .. })
    ));

    let mut moved_dir_cfg = dev_cfg;
    moved_dir_cfg.state_dir_path = Some(dir_other.path().to_str().unwrap().to_owned());
    assert!(matches!(
        CloudAuthManagerHandle::new(
            Arc::clone(&store) as Arc<dyn SecretStoreBridge>,
            Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
            moved_dir_cfg,
        ),
        Err(FfiCloudAuthError::Conflict { .. })
    ));
}

#[test]
fn distinct_namespaces_and_case_variants_isolate_keys_and_markers_in_shared_state_dir() {
    let shared_dir = tempfile::tempdir().expect("tempdir");
    let shared_dir_str = shared_dir.path().to_str().unwrap().to_owned();
    let shared_store = Arc::new(MockSecretBridge::default());
    let signer = Arc::new(MockDpopBridge::default());

    let mk_cfg = |ns: &str| {
        let mut cfg = default_cloud_auth_config();
        cfg.vault_namespace = ns.into();
        cfg.state_dir_path = Some(shared_dir_str.clone());
        cfg
    };
    let mgr_a = CloudAuthManagerHandle::new(
        Arc::clone(&shared_store) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        mk_cfg("test.iso.Alpha"),
    )
    .unwrap();
    let mgr_b = CloudAuthManagerHandle::new(
        Arc::clone(&shared_store) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        mk_cfg("test.iso.Beta"),
    )
    .unwrap();
    let mgr_a_lower = CloudAuthManagerHandle::new(
        Arc::clone(&shared_store) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        mk_cfg("test.iso.alpha"),
    )
    .unwrap();

    mgr_a
        .sign_in(
            FfiCloudTokensInput::new("acct-A".into(), SENTINEL_ACCESS.into(), None, 200_000, None),
            1_000,
        )
        .unwrap();

    *shared_store.fail_with.lock().unwrap() = Some(FfiSecretStoreError::Locked {
        reason: "locked".into(),
    });
    assert!(matches!(
        mgr_a.mark_revoked(),
        Err(FfiCloudAuthError::SecretStoreLocked { .. })
    ));
    *shared_store.fail_with.lock().unwrap() = None;

    mgr_b
        .sign_in(
            FfiCloudTokensInput::new("acct-B".into(), "goat_at_B".into(), None, 200_000, None),
            2_000,
        )
        .unwrap();
    mgr_a_lower
        .sign_in(
            FfiCloudTokensInput::new("acct-a".into(), "goat_at_a".into(), None, 200_000, None),
            2_001,
        )
        .unwrap();

    let alpha_marker = marker_path_for(shared_dir.path(), "test.iso.Alpha");
    assert!(
        read_state_record(&alpha_marker, "test.iso.Alpha")
            .unwrap()
            .is_some(),
        "Alpha's pending-wipe marker must survive sign-ins on Beta and case-variant alpha"
    );
    assert!(matches!(
        mgr_a.restore_session(3_000),
        Err(FfiCloudAuthError::Conflict { .. })
    ));
}

#[test]
fn unwritable_state_dir_still_wipes_store_and_enforces_dir_trust_and_nofollow() {
    let dir = tempfile::tempdir().expect("tempdir");
    let signer = Arc::new(MockDpopBridge::default());

    let mut rel_cfg = default_cloud_auth_config();
    rel_cfg.vault_namespace = "test.relative_dir".into();
    rel_cfg.state_dir_path = Some("relative/state/dir".into());
    assert!(matches!(
        CloudAuthManagerHandle::new(
            Arc::new(MockSecretBridge::default()) as Arc<dyn SecretStoreBridge>,
            Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
            rel_cfg,
        ),
        Err(FfiCloudAuthError::InvalidInput { .. })
    ));

    let file_as_dir = dir.path().join("not-a-dir");
    std::fs::write(&file_as_dir, b"blocking-file").unwrap();
    let store_b = Arc::new(MockSecretBridge::default());
    let ns_b = "test.marker_write_err_still_wipes";
    let mut cfg_b = default_cloud_auth_config();
    cfg_b.vault_namespace = ns_b.into();
    cfg_b.state_dir_path = Some(file_as_dir.to_str().unwrap().to_owned());
    let mgr_b = CloudAuthManagerHandle::new(
        Arc::clone(&store_b) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        cfg_b,
    )
    .unwrap();
    TokenVault::save_session_for(
        &crate::secret_store_ffi::SecretStoreBridgeAdapter::new(
            Arc::clone(&store_b) as Arc<dyn SecretStoreBridge>
        ),
        ns_b,
        &goat2_client_core::cloud_auth::StoredCloudTokens {
            account_id: "acct-b".into(),
            access_token: zeroize::Zeroizing::new(SENTINEL_ACCESS.into()),
            refresh_token: None,
            expires_at_ms: 200_000,
            dpop_thumbprint: None,
        },
    )
    .unwrap();
    assert!(mgr_b.mark_revoked().is_err());
    assert!(
        !store_b
            .entries
            .lock()
            .unwrap()
            .contains_key(&TokenVault::tokens_key(ns_b)),
        "functioning SecretStore must still be wiped even when marker write fails"
    );
    assert!(matches!(
        mgr_b.restore_session(3_000),
        Err(FfiCloudAuthError::Conflict { .. })
    ));

    // Oversized (>4096B), symlinked, and permissive-dir (0o777 / 0o770 even when marker absent!)
    // must fail closed.
    let bad_dir = dir.path().join("bad-markers");
    std::fs::create_dir(&bad_dir).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bad_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let oversized_path = marker_path_for(&bad_dir, "test.oversized");
    std::fs::write(&oversized_path, vec![b'a'; 5000]).unwrap();
    assert!(read_state_record(&oversized_path, "test.oversized").is_err());

    #[cfg(unix)]
    {
        use crate::cloud_auth_ffi::marker::platform_nofollow_nonblock_flags;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

        let target = bad_dir.join("real.txt");
        std::fs::write(&target, b"{}").unwrap();
        let sym_path = marker_path_for(&bad_dir, "test.symlink");
        std::os::unix::fs::symlink(&target, &sym_path).unwrap();
        assert!(read_state_record(&sym_path, "test.symlink").is_err());

        // Prove platform O_NOFOLLOW | O_NONBLOCK rejects opening symlink directly at kernel level.
        let flags = platform_nofollow_nonblock_flags();
        assert_ne!(flags, 0, "expected non-zero O_NOFOLLOW|O_NONBLOCK on Unix");
        let open_sym = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(flags)
            .open(&sym_path);
        assert!(open_sym.is_err(), "O_NOFOLLOW must reject symlink open");

        // Permissive state dir (0o777 and 0o770) MUST fail closed on restore even when marker is absent!
        let perm_dir = dir.path().join("permissive-dir");
        std::fs::create_dir(&perm_dir).unwrap();
        let mut perm_cfg = default_cloud_auth_config();
        perm_cfg.vault_namespace = "test.permissive_dir_restore".into();
        perm_cfg.state_dir_path = Some(perm_dir.to_str().unwrap().to_owned());
        let perm_mgr = CloudAuthManagerHandle::new(
            Arc::new(MockSecretBridge::default()) as Arc<dyn SecretStoreBridge>,
            Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
            perm_cfg,
        )
        .unwrap();
        for mode in [0o777, 0o770] {
            std::fs::set_permissions(&perm_dir, std::fs::Permissions::from_mode(mode)).unwrap();
            assert!(
                matches!(
                    perm_mgr.restore_session(5_000),
                    Err(FfiCloudAuthError::SecretStoreFailed { .. })
                ),
                "mode {mode:#o} must fail closed on restore even when marker file is absent"
            );
        }
        std::fs::set_permissions(&perm_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
}
