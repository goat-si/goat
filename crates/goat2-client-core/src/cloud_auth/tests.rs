//! Unit tests for Cloud Auth, RFC 9449 DPoP, origin policy, refresh fencing, and redaction (`M1-B`).

use crate::cloud_auth::{
    CLOUD_META_SECRET_KEY, CLOUD_TOKENS_SECRET_KEY, CloudAuthConfig, CloudAuthError,
    CloudAuthSession, CloudSessionState, DpopHashProvider, DpopProofInput, DpopProofRequest,
    OriginPolicy, PureSha256, RefreshStartOutcome, RefreshTicket, StoredCloudTokens,
    base64url_decode_strict, base64url_encode, compute_access_token_hash, compute_jwk_thumbprint,
    mint_dpop_proof, normalize_dpop_htu, validate_oauth_callback,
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

#[derive(Default)]
struct MemorySecretStore {
    entries: Mutex<HashMap<String, String>>,
    fail_writes: Mutex<bool>,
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
            // RFC 7515 / RFC 7638 valid P-256 test vector coordinates (32 bytes each).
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
fn pure_sha256_matches_nist_and_rfc9449_vectors() {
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
    // RFC 9449 §4.2 example `ath` value for "Kz~8mIX1E2..."? Test deterministic known base64url digest:
    let ath = compute_access_token_hash("abc", &hasher).unwrap();
    assert_eq!(ath, "ungWv48Bz-pBQUDeXa4iI7ADYaOWF3qctBD_YfIAFa0");
}

#[test]
fn dpop_proof_jwt_construction_matches_rfc9449_and_supports_nonce_retry() {
    let signer = MockSigner::default();
    let hasher = PureSha256;
    let input = DpopProofInput {
        request: DpopProofRequest {
            http_method: "post".into(),
            target_url: "https://relay.trygoat.ai:443/v1/tokens?foo=bar#frag".into(),
            nonce: Some("server-nonce-42".into()),
        },
        jti: "11111111-2222-4333-8444-555555555555".into(),
        issued_at_secs: 1_700_000_000,
        access_token: Some(Zeroizing::new(SENTINEL_ACCESS.into())),
    };

    let output = mint_dpop_proof(&input, OriginPolicy::default(), &signer, &hasher).unwrap();
    assert_eq!(output.htm, "POST");
    assert_eq!(output.htu, "https://relay.trygoat.ai/v1/tokens");
    assert_eq!(output.nonce_used.as_deref(), Some("server-nonce-42"));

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
    assert_eq!(header["jwk"]["kty"], "EC");
    assert_eq!(header["jwk"]["crv"], "P-256");
    assert_eq!(header["jwk"]["x"], signer.jwk.x);
    assert_eq!(header["jwk"]["y"], signer.jwk.y);
    assert!(header["jwk"].get("d").is_none());

    let payload: Value =
        serde_json::from_slice(&base64url_decode_strict(parts[1]).unwrap()).unwrap();
    assert_eq!(payload["htm"], "POST");
    assert_eq!(payload["htu"], "https://relay.trygoat.ai/v1/tokens");
    assert_eq!(payload["jti"], "11111111-2222-4333-8444-555555555555");
    assert_eq!(payload["iat"], 1_700_000_000);
    assert_eq!(
        payload["ath"],
        compute_access_token_hash(SENTINEL_ACCESS, &hasher).unwrap()
    );
    assert_eq!(payload["nonce"], "server-nonce-42");

    let sig_bytes = base64url_decode_strict(parts[2]).unwrap();
    assert_eq!(sig_bytes, vec![0x42; ES256_COMPACT_SIGNATURE_LEN]);
    assert_eq!(
        output.jwk_thumbprint,
        compute_jwk_thumbprint(&signer.jwk, &hasher).unwrap()
    );

    // Secrets and proofs must never appear in Debug output.
    let debug_in = format!("{input:?}");
    let debug_out = format!("{output:?}");
    assert!(!debug_in.contains(SENTINEL_ACCESS));
    assert!(!debug_out.contains(output.proof_jwt.as_str()));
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
        assert!(
            matches!(
                normalize_dpop_htu(bad, strict),
                Err(CloudAuthError::OriginRejected { .. })
            ),
            "strict policy must reject {bad}"
        );
    }

    assert_eq!(
        normalize_dpop_htu("http://127.0.0.1:8080/v1/token?a=1", dev)
            .unwrap()
            .0,
        "http://127.0.0.1:8080/v1/token"
    );
    assert_eq!(
        normalize_dpop_htu("http://localhost:3000/v1/token", dev)
            .unwrap()
            .0,
        "http://localhost:3000/v1/token"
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
    };

    // Non-canonical base64url trailing bits must fail.
    assert!(base64url_decode_strict("AB").is_err());
    assert!(base64url_decode_strict("AAAA=").is_err());

    // Wrong signature length rejected.
    let mut bad_sig_signer = MockSigner {
        sig: vec![0x30; 70],
        ..Default::default()
    };
    assert!(matches!(
        mint_dpop_proof(&base_req, OriginPolicy::default(), &bad_sig_signer, &hasher),
        Err(CloudAuthError::DpopFailed { .. })
    ));

    // All-zero `r` or `s` rejected.
    bad_sig_signer.sig = vec![0x00; 64];
    assert!(matches!(
        mint_dpop_proof(&base_req, OriginPolicy::default(), &bad_sig_signer, &hasher),
        Err(CloudAuthError::DpopFailed { .. })
    ));

    // Zero coordinate or wrong-length coordinate rejected.
    let mut bad_jwk_signer = MockSigner::default();
    bad_jwk_signer.jwk.x = base64url_encode(&[0u8; 32]);
    assert!(matches!(
        mint_dpop_proof(&base_req, OriginPolicy::default(), &bad_jwk_signer, &hasher),
        Err(CloudAuthError::DpopFailed { .. })
    ));
}

#[test]
fn single_flight_refresh_fencing_and_atomic_rotation_prevent_stale_clobbering() {
    let store = MemorySecretStore::default();
    let mut session = CloudAuthSession::new(CloudAuthConfig::default()).unwrap();
    let initial = StoredCloudTokens {
        account_id: "acct-1".into(),
        access_token: Zeroizing::new(SENTINEL_ACCESS.into()),
        refresh_token: Some(Zeroizing::new(SENTINEL_REFRESH.into())),
        expires_at_ms: 100_000,
        dpop_thumbprint: Some("jkt-1".into()),
    };

    // Redaction check on StoredCloudTokens Debug.
    let tok_dbg = format!("{initial:?}");
    assert!(!tok_dbg.contains(SENTINEL_ACCESS));
    assert!(!tok_dbg.contains(SENTINEL_REFRESH));

    let meta = session.sign_in(&store, initial, 10_000).unwrap();
    assert_eq!(meta.state, CloudSessionState::Authenticated);

    // Outside skew window: fresh token available unless forced.
    assert_eq!(
        session.begin_refresh(10_000, false).unwrap(),
        RefreshStartOutcome::FreshTokenAvailable {
            expires_at_ms: 100_000,
        }
    );

    // Inside skew window (100_000 - 60_000 = 40_000): first caller wins single-flight slot.
    let first = session.begin_refresh(45_000, false).unwrap();
    let ticket = match first {
        RefreshStartOutcome::Proceed {
            session_generation,
            refresh_epoch,
        } => RefreshTicket {
            session_generation,
            refresh_epoch,
        },
        other => panic!("expected Proceed, got {other:?}"),
    };

    // Second concurrent caller coalesces as InFlight.
    assert_eq!(
        session.begin_refresh(45_001, true).unwrap(),
        RefreshStartOutcome::InFlight {
            refresh_epoch: ticket.refresh_epoch,
        }
    );

    // Atomic rotation succeeds with matching ticket.
    let rotated = StoredCloudTokens {
        account_id: "acct-1".into(),
        access_token: Zeroizing::new("goat_at_rotated_2".into()),
        refresh_token: Some(Zeroizing::new("goat_rt_rotated_2".into())),
        expires_at_ms: 300_000,
        dpop_thumbprint: Some("jkt-1".into()),
    };
    let rotated_meta = session
        .commit_refresh(&store, ticket, rotated, 46_000)
        .unwrap();
    assert_eq!(rotated_meta.expires_at_ms, Some(300_000));
    assert_eq!(
        session.current_access_token().unwrap().as_str(),
        "goat_at_rotated_2"
    );

    // Replaying the already-committed stale ticket is rejected and does NOT clobber tokens.
    let stale_tokens = StoredCloudTokens {
        account_id: "acct-1".into(),
        access_token: Zeroizing::new("goat_at_stale".into()),
        refresh_token: None,
        expires_at_ms: 200_000,
        dpop_thumbprint: None,
    };
    assert!(matches!(
        session.commit_refresh(&store, ticket, stale_tokens.clone(), 47_000),
        Err(CloudAuthError::Contract(CoreContractError::Conflict { .. }))
    ));
    assert_eq!(
        session.current_access_token().unwrap().as_str(),
        "goat_at_rotated_2"
    );

    // Sign-out during an in-flight refresh bumps generation, wipes SecretStore, and rejects late commit.
    let second = session.begin_refresh(250_000, false).unwrap();
    let second_ticket = match second {
        RefreshStartOutcome::Proceed {
            session_generation,
            refresh_epoch,
        } => RefreshTicket {
            session_generation,
            refresh_epoch,
        },
        other => panic!("expected Proceed, got {other:?}"),
    };

    session.sign_out(&store).unwrap();
    assert_eq!(session.state_at(250_001), CloudSessionState::SignedOut);
    assert!(store.get_secret(CLOUD_TOKENS_SECRET_KEY).unwrap().is_none());
    assert!(store.get_secret(CLOUD_META_SECRET_KEY).unwrap().is_none());

    assert!(matches!(
        session.commit_refresh(&store, second_ticket, stale_tokens, 250_002),
        Err(CloudAuthError::Contract(CoreContractError::Conflict { .. }))
    ));
    assert_eq!(session.state_at(250_003), CloudSessionState::SignedOut);
}

#[test]
fn oauth_callback_and_dpop_nonce_retry_flow() {
    let expected_state = "abcdefghijklmnop12345678";
    let ok = validate_oauth_callback(
        "goat2://oauth/callback?state=abcdefghijklmnop12345678&handoff=handoff-xyz",
        "goat2://oauth/callback",
        expected_state,
    )
    .unwrap();
    assert_eq!(ok.code.as_str(), "handoff-xyz");
    assert!(!format!("{ok:?}").contains("handoff-xyz"));

    // State mismatch & disallowed scheme rejected.
    assert!(matches!(
        validate_oauth_callback(
            "goat2://oauth/callback?state=wrongstate12345678901234&handoff=x",
            "goat2://oauth/callback",
            expected_state,
        ),
        Err(CloudAuthError::InvalidCallback { .. })
    ));
    assert!(matches!(
        validate_oauth_callback(
            "evil://oauth/callback?state=abcdefghijklmnop12345678&handoff=x",
            "evil://oauth/callback",
            expected_state,
        ),
        Err(CloudAuthError::InvalidCallback { .. })
    ));

    // Cached DPoP nonce is automatically applied on retry for the same origin.
    let mut session = CloudAuthSession::with_defaults();
    let signer = MockSigner::default();
    let hasher = PureSha256;
    session
        .record_dpop_nonce("https://relay.trygoat.ai/v1/token?a=1", "nonce-retry-1")
        .unwrap();
    let proof = session
        .mint_dpop_proof(
            DpopProofRequest {
                http_method: "POST".into(),
                target_url: "https://relay.trygoat.ai/v1/other".into(),
                nonce: None,
            },
            "22222222-3333-4444-8555-666666666666".into(),
            1_700_000_010,
            false,
            &signer,
            &hasher,
        )
        .unwrap();
    assert_eq!(proof.nonce_used.as_deref(), Some("nonce-retry-1"));
}
