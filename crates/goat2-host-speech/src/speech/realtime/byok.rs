//! BYOK Realtime session broker (OpenAI Realtime WebRTC, server-side SDP exchange).
//!
//! Uses the fixed official provider HTTPS endpoint only (zero SSRF surface) and
//! requires a [`ValidatedByokApiKey`] from [`super::auth_guard`]. The host's own
//! `OPENAI_API_KEY` signs the `/v1/realtime/calls` request; the browser only ever sees the
//! SDP answer. Consumer OAuth tokens are structurally refused before any network request.

mod sideband;
use super::ThreadRealtimeInitialItem;
use std::path::PathBuf;
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{LiveVoiceByokHandshake, LiveVoiceByokProvider};
use serde_json::json;

use super::auth_guard::{AuthGuardError, ValidatedByokApiKey, resolve_byok_api_key_from_env};
use super::byok_vault::resolve_byok_api_key;

/// Fixed official OpenAI Realtime WebRTC call endpoint.
pub const OPENAI_REALTIME_CALLS_URL: &str = "https://api.openai.com/v1/realtime/calls";
/// Default OpenAI Realtime model when caller omits `model`.
pub const DEFAULT_OPENAI_REALTIME_MODEL: &str = "gpt-realtime";

const BYOK_HTTP_TIMEOUT: Duration = Duration::from_secs(20);

/// Input for initiating a BYOK realtime session.
#[derive(Debug, Clone)]
pub struct ByokSessionRequest {
    pub provider: LiveVoiceByokProvider,
    pub model: Option<String>,
    pub voice: Option<String>,
    pub sdp_offer: Option<String>,
    pub initial_items: Vec<ThreadRealtimeInitialItem>,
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
    #[error("invalid voice identifier")]
    InvalidVoice,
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

/// Production BYOK broker talking only to the fixed official HTTPS endpoint.
pub struct HttpByokRealtimeBroker {
    client: reqwest::Client,
    data_dir: Option<PathBuf>,
}

impl HttpByokRealtimeBroker {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir: Some(data_dir),
            ..Self::default()
        }
    }

    fn resolve_key(
        &self,
        provider: LiveVoiceByokProvider,
    ) -> Result<ValidatedByokApiKey, AuthGuardError> {
        match &self.data_dir {
            Some(dir) => resolve_byok_api_key(dir, provider),
            None => resolve_byok_api_key_from_env(provider),
        }
    }
}

impl Default for HttpByokRealtimeBroker {
    fn default() -> Self {
        let client = reqwest::Client::builder()
            .timeout(BYOK_HTTP_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            client,
            data_dir: None,
        }
    }
}

fn is_safe_model_id(model: &str) -> bool {
    !model.is_empty()
        && model.len() <= 128
        && model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/'))
}

fn is_safe_voice_id(voice: &str) -> bool {
    !voice.is_empty()
        && voice.len() <= 64
        && voice
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// Builds the `multipart/form-data` body of the documented server-side WebRTC flow: an
/// `sdp` part with the browser's offer and a `session` part with the realtime session
/// configuration (model and output voice).
fn openai_calls_multipart(
    boundary: &str,
    sdp_offer: &str,
    model: &str,
    voice: Option<&str>,
    with_history: bool,
) -> Vec<u8> {
    let mut session = json!({ "type": "realtime", "model": model });
    if let Some(voice) = voice {
        session["audio"] = json!({ "output": { "voice": voice } });
    }
    if with_history {
        session["instructions"] = json!(super::COORDINATOR_CONTEXT_PROMPT);
    }
    let mut body = String::new();
    body.push_str(&format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"sdp\"\r\nContent-Type: application/sdp\r\n\r\n"
    ));
    body.push_str(sdp_offer);
    body.push_str(&format!(
        "\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"session\"\r\nContent-Type: application/json\r\n\r\n"
    ));
    body.push_str(&session.to_string());
    body.push_str(&format!("\r\n--{boundary}--\r\n"));
    body.into_bytes()
}

impl HttpByokRealtimeBroker {
    async fn negotiate_openai(
        &self,
        key: &ValidatedByokApiKey,
        model: &str,
        voice: Option<&str>,
        sdp_offer: &str,
        items: &[ThreadRealtimeInitialItem],
    ) -> Result<LiveVoiceByokHandshake, ByokRealtimeError> {
        let boundary = format!("goat-live-voice-{}", uuid::Uuid::new_v4().simple());
        let resp = self
            .client
            .post(OPENAI_REALTIME_CALLS_URL)
            .bearer_auth(key.expose())
            .header(reqwest::header::ACCEPT, "application/sdp")
            .header(
                reqwest::header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(openai_calls_multipart(
                &boundary,
                sdp_offer,
                model,
                voice,
                !items.is_empty(),
            ))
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
        let location = resp.headers().get(reqwest::header::LOCATION).cloned();
        let sdp_answer = resp
            .text()
            .await
            .map_err(|_| ByokRealtimeError::InvalidResponse("unreadable SDP body".into()))?;
        if sdp_answer.trim().is_empty() || !sdp_answer.contains("v=0") {
            return Err(ByokRealtimeError::InvalidResponse(
                "upstream did not return a valid SDP answer".into(),
            ));
        }
        if !items.is_empty() {
            sideband::seed(key, location.as_ref(), items).await?;
        }
        Ok(LiveVoiceByokHandshake::WebrtcSdp { sdp_answer })
    }
}

#[async_trait]
impl ByokRealtimeBroker for HttpByokRealtimeBroker {
    fn configured_providers(&self) -> Vec<LiveVoiceByokProvider> {
        [LiveVoiceByokProvider::Openai]
            .into_iter()
            .filter(|provider| self.resolve_key(*provider).is_ok())
            .collect()
    }

    async fn negotiate(
        &self,
        request: ByokSessionRequest,
    ) -> Result<LiveVoiceByokHandshake, ByokRealtimeError> {
        let key = self.resolve_key(request.provider)?;
        let model = request
            .model
            .as_deref()
            .filter(|m| !m.trim().is_empty())
            .unwrap_or(DEFAULT_OPENAI_REALTIME_MODEL);
        if !is_safe_model_id(model) {
            return Err(ByokRealtimeError::InvalidModel);
        }
        let voice = request.voice.as_deref().filter(|v| !v.trim().is_empty());
        if voice.is_some_and(|v| !is_safe_voice_id(v)) {
            return Err(ByokRealtimeError::InvalidVoice);
        }
        let sdp = request
            .sdp_offer
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or(ByokRealtimeError::MissingSdpOffer)?;
        self.negotiate_openai(&key, model, voice, sdp, &request.initial_items)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_and_voice_validation_rejects_injection() {
        assert!(is_safe_model_id("gpt-realtime"));
        assert!(!is_safe_model_id(""));
        assert!(!is_safe_model_id("gpt-realtime&key=evil"));
        assert!(!is_safe_model_id("https://evil.example/realtime"));
        assert!(is_safe_voice_id("marin"));
        assert!(!is_safe_voice_id("marin\"}, \"x\": {"));
        assert!(!is_safe_voice_id(""));
    }

    #[test]
    fn calls_body_carries_the_offer_model_and_voice_and_never_the_key() {
        assert!(OPENAI_REALTIME_CALLS_URL.starts_with("https://api.openai.com/"));
        let body = String::from_utf8(openai_calls_multipart(
            "b0",
            "v=0\r\na=offer\r\n",
            "gpt-realtime",
            Some("marin"),
            true,
        ))
        .expect("utf8");
        assert!(body.starts_with("--b0\r\nContent-Disposition: form-data; name=\"sdp\"\r\n"));
        assert!(
            body.contains("Content-Type: application/sdp\r\n\r\nv=0\r\na=offer\r\n\r\n--b0\r\n")
        );
        let session_start = body
            .find("Content-Type: application/json\r\n\r\n")
            .expect("session part")
            + "Content-Type: application/json\r\n\r\n".len();
        let session_end = body.rfind("\r\n--b0--\r\n").expect("closing boundary");
        let session: serde_json::Value =
            serde_json::from_str(&body[session_start..session_end]).expect("session json");
        assert_eq!(
            session,
            json!({ "type": "realtime", "instructions":super::super::COORDINATOR_CONTEXT_PROMPT, "model": "gpt-realtime", "audio": { "output": { "voice": "marin" } } })
        );
        assert!(!body.contains("sk-"));

        let no_voice = String::from_utf8(openai_calls_multipart(
            "b1",
            "v=0",
            "gpt-realtime",
            None,
            false,
        ))
        .expect("utf8");
        assert!(!no_voice.contains("\"audio\""));
        assert!(!no_voice.contains("instructions"));
    }
}
