//! BYOK API key auth-guard, official URL guard, and redacted request builders.

use std::collections::BTreeMap;
use std::fmt;

use url::Url;
use zeroize::Zeroizing;

use super::LiveVoiceDomainError;
use super::byok::{
    BYOK_PROVIDERS_PATH, BYOK_SETTINGS_PATH, BYOK_TTS_PATH, ByokDirectEndpointKind, ByokProvider,
    MAX_BYOK_API_KEY_LEN, MAX_BYOK_SETTINGS_ENTRIES, MAX_BYOK_TTS_TEXT_CHARS, MIN_BYOK_API_KEY_LEN,
    is_safe_model_id, is_safe_voice_id,
};
use super::protocol::{LiveVoiceHttpMethod, LiveVoiceHttpRequest, LiveVoiceSettingsPayload};

#[derive(Clone, PartialEq, Eq)]
pub struct ValidatedByokApiKey {
    provider: ByokProvider,
    secret: Zeroizing<String>,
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
    pub const fn provider(&self) -> ByokProvider {
        self.provider
    }

    pub fn expose(&self) -> &str {
        self.secret.as_str()
    }

    /// Builds the official provider authentication header with redacted `Debug`.
    pub fn auth_header(&self) -> ByokAuthHeader {
        let raw_value = if self.provider.uses_bearer_prefix() {
            format!("Bearer {}", self.secret.as_str())
        } else {
            self.secret.as_str().to_owned()
        };
        ByokAuthHeader {
            name: self.provider.auth_header_name(),
            value: Zeroizing::new(raw_value),
        }
    }
}

/// Official provider authentication header with zeroized secret value and redacted `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct ByokAuthHeader {
    name: &'static str,
    value: Zeroizing<String>,
}

impl fmt::Debug for ByokAuthHeader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ByokAuthHeader")
            .field("name", &self.name)
            .field("value", &"<redacted-auth-header>")
            .finish()
    }
}

impl ByokAuthHeader {
    pub const fn name(&self) -> &'static str {
        self.name
    }

    pub fn expose_value(&self) -> &str {
        self.value.as_str()
    }
}

/// Direct official provider request descriptor with redacted auth header.
#[derive(Clone)]
pub struct ByokDirectRequestSpec {
    pub provider: ByokProvider,
    pub endpoint_kind: ByokDirectEndpointKind,
    pub url: String,
    pub auth_header: ByokAuthHeader,
}

impl fmt::Debug for ByokDirectRequestSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ByokDirectRequestSpec")
            .field("provider", &self.provider)
            .field("endpoint_kind", &self.endpoint_kind)
            .field("url", &self.url)
            .field("auth_header", &self.auth_header)
            .finish()
    }
}

/// Pen HTTP request whose body may carry a write-only BYOK API key; `Debug` always redacts secrets.
#[derive(Clone)]
pub struct RedactedHttpRequest {
    pub method: LiveVoiceHttpMethod,
    pub path: String,
    pub headers: BTreeMap<String, String>,
    body: Option<Zeroizing<String>>,
    pub timeout_ms: i64,
    pub contains_secret: bool,
}

impl fmt::Debug for RedactedHttpRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let body_preview = match (&self.body, self.contains_secret) {
            (Some(_), true) => Some("<redacted-secret-body>"),
            (Some(b), false) => Some(b.as_str()),
            (None, _) => None,
        };
        f.debug_struct("RedactedHttpRequest")
            .field("method", &self.method)
            .field("path", &self.path)
            .field("headers", &self.headers)
            .field("body", &body_preview)
            .field("timeout_ms", &self.timeout_ms)
            .field("contains_secret", &self.contains_secret)
            .finish()
    }
}

impl RedactedHttpRequest {
    pub fn expose_body(&self) -> Option<&str> {
        self.body.as_deref().map(String::as_str)
    }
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

/// Validates that `raw_key` is strictly an explicit BYOK API key for `provider` and NOT
/// a consumer OAuth token, JWT, refresh token, session cookie, or header-injection payload.
///
/// Exact parity with `crates/goat2-host-speech/src/speech/realtime/auth_guard.rs`.
pub fn validate_byok_api_key(
    provider: ByokProvider,
    raw_key: &str,
) -> Result<ValidatedByokApiKey, LiveVoiceDomainError> {
    if raw_key.is_empty() {
        return Err(LiveVoiceDomainError::auth_rejected(
            "missing",
            "BYOK API key is missing",
        ));
    }
    if raw_key.len() > MAX_BYOK_API_KEY_LEN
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
            return Err(LiveVoiceDomainError::auth_rejected(
                "consumer_oauth_forbidden",
                "consumer OAuth tokens and session credentials cannot be proxied",
            ));
        }
        return Err(LiveVoiceDomainError::auth_rejected(
            "invalid_characters",
            "BYOK API key contains invalid characters or header injection bytes",
        ));
    }

    if looks_like_jwt(raw_key) {
        return Err(LiveVoiceDomainError::auth_rejected(
            "consumer_oauth_forbidden",
            "JWT consumer tokens cannot be proxied",
        ));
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
            return Err(LiveVoiceDomainError::auth_rejected(
                "consumer_oauth_forbidden",
                format!("consumer OAuth/session credential forbidden ({label})"),
            ));
        }
    }

    if provider != ByokProvider::Gemini && lower.starts_with("aq.") {
        return Err(LiveVoiceDomainError::auth_rejected(
            "consumer_oauth_forbidden",
            "google session/AI Studio prefix forbidden for non-Gemini provider",
        ));
    }

    if raw_key.len() < MIN_BYOK_API_KEY_LEN {
        return Err(LiveVoiceDomainError::auth_rejected(
            "invalid_provider_format",
            "BYOK API key is shorter than minimum provider length",
        ));
    }

    let is_token_char = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_');
    let matches_provider = match provider {
        ByokProvider::Openai => raw_key.starts_with("sk-") && raw_key.bytes().all(is_token_char),
        ByokProvider::Elevenlabs => {
            let modern = raw_key.starts_with("sk_")
                && raw_key.len() >= 24
                && raw_key.bytes().all(is_token_char);
            let legacy_hex = raw_key.len() == 32 && raw_key.bytes().all(|b| b.is_ascii_hexdigit());
            modern || legacy_hex
        }
        ByokProvider::Gemini => raw_key
            .strip_prefix("AIza")
            .or_else(|| raw_key.strip_prefix("AQ."))
            .is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(is_token_char)),
        ByokProvider::Xai => raw_key.starts_with("xai-") && raw_key.bytes().all(is_token_char),
    };

    if !matches_provider {
        return Err(LiveVoiceDomainError::auth_rejected(
            "invalid_provider_format",
            format!(
                "BYOK API key does not match the expected {} API key format",
                provider.label()
            ),
        ));
    }

    Ok(ValidatedByokApiKey {
        provider,
        secret: Zeroizing::new(raw_key.to_owned()),
    })
}

/// Strictly validates that `raw_url` targets `provider`'s pinned official HTTPS/WSS host only.
/// Rejects HTTP/WS downgrade, non-allowlisted hosts, subdomains, IP literals, userinfo,
/// custom ports, path traversal, control bytes, and query-string API key leaks.
pub fn validate_official_provider_url(
    provider: ByokProvider,
    raw_url: &str,
) -> Result<Url, LiveVoiceDomainError> {
    if raw_url.is_empty()
        || raw_url.len() > 2048
        || raw_url
            .bytes()
            .any(|b| b <= 0x20 || b == 0x7f || b == b'\\')
    {
        return Err(LiveVoiceDomainError::invalid_input(
            "url",
            "provider URL contains empty, oversized, or disallowed control/whitespace characters",
        ));
    }
    let raw_without_query = raw_url.split(['?', '#']).next().unwrap_or(raw_url);
    let raw_lower = raw_without_query.to_ascii_lowercase();
    if raw_without_query.contains("/../")
        || raw_without_query.ends_with("/..")
        || raw_without_query.contains("/./")
        || raw_without_query.ends_with("/.")
        || raw_lower.contains("%2e")
        || raw_lower.contains("%2f")
        || raw_lower.contains("%5c")
    {
        return Err(LiveVoiceDomainError::invalid_input(
            "url",
            "provider URL path must not contain dot traversal or encoded slash segments",
        ));
    }
    let parsed = Url::parse(raw_url).map_err(|_| {
        LiveVoiceDomainError::invalid_input("url", "provider URL is not a valid absolute URL")
    })?;
    if !matches!(parsed.scheme(), "https" | "wss") {
        return Err(LiveVoiceDomainError::invalid_input(
            "url",
            "provider URL must use https or wss",
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(LiveVoiceDomainError::invalid_input(
            "url",
            "provider URL must not include embedded credentials",
        ));
    }
    if parsed.port().is_some() {
        return Err(LiveVoiceDomainError::invalid_input(
            "url",
            "provider URL must use the default TLS port only",
        ));
    }
    let expected_host = provider.official_host();
    match parsed.host_str() {
        Some(host) if host.eq_ignore_ascii_case(expected_host) => {}
        _ => {
            return Err(LiveVoiceDomainError::invalid_input(
                "url",
                format!("provider URL host must be strictly `{expected_host}`"),
            ));
        }
    }
    if parsed
        .path_segments()
        .is_some_and(|mut segs| segs.any(|s| s == ".." || s == "."))
    {
        return Err(LiveVoiceDomainError::invalid_input(
            "url",
            "provider URL path must not contain dot traversal segments",
        ));
    }
    if parsed.fragment().is_some() {
        return Err(LiveVoiceDomainError::invalid_input(
            "url",
            "provider URL must not contain a fragment",
        ));
    }
    if parsed.query_pairs().any(|(k, _)| {
        matches!(
            k.to_ascii_lowercase().as_str(),
            "key"
                | "api_key"
                | "api-key"
                | "apikey"
                | "xi-api-key"
                | "x-goog-api-key"
                | "secret"
                | "token"
                | "access_token"
                | "auth"
                | "authorization"
        )
    }) {
        return Err(LiveVoiceDomainError::auth_rejected(
            "secret_in_query_forbidden",
            "API keys and tokens must never be passed in URL query parameters",
        ));
    }
    Ok(parsed)
}

/// Builds a pinned official direct provider request descriptor with redacted auth header.
pub fn build_direct_provider_auth_spec(
    provider: ByokProvider,
    endpoint_kind: ByokDirectEndpointKind,
    raw_api_key: &str,
    voice_override: Option<&str>,
    model_override: Option<&str>,
) -> Result<ByokDirectRequestSpec, LiveVoiceDomainError> {
    let validated_key = validate_byok_api_key(provider, raw_api_key)?;
    let url = provider.direct_endpoint_url(endpoint_kind, voice_override, model_override)?;
    let auth_header = validated_key.auth_header();
    Ok(ByokDirectRequestSpec {
        provider,
        endpoint_kind,
        url,
        auth_header,
    })
}

/// Builds `GET /api/speech/live/providers` for paired-host Pen HTTP.
pub fn build_byok_providers_request() -> LiveVoiceHttpRequest {
    let mut headers = BTreeMap::new();
    headers.insert("Accept".to_owned(), "application/json".to_owned());
    LiveVoiceHttpRequest {
        method: LiveVoiceHttpMethod::Get,
        path: BYOK_PROVIDERS_PATH.to_owned(),
        headers,
        body_json: None,
        timeout_ms: 10_000,
    }
}

/// Validates and normalizes `PUT /api/speech/live/settings` matching host `byok_http.rs`.
pub fn build_byok_settings_put_request(
    settings: &LiveVoiceSettingsPayload,
) -> Result<LiveVoiceHttpRequest, LiveVoiceDomainError> {
    if settings.voices.len() > MAX_BYOK_SETTINGS_ENTRIES
        || settings.models.len() > MAX_BYOK_SETTINGS_ENTRIES
    {
        return Err(LiveVoiceDomainError::invalid_input(
            "settings",
            "too many provider voice or model entries",
        ));
    }
    let mut voices = BTreeMap::new();
    for (raw_provider, voice_id) in &settings.voices {
        let Some(provider) = ByokProvider::parse_slug(raw_provider) else {
            return Err(LiveVoiceDomainError::invalid_input(
                "voices",
                format!("unknown BYOK provider `{raw_provider}`"),
            ));
        };
        let trimmed = voice_id.trim();
        if !trimmed.is_empty() {
            if !is_safe_voice_id(trimmed) {
                return Err(LiveVoiceDomainError::invalid_input(
                    "voices",
                    "invalid voice identifier",
                ));
            }
            voices.insert(provider.slug().to_owned(), trimmed.to_owned());
        }
    }
    let mut models = BTreeMap::new();
    for (raw_provider, model_id) in &settings.models {
        let Some(provider) = ByokProvider::parse_slug(raw_provider) else {
            return Err(LiveVoiceDomainError::invalid_input(
                "models",
                format!("unknown BYOK provider `{raw_provider}`"),
            ));
        };
        let trimmed = model_id.trim();
        if !trimmed.is_empty() {
            if !is_safe_model_id(trimmed) {
                return Err(LiveVoiceDomainError::invalid_input(
                    "models",
                    "invalid model identifier",
                ));
            }
            models.insert(provider.slug().to_owned(), trimmed.to_owned());
        }
    }
    let normalized = LiveVoiceSettingsPayload {
        hearing_provider: settings.hearing_provider,
        speaking_provider: settings.speaking_provider,
        voices,
        models,
    };
    let body_json = serde_json::to_string(&normalized).map_err(|_| {
        LiveVoiceDomainError::protocol_error("serialize_failed", "failed to encode settings")
    })?;
    let mut headers = BTreeMap::new();
    headers.insert("Content-Type".to_owned(), "application/json".to_owned());
    headers.insert("Accept".to_owned(), "application/json".to_owned());
    Ok(LiveVoiceHttpRequest {
        method: LiveVoiceHttpMethod::Put,
        path: BYOK_SETTINGS_PATH.to_owned(),
        headers,
        body_json: Some(body_json),
        timeout_ms: 15_000,
    })
}

/// Validates the key and builds write-only `PUT /api/speech/live/providers/{provider}/key`.
/// The returned `RedactedHttpRequest` redacts its body in `Debug` and zeroizes on drop.
pub fn build_byok_key_put_request(
    provider: ByokProvider,
    raw_api_key: &str,
) -> Result<RedactedHttpRequest, LiveVoiceDomainError> {
    let validated = validate_byok_api_key(provider, raw_api_key)?;
    let body = serde_json::to_string(&serde_json::json!({ "apiKey": validated.expose() }))
        .map_err(|_| {
            LiveVoiceDomainError::protocol_error("serialize_failed", "failed to encode key body")
        })?;
    let mut headers = BTreeMap::new();
    headers.insert("Content-Type".to_owned(), "application/json".to_owned());
    headers.insert("Accept".to_owned(), "application/json".to_owned());
    Ok(RedactedHttpRequest {
        method: LiveVoiceHttpMethod::Put,
        path: format!("{BYOK_PROVIDERS_PATH}/{}/key", provider.slug()),
        headers,
        body: Some(Zeroizing::new(body)),
        timeout_ms: 15_000,
        contains_secret: true,
    })
}

/// Builds `DELETE /api/speech/live/providers/{provider}/key`.
pub fn build_byok_key_delete_request(provider: ByokProvider) -> LiveVoiceHttpRequest {
    let mut headers = BTreeMap::new();
    headers.insert("Accept".to_owned(), "application/json".to_owned());
    LiveVoiceHttpRequest {
        method: LiveVoiceHttpMethod::Delete,
        path: format!("{BYOK_PROVIDERS_PATH}/{}/key", provider.slug()),
        headers,
        body_json: None,
        timeout_ms: 15_000,
    }
}

/// Builds `GET /api/speech/live/providers/{provider}/voices`.
pub fn build_byok_voices_request(provider: ByokProvider) -> LiveVoiceHttpRequest {
    let mut headers = BTreeMap::new();
    headers.insert("Accept".to_owned(), "application/json".to_owned());
    LiveVoiceHttpRequest {
        method: LiveVoiceHttpMethod::Get,
        path: format!("{BYOK_PROVIDERS_PATH}/{}/voices", provider.slug()),
        headers,
        body_json: None,
        timeout_ms: 10_000,
    }
}

/// Validates and builds `POST /api/speech/live/tts` for modular BYOK speech synthesis.
pub fn build_byok_tts_request(
    text: &str,
    provider: Option<ByokProvider>,
    voice: Option<&str>,
    model: Option<&str>,
) -> Result<LiveVoiceHttpRequest, LiveVoiceDomainError> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_BYOK_TTS_TEXT_CHARS {
        return Err(LiveVoiceDomainError::invalid_input(
            "text",
            format!("TTS text must be 1..={MAX_BYOK_TTS_TEXT_CHARS} characters"),
        ));
    }
    let clean_voice = match voice.map(str::trim).filter(|v| !v.is_empty()) {
        Some(v) if is_safe_voice_id(v) => Some(v),
        Some(_) => {
            return Err(LiveVoiceDomainError::invalid_input(
                "voice",
                "invalid voice identifier",
            ));
        }
        None => None,
    };
    let clean_model = match model.map(str::trim).filter(|m| !m.is_empty()) {
        Some(m) if is_safe_model_id(m) => Some(m),
        Some(_) => {
            return Err(LiveVoiceDomainError::invalid_input(
                "model",
                "invalid model identifier",
            ));
        }
        None => None,
    };

    let mut payload = serde_json::Map::new();
    payload.insert(
        "text".to_owned(),
        serde_json::Value::String(trimmed.to_owned()),
    );
    if let Some(p) = provider {
        payload.insert(
            "provider".to_owned(),
            serde_json::Value::String(p.slug().to_owned()),
        );
    }
    if let Some(v) = clean_voice {
        payload.insert("voice".to_owned(), serde_json::Value::String(v.to_owned()));
    }
    if let Some(m) = clean_model {
        payload.insert("model".to_owned(), serde_json::Value::String(m.to_owned()));
    }
    let body_json = serde_json::to_string(&serde_json::Value::Object(payload)).map_err(|_| {
        LiveVoiceDomainError::protocol_error("serialize_failed", "failed to encode TTS request")
    })?;
    let mut headers = BTreeMap::new();
    headers.insert("Content-Type".to_owned(), "application/json".to_owned());
    headers.insert("Accept".to_owned(), "audio/mpeg, audio/wav".to_owned());
    Ok(LiveVoiceHttpRequest {
        method: LiveVoiceHttpMethod::Post,
        path: BYOK_TTS_PATH.to_owned(),
        headers,
        body_json: Some(body_json),
        timeout_ms: 25_000,
    })
}
