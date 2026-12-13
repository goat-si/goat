//! Official BYOK vendor REST adapters (OpenAI, Google GenAI / Vertex AI, xAI).
//!
//! Security boundary:
//! - Production endpoints are strictly hardcoded to official vendor HTTPS origins.
//! - Custom `base_url` overrides are only set via internal `ProviderEndpoints` (used by offline
//!   mock HTTP tests), never exposed to MCP or HTTP callers.
//! - Credentials are read strictly as `SecretPlaintext` and injected only into vendor auth headers
//!   using a `Policy::none()` HTTP client so redirects can never leak headers.

pub mod google;
pub mod openai;
pub mod xai;

use std::time::Duration;

use goat2_contracts::SecretPlaintext;

use crate::download::DownloadPolicy;
use crate::error::MediaGenError;

/// Official vendor API base URLs (production defaults).
#[derive(Debug, Clone)]
pub struct ProviderEndpoints {
    pub openai_base: String,
    pub google_base: String,
    pub vertex_base_template: String,
    #[cfg(test)]
    pub allow_non_google_vertex_host: bool,
    pub xai_base: String,
    pub download_policy: DownloadPolicy,
    pub poll_interval: Duration,
    pub poll_timeout: Duration,
}

impl Default for ProviderEndpoints {
    fn default() -> Self {
        Self {
            openai_base: "https://api.openai.com".to_owned(),
            google_base: "https://generativelanguage.googleapis.com".to_owned(),
            vertex_base_template: "https://{location}-aiplatform.googleapis.com".to_owned(),
            #[cfg(test)]
            allow_non_google_vertex_host: false,
            xai_base: "https://api.x.ai".to_owned(),
            download_policy: DownloadPolicy::strict(),
            poll_interval: Duration::from_secs(3),
            poll_timeout: Duration::from_secs(600),
        }
    }
}

/// Raw binary output produced by a vendor adapter before blob persistence.
#[derive(Debug, Clone)]
pub struct ProviderMediaOutput {
    pub bytes: Vec<u8>,
    pub mime_hint: String,
    pub revised_prompt: Option<String>,
    pub duration_ms: Option<u32>,
    pub has_audio: Option<bool>,
}

/// Build an API HTTP client that never auto-follows redirects (prevents auth header leakage).
pub(crate) fn api_http_client(timeout: Duration) -> Result<reqwest::Client, MediaGenError> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(timeout)
        .build()
        .map_err(|e| MediaGenError::Storage(format!("Failed to build HTTP client: {e}")))
}

/// Map common HTTP error status + body snippets into normalized [MediaGenError] without leaking keys.
pub(crate) fn classify_http_error(
    provider: &str,
    status: reqwest::StatusCode,
    body: &str,
) -> MediaGenError {
    let lower = body.to_ascii_lowercase();
    let safe_body = goat2_secret_redaction::redact_text(body);
    let snippet: String = safe_body.chars().take(280).collect();
    if status.as_u16() == 401 || status.as_u16() == 403 {
        return MediaGenError::AuthMissing(format!(
            "{provider} rejected the API key (HTTP {}). Check your key in Settings > Secrets.",
            status.as_u16()
        ));
    }
    if status.as_u16() == 429
        || lower.contains("insufficient_quota")
        || lower.contains("quota")
        || lower.contains("rate_limit")
    {
        return MediaGenError::QuotaExceeded(format!(
            "{provider} quota or rate limit exceeded (HTTP {}): {snippet}",
            status.as_u16()
        ));
    }
    if lower.contains("content_policy") || lower.contains("moderation") || lower.contains("safety")
    {
        return MediaGenError::SafetyBlocked(format!(
            "{provider} declined the request under content policy: {snippet}"
        ));
    }
    if matches!(status.as_u16(), 400 | 404 | 413 | 422) {
        return MediaGenError::InvalidRequest(format!(
            "{provider} rejected the request parameters (HTTP {}): {snippet}",
            status.as_u16()
        ));
    }
    MediaGenError::Provider(format!(
        "{provider} request failed (HTTP {}): {snippet}",
        status.as_u16()
    ))
}

pub(crate) fn data_url(mime: &str, bytes: &[u8]) -> String {
    use base64::Engine as _;
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    format!("data:{mime};base64,{encoded}")
}

pub(crate) fn bearer_header(secret: &SecretPlaintext) -> String {
    format!("Bearer {}", secret.as_str())
}

/// Bound metadata and inline-media JSON before allocating the entire response.
pub(crate) const METADATA_JSON_MAX_BYTES: usize = 2 * 1024 * 1024;
pub(crate) const IMAGE_JSON_MAX_BYTES: usize = goat2_contracts::MEDIA_GENERATED_IMAGE_MAX_BYTES * 2;
pub(crate) const VIDEO_JSON_MAX_BYTES: usize =
    (goat2_contracts::MEDIA_GENERATED_VIDEO_MAX_BYTES / 3 + 1) * 4 + METADATA_JSON_MAX_BYTES;

pub(crate) async fn read_body_limited(
    mut response: reqwest::Response,
    max_bytes: usize,
) -> Result<String, MediaGenError> {
    if response
        .content_length()
        .is_some_and(|length| length > max_bytes as u64)
    {
        return Err(MediaGenError::Provider(
            "Provider response too large".into(),
        ));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| MediaGenError::Provider(format!("Provider response read failed: {e}")))?
    {
        if chunk.len() > max_bytes.saturating_sub(bytes.len()) {
            return Err(MediaGenError::Provider(
                "Provider response too large".into(),
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8(bytes)
        .map_err(|_| MediaGenError::Provider("Provider response is not valid UTF-8".into()))
}
