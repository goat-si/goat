//! Strict authentication boundary for Unified Realtime & Modular Live Voice.
//!
//! HARD INVARIANT: GOAT NEVER proxies consumer OAuth tokens or consumer session
//! cookies. BYOS sessions delegate exclusively to official `codex app-server`
//! JSON-RPC; BYOK sessions accept only explicit, positively validated provider
//! API keys (`OPENAI_API_KEY`, `ELEVENLABS_API_KEY`, `GEMINI_API_KEY`, `XAI_API_KEY`).

use std::fmt;

use goat2_contracts::LiveVoiceByokProvider;
use reqwest::header::{AUTHORIZATION, HeaderName, HeaderValue};

/// Structural invariant: consumer OAuth token proxying is permanently forbidden.
pub const CONSUMER_OAUTH_PROXYING_ALLOWED: bool = false;

/// Minimum plausible length for an explicit provider API key.
const MIN_API_KEY_LEN: usize = 20;
/// Upper bound on API key length to prevent header abuse.
const MAX_API_KEY_LEN: usize = 512;

/// Validated, redacted explicit BYOK API key.
#[derive(Clone, PartialEq, Eq)]
pub struct ValidatedByokApiKey {
    provider: LiveVoiceByokProvider,
    secret: String,
}

impl fmt::Debug for ValidatedByokApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ValidatedByokApiKey")
            .field("provider", &self.provider)
            .field("secret", &"<redacted-api-key>")
            .finish()
    }
}

impl ValidatedByokApiKey {
    pub fn provider(&self) -> LiveVoiceByokProvider {
        self.provider
    }

    pub fn expose(&self) -> &str {
        &self.secret
    }
}

/// Reason an API key or auth credential was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AuthGuardError {
    #[error("BYOK API key is missing")]
    Missing,
    #[error("consumer OAuth tokens and session credentials cannot be proxied ({0})")]
    ConsumerOAuthForbidden(&'static str),
    #[error("BYOK API key contains invalid characters or header injection bytes")]
    InvalidCharacters,
    #[error("BYOK API key does not match the expected provider API key format")]
    InvalidProviderFormat,
}

fn looks_like_jwt(value: &str) -> bool {
    if value.starts_with("eyJ") {
        return true;
    }
    let mut parts = value.split('.');
    let Some(first) = parts.next() else {
        return false;
    };
    let Some(second) = parts.next() else {
        return false;
    };
    let Some(third) = parts.next() else {
        return false;
    };
    parts.next().is_none()
        && first.len() >= 10
        && second.len() >= 10
        && third.len() >= 10
        && first.starts_with("ey")
}

/// Validates that `raw_key` is strictly an explicit provider API key and NOT a
/// consumer OAuth token, JWT, refresh token, or session cookie.
pub fn validate_byok_api_key(
    provider: LiveVoiceByokProvider,
    raw_key: &str,
) -> Result<ValidatedByokApiKey, AuthGuardError> {
    if raw_key.is_empty() {
        return Err(AuthGuardError::Missing);
    }
    // Reject any whitespace, CR/LF, or non-printable ASCII before checking prefixes so
    // header injection or padded `Bearer ...` strings always fail closed.
    if raw_key.len() > MAX_API_KEY_LEN
        || !raw_key
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b';' | b'=' | b':' | b'"' | b'\''))
    {
        let lower = raw_key.to_ascii_lowercase();
        if lower.contains("bearer ")
            || lower.contains("session")
            || lower.contains("oauth")
            || lower.contains("cookie")
        {
            return Err(AuthGuardError::ConsumerOAuthForbidden(
                "bearer/session/cookie credential",
            ));
        }
        return Err(AuthGuardError::InvalidCharacters);
    }

    // Explicit consumer OAuth / session token deny-list.
    if looks_like_jwt(raw_key) {
        return Err(AuthGuardError::ConsumerOAuthForbidden("jwt_token"));
    }
    let lower = raw_key.to_ascii_lowercase();
    for (prefix, label) in [
        ("sess-", "consumer_session_token"),
        ("rt_", "oauth_refresh_token"),
        ("1//", "google_oauth_refresh_token"),
        ("ya29.", "google_oauth_access_token"),
        ("oauth", "oauth_token"),
        ("at_", "oauth_access_token"),
    ] {
        if lower.starts_with(prefix) {
            return Err(AuthGuardError::ConsumerOAuthForbidden(label));
        }
    }
    // `AQ.` is a valid Google AI Studio API key prefix for Gemini, but forbidden for other providers.
    if provider != LiveVoiceByokProvider::Gemini && lower.starts_with("aq.") {
        return Err(AuthGuardError::ConsumerOAuthForbidden(
            "google_session_token",
        ));
    }

    if raw_key.len() < MIN_API_KEY_LEN {
        return Err(AuthGuardError::InvalidProviderFormat);
    }

    let is_token_char = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_');
    // Strict positive per-provider API key validation.
    let matches_provider = match provider {
        LiveVoiceByokProvider::Openai => {
            raw_key.starts_with("sk-") && raw_key.bytes().all(is_token_char)
        }
        LiveVoiceByokProvider::Elevenlabs => {
            let modern = raw_key.starts_with("sk_")
                && raw_key.len() >= 24
                && raw_key.bytes().all(is_token_char);
            let legacy_hex = raw_key.len() == 32 && raw_key.bytes().all(|b| b.is_ascii_hexdigit());
            modern || legacy_hex
        }
        LiveVoiceByokProvider::Gemini => raw_key
            .strip_prefix("AIza")
            .or_else(|| raw_key.strip_prefix("AQ."))
            .is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(is_token_char)),
        LiveVoiceByokProvider::Xai => {
            raw_key.starts_with("xai-") && raw_key.bytes().all(is_token_char)
        }
    };
    if !matches_provider {
        return Err(AuthGuardError::InvalidProviderFormat);
    }

    Ok(ValidatedByokApiKey {
        provider,
        secret: raw_key.to_owned(),
    })
}

/// Builds the official provider authentication header marked `sensitive` so tracing/debug never logs it.
pub fn auth_header_for_key(
    key: &ValidatedByokApiKey,
) -> Result<(HeaderName, HeaderValue), AuthGuardError> {
    let (name, raw) = match key.provider() {
        LiveVoiceByokProvider::Openai | LiveVoiceByokProvider::Xai => {
            (AUTHORIZATION, format!("Bearer {}", key.expose()))
        }
        LiveVoiceByokProvider::Elevenlabs => (
            HeaderName::from_static("xi-api-key"),
            key.expose().to_owned(),
        ),
        LiveVoiceByokProvider::Gemini => (
            HeaderName::from_static("x-goog-api-key"),
            key.expose().to_owned(),
        ),
    };
    let mut value = HeaderValue::from_str(&raw).map_err(|_| AuthGuardError::InvalidCharacters)?;
    value.set_sensitive(true);
    Ok((name, value))
}

/// Reads an explicit BYOK API key from the host environment. Never reads consumer OAuth stores (`auth.json`, Keychain OAuth).
pub fn resolve_byok_api_key_from_env(
    provider: LiveVoiceByokProvider,
) -> Result<ValidatedByokApiKey, AuthGuardError> {
    let raw = match provider {
        LiveVoiceByokProvider::Openai => std::env::var("OPENAI_API_KEY"),
        LiveVoiceByokProvider::Elevenlabs => std::env::var("ELEVENLABS_API_KEY"),
        LiveVoiceByokProvider::Gemini => std::env::var("GEMINI_API_KEY"),
        LiveVoiceByokProvider::Xai => {
            std::env::var("XAI_API_KEY").or_else(|_| std::env::var("GROK_API_KEY"))
        }
    }
    .map_err(|_| AuthGuardError::Missing)?;
    validate_byok_api_key(provider, raw.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_valid_explicit_byok_api_keys_for_all_four_providers_and_redacts_debug() {
        let cases = [
            (
                LiveVoiceByokProvider::Openai,
                "sk-proj-1234567890abcdefghij",
                "authorization",
                "Bearer sk-proj-1234567890abcdefghij",
            ),
            (
                LiveVoiceByokProvider::Elevenlabs,
                "sk_1234567890abcdef1234567890abcdef",
                "xi-api-key",
                "sk_1234567890abcdef1234567890abcdef",
            ),
            (
                LiveVoiceByokProvider::Elevenlabs,
                "0123456789abcdef0123456789abcdef",
                "xi-api-key",
                "0123456789abcdef0123456789abcdef",
            ),
            (
                LiveVoiceByokProvider::Gemini,
                "AIzaSyD-1234567890abcdefghijklm",
                "x-goog-api-key",
                "AIzaSyD-1234567890abcdefghijklm",
            ),
            (
                LiveVoiceByokProvider::Gemini,
                "AQ.Abcdef1234567890abcdefghijklm",
                "x-goog-api-key",
                "AQ.Abcdef1234567890abcdefghijklm",
            ),
            (
                LiveVoiceByokProvider::Xai,
                "xai-1234567890abcdefghij1234567890",
                "authorization",
                "Bearer xai-1234567890abcdefghij1234567890",
            ),
        ];
        for (provider, sample, expected_header, expected_value) in cases {
            let key = validate_byok_api_key(provider, sample).expect("valid key");
            assert_eq!(key.provider(), provider);
            let debug = format!("{key:?}");
            assert!(!debug.contains(sample));
            assert!(debug.contains("<redacted-api-key>"));
            let (name, val) = auth_header_for_key(&key).expect("auth header");
            assert_eq!(name.as_str(), expected_header);
            assert!(val.is_sensitive());
            assert_eq!(val.to_str().expect("header str"), expected_value);
            assert!(!format!("{val:?}").contains(sample));
        }
    }

    #[test]
    fn rejects_consumer_oauth_tokens_and_session_credentials() {
        let forbidden_samples = [
            "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.signaturevalue12345",
            "sess-abcdef1234567890abcdef123456",
            "ya29.a0AfH6SMC1234567890abcdefghijk",
            "1//04abcdef1234567890abcdefghijklm",
            "rt_abcdef1234567890abcdefghijklm",
            "AQ.Abcdef1234567890abcdefghijklm",
            "Bearer sk-proj-1234567890abcdefghij",
            "__Secure-next-auth.session-token=abc",
        ];
        for sample in forbidden_samples {
            let err = validate_byok_api_key(LiveVoiceByokProvider::Openai, sample)
                .expect_err("must reject consumer OAuth token");
            assert!(
                matches!(err, AuthGuardError::ConsumerOAuthForbidden(_)),
                "expected ConsumerOAuthForbidden for {sample}, got {err:?}"
            );
        }
    }

    #[test]
    fn rejects_header_injection_and_cross_provider_keys() {
        assert!(matches!(
            validate_byok_api_key(
                LiveVoiceByokProvider::Openai,
                "sk-proj-1234567890\r\nX-Evil: 1"
            ),
            Err(AuthGuardError::InvalidCharacters)
        ));
        assert!(matches!(
            validate_byok_api_key(
                LiveVoiceByokProvider::Openai,
                "AIzaSyD-1234567890abcdefghijklm"
            ),
            Err(AuthGuardError::InvalidProviderFormat)
        ));
        assert!(matches!(
            validate_byok_api_key(
                LiveVoiceByokProvider::Elevenlabs,
                "sk-proj-1234567890abcdefghij"
            ),
            Err(AuthGuardError::InvalidProviderFormat)
        ));
        assert!(matches!(
            validate_byok_api_key(
                LiveVoiceByokProvider::Xai,
                "sk_1234567890abcdef1234567890abcdef"
            ),
            Err(AuthGuardError::InvalidProviderFormat)
        ));
        assert!(matches!(
            validate_byok_api_key(
                LiveVoiceByokProvider::Gemini,
                "xai-1234567890abcdefghij1234567890"
            ),
            Err(AuthGuardError::InvalidProviderFormat)
        ));
    }
}
