//! Modular BYOK Hearing (Speech-to-Text) adapters for all 4 providers:
//! - ElevenLabs Scribe (`POST https://api.elevenlabs.io/v1/speech-to-text`, `xi-api-key`)
//! - OpenAI Audio Transcriptions (`POST https://api.openai.com/v1/audio/transcriptions`, `Bearer`)
//! - Gemini Audio Transcription (`POST https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent`, `x-goog-api-key`)
//! - Grok (xAI) Audio Transcriptions (`POST https://api.x.ai/v1/audio/transcriptions`, `Bearer`)
//!
//! All requests pin official HTTPS origins (`https_only`, `redirect::Policy::none`), mark auth
//! headers `sensitive`, and redact upstream failure bodies so API keys can never leak.

use std::path::Path;
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use goat2_contracts::LiveVoiceByokProvider;
use reqwest::multipart::{Form, Part};
use serde::Deserialize;
use serde_json::{Value, json};

use super::auth_guard::{AuthGuardError, ValidatedByokApiKey, auth_header_for_key};
use super::byok_vault::resolve_byok_api_key;

pub const ELEVENLABS_STT_URL: &str = "https://api.elevenlabs.io/v1/speech-to-text";
pub const OPENAI_STT_URL: &str = "https://api.openai.com/v1/audio/transcriptions";
pub const XAI_STT_URL: &str = "https://api.x.ai/v1/audio/transcriptions";
pub const GEMINI_STT_BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta/models";

pub const DEFAULT_ELEVENLABS_STT_MODEL: &str = "scribe_v2";
pub const DEFAULT_OPENAI_STT_MODEL: &str = "gpt-4o-mini-transcribe";
pub const DEFAULT_GEMINI_STT_MODEL: &str = "gemini-2.5-flash";
pub const DEFAULT_XAI_STT_MODEL: &str = "grok-voice-latest";

/// Hard cap on a single buffered utterance (~2.5 min of 16 kHz mono PCM16).
pub const MAX_MODULAR_STT_PCM_BYTES: usize = 5 * 1024 * 1024;
const STT_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, thiserror::Error)]
pub enum ModularSttError {
    #[error("{0}")]
    Auth(#[from] AuthGuardError),
    #[error("audio clip is empty or exceeds maximum length")]
    InvalidAudio,
    #[error("invalid model identifier")]
    InvalidModel,
    #[error("STT upstream rejected the request (HTTP {status})")]
    UpstreamStatus { status: u16 },
    #[error("failed to reach {provider} transcription endpoint")]
    Transport { provider: &'static str },
    #[error("STT upstream returned an invalid response")]
    InvalidResponse,
}

fn is_safe_model(model: &str) -> bool {
    !model.is_empty()
        && model.len() <= 128
        && model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn is_safe_locale(locale: &str) -> bool {
    !locale.is_empty()
        && locale.len() <= 16
        && locale
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// Normalizes a BCP-47 locale (`en-US`, `ko-KR`, `auto`) into an ISO-639-1 language code.
fn language_code(locale: Option<&str>) -> Option<String> {
    let raw = locale?.trim();
    if raw.is_empty() || raw.eq_ignore_ascii_case("auto") || !is_safe_locale(raw) {
        return None;
    }
    let primary = raw.split(['-', '_']).next()?.to_ascii_lowercase();
    (2..=3).contains(&primary.len()).then_some(primary)
}

/// Wraps mono 16-bit signed little-endian PCM in a canonical 44-byte RIFF WAVE container.
pub fn encode_pcm16_wav(pcm16: &[u8], sample_rate_hz: u32) -> Result<Vec<u8>, ModularSttError> {
    if pcm16.is_empty()
        || !pcm16.len().is_multiple_of(2)
        || pcm16.len() > MAX_MODULAR_STT_PCM_BYTES
        || !(8_000..=48_000).contains(&sample_rate_hz)
    {
        return Err(ModularSttError::InvalidAudio);
    }
    let data_len = u32::try_from(pcm16.len()).map_err(|_| ModularSttError::InvalidAudio)?;
    let chunk_size = 36u32
        .checked_add(data_len)
        .ok_or(ModularSttError::InvalidAudio)?;
    let byte_rate = sample_rate_hz.saturating_mul(2);
    let mut wav = Vec::with_capacity(44 + pcm16.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&chunk_size.to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes()); // PCM chunk size
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM format
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&sample_rate_hz.to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes()); // block align
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.extend_from_slice(pcm16);
    Ok(wav)
}

pub(crate) fn stt_endpoint_url(
    provider: LiveVoiceByokProvider,
    model_override: Option<&str>,
) -> Result<(String, String), ModularSttError> {
    let default = match provider {
        LiveVoiceByokProvider::Elevenlabs => DEFAULT_ELEVENLABS_STT_MODEL,
        LiveVoiceByokProvider::Openai => DEFAULT_OPENAI_STT_MODEL,
        LiveVoiceByokProvider::Gemini => DEFAULT_GEMINI_STT_MODEL,
        LiveVoiceByokProvider::Xai => DEFAULT_XAI_STT_MODEL,
    };
    let model = model_override
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .unwrap_or(default);
    if !is_safe_model(model) {
        return Err(ModularSttError::InvalidModel);
    }
    let url = match provider {
        LiveVoiceByokProvider::Elevenlabs => ELEVENLABS_STT_URL.to_owned(),
        LiveVoiceByokProvider::Openai => OPENAI_STT_URL.to_owned(),
        LiveVoiceByokProvider::Gemini => format!("{GEMINI_STT_BASE_URL}/{model}:generateContent"),
        LiveVoiceByokProvider::Xai => XAI_STT_URL.to_owned(),
    };
    Ok((url, model.to_owned()))
}

pub(crate) fn build_gemini_stt_body(wav: &[u8], locale: Option<&str>) -> Value {
    let instruction = match language_code(locale) {
        Some(lang) => format!(
            "Transcribe the spoken audio verbatim in language '{lang}'. Return only the transcript text without commentary."
        ),
        None => "Transcribe the spoken audio verbatim. Return only the transcript text without commentary.".to_owned(),
    };
    json!({
        "contents": [{
            "parts": [
                { "text": instruction },
                {
                    "inlineData": {
                        "mimeType": "audio/wav",
                        "data": STANDARD.encode(wav)
                    }
                }
            ]
        }],
        "generationConfig": { "temperature": 0.0 }
    })
}

fn build_http_client() -> Result<reqwest::Client, ModularSttError> {
    reqwest::Client::builder()
        .https_only(true)
        .timeout(STT_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| ModularSttError::Transport { provider: "byok" })
}

#[derive(Deserialize)]
struct TextTranscriptResponse {
    #[serde(default)]
    text: String,
}

#[derive(Deserialize)]
struct GeminiGenerateResponse {
    #[serde(default)]
    candidates: Vec<GeminiCandidate>,
}

#[derive(Deserialize)]
struct GeminiCandidate {
    content: Option<GeminiContent>,
}

#[derive(Deserialize)]
struct GeminiContent {
    #[serde(default)]
    parts: Vec<GeminiPart>,
}

#[derive(Deserialize)]
struct GeminiPart {
    text: Option<String>,
}

/// Transcribes a mono PCM16 utterance using the configured BYOK provider.
pub async fn transcribe_pcm16(
    provider: LiveVoiceByokProvider,
    data_dir: &Path,
    pcm16: &[u8],
    sample_rate_hz: u32,
    locale: Option<&str>,
    model_override: Option<&str>,
) -> Result<String, ModularSttError> {
    let key = resolve_byok_api_key(data_dir, provider)?;
    transcribe_pcm16_with_key(&key, pcm16, sample_rate_hz, locale, model_override).await
}

pub(crate) async fn transcribe_pcm16_with_key(
    key: &ValidatedByokApiKey,
    pcm16: &[u8],
    sample_rate_hz: u32,
    locale: Option<&str>,
    model_override: Option<&str>,
) -> Result<String, ModularSttError> {
    let provider = key.provider();
    let wav = encode_pcm16_wav(pcm16, sample_rate_hz)?;
    let (url, model) = stt_endpoint_url(provider, model_override)?;
    let (auth_name, auth_value) = auth_header_for_key(key)?;
    let client = build_http_client()?;
    let lang = language_code(locale);

    let response = match provider {
        LiveVoiceByokProvider::Elevenlabs => {
            let file_part = Part::bytes(wav)
                .file_name("utterance.wav")
                .mime_str("audio/wav")
                .map_err(|_| ModularSttError::InvalidAudio)?;
            let mut form = Form::new().text("model_id", model).part("file", file_part);
            if let Some(code) = lang {
                form = form.text("language_code", code);
            }
            client
                .post(&url)
                .header(auth_name, auth_value)
                .multipart(form)
                .send()
                .await
                .map_err(|_| ModularSttError::Transport {
                    provider: "ElevenLabs",
                })?
        }
        LiveVoiceByokProvider::Openai | LiveVoiceByokProvider::Xai => {
            let file_part = Part::bytes(wav)
                .file_name("utterance.wav")
                .mime_str("audio/wav")
                .map_err(|_| ModularSttError::InvalidAudio)?;
            let mut form = Form::new().text("model", model).part("file", file_part);
            if let Some(code) = lang {
                form = form.text("language", code);
            }
            let label = if provider == LiveVoiceByokProvider::Openai {
                "OpenAI"
            } else {
                "Grok (xAI)"
            };
            client
                .post(&url)
                .header(auth_name, auth_value)
                .multipart(form)
                .send()
                .await
                .map_err(|_| ModularSttError::Transport { provider: label })?
        }
        LiveVoiceByokProvider::Gemini => {
            let body = build_gemini_stt_body(&wav, locale);
            client
                .post(&url)
                .header(auth_name, auth_value)
                .json(&body)
                .send()
                .await
                .map_err(|_| ModularSttError::Transport { provider: "Gemini" })?
        }
    };

    let status = response.status();
    if !status.is_success() {
        // Never echo upstream body: upstream auth errors can quote keys or headers.
        return Err(ModularSttError::UpstreamStatus {
            status: status.as_u16(),
        });
    }

    match provider {
        LiveVoiceByokProvider::Gemini => {
            let parsed: GeminiGenerateResponse = response
                .json()
                .await
                .map_err(|_| ModularSttError::InvalidResponse)?;
            let text = parsed
                .candidates
                .into_iter()
                .filter_map(|c| c.content)
                .flat_map(|c| c.parts)
                .filter_map(|p| p.text)
                .collect::<Vec<_>>()
                .join(" ");
            Ok(text.trim().to_owned())
        }
        LiveVoiceByokProvider::Elevenlabs
        | LiveVoiceByokProvider::Openai
        | LiveVoiceByokProvider::Xai => {
            let parsed: TextTranscriptResponse = response
                .json()
                .await
                .map_err(|_| ModularSttError::InvalidResponse)?;
            Ok(parsed.text.trim().to_owned())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_canonical_wav_header_and_rejects_invalid_pcm() {
        let pcm = vec![0u8; 320];
        let wav = encode_pcm16_wav(&pcm, 16_000).expect("valid wav");
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(wav.len(), 44 + 320);

        assert!(matches!(
            encode_pcm16_wav(&[], 16_000),
            Err(ModularSttError::InvalidAudio)
        ));
        assert!(matches!(
            encode_pcm16_wav(&[1, 2, 3], 16_000),
            Err(ModularSttError::InvalidAudio)
        ));
        assert!(matches!(
            encode_pcm16_wav(&pcm, 4_000),
            Err(ModularSttError::InvalidAudio)
        ));
    }

    #[test]
    fn pins_official_https_endpoints_and_rejects_model_injection() {
        let (el_url, el_model) =
            stt_endpoint_url(LiveVoiceByokProvider::Elevenlabs, None).expect("el");
        assert_eq!(el_url, "https://api.elevenlabs.io/v1/speech-to-text");
        assert_eq!(el_model, "scribe_v2");

        let (oa_url, oa_model) = stt_endpoint_url(LiveVoiceByokProvider::Openai, None).expect("oa");
        assert_eq!(oa_url, "https://api.openai.com/v1/audio/transcriptions");
        assert_eq!(oa_model, "gpt-4o-mini-transcribe");

        let (gm_url, gm_model) = stt_endpoint_url(LiveVoiceByokProvider::Gemini, None).expect("gm");
        assert_eq!(
            gm_url,
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash:generateContent"
        );
        assert_eq!(gm_model, "gemini-2.5-flash");

        let (xai_url, xai_model) = stt_endpoint_url(LiveVoiceByokProvider::Xai, None).expect("xai");
        assert_eq!(xai_url, "https://api.x.ai/v1/audio/transcriptions");
        assert_eq!(xai_model, "grok-voice-latest");

        assert!(matches!(
            stt_endpoint_url(LiveVoiceByokProvider::Gemini, Some("../evil?key=1")),
            Err(ModularSttError::InvalidModel)
        ));
    }

    #[test]
    fn gemini_stt_body_contains_inline_wav_and_never_secrets() {
        let wav = encode_pcm16_wav(&[0u8; 64], 16_000).expect("wav");
        let body = build_gemini_stt_body(&wav, Some("ko-KR"));
        assert_eq!(
            body["contents"][0]["parts"][1]["inlineData"]["mimeType"],
            "audio/wav"
        );
        assert!(
            body["contents"][0]["parts"][0]["text"]
                .as_str()
                .expect("prompt")
                .contains("'ko'")
        );
    }
}
