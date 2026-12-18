//! Unit tests for `CloudAuthManagerHandle`, SHA-256 parity, DPoP minting, refresh fencing,
//! and secret redaction across M1-0 FFI bridges (`M1-B`).

use crate::cloud_auth_ffi::{
    CloudAuthManagerHandle, FfiCloudAuthError, FfiCloudSessionState, FfiCloudTokensInput,
    FfiDpopProofRequest, FfiRefreshStartOutcome, FfiRefreshTicket, Sha2DpopHasher,
    default_cloud_auth_config,
};
use crate::dpop_signer_ffi::{DpopSignerBridge, FfiDpopPublicJwk, FfiDpopSignerError};
use crate::secret_store_ffi::{FfiSecretStoreError, SecretStoreBridge};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use goat2_client_core::cloud_auth::{
    CLOUD_META_SECRET_KEY, CLOUD_TOKENS_SECRET_KEY, DpopHashProvider, PureSha256,
};
use goat2_client_core::contracts::ES256_COMPACT_SIGNATURE_LEN;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const SENTINEL_ACCESS: &str = "goat_at_SENTINEL_FFI_ACCESS_5512";
const SENTINEL_REFRESH: &str = "goat_rt_SENTINEL_FFI_REFRESH_6623";
const SENTINEL_FOREIGN_ERR: &str = "FOREIGN_RAW_SECRET_991188";

#[derive(Default)]
struct MockSecretBridge {
    entries: Mutex<HashMap<String, String>>,
    fail_with: Mutex<Option<FfiSecretStoreError>>,
    should_panic: Mutex<bool>,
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
        if let Some(err) = self.fail_with.lock().unwrap().clone() {
            return Err(err);
        }
        self.entries.lock().unwrap().remove(&key);
        Ok(())
    }
}

struct MockDpopBridge {
    jwk: Mutex<FfiDpopPublicJwk>,
    sig: Mutex<Vec<u8>>,
    fail_with: Mutex<Option<FfiDpopSignerError>>,
    should_panic: Mutex<bool>,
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
    let store = Arc::new(MockSecretBridge::default());
    let signer = Arc::new(MockDpopBridge::default());
    let mgr = CloudAuthManagerHandle::new(
        Arc::clone(&store) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        default_cloud_auth_config(),
    )
    .unwrap();

    assert_eq!(
        mgr.session_state(1_000).unwrap(),
        FfiCloudSessionState::SignedOut
    );

    let tokens_in = FfiCloudTokensInput {
        account_id: "acct-ffi-1".into(),
        access_token: SENTINEL_ACCESS.into(),
        refresh_token: Some(SENTINEL_REFRESH.into()),
        expires_at_ms: 120_000,
        dpop_thumbprint: Some(mgr.public_key_thumbprint().unwrap()),
    };
    assert!(!format!("{tokens_in:?}").contains(SENTINEL_ACCESS));
    assert!(!format!("{tokens_in:?}").contains(SENTINEL_REFRESH));

    let meta = mgr.sign_in(tokens_in, 10_000).unwrap();
    assert_eq!(meta.state, FfiCloudSessionState::Authenticated);
    assert!(
        store
            .entries
            .lock()
            .unwrap()
            .contains_key(CLOUD_TOKENS_SECRET_KEY)
    );

    // Mint DPoP proof bound to access token + server nonce retry.
    mgr.record_dpop_nonce(
        "https://relay.trygoat.ai/v1/relay?x=1".into(),
        "srv-nonce-99".into(),
    )
    .unwrap();
    let proof = mgr
        .mint_dpop_proof(
            FfiDpopProofRequest {
                http_method: "GET".into(),
                target_url: "https://relay.trygoat.ai/v1/machines?limit=10#top".into(),
                nonce: None,
            },
            1_700_000_000,
            true,
        )
        .unwrap();
    assert!(!format!("{proof:?}").contains(&proof.proof_jwt));
    assert_eq!(proof.htu, "https://relay.trygoat.ai/v1/machines");
    assert_eq!(proof.nonce_used.as_deref(), Some("srv-nonce-99"));
    assert_eq!(proof.jti.len(), 36);

    let parts: Vec<&str> = proof.proof_jwt.split('.').collect();
    assert_eq!(parts.len(), 3);
    let payload: Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
    assert!(payload["ath"].as_str().is_some_and(|s| !s.is_empty()));
    assert_eq!(payload["nonce"], "srv-nonce-99");

    // Plaintext HTTP rejected under strict default config.
    let origin_err = mgr
        .mint_dpop_proof(
            FfiDpopProofRequest {
                http_method: "GET".into(),
                target_url: "http://127.0.0.1:8080/v1/machines".into(),
                nonce: None,
            },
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
    assert!(matches!(
        mgr.begin_refresh(80_001, true).unwrap(),
        FfiRefreshStartOutcome::InFlight { .. }
    ));

    let rotated = mgr
        .commit_refresh(
            ticket,
            FfiCloudTokensInput {
                account_id: "acct-ffi-1".into(),
                access_token: "goat_at_rotated_ffi".into(),
                refresh_token: Some("goat_rt_rotated_ffi".into()),
                expires_at_ms: 400_000,
                dpop_thumbprint: None,
            },
            80_002,
        )
        .unwrap();
    assert_eq!(rotated.expires_at_ms, Some(400_000));

    // Second handle restores cleanly from SecretStoreBridge.
    let mgr2 = CloudAuthManagerHandle::new(
        Arc::clone(&store) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        default_cloud_auth_config(),
    )
    .unwrap();
    let restored = mgr2.restore_session(85_000).unwrap().expect("restored");
    assert_eq!(restored.account_id, "acct-ffi-1");
    assert_eq!(restored.expires_at_ms, Some(400_000));

    // Sign-out wipes SecretStore keys.
    mgr2.sign_out().unwrap();
    assert_eq!(
        mgr2.session_state(85_001).unwrap(),
        FfiCloudSessionState::SignedOut
    );
    assert!(
        !store
            .entries
            .lock()
            .unwrap()
            .contains_key(CLOUD_TOKENS_SECRET_KEY)
    );
    assert!(
        !store
            .entries
            .lock()
            .unwrap()
            .contains_key(CLOUD_META_SECRET_KEY)
    );
}

#[test]
fn cloud_auth_manager_contains_foreign_panics_and_redacts_foreign_errors() {
    let store = Arc::new(MockSecretBridge::default());
    let signer = Arc::new(MockDpopBridge::default());
    let mgr = CloudAuthManagerHandle::new(
        Arc::clone(&store) as Arc<dyn SecretStoreBridge>,
        Arc::clone(&signer) as Arc<dyn DpopSignerBridge>,
        default_cloud_auth_config(),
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
            FfiDpopProofRequest {
                http_method: "POST".into(),
                target_url: "https://relay.trygoat.ai/v1/token".into(),
                nonce: None,
            },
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
