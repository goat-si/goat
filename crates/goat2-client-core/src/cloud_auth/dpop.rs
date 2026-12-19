//! Deterministic RFC 9449 DPoP proof JWT construction and RFC 7638 JWK thumbprints (`M1-B`).
//!
//! Signing is delegated strictly to [`DpopSigner`] (verified 64-byte compact raw ES256 `r || s`).
//! SHA-256 hashing is injectable via [`DpopHashProvider`]: `goat2-client-ffi` injects RustCrypto
//! `sha2::Sha256`, while pure-core / WASM callers can use [`PureSha256`] (FIPS 180-4).

use crate::cloud_auth::types::{
    CloudAuthError, DPOP_JWT_ALG, DPOP_JWT_TYP, DpopProofRequest, OriginPolicy,
};
use crate::cloud_auth::validator::{
    base64url_encode, normalize_dpop_htu, validate_dpop_jti, validate_dpop_nonce,
    validate_dpop_public_jwk, validate_http_method, validate_token_material,
};
use crate::contracts::{DpopPublicKeyJwk, DpopSigner, ES256_COMPACT_SIGNATURE_LEN};
use serde::Serialize;
use std::fmt;
use zeroize::Zeroizing;

/// Injectable SHA-256 hash provider for `ath` (RFC 9449) and `jkt` (RFC 7638) computation.
pub trait DpopHashProvider: Send + Sync {
    fn sha256(&self, data: &[u8]) -> [u8; 32];
}

/// Pure-Rust FIPS 180-4 SHA-256 implementation for zero-dep `goat2-client-core` / WASM usage.
#[derive(Debug, Default, Clone, Copy)]
pub struct PureSha256;

impl DpopHashProvider for PureSha256 {
    fn sha256(&self, data: &[u8]) -> [u8; 32] {
        sha256_fips180_4(data)
    }
}

/// Complete deterministic input for minting one RFC 9449 DPoP proof JWT.
#[derive(Clone, PartialEq, Eq)]
pub struct DpopProofInput {
    pub request: DpopProofRequest,
    pub jti: String,
    pub issued_at_secs: u64,
    pub access_token: Option<Zeroizing<String>>,
    /// When set (e.g. bound to a stored DPoP-bound access token), minting fails closed unless the
    /// active signer's computed RFC 7638 thumbprint equals `expected_jwk_thumbprint`.
    pub expected_jwk_thumbprint: Option<String>,
}

impl fmt::Debug for DpopProofInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DpopProofInput")
            .field("request", &self.request)
            .field("jti", &self.jti)
            .field("issued_at_secs", &self.issued_at_secs)
            .field(
                "access_token",
                &self.access_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("expected_jwk_thumbprint", &self.expected_jwk_thumbprint)
            .finish()
    }
}

/// Output of minting an RFC 9449 DPoP proof JWT.
///
/// `Debug` redacts `proof_jwt` and `nonce_used` so proofs and server nonces never leak into logs.
#[derive(Clone, PartialEq, Eq)]
pub struct DpopProofOutput {
    pub proof_jwt: Zeroizing<String>,
    pub jwk_thumbprint: String,
    pub htm: String,
    pub htu: String,
    pub jti: String,
    pub issued_at_secs: u64,
    pub nonce_used: Option<String>,
}

impl fmt::Debug for DpopProofOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DpopProofOutput")
            .field("proof_jwt", &"[REDACTED]")
            .field("jwk_thumbprint", &self.jwk_thumbprint)
            .field("htm", &self.htm)
            .field("htu", &self.htu)
            .field("jti", &self.jti)
            .field("issued_at_secs", &self.issued_at_secs)
            .field(
                "nonce_used",
                &self.nonce_used.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

#[derive(Serialize)]
struct DpopHeader<'a> {
    typ: &'static str,
    alg: &'static str,
    jwk: &'a DpopPublicKeyJwk,
}

#[derive(Serialize)]
struct DpopPayload<'a> {
    htm: &'a str,
    htu: &'a str,
    jti: &'a str,
    iat: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    ath: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    nonce: Option<&'a str>,
}

/// Compute the canonical RFC 7638 SHA-256 JWK thumbprint (`jkt`) for a validated EC P-256 public JWK.
pub fn compute_jwk_thumbprint(
    jwk: &DpopPublicKeyJwk,
    hasher: &dyn DpopHashProvider,
) -> Result<String, CloudAuthError> {
    validate_dpop_public_jwk(jwk)?;
    // RFC 7638 §3.2: lexicographically ordered members with no whitespace.
    // `x` and `y` are validated base64url strings (`[A-Za-z0-9_-]`), requiring no JSON escaping.
    let canonical = format!(
        r#"{{"crv":"P-256","kty":"EC","x":"{}","y":"{}"}}"#,
        jwk.x, jwk.y
    );
    Ok(base64url_encode(&hasher.sha256(canonical.as_bytes())))
}

/// Compute the RFC 9449 §4.2 `ath` claim: unpadded base64url(SHA-256(ASCII access token)).
pub fn compute_access_token_hash(
    access_token: &str,
    hasher: &dyn DpopHashProvider,
) -> Result<String, CloudAuthError> {
    validate_token_material("access_token", access_token)?;
    Ok(base64url_encode(&hasher.sha256(access_token.as_bytes())))
}

/// Mint a deterministic RFC 9449 DPoP proof JWT using `signer` and `hasher`.
pub fn mint_dpop_proof(
    input: &DpopProofInput,
    policy: OriginPolicy,
    signer: &dyn DpopSigner,
    hasher: &dyn DpopHashProvider,
) -> Result<DpopProofOutput, CloudAuthError> {
    if input.issued_at_secs == 0 {
        return Err(CloudAuthError::DpopFailed {
            reason: "DPoP issued_at_secs must be positive".into(),
        });
    }
    let htm = validate_http_method(&input.request.http_method)?;
    let (htu, _origin) = normalize_dpop_htu(&input.request.target_url, policy)?;
    validate_dpop_jti(&input.jti)?;

    let nonce_ref = match input.request.nonce.as_deref() {
        Some(n) => {
            validate_dpop_nonce(n)?;
            Some(n)
        }
        None => None,
    };

    let ath = match input.access_token.as_deref() {
        Some(token) => Some(compute_access_token_hash(token, hasher)?),
        None => None,
    };

    let jwk = signer.public_key_jwk()?;
    validate_dpop_public_jwk(&jwk)?;
    let jwk_thumbprint = compute_jwk_thumbprint(&jwk, hasher)?;
    if let Some(expected_jkt) = input.expected_jwk_thumbprint.as_deref()
        && expected_jkt != jwk_thumbprint
    {
        return Err(CloudAuthError::DpopFailed {
            reason: "active DPoP key thumbprint does not match bound session token".into(),
        });
    }

    let header = DpopHeader {
        typ: DPOP_JWT_TYP,
        alg: DPOP_JWT_ALG,
        jwk: &jwk,
    };
    let payload = DpopPayload {
        htm,
        htu: &htu,
        jti: &input.jti,
        iat: input.issued_at_secs,
        ath: ath.as_deref(),
        nonce: nonce_ref,
    };

    let header_json = serde_json::to_vec(&header).map_err(|_| CloudAuthError::DpopFailed {
        reason: "failed to encode DPoP header".into(),
    })?;
    let payload_json = serde_json::to_vec(&payload).map_err(|_| CloudAuthError::DpopFailed {
        reason: "failed to encode DPoP payload".into(),
    })?;

    let signing_input = Zeroizing::new(format!(
        "{}.{}",
        base64url_encode(&header_json),
        base64url_encode(&payload_json),
    ));

    let signature = Zeroizing::new(signer.sign_es256(signing_input.as_bytes())?);
    validate_es256_compact_signature(&signature)?;

    let proof_jwt = Zeroizing::new(format!(
        "{}.{}",
        signing_input.as_str(),
        base64url_encode(&signature),
    ));

    Ok(DpopProofOutput {
        proof_jwt,
        jwk_thumbprint,
        htm: htm.to_owned(),
        htu,
        jti: input.jti.clone(),
        issued_at_secs: input.issued_at_secs,
        nonce_used: nonce_ref.map(str::to_owned),
    })
}

fn validate_es256_compact_signature(sig: &[u8]) -> Result<(), CloudAuthError> {
    if sig.len() != ES256_COMPACT_SIGNATURE_LEN {
        return Err(CloudAuthError::DpopFailed {
            reason: "ES256 signature must be exactly 64 compact raw bytes".into(),
        });
    }
    let (r, s) = sig.split_at(32);
    if r.iter().all(|&b| b == 0) || s.iter().all(|&b| b == 0) {
        return Err(CloudAuthError::DpopFailed {
            reason: "ES256 signature components cannot be zero".into(),
        });
    }
    Ok(())
}

// FIPS 180-4 SHA-256 initial hash values and round constants.
const SHA256_H0: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

fn sha256_fips180_4(data: &[u8]) -> [u8; 32] {
    let mut state = SHA256_H0;
    let bit_len = (data.len() as u64).wrapping_mul(8);

    let full_chunks = data.chunks_exact(64);
    let rem = full_chunks.remainder();
    for block in full_chunks {
        compress_sha256_block(&mut state, block);
    }

    let mut pad = [0u8; 128];
    pad[..rem.len()].copy_from_slice(rem);
    pad[rem.len()] = 0x80;
    let total_pad_len = if rem.len() + 1 + 8 <= 64 { 64 } else { 128 };
    pad[total_pad_len - 8..total_pad_len].copy_from_slice(&bit_len.to_be_bytes());

    compress_sha256_block(&mut state, &pad[..64]);
    if total_pad_len == 128 {
        compress_sha256_block(&mut state, &pad[64..128]);
    }

    let mut out = [0u8; 32];
    for (i, word) in state.iter().enumerate() {
        out[i * 4..(i + 1) * 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn compress_sha256_block(state: &mut [u32; 8], block: &[u8]) {
    let mut w = [0u32; 64];
    for (i, word_bytes) in block.chunks_exact(4).enumerate() {
        w[i] = u32::from_be_bytes([word_bytes[0], word_bytes[1], word_bytes[2], word_bytes[3]]);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16]
            .wrapping_add(s0)
            .wrapping_add(w[i - 7])
            .wrapping_add(s1);
    }

    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for i in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ ((!e) & g);
        let temp1 = h
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(SHA256_K[i])
            .wrapping_add(w[i]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let temp2 = s0.wrapping_add(maj);

        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(temp1);
        d = c;
        c = b;
        b = a;
        a = temp1.wrapping_add(temp2);
    }

    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
    state[4] = state[4].wrapping_add(e);
    state[5] = state[5].wrapping_add(f);
    state[6] = state[6].wrapping_add(g);
    state[7] = state[7].wrapping_add(h);
}
