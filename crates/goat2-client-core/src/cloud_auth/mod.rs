//! GOAT Cloud account session, OAuth callback verification, RFC 9449 DPoP proofs, and relay tokens (`M1-B`).
//!
//! Disjoint lane ownership: `M1-B` owns `crates/goat2-client-core/src/cloud_auth/**` and
//! `crates/goat2-client-ffi/src/cloud_auth_ffi.rs` (+ `cloud_auth_ffi/**`).

pub mod dpop;
mod nonce_cache;
pub mod session;
pub mod tokens;
pub mod types;
pub mod validator;

#[cfg(test)]
mod tests;

pub use dpop::{
    DpopHashProvider, DpopProofInput, DpopProofOutput, PureSha256, compute_access_token_hash,
    compute_jwk_thumbprint, mint_dpop_proof,
};
pub use nonce_cache::PreparedDpopMint;
pub use session::{CloudAuthSession, VaultOpKind, VaultOpLease};
pub use tokens::{RefreshStartOutcome, RefreshTicket, StoredCloudTokens, TokenVault};
pub use types::{
    ALLOWED_OAUTH_SCHEMES, CLOUD_META_SECRET_KEY, CLOUD_TOKENS_SECRET_KEY, CloudAuthConfig,
    CloudAuthError, CloudSessionMeta, CloudSessionState, DEFAULT_MAX_DPOP_NONCE_ORIGINS,
    DEFAULT_REFRESH_SKEW_MS, DEFAULT_VAULT_NAMESPACE, DPOP_JWT_ALG, DPOP_JWT_TYP, DpopProofRequest,
    MAX_DPOP_NONCE_BYTES, MAX_TOKEN_BYTES, OriginPolicy, P256_COORDINATE_BYTES,
};
pub use validator::{
    OAuthCallbackOutcome, base64url_decode_strict, base64url_encode, constant_time_eq,
    is_allowed_oauth_redirect_uri, normalize_dpop_htu, validate_account_id, validate_dpop_jti,
    validate_dpop_nonce, validate_dpop_public_jwk, validate_http_method, validate_oauth_callback,
    validate_origin, validate_token_material,
};
