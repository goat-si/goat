//! Unit tests for Cloud Auth, RFC 9449 DPoP, origin policy, atomic vault persistence,
//! teardown/revocation latches, refresh fencing, and redaction (`M1-B`).

use crate::cloud_auth::{
    CLOUD_TOKENS_SECRET_KEY, CloudAuthConfig, CloudAuthError, CloudAuthSession, CloudSessionState,
    DpopHashProvider, DpopProofInput, DpopProofRequest, OriginPolicy, PureSha256,
    RefreshStartOutcome, RefreshTicket, StoredCloudTokens, base64url_decode_strict,
    base64url_encode, compute_access_token_hash, compute_jwk_thumbprint,
    is_allowed_oauth_redirect_uri, mint_dpop_proof, normalize_dpop_htu, validate_oauth_callback,
};
use crate::contracts::{
    CoreContractError, DpopPublicKeyJwk, DpopSigner, DpopSignerError, ES256_COMPACT_SIGNATURE_LEN,
    SecretStore, SecretStoreError,
};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Mutex;
use zeroize::Zeroizing;

const SENTINEL_ACCESS: &str = "goat_at_SENTINEL_SECRET_ACCESS_9911";
const SENTINEL_REFRESH: &str = "goat_rt_SENTINEL_SECRET_REFRESH_8822";
const SENTINEL_QUERY_SECRET: &str = "QUERY_SECRET_MARKER_4421";
const SENTINEL_NONCE: &str = "NONCE_SECRET_MARKER_8831";
// Independently computed RFC 7638 SHA-256 JWK thumbprint for the RFC 7515 P-256 test vector key.
const EXPECTED_MOCK_JWK_THUMBPRINT: &str = "oKIywvGUpTVTyxMQ3bwIIeQUudfr_CkLMjCE19ECD-U";

#[derive(Default)]
struct MemorySecretStore {
    entries: Mutex<HashMap<String, String>>,
    fail_writes: Mutex<bool>,
    fail_deletes: Mutex<bool>,
}

impl SecretStore for MemorySecretStore {
    fn get_secret(&self, key: &str) -> Result<Option<Zeroizing<String>>, SecretStoreError> {
        Ok(self
            .entries
            .lock()
            .unwrap()
            .get(key)
            .cloned()
            .map(Zeroizing::new))
    }

    fn set_secret(&self, key: &str, value: &str) -> Result<(), SecretStoreError> {
        if *self.fail_writes.lock().unwrap() {
            return Err(SecretStoreError::Storage {
                reason: "simulated disk write failure".into(),
            });
        }
        self.entries
            .lock()
            .unwrap()
            .insert(key.to_owned(), value.to_owned());
        Ok(())
    }

    fn delete_secret(&self, key: &str) -> Result<(), SecretStoreError> {
        if *self.fail_deletes.lock().unwrap() {
            return Err(SecretStoreError::Storage {
                reason: "simulated delete failure".into(),
            });
        }
        self.entries.lock().unwrap().remove(key);
        Ok(())
    }
}

struct MockSigner {
    jwk: DpopPublicKeyJwk,
    sig: Vec<u8>,
    last_input: Mutex<Option<Vec<u8>>>,
}

impl Default for MockSigner {
    fn default() -> Self {
        Self {
            jwk: DpopPublicKeyJwk {
                kty: "EC".into(),
                crv: "P-256".into(),
                x: "f83OJ3D2xF1Bg8vub9tLe1gHMzV76e8Tus9uPHvRVEU".into(),
                y: "x_FEzRu9m36HLN_tue659LNpXW6pCyStikYjKIWI5a0".into(),
            },
            sig: vec![0x42; ES256_COMPACT_SIGNATURE_LEN],
            last_input: Mutex::new(None),
        }
    }
}

impl DpopSigner for MockSigner {
    fn public_key_jwk(&self) -> Result<DpopPublicKeyJwk, DpopSignerError> {
        Ok(self.jwk.clone())
    }

    fn sign_es256(&self, signing_input: &[u8]) -> Result<Vec<u8>, DpopSignerError> {
        *self.last_input.lock().unwrap() = Some(signing_input.to_vec());
        Ok(self.sig.clone())
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn pure_sha256_and_rfc7638_jkt_match_independent_vectors() {
    let hasher = PureSha256;
    assert_eq!(
        hex(&hasher.sha256(b"")),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        hex(&hasher.sha256(b"abc")),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        hex(&hasher.sha256(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq")),
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
    );
    assert_eq!(
        compute_access_token_hash("abc", &hasher).unwrap(),
        "ungWv48Bz-pBQUDeXa4iI7ADYaOWF3qctBD_YfIAFa0"
    );
    let signer = MockSigner::default();
    assert_eq!(
        compute_jwk_thumbprint(&signer.jwk, &hasher).unwrap(),
        EXPECTED_MOCK_JWK_THUMBPRINT
    );
}

#[test]
fn dpop_proof_jwt_construction_redacts_debug_and_verifies_bound_jkt() {
    let signer = MockSigner::default();
    let hasher = PureSha256;
    let input = DpopProofInput {
        request: DpopProofRequest {
            http_method: "post".into(),
            target_url: format!(
                "https://relay.trygoat.ai:443/v1/tokens?secret={SENTINEL_QUERY_SECRET}#frag"
            ),
            nonce: Some(SENTINEL_NONCE.into()),
        },
        jti: "11111111-2222-4333-8444-555555555555".into(),
        issued_at_secs: 1_700_000_000,
        access_token: Some(Zeroizing::new(SENTINEL_ACCESS.into())),
        expected_jwk_thumbprint: Some(EXPECTED_MOCK_JWK_THUMBPRINT.into()),
    };

    let output = mint_dpop_proof(&input, OriginPolicy::default(), &signer, &hasher).unwrap();
    assert_eq!(output.htm, "POST");
    assert_eq!(output.htu, "https://relay.trygoat.ai/v1/tokens");
    assert_eq!(output.nonce_used.as_deref(), Some(SENTINEL_NONCE));
    assert_eq!(output.jwk_thumbprint, EXPECTED_MOCK_JWK_THUMBPRINT);

    let parts: Vec<&str> = output.proof_jwt.split('.').collect();
    assert_eq!(parts.len(), 3);
    assert_eq!(
        signer.last_input.lock().unwrap().as_deref(),
        Some(format!("{}.{}", parts[0], parts[1]).as_bytes())
    );

    let header: Value =
        serde_json::from_slice(&base64url_decode_strict(parts[0]).unwrap()).unwrap();
    assert_eq!(header["typ"], "dpop+jwt");
    assert_eq!(header["alg"], "ES256");
    assert!(header["jwk"].get("d").is_none());

    let payload: Value =
        serde_json::from_slice(&base64url_decode_strict(parts[1]).unwrap()).unwrap();
    assert_eq!(payload["htm"], "POST");
    assert_eq!(payload["htu"], "https://relay.trygoat.ai/v1/tokens");
    assert_eq!(payload["nonce"], SENTINEL_NONCE);

    // Zero secrets, query strings, or nonces in Debug output.
    let debug_in = format!("{input:?}");
    let debug_out = format!("{output:?}");
    assert!(!debug_in.contains(SENTINEL_ACCESS));
    assert!(!debug_in.contains(SENTINEL_QUERY_SECRET));
    assert!(!debug_in.contains(SENTINEL_NONCE));
    assert!(!debug_out.contains(output.proof_jwt.as_str()));
    assert!(!debug_out.contains(SENTINEL_NONCE));

    // Mismatched bound JKT fails closed.
    let mut bad_jkt_input = input;
    bad_jkt_input.expected_jwk_thumbprint = Some("wrong-thumbprint".into());
    assert!(matches!(
        mint_dpop_proof(&bad_jkt_input, OriginPolicy::default(), &signer, &hasher),
        Err(CloudAuthError::DpopFailed { .. })
    ));
}

#[test]
fn origin_policy_enforces_https_and_explicit_dev_loopback() {
    let strict = OriginPolicy::default();
    let dev = OriginPolicy {
        allow_loopback_http: true,
    };

    assert_eq!(
        normalize_dpop_htu("https://auth.trygoat.ai/oauth/token?x=1#y", strict)
            .unwrap()
            .0,
        "https://auth.trygoat.ai/oauth/token"
    );
    for bad in [
        "http://auth.trygoat.ai/oauth/token",
        "http://localhost:8080/v1/token",
        "http://127.0.0.1:8080/v1/token",
        "http://[::1]:8080/v1/token",
        "https://user:pass@auth.trygoat.ai/v1/token",
        "ftp://auth.trygoat.ai/file",
    ] {
        assert!(matches!(
            normalize_dpop_htu(bad, strict),
            Err(CloudAuthError::OriginRejected { .. })
        ));
    }
    assert_eq!(
        normalize_dpop_htu("http://127.0.0.1:8080/v1/token?a=1", dev)
            .unwrap()
            .0,
        "http://127.0.0.1:8080/v1/token"
    );
    assert!(matches!(
        normalize_dpop_htu("http://example.com/v1/token", dev),
        Err(CloudAuthError::OriginRejected { .. })
    ));
}

#[test]
fn dpop_rejects_bad_jwk_coords_bad_signatures_and_non_canonical_base64url() {
    let hasher = PureSha256;
    let base_req = DpopProofInput {
        request: DpopProofRequest {
            http_method: "GET".into(),
            target_url: "https://relay.trygoat.ai/v1/machines".into(),
            nonce: None,
        },
        jti: "aaaaaaaaaaaaaaaa".into(),
        issued_at_secs: 1_700_000_000,
        access_token: None,
        expected_jwk_thumbprint: None,
    };

    assert!(base64url_decode_strict("AB").is_err());
    assert!(base64url_decode_strict("AAAA=").is_err());

    let mut bad_sig_signer = MockSigner {
        sig: vec![0x30; 70],
        ..Default::default()
    };
    assert!(matches!(
        mint_dpop_proof(&base_req, OriginPolicy::default(), &bad_sig_signer, &hasher),
        Err(CloudAuthError::DpopFailed { .. })
    ));

    bad_sig_signer.sig = vec![0x00; 64];
    assert!(matches!(
        mint_dpop_proof(&base_req, OriginPolicy::default(), &bad_sig_signer, &hasher),
        Err(CloudAuthError::DpopFailed { .. })
    ));

    let mut bad_jwk_signer = MockSigner::default();
    bad_jwk_signer.jwk.x = base64url_encode(&[0u8; 32]);
    assert!(matches!(
        mint_dpop_proof(&base_req, OriginPolicy::default(), &bad_jwk_signer, &hasher),
        Err(CloudAuthError::DpopFailed { .. })
    ));
}

#[test]
fn atomic_single_key_persistence_failed_wipe_latch_and_refresh_fencing() {
    let store = MemorySecretStore::default();
    let mut session = CloudAuthSession::new(CloudAuthConfig::default()).unwrap();
    let initial = StoredCloudTokens {
        account_id: "acct-1".into(),
        access_token: Zeroizing::new(SENTINEL_ACCESS.into()),
        refresh_token: Some(Zeroizing::new(SENTINEL_REFRESH.into())),
        expires_at_ms: 100_000,
        dpop_thumbprint: Some(EXPECTED_MOCK_JWK_THUMBPRINT.into()),
    };

    assert!(!format!("{initial:?}").contains(SENTINEL_ACCESS));
    assert!(!format!("{initial:?}").contains(SENTINEL_REFRESH));

    let meta = session.sign_in(&store, initial.clone(), 10_000).unwrap();
    assert_eq!(meta.state, CloudSessionState::Authenticated);

    // Simulated write failure during refresh preserves the existing stored session intact.
    let ticket = match session.begin_refresh(45_000, false).unwrap() {
        RefreshStartOutcome::Proceed {
            session_generation,
            refresh_epoch,
        } => RefreshTicket {
            session_generation,
            refresh_epoch,
        },
        other => panic!("expected Proceed, got {other:?}"),
    };
    assert!(matches!(
        session.begin_refresh(45_001, true).unwrap(),
        RefreshStartOutcome::InFlight { .. }
    ));

    *store.fail_writes.lock().unwrap() = true;
    let rotated = StoredCloudTokens {
        account_id: "acct-1".into(),
        access_token: Zeroizing::new("goat_at_rotated_2".into()),
        refresh_token: Some(Zeroizing::new("goat_rt_rotated_2".into())),
        expires_at_ms: 300_000,
        dpop_thumbprint: Some(EXPECTED_MOCK_JWK_THUMBPRINT.into()),
    };
    assert!(
        session
            .commit_refresh(&store, ticket, rotated.clone(), 46_000)
            .is_err()
    );
    *store.fail_writes.lock().unwrap() = false;

    // A fresh session restoring after the failed write STILL gets the prior valid session!
    let mut restarted = CloudAuthSession::with_defaults();
    let restored = restarted
        .restore_from_store(&store, 20_000)
        .unwrap()
        .unwrap();
    assert_eq!(restored.account_id, "acct-1");
    assert_eq!(
        restarted.current_access_token().unwrap().as_str(),
        SENTINEL_ACCESS
    );

    // Now commit rotation succeeds and advances session_generation.
    let gen_before = session.session_generation();
    session
        .commit_refresh(&store, ticket, rotated, 46_000)
        .unwrap();
    assert!(session.session_generation() > gen_before);
    assert_eq!(
        session.current_access_token().unwrap().as_str(),
        "goat_at_rotated_2"
    );

    // Failed delete during sign_out latches WipeFailed and blocks restore!
    *store.fail_deletes.lock().unwrap() = true;
    assert!(session.sign_out(&store).is_err());
    assert_eq!(session.state_at(50_000), CloudSessionState::SignedOut);
    assert!(matches!(
        session.restore_from_store(&store, 50_001),
        Err(CloudAuthError::Contract(CoreContractError::Conflict { .. }))
    ));

    // Retrying sign_out once delete recovers clears the store and latch.
    *store.fail_deletes.lock().unwrap() = false;
    session.sign_out(&store).unwrap();
    assert!(store.get_secret(CLOUD_TOKENS_SECRET_KEY).unwrap().is_none());
}

#[test]
fn oauth_callback_rejects_duplicate_params_and_session_debug_redacts_nonces() {
    let expected_state = "abcdefghijklmnop12345678";
    let ok = validate_oauth_callback(
        "goat2://oauth/callback?state=abcdefghijklmnop12345678&handoff=handoff-xyz",
        "goat2://oauth/callback",
        expected_state,
    )
    .unwrap();
    assert_eq!(ok.code.as_str(), "handoff-xyz");
    assert!(!format!("{ok:?}").contains("handoff-xyz"));

    // Duplicate `state` and duplicate empty `error` params MUST be rejected!
    assert!(matches!(
        validate_oauth_callback(
            "goat2://oauth/callback?state=abcdefghijklmnop12345678&state=wrong&handoff=x",
            "goat2://oauth/callback",
            expected_state,
        ),
        Err(CloudAuthError::InvalidCallback { .. })
    ));
    assert!(matches!(
        validate_oauth_callback(
            "goat2://oauth/callback?state=abcdefghijklmnop12345678&error=&error=&handoff=x",
            "goat2://oauth/callback",
            expected_state,
        ),
        Err(CloudAuthError::InvalidCallback { .. })
    ));

    // Session Debug never leaks cached nonces, and restore clears previous nonces.
    let store = MemorySecretStore::default();
    let mut session = CloudAuthSession::with_defaults();
    session
        .record_dpop_nonce("https://relay.trygoat.ai/v1/token", SENTINEL_NONCE)
        .unwrap();
    assert!(!format!("{session:?}").contains(SENTINEL_NONCE));

    let tokens = StoredCloudTokens {
        account_id: "acct-2".into(),
        access_token: Zeroizing::new("goat_at_new".into()),
        refresh_token: None,
        expires_at_ms: 500_000,
        dpop_thumbprint: None,
    };
    crate::cloud_auth::TokenVault::save_session(&store, &tokens).unwrap();
    session.restore_from_store(&store, 1_000).unwrap();
    assert_eq!(
        session
            .cached_dpop_nonce("https://relay.trygoat.ai/v1/token")
            .unwrap(),
        None
    );

    // Commit-tagged managed vault bundles MUST be rejected by unverified load_session_for and
    // restore_from_store, and untagged save_session_for MUST refuse to downgrade a tagged vault.
    crate::cloud_auth::TokenVault::save_session_with_commit(
        &store,
        "goat.cloud.default",
        &tokens,
        Some("0123456789abcdef0123456789abcdef"),
    )
    .unwrap();
    assert!(matches!(
        crate::cloud_auth::TokenVault::load_session_for(&store, "goat.cloud.default"),
        Err(CloudAuthError::Contract(CoreContractError::Conflict { .. }))
    ));
    assert!(matches!(
        session.restore_from_store(&store, 2_000),
        Err(CloudAuthError::Contract(CoreContractError::Conflict { .. }))
    ));
    assert!(matches!(
        crate::cloud_auth::TokenVault::save_session_for(&store, "goat.cloud.default", &tokens),
        Err(CloudAuthError::Contract(CoreContractError::Conflict { .. }))
    ));
}

#[test]
fn oauth_redirect_uri_allows_native_schemes_and_rejects_lookalikes() {
    for allowed in [
        "goat2://oauth/callback",
        "goat2-dev://oauth/callback",
        "goat2-preview://oauth/callback",
        "goat2-native://oauth/callback",
        "goat2-native-dev://oauth/callback",
    ] {
        assert!(
            is_allowed_oauth_redirect_uri(allowed),
            "expected redirect URI {allowed:?} to be allowed"
        );
    }

    let expected_state = "abcdefghijklmnop12345678";
    for scheme in ["goat2-native", "goat2-native-dev"] {
        let redirect = format!("{scheme}://oauth/callback");
        let callback = format!("{redirect}?state={expected_state}&handoff=handoff-native-1");
        let ok = validate_oauth_callback(&callback, &redirect, expected_state)
            .expect("native scheme callback should succeed");
        assert_eq!(ok.code.as_str(), "handoff-native-1");
    }

    // Mismatched scheme between callback URL and expected redirect URI must fail.
    assert!(matches!(
        validate_oauth_callback(
            "goat2-native-dev://oauth/callback?state=abcdefghijklmnop12345678&handoff=h1",
            "goat2-native://oauth/callback",
            expected_state,
        ),
        Err(CloudAuthError::InvalidCallback { .. })
    ));

    // Legacy `goat`, look-alikes, ports, queries, fragments, userinfo, and wrong hosts/paths must fail.
    for rejected in [
        "goat://oauth/callback",
        "goat2-native-evil://oauth/callback",
        "goat2-nativedev://oauth/callback",
        "goat2-native.dev://oauth/callback",
        "goat2-native://oauth:8080/callback",
        "goat2-native-dev://oauth:8080/callback",
        "goat2-native://oauth/callback?x=1",
        "goat2-native-dev://oauth/callback?x=1",
        "goat2-native://user@oauth/callback",
        "goat2-native://user:pass@oauth/callback",
        "goat2-native://oauth/callback#frag",
        "goat2-native://oauth/other",
        "goat2-native://oauth/callback/",
        "goat2-native://other/callback",
        "goat2-native://",
        "goat2-native-dev://oauth/other",
    ] {
        assert!(
            !is_allowed_oauth_redirect_uri(rejected),
            "expected redirect URI {rejected:?} to be rejected"
        );
    }
    for raw_rejected in [
        "goat2://oauth/callback\n",
        " goat2://oauth/callback",
        "goat2://oauth/callback ",
        "goat2://@oauth/callback",
        "goat2://:@oauth/callback",
        "goat2://oauth:/callback",
        "goat2://oauth/x/../callback",
        "goat2://oauth/callback/.",
    ] {
        assert!(
            !is_allowed_oauth_redirect_uri(raw_rejected),
            "expected raw redirect URI {raw_rejected:?} to be rejected"
        );
    }
}

#[test]
fn oauth_callback_canonicalizes_benign_artifacts_and_emits_distinct_safe_reasons() {
    let expected_redirect = "goat2://oauth/callback";
    let expected_state = "STATE_SECRET_0123456789abcdef";
    let secret_code = "HANDOFF_SECRET_99887766";

    // Benign browser/server redirect artifacts MUST succeed.
    for valid_url in [
        format!("goat2://oauth/callback?state={expected_state}&handoff={secret_code}#"),
        format!("goat2://oauth/callback/?state={expected_state}&handoff={secret_code}"),
        format!("GOAT2://OAUTH/callback/?state={expected_state}&handoff={secret_code}#"),
    ] {
        let outcome = validate_oauth_callback(&valid_url, expected_redirect, expected_state)
            .unwrap_or_else(|err| panic!("expected {valid_url:?} to succeed, got {err:?}"));
        assert_eq!(outcome.code.as_str(), secret_code);
        assert_eq!(outcome.state.as_str(), expected_state);
    }

    // Native scheme trailing slash + bare `#` MUST also succeed.
    let native_ok = validate_oauth_callback(
        &format!("goat2-native://oauth/callback/?state={expected_state}&handoff={secret_code}#"),
        "goat2-native://oauth/callback",
        expected_state,
    )
    .expect("native scheme trailing slash + bare # should succeed");
    assert_eq!(native_ok.code.as_str(), secret_code);

    // Every failure category MUST return its distinct safe static reason without echoing secrets.
    let secret_frag = "FRAG_SECRET_554433";
    let secret_err = "ERR_SECRET_221100";
    let oversized_code = format!("{secret_code}{}", "x".repeat(16 * 1024));
    let cases: &[(&str, &str, &str, &str)] = &[
        (
            "invalid_session_params",
            &format!("goat2://oauth/callback?state={expected_state}&handoff={secret_code}"),
            "https://evil.example/callback",
            expected_state,
        ),
        (
            "invalid_session_params",
            &format!("goat2://oauth/callback?state={expected_state}&handoff={secret_code}"),
            expected_redirect,
            "short",
        ),
        (
            "malformed_url",
            "://not-a-url",
            expected_redirect,
            expected_state,
        ),
        (
            "malformed_url",
            &format!("goat2://oauth/callback?state={expected_state}&handoff={secret_code}\r\n"),
            expected_redirect,
            expected_state,
        ),
        (
            "malformed_url",
            &format!("goat2://oauth/callback?state={expected_state}&handoff={secret_code}\t"),
            expected_redirect,
            expected_state,
        ),
        (
            "malformed_url",
            &format!(" goat2://oauth/callback?state={expected_state}&handoff={secret_code}"),
            expected_redirect,
            expected_state,
        ),
        (
            "malformed_url",
            &format!("goat2://oauth/callback?state={expected_state}&handoff={secret_code} "),
            expected_redirect,
            expected_state,
        ),
        (
            "redirect_mismatch",
            &format!("goat2://oauth/callback/extra?state={expected_state}&handoff={secret_code}"),
            expected_redirect,
            expected_state,
        ),
        (
            "redirect_mismatch",
            &format!("goat2://oauth/callback/.?state={expected_state}&handoff={secret_code}"),
            expected_redirect,
            expected_state,
        ),
        (
            "redirect_mismatch",
            &format!("goat2://oauth/callback/./?state={expected_state}&handoff={secret_code}"),
            expected_redirect,
            expected_state,
        ),
        (
            "redirect_mismatch",
            &format!("goat2://oauth/callback/%2e?state={expected_state}&handoff={secret_code}"),
            expected_redirect,
            expected_state,
        ),
        (
            "redirect_mismatch",
            &format!("goat2://oauth/callback/%2E?state={expected_state}&handoff={secret_code}"),
            expected_redirect,
            expected_state,
        ),
        (
            "redirect_mismatch",
            &format!(
                "goat2://oauth/callback/extra/..?state={expected_state}&handoff={secret_code}"
            ),
            expected_redirect,
            expected_state,
        ),
        (
            "redirect_mismatch",
            &format!(
                "goat2://oauth/callback/extra/%2e%2e?state={expected_state}&handoff={secret_code}"
            ),
            expected_redirect,
            expected_state,
        ),
        (
            "redirect_mismatch",
            &format!("goat2://oauth/x/../callback?state={expected_state}&handoff={secret_code}"),
            expected_redirect,
            expected_state,
        ),
        (
            "redirect_mismatch",
            &format!("goat2://@oauth/callback?state={expected_state}&handoff={secret_code}"),
            expected_redirect,
            expected_state,
        ),
        (
            "redirect_mismatch",
            &format!("goat2://:@oauth/callback?state={expected_state}&handoff={secret_code}"),
            expected_redirect,
            expected_state,
        ),
        (
            "redirect_mismatch",
            &format!("goat2://oauth:/callback?state={expected_state}&handoff={secret_code}"),
            expected_redirect,
            expected_state,
        ),
        (
            "redirect_mismatch",
            &format!("goat2://oauth/callback//?state={expected_state}&handoff={secret_code}"),
            expected_redirect,
            expected_state,
        ),
        (
            "redirect_mismatch",
            &format!("goat2://oauth/CALLBACK?state={expected_state}&handoff={secret_code}"),
            expected_redirect,
            expected_state,
        ),
        (
            "redirect_mismatch",
            &format!("goat2://user@oauth/callback?state={expected_state}&handoff={secret_code}"),
            expected_redirect,
            expected_state,
        ),
        (
            "redirect_mismatch",
            &format!("goat2://oauth:8080/callback?state={expected_state}&handoff={secret_code}"),
            expected_redirect,
            expected_state,
        ),
        (
            "unexpected_fragment",
            &format!(
                "goat2://oauth/callback?state={expected_state}&handoff={secret_code}#{secret_frag}"
            ),
            expected_redirect,
            expected_state,
        ),
        (
            "unexpected_fragment",
            &format!("goat2://oauth/callback/?state={expected_state}&handoff={secret_code}##"),
            expected_redirect,
            expected_state,
        ),
        (
            "unexpected_fragment",
            &format!("goat2://oauth/callback?state={expected_state}&handoff={secret_code}# "),
            expected_redirect,
            expected_state,
        ),
        (
            "duplicate_param",
            &format!(
                "goat2://oauth/callback?state={expected_state}&state=other&handoff={secret_code}"
            ),
            expected_redirect,
            expected_state,
        ),
        (
            "missing_state",
            &format!("goat2://oauth/callback?handoff={secret_code}"),
            expected_redirect,
            expected_state,
        ),
        (
            "state_mismatch",
            &format!("goat2://oauth/callback?state=WRONG_STATE_SECRET_777&handoff={secret_code}"),
            expected_redirect,
            expected_state,
        ),
        (
            "provider_denied",
            &format!(
                "goat2://oauth/callback?state={expected_state}&error={secret_err}&handoff={secret_code}"
            ),
            expected_redirect,
            expected_state,
        ),
        (
            "missing_code",
            &format!("goat2://oauth/callback?state={expected_state}"),
            expected_redirect,
            expected_state,
        ),
        (
            "invalid_code_format",
            &format!("goat2://oauth/callback?state={expected_state}&handoff={oversized_code}"),
            expected_redirect,
            expected_state,
        ),
        (
            "invalid_code_format",
            &format!("goat2://oauth/callback?state={expected_state}&handoff={secret_code}%0A"),
            expected_redirect,
            expected_state,
        ),
    ];

    for &(expected_reason, url, redirect, state) in cases {
        let err = validate_oauth_callback(url, redirect, state)
            .expect_err(&format!("expected {url:?} to fail with {expected_reason}"));
        match &err {
            CloudAuthError::InvalidCallback { reason } => {
                assert_eq!(reason, expected_reason, "unexpected reason for {url:?}");
            }
            other => panic!("expected InvalidCallback for {url:?}, got {other:?}"),
        }
        let rendered = format!("{err} | {err:?}");
        for secret in [
            expected_state,
            secret_code,
            secret_frag,
            secret_err,
            "WRONG_STATE_SECRET_777",
        ] {
            assert!(
                !rendered.contains(secret),
                "error leaked secret {secret:?}: {rendered}"
            );
        }
    }
}
