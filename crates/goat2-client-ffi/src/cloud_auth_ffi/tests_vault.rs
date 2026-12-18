//! Cross-handle, distinct-proxy, and durable wipe-latch regression tests (`M1-B` Round 2).

use crate::cloud_auth_ffi::tests::{
    MockDpopBridge, MockSecretBridge, SENTINEL_ACCESS, test_config,
};
use crate::cloud_auth_ffi::{
    CloudAuthManagerHandle, FfiCloudAuthError, FfiCloudSessionState, FfiCloudTokensInput,
    FfiRefreshStartOutcome, FfiRefreshTicket,
};
use crate::dpop_signer_ffi::DpopSignerBridge;
use crate::secret_store_ffi::{FfiSecretStoreError, SecretStoreBridge};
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
    let store = Arc::new(MockSecretBridge::default());
    let signer = Arc::new(MockDpopBridge::default());
    let cfg = test_config("test.shared_two_managers");

    let mgr_a = CloudAuthManagerHandle::new(
        Arc::clone(&store) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        cfg.clone(),
    )
    .unwrap();
    let mgr_b = CloudAuthManagerHandle::new(
        Arc::clone(&store) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        cfg.clone(),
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

    // B observes the shared session and A enters refresh.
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

    // B revokes the shared session.
    mgr_b.mark_revoked().unwrap();

    // A MUST immediately see Revoked, fail bound DPoP minting, and fail stale commit_refresh!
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

    // A third handle C for the same vault cannot restore the revoked session either.
    let mgr_c = CloudAuthManagerHandle::new(
        Arc::clone(&store) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        cfg,
    )
    .unwrap();
    assert!(matches!(
        mgr_c.restore_session(50_003),
        Err(FfiCloudAuthError::Conflict { .. })
    ));

    // Empty restore invalidates any stale in-memory credentials.
    let store2 = Arc::new(MockSecretBridge::default());
    let mgr_empty = CloudAuthManagerHandle::new(
        Arc::clone(&store2) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        test_config("test.empty_restore_invalidation"),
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
fn distinct_forwarding_proxies_coordinate_via_stable_vault_namespace() {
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
    let cfg = test_config("test.distinct_proxies");
    let mgr_a = CloudAuthManagerHandle::new(
        proxy_a,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        cfg.clone(),
    )
    .unwrap();
    let mgr_b = CloudAuthManagerHandle::new(
        proxy_b,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        cfg,
    )
    .unwrap();

    mgr_a
        .sign_in(
            FfiCloudTokensInput::new("acct-p".into(), SENTINEL_ACCESS.into(), None, 200_000, None),
            1_000,
        )
        .unwrap();

    // Reentrant restore via DISTINCT proxy B during A's delete callback MUST fail closed with Conflict!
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
fn failed_wipe_survives_handle_recreation_and_durable_marker_blocks_cold_restore() {
    let dir = tempfile::tempdir().expect("tempdir");
    let marker_path = dir.path().join("pending-wipe.json");
    let marker_str = marker_path.to_str().unwrap().to_owned();

    let store = Arc::new(MockSecretBridge::default());
    let signer = Arc::new(MockDpopBridge::default());

    let mut cfg = test_config("test.wipe_failed_recreate");
    cfg.pending_wipe_marker_path = Some(marker_str.clone());

    let mgr = CloudAuthManagerHandle::new(
        Arc::clone(&store) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        cfg.clone(),
    )
    .unwrap();

    mgr.sign_in(
        FfiCloudTokensInput::new("acct-w".into(), SENTINEL_ACCESS.into(), None, 200_000, None),
        1_000,
    )
    .unwrap();

    // Lock the Keychain/store so mark_revoked fails to delete tokens.
    *store.fail_with.lock().unwrap() = Some(FfiSecretStoreError::Locked {
        reason: "device locked".into(),
    });
    assert!(matches!(
        mgr.mark_revoked(),
        Err(FfiCloudAuthError::SecretStoreLocked { .. })
    ));
    assert!(
        marker_path.is_file(),
        "durable pending-wipe marker must exist"
    );

    // Unlock store, drop the manager, recreate a new manager for the SAME namespace: restore MUST fail.
    *store.fail_with.lock().unwrap() = None;
    drop(mgr);

    let recreated = CloudAuthManagerHandle::new(
        Arc::clone(&store) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        cfg,
    )
    .unwrap();
    assert!(matches!(
        recreated.restore_session(3_000),
        Err(FfiCloudAuthError::Conflict { .. })
    ));

    // Simulate a FULL COLD PROCESS RESTART (fresh vault namespace pointing at the same durable marker):
    // restore MUST STILL fail closed with Conflict!
    let mut cold_cfg = test_config("test.wipe_failed_cold_restart");
    cold_cfg.pending_wipe_marker_path = Some(marker_str);
    let cold_mgr = CloudAuthManagerHandle::new(
        Arc::clone(&store) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        cold_cfg,
    )
    .unwrap();
    assert!(matches!(
        cold_mgr.restore_session(4_000),
        Err(FfiCloudAuthError::Conflict { .. })
    ));

    // Retrying mark_revoked once unlocked completes the wipe and removes the durable marker!
    cold_mgr.mark_revoked().unwrap();
    assert!(!marker_path.exists());
}
