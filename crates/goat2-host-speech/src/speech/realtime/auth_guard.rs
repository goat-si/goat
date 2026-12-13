//! Strict authentication boundary for Unified Realtime Live Voice.
//!
//! HARD INVARIANT: GOAT NEVER proxies consumer OAuth tokens or consumer session
//! cookies. BYOS sessions delegate exclusively to official `codex app-server`
//! JSON-RPC; BYOK sessions accept only explicit, positively validated provider
//! API keys (`OPENAI_API_KEY` / `GEMINI_API_KEY`).

use std::fmt;

use goat2_contracts::LiveVoiceByokProvider;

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
        ("aq.", "google_session_token"),
        ("oauth", "oauth_token"),
        ("at_", "oauth_access_token"),
    ] {
        if lower.starts_with(prefix) {
            return Err(AuthGuardError::ConsumerOAuthForbidden(label));
        }
    }

    if raw_key.len() < MIN_API_KEY_LEN {
        return Err(AuthGuardError::InvalidProviderFormat);
    }

    // Strict positive per-provider API key validation.
    let matches_provider = match provider {
        LiveVoiceByokProvider::Openai => {
            raw_key.starts_with("sk-")
                && raw_key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        }
        LiveVoiceByokProvider::Gemini => {
            raw_key.starts_with("AIza")
                && raw_key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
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

/// Reads an explicit BYOK API key from the host environment (`OPENAI_API_KEY` or
/// `GEMINI_API_KEY`). Never reads consumer OAuth stores (`auth.json`, Keychain OAuth).
pub fn resolve_byok_api_key_from_env(
    provider: LiveVoiceByokProvider,
) -> Result<ValidatedByokApiKey, AuthGuardError> {
    let env_name = match provider {
        LiveVoiceByokProvider::Openai => "OPENAI_API_KEY",
        LiveVoiceByokProvider::Gemini => "GEMINI_API_KEY",
    };
    let raw = std::env::var(env_name).map_err(|_| AuthGuardError::Missing)?;
    validate_byok_api_key(provider, &raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_valid_explicit_byok_api_keys_and_redacts_debug() {
        let openai = validate_byok_api_key(
            LiveVoiceByokProvider::Openai,
            "sk-proj-1234567890abcdefghij",
        )
        .expect("valid openai key");
        assert_eq!(openai.provider(), LiveVoiceByokProvider::Openai);
        let debug = format!("{openai:?}");
        assert!(!debug.contains("1234567890"));
        assert!(debug.contains("<redacted-api-key>"));

        let gemini = validate_byok_api_key(
            LiveVoiceByokProvider::Gemini,
            "AIzaSyD-1234567890abcdefghijklm",
        )
        .expect("valid gemini key");
        assert_eq!(gemini.provider(), LiveVoiceByokProvider::Gemini);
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
            for provider in [LiveVoiceByokProvider::Openai, LiveVoiceByokProvider::Gemini] {
                let err = validate_byok_api_key(provider, sample)
                    .expect_err("must reject consumer OAuth token");
                assert!(
                    matches!(err, AuthGuardError::ConsumerOAuthForbidden(_)),
                    "expected ConsumerOAuthForbidden for {sample}, got {err:?}"
                );
            }
        }
    }

    #[test]
    fn rejects_header_injection_and_wrong_provider_prefix() {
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
                LiveVoiceByokProvider::Gemini,
                "sk-proj-1234567890abcdefghij"
            ),
            Err(AuthGuardError::InvalidProviderFormat)
        ));
    }
}
