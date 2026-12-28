//! A webhook endpoint's declared URL secret: the second path segment of /v1/hooks/{id}/{secret}.
//!
//! The value lives in the file secret store, never in SQLite, and is registered as a live secret for as long as a copy
//! is in memory, so every redaction call in the process removes it.

use std::fmt;
use std::sync::Arc;

use goat2_contracts::public_webhook::is_valid_url_secret;
use goat2_secret_redaction::live::{LiveSecretGroup, register_live_secret_variants};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq as _;

use super::{UNKNOWN_HOOK_TOKEN, WebhookGatewayError, WebhookSecret};

#[derive(Clone)]
pub struct WebhookUrlSecret {
    value: WebhookSecret,
    _live: Arc<Option<LiveSecretGroup>>,
}

impl WebhookUrlSecret {
    /// 16 to 128 unreserved ASCII characters, as the relay edge routes them.
    pub fn new(raw: &str) -> Result<Self, WebhookGatewayError> {
        if !is_valid_url_secret(raw) {
            return Err(WebhookGatewayError::InvalidConfig(
                "url secret must be 16 to 128 letters, digits or -._~",
            ));
        }
        Ok(Self {
            value: WebhookSecret::new(raw.as_bytes().to_vec())?,
            _live: Arc::new(register_live_secret_variants(raw)),
        })
    }

    pub fn as_bytes(&self) -> &[u8] {
        self.value.as_bytes()
    }

    /// The value as text (it is ASCII by construction).
    pub fn expose(&self) -> &str {
        std::str::from_utf8(self.value.as_bytes()).unwrap_or_default()
    }

    /// Whether the sender's path segment is this secret, in constant time. A missing one never matches.
    pub fn matches(&self, sent: Option<&str>) -> bool {
        same(sent.unwrap_or_default().as_bytes(), self.as_bytes())
    }
}

impl fmt::Debug for WebhookUrlSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("WebhookUrlSecret(<redacted>)")
    }
}

/// The comparison an address without a declared secret costs, so its 404 takes the work of a wrong secret.
pub(super) fn compare_with_unknown(sent: Option<&str>) {
    std::hint::black_box(same(
        sent.unwrap_or_default().as_bytes(),
        UNKNOWN_HOOK_TOKEN.as_bytes(),
    ));
}

/// Digests have one length, so neither length nor content shows in the timing.
pub(super) fn same(a: &[u8], b: &[u8]) -> bool {
    Sha256::digest(a).ct_eq(&Sha256::digest(b)).into()
}
