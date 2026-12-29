//! Unit tests for `CloudAuthManagerHandle`, SHA-256 parity, reentrant/cross-handle vault fencing,
//! teardown latching, bound DPoP staleness checks, and Kotlin/Swift redaction guarantees (`M1-B`).

use crate::cloud_auth_ffi::{
    CloudAuthManagerHandle, FfiCloudAuthError, FfiCloudSessionState, FfiCloudTokensInput,
    FfiRefreshStartOutcome, FfiRefreshTicket, Sha2DpopHasher, default_cloud_auth_config,
};
use crate::dpop_signer_ffi::{DpopSignerBridge, FfiDpopPublicJwk, FfiDpopSignerError};
use crate::secret_store_ffi::{FfiSecretStoreError, SecretStoreBridge};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use goat2_client_core::cloud_auth::{DpopHashProvider, PureSha256};
use goat2_client_core::contracts::ES256_COMPACT_SIGNATURE_LEN;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

pub(super) const SENTINEL_ACCESS: &str = "goat_at_SENTINEL_FFI_ACCESS_5512";
pub(super) const SENTINEL_REFRESH: &str = "goat_rt_SENTINEL_FFI_REFRESH_6623";
pub(super) const SENTINEL_FOREIGN_ERR: &str = "FOREIGN_RAW_SECRET_991188";
const SENTINEL_NONCE: &str = "SRV_NONCE_SECRET_991";

pub(super) type HookFn = Box<dyn FnMut() + Send>;

/// Per-test isolated state directory + config, dropped automatically when each test finishes.
pub(super) struct TestVaultEnv {
    _dir: tempfile::TempDir,
    pub(super) config: crate::cloud_auth_ffi::FfiCloudAuthConfig,
}

pub(super) fn test_env(ns: &str) -> TestVaultEnv {
    let dir = tempfile::tempdir().expect("test state dir");
    let mut config = default_cloud_auth_config();
    config.vault_namespace = ns.into();
    config.state_dir_path = Some(dir.path().to_str().expect("utf-8 tempdir").to_owned());
    TestVaultEnv { _dir: dir, config }
}

#[derive(Default)]
pub(super) struct MockSecretBridge {
    pub(super) entries: Mutex<HashMap<String, String>>,
    pub(super) fail_with: Mutex<Option<FfiSecretStoreError>>,
    pub(super) should_panic: Mutex<bool>,
    pub(super) on_set: Mutex<Option<HookFn>>,
    pub(super) on_delete: Mutex<Option<HookFn>>,
}

impl SecretStoreBridge for MockSecretBridge {
    fn get_secret(&self, key: String) -> Result<Option<String>, FfiSecretStoreError> {
        if *self.should_panic.lock().unwrap() {
            panic!("foreign secret panic {SENTINEL_FOREIGN_ERR}");
        }
        if let Some(err) = self.fail_with.lock().unwrap().clone() {
            return Err(err);
        }
        Ok(self.entries.lock().unwrap().get(&key).cloned())
    }

    fn set_secret(&self, key: String, value: String) -> Result<(), FfiSecretStoreError> {
        if *self.should_panic.lock().unwrap() {
            panic!("foreign secret panic {SENTINEL_FOREIGN_ERR}");
        }
        if let Some(mut hook) = self.on_set.lock().unwrap().take() {
            hook();
        }
        if let Some(err) = self.fail_with.lock().unwrap().clone() {
            return Err(err);
        }
        self.entries.lock().unwrap().insert(key, value);
        Ok(())
    }

    fn delete_secret(&self, key: String) -> Result<(), FfiSecretStoreError> {
        if *self.should_panic.lock().unwrap() {
            panic!("foreign secret panic {SENTINEL_FOREIGN_ERR}");
        }
        if let Some(mut hook) = self.on_delete.lock().unwrap().take() {
            hook();
        }
        if let Some(err) = self.fail_with.lock().unwrap().clone() {
            return Err(err);
        }
        self.entries.lock().unwrap().remove(&key);
        Ok(())
    }
}

pub(super) struct MockDpopBridge {
    pub(super) jwk: Mutex<FfiDpopPublicJwk>,
    pub(super) sig: Mutex<Vec<u8>>,
    pub(super) fail_with: Mutex<Option<FfiDpopSignerError>>,
    pub(super) should_panic: Mutex<bool>,
    pub(super) on_sign: Mutex<Option<HookFn>>,
}

impl Default for MockDpopBridge {
    fn default() -> Self {
        Self {
            jwk: Mutex::new(FfiDpopPublicJwk {
                kty: "EC".into(),
                crv: "P-256".into(),
                x: "f83OJ3D2xF1Bg8vub9tLe1gHMzV76e8Tus9uPHvRVEU".into(),
                y: "x_FEzRu9m36HLN_tue659LNpXW6pCyStikYjKIWI5a0".into(),
            }),
            sig: Mutex::new(vec![0x5A; ES256_COMPACT_SIGNATURE_LEN]),
            fail_with: Mutex::new(None),
            should_panic: Mutex::new(false),
            on_sign: Mutex::new(None),
        }
    }
}

impl DpopSignerBridge for MockDpopBridge {
    fn public_key_jwk(&self) -> Result<FfiDpopPublicJwk, FfiDpopSignerError> {
        if *self.should_panic.lock().unwrap() {
            panic!("foreign dpop panic {SENTINEL_FOREIGN_ERR}");
        }
        if let Some(err) = self.fail_with.lock().unwrap().clone() {
            return Err(err);
        }
        Ok(self.jwk.lock().unwrap().clone())
    }

    fn sign_es256(&self, _signing_input: Vec<u8>) -> Result<Vec<u8>, FfiDpopSignerError> {
        if *self.should_panic.lock().unwrap() {
            panic!("foreign dpop panic {SENTINEL_FOREIGN_ERR}");
        }
        if let Some(mut hook) = self.on_sign.lock().unwrap().take() {
            hook();
        }
        if let Some(err) = self.fail_with.lock().unwrap().clone() {
            return Err(err);
        }
        Ok(self.sig.lock().unwrap().clone())
    }
}

#[test]
fn pure_sha256_matches_rustcrypto_sha2_across_block_boundaries() {
    let pure = PureSha256;
    let rustcrypto = Sha2DpopHasher;
    for len in [0usize, 1, 31, 55, 56, 63, 64, 65, 119, 120, 128, 255] {
        let input: Vec<u8> = (0..len).map(|i| ((i * 37 + 13) & 0xff) as u8).collect();
        assert_eq!(
            pure.sha256(&input),
            rustcrypto.sha256(&input),
            "SHA-256 mismatch at length {len}"
        );
    }
}

#[test]
fn cloud_auth_manager_end_to_end_dpop_refresh_and_redaction() {
    let env = test_env("test.end_to_end");
    let store = Arc::new(MockSecretBridge::default());
    let signer = Arc::new(MockDpopBridge::default());
    let mgr = CloudAuthManagerHandle::new(
        Arc::clone(&store) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        env.config.clone(),
    )
    .unwrap();

    assert_eq!(
        mgr.session_state(1_000).unwrap(),
        FfiCloudSessionState::SignedOut
    );
    let jkt = mgr.public_key_thumbprint().unwrap();
    assert_eq!(jkt, "oKIywvGUpTVTyxMQ3bwIIeQUudfr_CkLMjCE19ECD-U");

    let tokens_in = FfiCloudTokensInput::new(
        "acct-ffi-1".into(),
        SENTINEL_ACCESS.into(),
        Some(SENTINEL_REFRESH.into()),
        120_000,
        Some(jkt.clone()),
    );
    assert!(!format!("{tokens_in:?}").contains(SENTINEL_ACCESS));
    assert!(!format!("{tokens_in:?}").contains(SENTINEL_REFRESH));
    assert!(!format!("{tokens_in}").contains(SENTINEL_ACCESS));
    assert!(!format!("{tokens_in}").contains(SENTINEL_REFRESH));

    let meta = mgr.sign_in(tokens_in, 10_000).unwrap();
    assert_eq!(meta.state, FfiCloudSessionState::Authenticated);

    // Mint DPoP proof bound to access token + server nonce retry; opaque Display/Debug redact secrets.
    mgr.record_dpop_nonce(
        "https://relay.trygoat.ai/v1/relay?x=1".into(),
        SENTINEL_NONCE.into(),
    )
    .unwrap();
    let proof = mgr
        .mint_dpop_proof(
            "GET".into(),
            "https://relay.trygoat.ai/v1/machines?limit=10#top".into(),
            None,
            1_700_000_000,
            true,
        )
        .unwrap();
    assert!(!format!("{proof:?}").contains(&proof.proof_jwt()));
    assert!(!format!("{proof:?}").contains(SENTINEL_NONCE));
    assert!(!format!("{proof}").contains(&proof.proof_jwt()));
    assert!(!format!("{proof}").contains(SENTINEL_NONCE));
    assert_eq!(proof.htu(), "https://relay.trygoat.ai/v1/machines");
    assert_eq!(proof.nonce_used().as_deref(), Some(SENTINEL_NONCE));
    assert_eq!(proof.jti().len(), 36);

    let jwt = proof.proof_jwt();
    let parts: Vec<&str> = jwt.split('.').collect();
    assert_eq!(parts.len(), 3);
    let payload: Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
    assert!(payload["ath"].as_str().is_some_and(|s| !s.is_empty()));
    assert_eq!(payload["nonce"], SENTINEL_NONCE);

    // OAuth callback opaque result redacts code & state in both Display and Debug.
    let oauth = mgr
        .verify_oauth_callback(
            "goat2://oauth/callback?state=abcdefghijklmnop12345678&handoff=SECRET_CODE_888".into(),
            "goat2://oauth/callback".into(),
            "abcdefghijklmnop12345678".into(),
        )
        .unwrap();
    assert_eq!(oauth.code(), "SECRET_CODE_888");
    assert!(!format!("{oauth:?}").contains("SECRET_CODE_888"));
    assert!(!format!("{oauth}").contains("SECRET_CODE_888"));

    // Plaintext HTTP rejected under strict default config.
    let origin_err = mgr
        .mint_dpop_proof(
            "GET".into(),
            "http://127.0.0.1:8080/v1/machines".into(),
            None,
            1_700_000_001,
            false,
        )
        .unwrap_err();
    assert!(matches!(
        origin_err,
        FfiCloudAuthError::OriginRejected { .. }
    ));

    // Single-flight refresh + atomic rotation + restore on a fresh handle.
    let ticket = match mgr.begin_refresh(80_000, false).unwrap() {
        FfiRefreshStartOutcome::Proceed {
            session_generation,
            refresh_epoch,
        } => FfiRefreshTicket {
            session_generation,
            refresh_epoch,
        },
        other => panic!("expected Proceed, got {other:?}"),
    };
    let rotated = mgr
        .commit_refresh(
            ticket,
            FfiCloudTokensInput::new(
                "acct-ffi-1".into(),
                "goat_at_rotated_ffi".into(),
                Some("goat_rt_rotated_ffi".into()),
                400_000,
                Some(jkt),
            ),
            80_002,
        )
        .unwrap();
    assert_eq!(rotated.expires_at_ms, Some(400_000));

    let mgr2 = CloudAuthManagerHandle::new(
        Arc::clone(&store) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        env.config.clone(),
    )
    .unwrap();
    let restored = mgr2.restore_session(85_000).unwrap().expect("restored");
    assert_eq!(restored.account_id, "acct-ffi-1");
    assert_eq!(restored.expires_at_ms, Some(400_000));

    mgr2.sign_out().unwrap();
    assert_eq!(
        mgr2.session_state(85_001).unwrap(),
        FfiCloudSessionState::SignedOut
    );
    assert!(!store.entries.lock().unwrap().contains_key(
        &goat2_client_core::cloud_auth::TokenVault::tokens_key("test.end_to_end")
    ));
}

#[test]
fn reentrant_restore_competing_sign_in_and_bound_dpop_staleness_all_fail_closed() {
    let env = test_env("test.reentrant_same_ns");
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

    mgr_a
        .sign_in(
            FfiCloudTokensInput::new("acct-1".into(), SENTINEL_ACCESS.into(), None, 100_000, None),
            1_000,
        )
        .unwrap();

    // Probe 1 (P1 #1): reentrant restore_session during sign_out/mark_revoked delete callback MUST fail closed.
    let reentrant_res = Arc::new(Mutex::new(None));
    let mgr_clone = Arc::clone(&mgr_a);
    let res_clone = Arc::clone(&reentrant_res);
    *store.on_delete.lock().unwrap() = Some(Box::new(move || {
        *res_clone.lock().unwrap() = Some(mgr_clone.restore_session(2_000));
    }));
    mgr_a.mark_revoked().unwrap();
    assert!(matches!(
        reentrant_res.lock().unwrap().take(),
        Some(Err(FfiCloudAuthError::Conflict { .. }))
    ));
    assert_eq!(
        mgr_a.session_state(2_001).unwrap(),
        FfiCloudSessionState::Revoked
    );
    // Restore stays blocked after revocation until explicit sign_in.
    assert!(matches!(
        mgr_a.restore_session(2_002),
        Err(FfiCloudAuthError::Conflict { .. })
    ));

    // Probe 2 (P1 #2): competing sign_in on Handle B inside Handle A's commit_refresh set_secret
    // MUST fail closed with Conflict (plus abort_refresh returns false while committing).
    mgr_a
        .sign_in(
            FfiCloudTokensInput::new("acct-1".into(), "goat_at_v1".into(), None, 100_000, None),
            10_000,
        )
        .unwrap();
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

    let competing_signin = Arc::new(Mutex::new(None));
    let competing_abort = Arc::new(Mutex::new(None));
    let mgr_b_clone = Arc::clone(&mgr_b);
    let mgr_a_clone = Arc::clone(&mgr_a);
    let signin_slot = Arc::clone(&competing_signin);
    let abort_slot = Arc::clone(&competing_abort);
    *store.on_set.lock().unwrap() = Some(Box::new(move || {
        *abort_slot.lock().unwrap() = Some(mgr_a_clone.abort_refresh(ticket).unwrap());
        *signin_slot.lock().unwrap() = Some(mgr_b_clone.sign_in(
            FfiCloudTokensInput::new(
                "acct-2".into(),
                "goat_at_competing".into(),
                None,
                200_000,
                None,
            ),
            50_001,
        ));
    }));
    let committed = mgr_a
        .commit_refresh(
            ticket,
            FfiCloudTokensInput::new("acct-1".into(), "goat_at_v2".into(), None, 300_000, None),
            50_002,
        )
        .unwrap();
    assert_eq!(committed.account_id, "acct-1");
    assert_eq!(competing_abort.lock().unwrap().take(), Some(false));
    assert!(matches!(
        competing_signin.lock().unwrap().take(),
        Some(Err(FfiCloudAuthError::Conflict { .. }))
    ));

    // Probe 3 (P2 #2): reentrant sign_out inside sign_es256 invalidates bound DPoP proof.
    let mgr_a_signout = Arc::clone(&mgr_a);
    *signer.on_sign.lock().unwrap() = Some(Box::new(move || {
        mgr_a_signout.sign_out().unwrap();
    }));
    let stale_proof_err = mgr_a
        .mint_dpop_proof(
            "POST".into(),
            "https://relay.trygoat.ai/v1/token".into(),
            None,
            1_700_000_050,
            true,
        )
        .unwrap_err();
    assert!(matches!(
        stale_proof_err,
        FfiCloudAuthError::Conflict { .. }
    ));
}

#[test]
fn cloud_auth_manager_contains_foreign_panics_and_redacts_foreign_errors() {
    let env = test_env("test.panics_and_errors");
    let store = Arc::new(MockSecretBridge::default());
    let signer = Arc::new(MockDpopBridge::default());
    let mgr = CloudAuthManagerHandle::new(
        Arc::clone(&store) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        env.config.clone(),
    )
    .unwrap();

    *store.fail_with.lock().unwrap() = Some(FfiSecretStoreError::Locked {
        reason: format!("Keychain locked {SENTINEL_FOREIGN_ERR}"),
    });
    let err = mgr.restore_session(1_000).unwrap_err();
    assert!(matches!(err, FfiCloudAuthError::SecretStoreLocked { .. }));
    assert!(!err.to_string().contains(SENTINEL_FOREIGN_ERR));

    *store.fail_with.lock().unwrap() = None;
    *signer.fail_with.lock().unwrap() = Some(FfiDpopSignerError::SigningFailed {
        reason: format!("CryptoKit error {SENTINEL_FOREIGN_ERR}"),
    });
    let dpop_err = mgr
        .mint_dpop_proof(
            "POST".into(),
            "https://relay.trygoat.ai/v1/token".into(),
            None,
            1_700_000_000,
            false,
        )
        .unwrap_err();
    assert!(matches!(
        dpop_err,
        FfiCloudAuthError::DpopSignerFailed { .. }
    ));
    assert!(!dpop_err.to_string().contains(SENTINEL_FOREIGN_ERR));

    *signer.fail_with.lock().unwrap() = None;
    *signer.should_panic.lock().unwrap() = true;
    let panic_err = mgr.public_key_thumbprint().unwrap_err();
    assert!(matches!(
        panic_err,
        FfiCloudAuthError::DpopSignerFailed { .. }
    ));
    assert!(!panic_err.to_string().contains(SENTINEL_FOREIGN_ERR));
}

#[test]
fn generated_kotlin_and_swift_bindings_have_no_message_collision_or_secret_data_classes() {
    let exe = std::env::current_exe().expect("test executable path");
    let deps = exe.parent().expect("deps folder");
    let lib_name = if cfg!(target_os = "macos") {
        "libgoat2_client_ffi.dylib"
    } else if cfg!(windows) {
        "goat2_client_ffi.dll"
    } else {
        "libgoat2_client_ffi.so"
    };
    let source = camino::Utf8PathBuf::from_path_buf(deps.join(lib_name)).expect("UTF-8 cdylib");
    assert!(
        source.is_file(),
        "cdylib missing at {source}; run `cargo test -p goat2-client-ffi` to build cdylib"
    );
    let dir = tempfile::tempdir().expect("tempdir");
    let out = camino::Utf8PathBuf::from_path_buf(dir.path().to_owned()).expect("UTF-8 out");

    uniffi::generate(uniffi::GenerateOptions {
        languages: vec![
            uniffi::TargetLanguage::Swift,
            uniffi::TargetLanguage::Kotlin,
        ],
        source,
        out_dir: out.clone(),
        format: false,
        crate_filter: Some("goat2_client_ffi".to_owned()),
        metadata_no_deps: true,
        features: Vec::new(),
        all_features: false,
        no_default_features: false,
        target: None,
        config_override: None,
    })
    .expect("generate bindings");

    let kotlin =
        std::fs::read_to_string(out.join("expo/modules/goatpenrs/core/goat_client_core.kt"))
            .expect("kotlin");

    // P1 #5: Inspect FfiRpcException block specifically — no colliding `val \`message\`` or `dataJson`.
    let exc_start = kotlin
        .find("sealed class FfiRpcException")
        .expect("FfiRpcException present");
    let exc_end = kotlin[exc_start..]
        .find("FfiConverterTypeFfiRpcError")
        .map(|off| exc_start + off)
        .expect("FfiConverterTypeFfiRpcError present");
    let exc_block = &kotlin[exc_start..exc_end];
    assert!(
        !exc_block.contains("val `message`:") && !exc_block.contains("val `dataJson`:"),
        "FfiRpcException must not declare colliding `message` or untrusted `dataJson` fields:\n{exc_block}"
    );

    // P1 #6: Secret-bearing objects MUST be opaque classes (not Kotlin `data class` with unredacted toString).
    assert!(kotlin.contains("open class FfiCloudTokensInput:"));
    assert!(kotlin.contains("open class FfiDpopProofResult:"));
    assert!(kotlin.contains("open class FfiOAuthCallbackResult:"));
    assert!(!kotlin.contains("data class FfiDpopProofResult"));
    assert!(!kotlin.contains("data class FfiOAuthCallbackResult"));
    assert!(!kotlin.contains("data class FfiCloudTokensInput"));
    assert!(!kotlin.contains("data class FfiDpopProofRequest"));

    let swift = std::fs::read_to_string(out.join("GoatClientCore.swift")).expect("swift");
    assert!(swift.contains("open class FfiCloudTokensInput:"));
    assert!(swift.contains("open class FfiDpopProofResult:"));
    assert!(swift.contains("open class FfiOAuthCallbackResult:"));
    assert!(swift.contains("CustomStringConvertible"));
    assert!(!swift.contains(" async "));
    assert!(!kotlin.contains("suspend fun"));
}

#[test]
fn dropping_cloud_auth_handle_releases_foreign_bridges_without_pinning() {
    let env = test_env("test.bridge_drop_eviction");
    let store = Arc::new(MockSecretBridge::default());
    let signer = Arc::new(MockDpopBridge::default());
    let weak_store = Arc::downgrade(&store);
    let weak_signer = Arc::downgrade(&signer);

    let mgr = CloudAuthManagerHandle::new(
        store as Arc<dyn SecretStoreBridge>,
        signer as Arc<dyn DpopSignerBridge>,
        env.config.clone(),
    )
    .unwrap();
    assert!(weak_store.upgrade().is_some());
    assert!(weak_signer.upgrade().is_some());

    drop(mgr);
    assert!(
        weak_store.upgrade().is_none(),
        "static vault registry must not permanently pin SecretStoreBridge after handle drop"
    );
    assert!(
        weak_signer.upgrade().is_none(),
        "static vault registry must not permanently pin DpopSignerBridge after handle drop"
    );
}

#[test]
fn refresh_tickets_are_incarnation_fenced_across_drop_and_recreate() {
    let env = test_env("test.ticket_incarnation_fence");
    let store = Arc::new(MockSecretBridge::default());
    let signer = Arc::new(MockDpopBridge::default());

    let mgr1 = CloudAuthManagerHandle::new(
        Arc::clone(&store) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        env.config.clone(),
    )
    .unwrap();
    mgr1.sign_in(
        FfiCloudTokensInput::new(
            "acct-inc".into(),
            SENTINEL_ACCESS.into(),
            None,
            100_000,
            None,
        ),
        1_000,
    )
    .unwrap();
    let old_ticket = match mgr1.begin_refresh(90_000, false).unwrap() {
        FfiRefreshStartOutcome::Proceed {
            session_generation,
            refresh_epoch,
        } => FfiRefreshTicket {
            session_generation,
            refresh_epoch,
        },
        other => panic!("expected Proceed on incarnation 0, got {other:?}"),
    };
    drop(mgr1);

    // Recreate handle for the same namespace -> new incarnation MUST issue a distinct ticket and
    // reject old_ticket in both abort_refresh and commit_refresh.
    let mgr2 = CloudAuthManagerHandle::new(
        Arc::clone(&store) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        env.config.clone(),
    )
    .unwrap();
    mgr2.sign_in(
        FfiCloudTokensInput::new(
            "acct-inc".into(),
            SENTINEL_ACCESS.into(),
            None,
            100_000,
            None,
        ),
        2_000,
    )
    .unwrap();
    let new_ticket = match mgr2.begin_refresh(91_000, false).unwrap() {
        FfiRefreshStartOutcome::Proceed {
            session_generation,
            refresh_epoch,
        } => FfiRefreshTicket {
            session_generation,
            refresh_epoch,
        },
        other => panic!("expected Proceed on incarnation 1, got {other:?}"),
    };
    assert_ne!(
        old_ticket, new_ticket,
        "recreated vault incarnation must not reissue equal refresh tickets"
    );
    assert!(
        !mgr2.abort_refresh(old_ticket).unwrap(),
        "stale ticket from prior incarnation must NOT abort active refresh"
    );
    assert!(matches!(
        mgr2.commit_refresh(
            old_ticket,
            FfiCloudTokensInput::new(
                "acct-inc".into(),
                "goat_at_stale".into(),
                None,
                200_000,
                None
            ),
            91_500,
        ),
        Err(FfiCloudAuthError::Conflict { .. })
    ));
    // Active refresh on new_ticket must still succeed cleanly.
    assert!(mgr2.abort_refresh(new_ticket).unwrap());
}

#[test]
fn verify_oauth_callback_canonicalizes_artifacts_and_preserves_safe_static_reasons() {
    let env = test_env("test.oauth_callback_reasons");
    let store = Arc::new(MockSecretBridge::default());
    let signer = Arc::new(MockDpopBridge::default());
    let mgr = CloudAuthManagerHandle::new(
        Arc::clone(&store) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        env.config.clone(),
    )
    .unwrap();

    let expected_redirect = "goat2://oauth/callback";
    let expected_state = "FFI_STATE_SECRET_0123456789ab";
    let secret_code = "FFI_HANDOFF_SECRET_776655";
    let secret_frag = "FFI_FRAG_SECRET_443322";
    let secret_err = "FFI_ERR_SECRET_112233";

    // Benign bare `#` and trailing `/callback/` pass across UniFFI.
    for valid_url in [
        format!("goat2://oauth/callback?state={expected_state}&handoff={secret_code}#"),
        format!("goat2://oauth/callback/?state={expected_state}&handoff={secret_code}"),
        format!("GOAT2://OAUTH/callback/?state={expected_state}&handoff={secret_code}#"),
    ] {
        let verified = mgr
            .verify_oauth_callback(
                valid_url.clone(),
                expected_redirect.into(),
                expected_state.into(),
            )
            .unwrap_or_else(|err| panic!("expected {valid_url:?} to succeed, got {err:?}"));
        assert_eq!(verified.code(), secret_code);
        assert_eq!(verified.state(), expected_state);
        assert!(!format!("{verified}").contains(secret_code));
        assert!(!format!("{verified:?}").contains(expected_state));
    }

    // Distinct safe static reason categories across FFI with zero secret leakage.
    let cases: &[(&str, String, &str, &str)] = &[
        (
            "invalid OAuth callback URL: invalid_session_params",
            format!("goat2://oauth/callback?state={expected_state}&handoff={secret_code}"),
            "https://evil.example/callback",
            expected_state,
        ),
        (
            "invalid OAuth callback URL: malformed_url",
            format!("goat2://oauth/callback?state={expected_state}&handoff={secret_code}\n"),
            expected_redirect,
            expected_state,
        ),
        (
            "invalid OAuth callback URL: redirect_mismatch",
            format!("goat2://oauth/callback/extra?state={expected_state}&handoff={secret_code}"),
            expected_redirect,
            expected_state,
        ),
        (
            "invalid OAuth callback URL: redirect_mismatch",
            format!("goat2://oauth/callback/.?state={expected_state}&handoff={secret_code}"),
            expected_redirect,
            expected_state,
        ),
        (
            "invalid OAuth callback URL: unexpected_fragment",
            format!(
                "goat2://oauth/callback?state={expected_state}&handoff={secret_code}#{secret_frag}"
            ),
            expected_redirect,
            expected_state,
        ),
        (
            "invalid OAuth callback URL: unexpected_fragment",
            format!("goat2://oauth/callback?state={expected_state}&handoff={secret_code}# "),
            expected_redirect,
            expected_state,
        ),
        (
            "invalid OAuth callback URL: duplicate_param",
            format!(
                "goat2://oauth/callback?state={expected_state}&state=dup&handoff={secret_code}"
            ),
            expected_redirect,
            expected_state,
        ),
        (
            "invalid OAuth callback URL: missing_state",
            format!("goat2://oauth/callback?handoff={secret_code}"),
            expected_redirect,
            expected_state,
        ),
        (
            "invalid OAuth callback URL: state_mismatch",
            format!("goat2://oauth/callback?state=WRONG_FFI_STATE_999&handoff={secret_code}"),
            expected_redirect,
            expected_state,
        ),
        (
            "invalid OAuth callback URL: provider_denied",
            format!(
                "goat2://oauth/callback?state={expected_state}&error={secret_err}&handoff={secret_code}"
            ),
            expected_redirect,
            expected_state,
        ),
        (
            "invalid OAuth callback URL: missing_code",
            format!("goat2://oauth/callback?state={expected_state}"),
            expected_redirect,
            expected_state,
        ),
        (
            "invalid OAuth callback URL: invalid_code_format",
            format!("goat2://oauth/callback?state={expected_state}&handoff={secret_code}%0D"),
            expected_redirect,
            expected_state,
        ),
    ];

    for (expected_reason, url, redirect, state) in cases {
        let err = mgr
            .verify_oauth_callback(url.clone(), (*redirect).into(), (*state).into())
            .expect_err(&format!("expected {url:?} to fail with {expected_reason}"));
        match &err {
            FfiCloudAuthError::InvalidCallback { reason } => {
                assert_eq!(reason, expected_reason, "unexpected FFI reason for {url:?}");
            }
            other => panic!("expected FfiCloudAuthError::InvalidCallback, got {other:?}"),
        }
        let rendered = format!("{err} | {err:?}");
        for secret in [
            expected_state,
            secret_code,
            secret_frag,
            secret_err,
            "WRONG_FFI_STATE_999",
        ] {
            assert!(
                !rendered.contains(secret),
                "FFI error leaked secret {secret:?}: {rendered}"
            );
        }
    }

    // Fail-closed allowlist check: arbitrary unrecognized core InvalidCallback reasons NEVER cross FFI.
    let untrusted = goat2_client_core::cloud_auth::CloudAuthError::InvalidCallback {
        reason: format!("leaked raw query state={expected_state} {SENTINEL_FOREIGN_ERR}"),
    };
    let mapped = FfiCloudAuthError::from(untrusted);
    assert_eq!(
        mapped,
        FfiCloudAuthError::InvalidCallback {
            reason: "invalid OAuth callback URL".into(),
        }
    );
    let rendered = format!("{mapped} | {mapped:?}");
    assert!(!rendered.contains(expected_state));
    assert!(!rendered.contains(SENTINEL_FOREIGN_ERR));
}
