//! Cross-handle, distinct-proxy, policy-binding, namespace-isolation, and durable wipe-marker
//! regression tests (`M1-B` Rounds 2 & 3).

use crate::cloud_auth_ffi::marker::default_marker_path;
use crate::cloud_auth_ffi::tests::{
    MockDpopBridge, MockSecretBridge, SENTINEL_ACCESS, test_config,
};
use crate::cloud_auth_ffi::{
    CloudAuthManagerHandle, FfiCloudAuthError, FfiCloudSessionState, FfiCloudTokensInput,
    FfiRefreshStartOutcome, FfiRefreshTicket,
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
fn conflicting_security_policy_on_same_namespace_fails_closed() {
    let store = Arc::new(MockSecretBridge::default());
    let signer = Arc::new(MockDpopBridge::default());

    let mut dev_cfg = test_config("test.immutable_policy");
    dev_cfg.allow_loopback_http = true;
    let dev_mgr = CloudAuthManagerHandle::new(
        Arc::clone(&store) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        dev_cfg,
    )
    .unwrap();
    drop(dev_mgr);

    // A strict handle on the same namespace MUST fail closed instead of silently inheriting dev loopback!
    let mut strict_cfg = test_config("test.immutable_policy");
    strict_cfg.allow_loopback_http = false;
    assert!(matches!(
        CloudAuthManagerHandle::new(
            Arc::clone(&store) as Arc<dyn SecretStoreBridge>,
            Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
            strict_cfg,
        ),
        Err(FfiCloudAuthError::Conflict { .. })
    ));
}

#[test]
fn distinct_namespaces_use_disjoint_secret_store_keys() {
    let shared_store = Arc::new(MockSecretBridge::default());
    let signer = Arc::new(MockDpopBridge::default());

    let mgr_a = CloudAuthManagerHandle::new(
        Arc::clone(&shared_store) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        test_config("test.disjoint_ns.a"),
    )
    .unwrap();
    let mgr_b = CloudAuthManagerHandle::new(
        Arc::clone(&shared_store) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        test_config("test.disjoint_ns.b"),
    )
    .unwrap();

    mgr_a
        .sign_in(
            FfiCloudTokensInput::new("acct-a".into(), SENTINEL_ACCESS.into(), None, 200_000, None),
            1_000,
        )
        .unwrap();

    // B cannot restore A's session and B's mark_revoked leaves A's persisted bundle untouched.
    assert!(mgr_b.restore_session(1_001).unwrap().is_none());
    mgr_b.mark_revoked().unwrap();
    assert!(
        shared_store
            .entries
            .lock()
            .unwrap()
            .contains_key(&TokenVault::tokens_key("test.disjoint_ns.a"))
    );
    assert_eq!(
        mgr_a.session_state(1_002).unwrap(),
        FfiCloudSessionState::Authenticated
    );
}

#[test]
fn default_marker_survives_restart_and_marker_write_error_still_wipes_store() {
    let store = Arc::new(MockSecretBridge::default());
    let signer = Arc::new(MockDpopBridge::default());

    // Part A: default marker path (pending_wipe_marker_path = None) is always written on teardown.
    let ns_default = format!("test.default_marker.{}", std::process::id());
    let default_marker = default_marker_path(&ns_default);
    let _ = std::fs::remove_file(&default_marker);

    let cfg = test_config(&ns_default);
    assert!(cfg.pending_wipe_marker_path.is_none());
    let mgr = CloudAuthManagerHandle::new(
        Arc::clone(&store) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        cfg,
    )
    .unwrap();
    mgr.sign_in(
        FfiCloudTokensInput::new(
            "acct-def".into(),
            SENTINEL_ACCESS.into(),
            None,
            200_000,
            None,
        ),
        1_000,
    )
    .unwrap();

    *store.fail_with.lock().unwrap() = Some(FfiSecretStoreError::Locked {
        reason: "locked".into(),
    });
    assert!(matches!(
        mgr.mark_revoked(),
        Err(FfiCloudAuthError::SecretStoreLocked { .. })
    ));
    assert!(
        default_marker.is_file(),
        "default config must persist durable pending-wipe marker"
    );

    // Cold-process simulation: fresh namespace pointing at that same default marker path is blocked.
    *store.fail_with.lock().unwrap() = None;
    let mut cold_cfg = test_config(&format!("test.default_marker_cold.{}", std::process::id()));
    cold_cfg.pending_wipe_marker_path = Some(default_marker.to_str().unwrap().to_owned());
    let cold_mgr = CloudAuthManagerHandle::new(
        Arc::clone(&store) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        cold_cfg,
    )
    .unwrap();
    assert!(matches!(
        cold_mgr.restore_session(2_000),
        Err(FfiCloudAuthError::Conflict { .. })
    ));
    mgr.mark_revoked().unwrap();
    assert!(!default_marker.exists());

    // Part B: Unwritable marker path (directory) STILL wipes a functioning SecretStore, returns Err,
    // and keeps WipeFailed latched!
    let dir = tempfile::tempdir().expect("tempdir");
    let bad_marker = dir.path().join("marker-is-dir");
    std::fs::create_dir(&bad_marker).unwrap();

    let store_b = Arc::new(MockSecretBridge::default());
    let ns_b = "test.marker_write_err_still_wipes";
    let mut cfg_b = test_config(ns_b);
    cfg_b.pending_wipe_marker_path = Some(bad_marker.to_str().unwrap().to_owned());
    let mgr_b = CloudAuthManagerHandle::new(
        Arc::clone(&store_b) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        cfg_b,
    )
    .unwrap();
    // Seed directly into store_b since sign_in preflight rejects directory marker.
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
}

#[test]
fn sign_in_preflights_marker_and_rolls_back_on_post_write_marker_clear_failure() {
    let dir = tempfile::tempdir().expect("tempdir");
    let marker = dir.path().join("wipe-marker");
    let store = Arc::new(MockSecretBridge::default());
    let signer = Arc::new(MockDpopBridge::default());

    let ns = "test.sign_in_marker_failure";
    let mut cfg = test_config(ns);
    cfg.pending_wipe_marker_path = Some(marker.to_str().unwrap().to_owned());
    let mgr = CloudAuthManagerHandle::new(
        Arc::clone(&store) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        cfg,
    )
    .unwrap();

    mgr.sign_in(
        FfiCloudTokensInput::new("acct-A".into(), "goat_at_A".into(), None, 200_000, None),
        1_000,
    )
    .unwrap();

    // Case 1: Preflight blocks sign_in(B) BEFORE overwriting A when marker is a directory.
    std::fs::create_dir(&marker).unwrap();
    assert!(
        mgr.sign_in(
            FfiCloudTokensInput::new("acct-B".into(), "goat_at_B".into(), None, 300_000, None),
            2_000,
        )
        .is_err()
    );
    assert_eq!(
        mgr.session_meta(2_001).unwrap().unwrap().account_id,
        "acct-A"
    );
    assert!(
        store
            .entries
            .lock()
            .unwrap()
            .get(&TokenVault::tokens_key(ns))
            .unwrap()
            .contains("acct-A")
    );
    std::fs::remove_dir(&marker).unwrap();

    // Case 2: Concurrent post-write marker corruption (marker turns into directory during set_secret)
    // MUST invalidate live session A, remove newly written B from store, and latch recovery!
    let marker_for_hook = marker.clone();
    *store.on_set.lock().unwrap() = Some(Box::new(move || {
        std::fs::create_dir(&marker_for_hook).unwrap();
    }));
    assert!(
        mgr.sign_in(
            FfiCloudTokensInput::new("acct-B".into(), "goat_at_B".into(), None, 300_000, None),
            3_000,
        )
        .is_err()
    );
    assert_eq!(
        mgr.session_state(3_001).unwrap(),
        FfiCloudSessionState::SignedOut
    );
    assert!(
        !store
            .entries
            .lock()
            .unwrap()
            .contains_key(&TokenVault::tokens_key(ns)),
        "new bundle B must be wiped on post-write marker-clear failure"
    );
    assert!(matches!(
        mgr.restore_session(3_002),
        Err(FfiCloudAuthError::Conflict { .. })
    ));
}
