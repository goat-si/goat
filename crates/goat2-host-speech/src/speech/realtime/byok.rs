//! BYOK Realtime session broker (OpenAI WebRTC SDP + Gemini Live ephemeral token).
//!
//! Uses fixed official provider HTTPS endpoints only (zero SSRF surface) and
//! requires a [`ValidatedByokApiKey`] from [`super::auth_guard`]. Consumer OAuth
//! tokens are structurally refused before any network request can run.

use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{LiveVoiceByokHandshake, LiveVoiceByokProvider};
use serde_json::json;

use super::auth_guard::{AuthGuardError, ValidatedByokApiKey, resolve_byok_api_key_from_env};

/// Fixed official OpenAI Realtime WebRTC SDP call endpoint.
pub const OPENAI_REALTIME_CALLS_URL: &str = "https://api.openai.com/v1/realtime/calls";
/// Default OpenAI Realtime model when caller omits `model`.
pub const DEFAULT_OPENAI_REALTIME_MODEL: &str = "gpt-realtime";
/// Fixed official Gemini Live ephemeral auth token endpoint (never uses `?key=` query strings).
pub const GEMINI_LIVE_AUTH_TOKENS_URL: &str =
    "https://generativelanguage.googleapis.com/v1alpha/auth_tokens";
/// Fixed official Gemini Live constrained WebSocket URL used with ephemeral auth tokens.
pub const GEMINI_LIVE_WS_URL: &str = "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1alpha.GenerativeService.BidiGenerateContentConstrained";
/// Default Gemini Live model when caller omits `model`.
pub const DEFAULT_GEMINI_LIVE_MODEL: &str = "models/gemini-2.5-flash-native-audio-preview";

const BYOK_HTTP_TIMEOUT: Duration = Duration::from_secs(20);

/// Input for initiating a BYOK realtime session.
#[derive(Debug, Clone)]
pub struct ByokSessionRequest {
    pub provider: LiveVoiceByokProvider,
    pub model: Option<String>,
    pub voice: Option<String>,
    pub sdp_offer: Option<String>,
}

/// Errors produced by [`ByokRealtimeBroker`].
#[derive(Debug, thiserror::Error)]
pub enum ByokRealtimeError {
    #[error("{0}")]
    Auth(#[from] AuthGuardError),
    #[error("OpenAI BYOK realtime requires a non-empty WebRTC SDP offer")]
    MissingSdpOffer,
    #[error("invalid model identifier")]
    InvalidModel,
    #[error("BYOK upstream handshake failed (status {status})")]
    UpstreamStatus { status: u16 },
    #[error("BYOK upstream request failed: {0}")]
    Transport(String),
    #[error("BYOK upstream returned an invalid response: {0}")]
    InvalidResponse(String),
}

/// Pluggable BYOK realtime broker trait (production HTTP + deterministic test fakes).
#[async_trait]
pub trait ByokRealtimeBroker: Send + Sync {
    /// Reports which BYOK providers currently have a valid explicit API key configured.
    fn configured_providers(&self) -> Vec<LiveVoiceByokProvider>;

    /// Negotiates a BYOK realtime handshake with the official provider endpoint.
    async fn negotiate(
        &self,
        request: ByokSessionRequest,
    ) -> Result<LiveVoiceByokHandshake, ByokRealtimeError>;
}

/// Production BYOK broker talking only to fixed official HTTPS endpoints.
pub struct HttpByokRealtimeBroker {
    client: reqwest::Client,
}

impl Default for HttpByokRealtimeBroker {
    fn default() -> Self {
        let client = reqwest::Client::builder()
            .timeout(BYOK_HTTP_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self { client }
    }
}

fn is_safe_model_id(model: &str) -> bool {
    !model.is_empty()
        && model.len() <= 128
        && model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/'))
}

impl HttpByokRealtimeBroker {
    async fn negotiate_openai(
        &self,
        key: &ValidatedByokApiKey,
        model: &str,
        sdp_offer: &str,
    ) -> Result<LiveVoiceByokHandshake, ByokRealtimeError> {
        let mut url = reqwest::Url::parse(OPENAI_REALTIME_CALLS_URL)
            .map_err(|err| ByokRealtimeError::Transport(err.to_string()))?;
        url.query_pairs_mut().append_pair("model", model);

        let resp = self
            .client
            .post(url)
            .bearer_auth(key.expose())
            .header(reqwest::header::CONTENT_TYPE, "application/sdp")
            .body(sdp_offer.to_owned())
            .send()
            .await
            .map_err(|_| {
                ByokRealtimeError::Transport("failed to reach OpenAI Realtime endpoint".into())
            })?;

        let status = resp.status();
        if !status.is_success() {
            // Never echo upstream error body: upstream 401s can quote the API key.
            return Err(ByokRealtimeError::UpstreamStatus {
                status: status.as_u16(),
            });
        }
        let sdp_answer = resp
            .text()
            .await
            .map_err(|_| ByokRealtimeError::InvalidResponse("unreadable SDP body".into()))?;
        if sdp_answer.trim().is_empty() || !sdp_answer.contains("v=0") {
            return Err(ByokRealtimeError::InvalidResponse(
                "upstream did not return a valid SDP answer".into(),
            ));
        }
        Ok(LiveVoiceByokHandshake::WebrtcSdp { sdp_answer })
    }

    async fn negotiate_gemini(
        &self,
        key: &ValidatedByokApiKey,
        model: &str,
    ) -> Result<LiveVoiceByokHandshake, ByokRealtimeError> {
        let body = json!({
            "uses": 1,
            "bidiGenerateContentSetup": {
                "model": model
            }
        });
        // Always pass Gemini API key in the `x-goog-api-key` header, NEVER in the URL query string.
        let resp = self
            .client
            .post(GEMINI_LIVE_AUTH_TOKENS_URL)
            .header("x-goog-api-key", key.expose())
            .json(&body)
            .send()
            .await
            .map_err(|_| {
                ByokRealtimeError::Transport("failed to reach Gemini Live auth endpoint".into())
            })?;

        let status = resp.status();
        if !status.is_success() {
            return Err(ByokRealtimeError::UpstreamStatus {
                status: status.as_u16(),
            });
        }
        let payload: serde_json::Value = resp
            .json()
            .await
            .map_err(|_| ByokRealtimeError::InvalidResponse("invalid JSON payload".into()))?;
        let token = payload
            .get("name")
            .and_then(serde_json::Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                ByokRealtimeError::InvalidResponse("missing ephemeral auth token name".into())
            })?;
        Ok(LiveVoiceByokHandshake::WebsocketEphemeral {
            websocket_url: GEMINI_LIVE_WS_URL.to_owned(),
            ephemeral_token: token.to_owned(),
            expires_at_ms: None,
        })
    }
}

#[async_trait]
impl ByokRealtimeBroker for HttpByokRealtimeBroker {
    fn configured_providers(&self) -> Vec<LiveVoiceByokProvider> {
        let mut out = Vec::new();
        for provider in [LiveVoiceByokProvider::Openai, LiveVoiceByokProvider::Gemini] {
            if resolve_byok_api_key_from_env(provider).is_ok() {
                out.push(provider);
            }
        }
        out
    }

    async fn negotiate(
        &self,
        request: ByokSessionRequest,
    ) -> Result<LiveVoiceByokHandshake, ByokRealtimeError> {
        let key = resolve_byok_api_key_from_env(request.provider)?;
        let model = match request.provider {
            LiveVoiceByokProvider::Openai => request
                .model
                .as_deref()
                .filter(|m| !m.trim().is_empty())
                .unwrap_or(DEFAULT_OPENAI_REALTIME_MODEL),
            LiveVoiceByokProvider::Gemini => request
                .model
                .as_deref()
                .filter(|m| !m.trim().is_empty())
                .unwrap_or(DEFAULT_GEMINI_LIVE_MODEL),
        };
        if !is_safe_model_id(model) {
            return Err(ByokRealtimeError::InvalidModel);
        }
        match request.provider {
            LiveVoiceByokProvider::Openai => {
                let sdp = request
                    .sdp_offer
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .ok_or(ByokRealtimeError::MissingSdpOffer)?;
                self.negotiate_openai(&key, model, sdp).await
            }
            LiveVoiceByokProvider::Gemini => self.negotiate_gemini(&key, model).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_id_validation_rejects_url_or_query_injection() {
        assert!(is_safe_model_id("gpt-realtime"));
        assert!(is_safe_model_id(
            "models/gemini-2.5-flash-native-audio-preview"
        ));
        assert!(!is_safe_model_id(""));
        assert!(!is_safe_model_id("gpt-realtime&key=evil"));
        assert!(!is_safe_model_id("https://evil.example/realtime"));
    }

    #[test]
    fn gemini_url_never_contains_api_key_query_param() {
        assert!(!GEMINI_LIVE_AUTH_TOKENS_URL.contains("key="));
        assert!(!GEMINI_LIVE_WS_URL.contains("key="));
        assert!(OPENAI_REALTIME_CALLS_URL.starts_with("https://api.openai.com/"));
    }
}
