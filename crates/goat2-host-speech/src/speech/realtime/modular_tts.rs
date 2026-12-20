//! Modular BYOK Speaking (Text-to-Speech) adapters & voice listing for all 4 providers:
//! - ElevenLabs Streaming TTS (`POST https://api.elevenlabs.io/v1/text-to-speech/{voice_id}/stream`, `xi-api-key`) + live `GET /v1/voices`
//! - OpenAI TTS (`POST https://api.openai.com/v1/audio/speech`, `Authorization: Bearer`)
//! - Gemini TTS (`POST https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash-preview-tts:generateContent`, `x-goog-api-key`)
//! - Grok (xAI) TTS (`POST https://api.x.ai/v1/tts`, `Authorization: Bearer`)
//!
//! All requests pin official HTTPS origins (`https_only`, `redirect::Policy::none`), use
//! `HeaderValue::set_sensitive(true)`, cap synthesized output size, and never echo upstream errors.

use std::path::Path;
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use goat2_contracts::{LiveVoiceByokProvider, LiveVoiceVoiceOption};
use serde::Deserialize;
use serde_json::{Value, json};

use super::auth_guard::{AuthGuardError, ValidatedByokApiKey, auth_header_for_key};
use super::byok_vault::{curated_voices, default_voice, resolve_byok_api_key};
use super::modular_stt::encode_pcm16_wav;

pub const ELEVENLABS_TTS_BASE_URL: &str = "https://api.elevenlabs.io/v1/text-to-speech";
pub const ELEVENLABS_VOICES_URL: &str = "https://api.elevenlabs.io/v1/voices";
pub const OPENAI_TTS_URL: &str = "https://api.openai.com/v1/audio/speech";
pub const GEMINI_TTS_BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta/models";
pub const XAI_TTS_URL: &str = "https://api.x.ai/v1/tts";

pub const DEFAULT_ELEVENLABS_TTS_MODEL: &str = "eleven_flash_v2_5";
pub const DEFAULT_OPENAI_TTS_MODEL: &str = "gpt-4o-mini-tts";
pub const DEFAULT_GEMINI_TTS_MODEL: &str = "gemini-2.5-flash-preview-tts";

pub const MAX_TTS_TEXT_CHARS: usize = 4096;
pub const MAX_TTS_AUDIO_BYTES: usize = 8 * 1024 * 1024;
const TTS_TIMEOUT: Duration = Duration::from_secs(30);
const VOICES_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Debug, Clone)]
pub struct SynthesizedAudio {
    pub content_type: &'static str,
    pub bytes: Vec<u8>,
}

#[derive(Debug, thiserror::Error)]
pub enum ModularTtsError {
    #[error("{0}")]
    Auth(#[from] AuthGuardError),
    #[error("TTS text must be non-empty and at most {MAX_TTS_TEXT_CHARS} characters")]
    InvalidText,
    #[error("invalid voice identifier")]
    InvalidVoice,
    #[error("invalid model identifier")]
    InvalidModel,
    #[error("TTS upstream rejected the request (HTTP {status})")]
    UpstreamStatus { status: u16 },
    #[error("failed to reach {provider} speech synthesis endpoint")]
    Transport { provider: &'static str },
    #[error("TTS upstream returned an invalid or oversized audio payload")]
    InvalidResponse,
}

pub(crate) fn is_safe_voice(voice: &str) -> bool {
    !voice.is_empty()
        && voice.len() <= 64
        && voice
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn is_safe_model(model: &str) -> bool {
    !model.is_empty()
        && model.len() <= 128
        && model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

pub(crate) struct TtsRequestSpec {
    pub url: String,
    pub body: Value,
    pub accept: &'static str,
    pub output_content_type: &'static str,
}

pub(crate) fn build_tts_request_spec(
    provider: LiveVoiceByokProvider,
    text: &str,
    voice_override: Option<&str>,
    model_override: Option<&str>,
) -> Result<TtsRequestSpec, ModularTtsError> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_TTS_TEXT_CHARS {
        return Err(ModularTtsError::InvalidText);
    }
    let voice = voice_override
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default_voice(provider));
    if !is_safe_voice(voice) {
        return Err(ModularTtsError::InvalidVoice);
    }
    let model = match (
        provider,
        model_override.map(str::trim).filter(|m| !m.is_empty()),
    ) {
        (LiveVoiceByokProvider::Elevenlabs, m) => m.unwrap_or(DEFAULT_ELEVENLABS_TTS_MODEL),
        (LiveVoiceByokProvider::Openai, m) => m.unwrap_or(DEFAULT_OPENAI_TTS_MODEL),
        (LiveVoiceByokProvider::Gemini, m) => m.unwrap_or(DEFAULT_GEMINI_TTS_MODEL),
        (LiveVoiceByokProvider::Xai, m) => m.unwrap_or("grok-voice-latest"),
    };
    if !is_safe_model(model) {
        return Err(ModularTtsError::InvalidModel);
    }

    match provider {
        LiveVoiceByokProvider::Elevenlabs => Ok(TtsRequestSpec {
            url: format!("{ELEVENLABS_TTS_BASE_URL}/{voice}/stream"),
            body: json!({
                "text": trimmed,
                "model_id": model,
            }),
            accept: "audio/mpeg",
            output_content_type: "audio/mpeg",
        }),
        LiveVoiceByokProvider::Openai => Ok(TtsRequestSpec {
            url: OPENAI_TTS_URL.to_owned(),
            body: json!({
                "model": model,
                "voice": voice,
                "input": trimmed,
                "response_format": "mp3",
            }),
            accept: "audio/mpeg",
            output_content_type: "audio/mpeg",
        }),
        LiveVoiceByokProvider::Gemini => Ok(TtsRequestSpec {
            url: format!("{GEMINI_TTS_BASE_URL}/{model}:generateContent"),
            body: json!({
                "contents": [{ "parts": [{ "text": trimmed }] }],
                "generationConfig": {
                    "responseModalities": ["AUDIO"],
                    "speechConfig": {
                        "voiceConfig": {
                            "prebuiltVoiceConfig": { "voiceName": voice }
                        }
                    }
                }
            }),
            accept: "application/json",
            output_content_type: "audio/wav",
        }),
        LiveVoiceByokProvider::Xai => Ok(TtsRequestSpec {
            url: XAI_TTS_URL.to_owned(),
            body: json!({
                "text": trimmed,
                "voice_id": voice.to_ascii_lowercase(),
                "output_format": { "codec": "mp3" },
            }),
            accept: "audio/mpeg",
            output_content_type: "audio/mpeg",
        }),
    }
}

fn build_http_client(timeout: Duration) -> Result<reqwest::Client, ModularTtsError> {
    reqwest::Client::builder()
        .https_only(true)
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| ModularTtsError::Transport { provider: "byok" })
}

#[derive(Deserialize)]
struct GeminiTtsResponse {
    #[serde(default)]
    candidates: Vec<GeminiTtsCandidate>,
}

#[derive(Deserialize)]
struct GeminiTtsCandidate {
    content: Option<GeminiTtsContent>,
}

#[derive(Deserialize)]
struct GeminiTtsContent {
    #[serde(default)]
    parts: Vec<GeminiTtsPart>,
}

#[derive(Deserialize)]
struct GeminiTtsPart {
    #[serde(rename = "inlineData")]
    inline_data: Option<GeminiInlineData>,
}

#[derive(Deserialize)]
struct GeminiInlineData {
    #[serde(default)]
    data: String,
}

/// Synthesizes text to speech audio using the requested BYOK provider.
pub async fn synthesize_tts(
    provider: LiveVoiceByokProvider,
    data_dir: &Path,
    text: &str,
    voice_override: Option<&str>,
    model_override: Option<&str>,
) -> Result<SynthesizedAudio, ModularTtsError> {
    let key = resolve_byok_api_key(data_dir, provider)?;
    synthesize_tts_with_key(&key, text, voice_override, model_override).await
}

pub(crate) async fn synthesize_tts_with_key(
    key: &ValidatedByokApiKey,
    text: &str,
    voice_override: Option<&str>,
    model_override: Option<&str>,
) -> Result<SynthesizedAudio, ModularTtsError> {
    let provider = key.provider();
    let spec = build_tts_request_spec(provider, text, voice_override, model_override)?;
    let (auth_name, auth_value) = auth_header_for_key(key)?;
    let client = build_http_client(TTS_TIMEOUT)?;
    let label = match provider {
        LiveVoiceByokProvider::Elevenlabs => "ElevenLabs",
        LiveVoiceByokProvider::Openai => "OpenAI",
        LiveVoiceByokProvider::Gemini => "Gemini",
        LiveVoiceByokProvider::Xai => "Grok (xAI)",
    };

    let response = client
        .post(&spec.url)
        .header(auth_name, auth_value)
        .header(reqwest::header::ACCEPT, spec.accept)
        .json(&spec.body)
        .send()
        .await
        .map_err(|_| ModularTtsError::Transport { provider: label })?;

    let status = response.status();
    if !status.is_success() {
        // Never echo upstream response text: 401/403 bodies can reflect credentials.
        return Err(ModularTtsError::UpstreamStatus {
            status: status.as_u16(),
        });
    }

    if provider == LiveVoiceByokProvider::Gemini {
        let parsed: GeminiTtsResponse = response
            .json()
            .await
            .map_err(|_| ModularTtsError::InvalidResponse)?;
        let mut pcm = Vec::new();
        for part in parsed
            .candidates
            .into_iter()
            .filter_map(|c| c.content)
            .flat_map(|c| c.parts)
            .filter_map(|p| p.inline_data)
        {
            let decoded = STANDARD
                .decode(part.data)
                .map_err(|_| ModularTtsError::InvalidResponse)?;
            if pcm.len().saturating_add(decoded.len()) > MAX_TTS_AUDIO_BYTES {
                return Err(ModularTtsError::InvalidResponse);
            }
            pcm.extend_from_slice(&decoded);
        }
        let wav = encode_pcm16_wav(&pcm, 24_000).map_err(|_| ModularTtsError::InvalidResponse)?;
        return Ok(SynthesizedAudio {
            content_type: "audio/wav",
            bytes: wav,
        });
    }

    let bytes = response
        .bytes()
        .await
        .map_err(|_| ModularTtsError::InvalidResponse)?;
    if bytes.is_empty() || bytes.len() > MAX_TTS_AUDIO_BYTES {
        return Err(ModularTtsError::InvalidResponse);
    }
    Ok(SynthesizedAudio {
        content_type: spec.output_content_type,
        bytes: bytes.to_vec(),
    })
}

#[derive(Deserialize)]
struct ElevenLabsVoicesResponse {
    #[serde(default)]
    voices: Vec<ElevenLabsVoiceItem>,
}

#[derive(Deserialize)]
struct ElevenLabsVoiceItem {
    voice_id: String,
    name: String,
    #[serde(default)]
    category: Option<String>,
}

/// Lists available voices for a provider. For ElevenLabs with a configured key, queries the
/// user's account voices via `GET /v1/voices` and falls back to curated voices on network failure.
pub async fn list_provider_voices(
    provider: LiveVoiceByokProvider,
    data_dir: &Path,
) -> Vec<LiveVoiceVoiceOption> {
    if provider != LiveVoiceByokProvider::Elevenlabs {
        return curated_voices(provider);
    }
    let Ok(key) = resolve_byok_api_key(data_dir, provider) else {
        return curated_voices(provider);
    };
    let Ok((auth_name, auth_value)) = auth_header_for_key(&key) else {
        return curated_voices(provider);
    };
    let Ok(client) = build_http_client(VOICES_TIMEOUT) else {
        return curated_voices(provider);
    };
    let Ok(resp) = client
        .get(ELEVENLABS_VOICES_URL)
        .header(auth_name, auth_value)
        .send()
        .await
    else {
        return curated_voices(provider);
    };
    if !resp.status().is_success() {
        return curated_voices(provider);
    }
    let Ok(parsed) = resp.json::<ElevenLabsVoicesResponse>().await else {
        return curated_voices(provider);
    };
    let fetched: Vec<LiveVoiceVoiceOption> = parsed
        .voices
        .into_iter()
        .filter(|v| is_safe_voice(&v.voice_id) && !v.name.trim().is_empty())
        .take(64)
        .map(|v| LiveVoiceVoiceOption {
            id: v.voice_id,
            name: v.name.trim().to_owned(),
            category: v.category,
        })
        .collect();
    if fetched.is_empty() {
        curated_voices(provider)
    } else {
        fetched
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_official_tts_requests_for_all_four_providers() {
        let el = build_tts_request_spec(
            LiveVoiceByokProvider::Elevenlabs,
            "Hello world",
            Some("JBFqnCBsd6RMkjVDRZzb"),
            None,
        )
        .expect("elevenlabs");
        assert_eq!(
            el.url,
            "https://api.elevenlabs.io/v1/text-to-speech/JBFqnCBsd6RMkjVDRZzb/stream"
        );
        assert_eq!(el.body["model_id"], "eleven_flash_v2_5");
        assert_eq!(el.output_content_type, "audio/mpeg");

        let oa = build_tts_request_spec(
            LiveVoiceByokProvider::Openai,
            "Hello world",
            Some("cedar"),
            None,
        )
        .expect("openai");
        assert_eq!(oa.url, "https://api.openai.com/v1/audio/speech");
        assert_eq!(oa.body["voice"], "cedar");
        assert_eq!(oa.body["model"], "gpt-4o-mini-tts");

        let gm = build_tts_request_spec(
            LiveVoiceByokProvider::Gemini,
            "Hello world",
            Some("Puck"),
            None,
        )
        .expect("gemini");
        assert_eq!(
            gm.url,
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash-preview-tts:generateContent"
        );
        assert_eq!(
            gm.body["generationConfig"]["speechConfig"]["voiceConfig"]["prebuiltVoiceConfig"]["voiceName"],
            "Puck"
        );
        assert_eq!(gm.output_content_type, "audio/wav");

        let xai =
            build_tts_request_spec(LiveVoiceByokProvider::Xai, "Hello world", Some("Ara"), None)
                .expect("xai");
        assert_eq!(xai.url, "https://api.x.ai/v1/tts");
        assert_eq!(xai.body["voice_id"], "ara");
        assert_eq!(xai.output_content_type, "audio/mpeg");
    }

    #[test]
    fn rejects_path_traversal_voices_and_empty_or_oversized_text() {
        assert!(matches!(
            build_tts_request_spec(
                LiveVoiceByokProvider::Elevenlabs,
                "hi",
                Some("../voices"),
                None,
            ),
            Err(ModularTtsError::InvalidVoice)
        ));
        assert!(matches!(
            build_tts_request_spec(LiveVoiceByokProvider::Openai, "   ", None, None),
            Err(ModularTtsError::InvalidText)
        ));
        let too_long = "a".repeat(MAX_TTS_TEXT_CHARS + 1);
        assert!(matches!(
            build_tts_request_spec(LiveVoiceByokProvider::Openai, &too_long, None, None),
            Err(ModularTtsError::InvalidText)
        ));
    }
}
