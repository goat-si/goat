//! Bounded per-origin `DPoP-Nonce` cache and session-bound DPoP mint planning (`M1-B`).

use crate::cloud_auth::dpop::{DpopHashProvider, DpopProofInput, DpopProofOutput, mint_dpop_proof};
use crate::cloud_auth::session::CloudAuthSession;
use crate::cloud_auth::types::{CloudAuthError, DpopProofRequest};
use crate::cloud_auth::validator::{normalize_dpop_htu, validate_dpop_nonce};
use crate::contracts::{CoreContractError, DpopSigner};

/// Prepared DPoP minting plan plus the session generation that must still match after signing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedDpopMint {
    pub input: DpopProofInput,
    pub expected_generation: u64,
    pub bound_to_session: bool,
}

impl CloudAuthSession {
    /// Cache a server-supplied `DPoP-Nonce` for the origin of `target_url` (for `use_dpop_nonce` retry).
    pub fn record_dpop_nonce(
        &mut self,
        target_url: &str,
        nonce: &str,
    ) -> Result<String, CloudAuthError> {
        let (_htu, origin) = normalize_dpop_htu(target_url, self.config.origin_policy)?;
        validate_dpop_nonce(nonce)?;

        if !self.dpop_nonces.contains_key(&origin) {
            while self.dpop_nonces.len() >= self.config.max_dpop_nonce_origins {
                if let Some(evicted) = self.dpop_nonce_order.pop_front() {
                    self.dpop_nonces.remove(&evicted);
                } else {
                    break;
                }
            }
            self.dpop_nonce_order.push_back(origin.clone());
        }
        self.dpop_nonces.insert(origin.clone(), nonce.to_owned());
        Ok(origin)
    }

    /// Look up any cached `DPoP-Nonce` for the origin of `target_url`.
    pub fn cached_dpop_nonce(&self, target_url: &str) -> Result<Option<String>, CloudAuthError> {
        let (_htu, origin) = normalize_dpop_htu(target_url, self.config.origin_policy)?;
        Ok(self.dpop_nonces.get(&origin).cloned())
    }

    /// Prepare a deterministic [`PreparedDpopMint`] carrying the bound session generation and
    /// expected JWK thumbprint (when `bind_access_token == true`).
    pub fn prepare_dpop_mint(
        &self,
        request: DpopProofRequest,
        jti: String,
        issued_at_secs: u64,
        bind_access_token: bool,
    ) -> Result<PreparedDpopMint, CloudAuthError> {
        let (access_token, expected_jwk_thumbprint) = if bind_access_token {
            let tok = self.tokens.as_ref().ok_or(CloudAuthError::SignedOut)?;
            (Some(tok.access_token.clone()), tok.dpop_thumbprint.clone())
        } else {
            (None, None)
        };

        let resolved_nonce = match request.nonce {
            Some(explicit) => Some(explicit),
            None => self.cached_dpop_nonce(&request.target_url)?,
        };

        Ok(PreparedDpopMint {
            input: DpopProofInput {
                request: DpopProofRequest {
                    http_method: request.http_method,
                    target_url: request.target_url,
                    nonce: resolved_nonce,
                },
                jti,
                issued_at_secs,
                access_token,
                expected_jwk_thumbprint,
            },
            expected_generation: self.session_generation,
            bound_to_session: bind_access_token,
        })
    }

    /// Verify after an unlocked signer callback that a session-bound proof was not invalidated by a
    /// concurrent sign-out, revocation, account switch, or credential rotation.
    pub fn verify_dpop_mint_fresh(&self, plan: &PreparedDpopMint) -> Result<(), CloudAuthError> {
        if plan.bound_to_session
            && (self.session_generation != plan.expected_generation || self.tokens.is_none())
        {
            return Err(CloudAuthError::Contract(CoreContractError::Conflict {
                reason: "session credentials changed while minting bound DPoP proof".into(),
            }));
        }
        Ok(())
    }

    /// Mint an RFC 9449 DPoP proof JWT bound to `request` (and optionally the active access token).
    pub fn mint_dpop_proof(
        &self,
        request: DpopProofRequest,
        jti: String,
        issued_at_secs: u64,
        bind_access_token: bool,
        signer: &dyn DpopSigner,
        hasher: &dyn DpopHashProvider,
    ) -> Result<DpopProofOutput, CloudAuthError> {
        let plan = self.prepare_dpop_mint(request, jti, issued_at_secs, bind_access_token)?;
        let out = mint_dpop_proof(&plan.input, self.config.origin_policy, signer, hasher)?;
        self.verify_dpop_mint_fresh(&plan)?;
        Ok(out)
    }
}
