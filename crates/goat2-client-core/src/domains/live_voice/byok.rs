//! BYOK Live Voice provider catalog, strict auth-guard validation, official host/URL
//! guardrails, and safe request/auth builders for ElevenLabs, OpenAI, Gemini, and Grok (xAI).
//!
//! Parity references:
//! - `crates/goat2-host-speech/src/speech/realtime/auth_guard.rs`
//! - `crates/goat2-host-speech/src/speech/realtime/byok_vault.rs`
//! - `crates/goat2-host-speech/src/speech/realtime/byok_http.rs`
//! - `crates/goat2-host-speech/src/speech/realtime/modular_stt.rs`
//! - `crates/goat2-host-speech/src/speech/realtime/modular_tts.rs`
//! - `apps/mobile/src/connection/liveVoiceByokApi.ts`

use serde::{Deserialize, Serialize};

use super::{CONSUMER_OAUTH_PROXYING_ALLOWED, LiveVoiceDomainError};

pub use super::byok_auth::{
    ByokAuthHeader, ByokDirectRequestSpec, RedactedHttpRequest, ValidatedByokApiKey,
    build_byok_key_delete_request, build_byok_key_put_request, build_byok_providers_request,
    build_byok_settings_put_request, build_byok_tts_request, build_byok_voices_request,
    build_direct_provider_auth_spec, validate_byok_api_key, validate_official_provider_url,
};

/// Minimum plausible length for an explicit BYOK provider API key.
pub const MIN_BYOK_API_KEY_LEN: usize = 20;
/// Maximum allowed length for an explicit BYOK provider API key.
pub const MAX_BYOK_API_KEY_LEN: usize = 512;
/// Hard cap on TTS input length matching `modular_tts.rs::MAX_TTS_TEXT_CHARS`.
pub const MAX_BYOK_TTS_TEXT_CHARS: usize = 4096;
/// Hard cap on per-provider override entries in settings (`byok_http.rs`).
pub const MAX_BYOK_SETTINGS_ENTRIES: usize = 16;

pub const BYOK_PROVIDERS_PATH: &str = "/api/speech/live/providers";
pub const BYOK_SETTINGS_PATH: &str = "/api/speech/live/settings";
pub const BYOK_TTS_PATH: &str = "/api/speech/live/tts";

pub const DEFAULT_ELEVENLABS_VOICE_ID: &str = "JBFqnCBsd6RMkjVDRZzb";
pub const DEFAULT_OPENAI_VOICE_ID: &str = "marin";
pub const DEFAULT_GEMINI_VOICE_ID: &str = "Kore";
pub const DEFAULT_XAI_VOICE_ID: &str = "eve";

pub const DEFAULT_OPENAI_REALTIME_MODEL: &str = "gpt-realtime";
pub const DEFAULT_GEMINI_LIVE_MODEL: &str = "gemini-2.5-flash-native-audio-preview-12-2025";
pub const DEFAULT_XAI_REALTIME_MODEL: &str = "grok-voice-latest";

pub const DEFAULT_ELEVENLABS_STT_MODEL: &str = "scribe_v2";
pub const DEFAULT_OPENAI_STT_MODEL: &str = "gpt-4o-mini-transcribe";
pub const DEFAULT_GEMINI_STT_MODEL: &str = "gemini-2.5-flash";
pub const DEFAULT_XAI_STT_MODEL: &str = "grok-voice-latest";

pub const DEFAULT_ELEVENLABS_TTS_MODEL: &str = "eleven_flash_v2_5";
pub const DEFAULT_OPENAI_TTS_MODEL: &str = "gpt-4o-mini-tts";
pub const DEFAULT_GEMINI_TTS_MODEL: &str = "gemini-2.5-flash-preview-tts";
pub const DEFAULT_XAI_TTS_MODEL: &str = "grok-voice-latest";

/// Canonical BYOK providers supported for Live Voice v2 & Modular Voice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ByokProvider {
    Elevenlabs,
    Openai,
    Gemini,
    Xai,
}

/// All four BYOK providers in canonical display order.
pub const ALL_BYOK_PROVIDERS: [ByokProvider; 4] = [
    ByokProvider::Elevenlabs,
    ByokProvider::Openai,
    ByokProvider::Gemini,
    ByokProvider::Xai,
];

/// Upstream endpoint category for direct official provider validation/building.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ByokDirectEndpointKind {
    Realtime,
    Stt,
    Tts,
    Voices,
}

/// Curated or host-returned voice option for a BYOK provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ByokVoiceOption {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
}

/// Static canonical metadata for one BYOK provider (zero secret fields).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ByokProviderMetadata {
    pub provider: ByokProvider,
    pub slug: &'static str,
    pub label: &'static str,
    pub official_host: &'static str,
    pub auth_header_name: &'static str,
    pub uses_bearer_prefix: bool,
    pub env_var_names: Vec<&'static str>,
    pub supports_realtime: bool,
    pub supports_stt: bool,
    pub supports_tts: bool,
    pub default_voice: &'static str,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_realtime_model: Option<&'static str>,
    pub default_stt_model: &'static str,
    pub default_tts_model: &'static str,
    pub consumer_oauth_proxying_allowed: bool,
    pub curated_voices: Vec<ByokVoiceOption>,
}

impl ByokProvider {
    pub fn parse_slug(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "elevenlabs" => Some(Self::Elevenlabs),
            "openai" => Some(Self::Openai),
            "gemini" | "google" => Some(Self::Gemini),
            "xai" | "grok" => Some(Self::Xai),
            _ => None,
        }
    }

    pub const fn slug(self) -> &'static str {
        match self {
            Self::Elevenlabs => "elevenlabs",
            Self::Openai => "openai",
            Self::Gemini => "gemini",
            Self::Xai => "xai",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Elevenlabs => "ElevenLabs",
            Self::Openai => "OpenAI",
            Self::Gemini => "Gemini",
            Self::Xai => "Grok (xAI)",
        }
    }

    pub const fn official_host(self) -> &'static str {
        match self {
            Self::Elevenlabs => "api.elevenlabs.io",
            Self::Openai => "api.openai.com",
            Self::Gemini => "generativelanguage.googleapis.com",
            Self::Xai => "api.x.ai",
        }
    }

    pub const fn auth_header_name(self) -> &'static str {
        match self {
            Self::Openai | Self::Xai => "authorization",
            Self::Elevenlabs => "xi-api-key",
            Self::Gemini => "x-goog-api-key",
        }
    }

    pub const fn uses_bearer_prefix(self) -> bool {
        matches!(self, Self::Openai | Self::Xai)
    }

    pub const fn env_var_names(self) -> &'static [&'static str] {
        match self {
            Self::Elevenlabs => &["ELEVENLABS_API_KEY"],
            Self::Openai => &["OPENAI_API_KEY"],
            Self::Gemini => &["GEMINI_API_KEY"],
            Self::Xai => &["XAI_API_KEY", "GROK_API_KEY"],
        }
    }

    pub const fn supports_realtime(self) -> bool {
        !matches!(self, Self::Elevenlabs)
    }

    pub const fn default_voice(self) -> &'static str {
        match self {
            Self::Elevenlabs => DEFAULT_ELEVENLABS_VOICE_ID,
            Self::Openai => DEFAULT_OPENAI_VOICE_ID,
            Self::Gemini => DEFAULT_GEMINI_VOICE_ID,
            Self::Xai => DEFAULT_XAI_VOICE_ID,
        }
    }

    pub const fn default_realtime_model(self) -> Option<&'static str> {
        match self {
            Self::Elevenlabs => None,
            Self::Openai => Some(DEFAULT_OPENAI_REALTIME_MODEL),
            Self::Gemini => Some(DEFAULT_GEMINI_LIVE_MODEL),
            Self::Xai => Some(DEFAULT_XAI_REALTIME_MODEL),
        }
    }

    pub const fn default_stt_model(self) -> &'static str {
        match self {
            Self::Elevenlabs => DEFAULT_ELEVENLABS_STT_MODEL,
            Self::Openai => DEFAULT_OPENAI_STT_MODEL,
            Self::Gemini => DEFAULT_GEMINI_STT_MODEL,
            Self::Xai => DEFAULT_XAI_STT_MODEL,
        }
    }

    pub const fn default_tts_model(self) -> &'static str {
        match self {
            Self::Elevenlabs => DEFAULT_ELEVENLABS_TTS_MODEL,
            Self::Openai => DEFAULT_OPENAI_TTS_MODEL,
            Self::Gemini => DEFAULT_GEMINI_TTS_MODEL,
            Self::Xai => DEFAULT_XAI_TTS_MODEL,
        }
    }

    pub fn curated_voices(self) -> Vec<ByokVoiceOption> {
        let mk = |id: &str, name: &str, category: &str| ByokVoiceOption {
            id: id.to_owned(),
            name: name.to_owned(),
            category: Some(category.to_owned()),
        };
        match self {
            Self::Elevenlabs => vec![
                mk("JBFqnCBsd6RMkjVDRZzb", "George", "premade"),
                mk("21m00Tcm4TlvDq8ikWAM", "Rachel", "premade"),
                mk("EXAVITQu4vr4xnSDxMaL", "Sarah", "premade"),
                mk("TX3LPaxmHKxFdv7VOQHJ", "Liam", "premade"),
                mk("pNInz6obpgDQGcFmaJgB", "Adam", "premade"),
                mk("Xb7hH8MSUJpSbSDYk0k2", "Alice", "premade"),
                mk("cgSgspJ2msm6clMCkdW9", "Jessica", "premade"),
                mk("cjVigY5qzO86Huf0OWal", "Eric", "premade"),
            ],
            Self::Openai => [
                ("marin", "Marin"),
                ("alloy", "Alloy"),
                ("ash", "Ash"),
                ("ballad", "Ballad"),
                ("cedar", "Cedar"),
                ("coral", "Coral"),
                ("echo", "Echo"),
                ("sage", "Sage"),
                ("shimmer", "Shimmer"),
                ("verse", "Verse"),
            ]
            .into_iter()
            .map(|(id, name)| mk(id, name, "realtime"))
            .collect(),
            Self::Gemini => [
                "Kore", "Zephyr", "Puck", "Charon", "Fenrir", "Aoede", "Leda", "Orus",
            ]
            .into_iter()
            .map(|v| mk(v, v, "prebuilt"))
            .collect(),
            Self::Xai => [
                ("eve", "Eve"),
                ("ara", "Ara"),
                ("rex", "Rex"),
                ("sal", "Sal"),
                ("leo", "Leo"),
            ]
            .into_iter()
            .map(|(id, name)| mk(id, name, "realtime"))
            .collect(),
        }
    }

    pub fn metadata(self) -> ByokProviderMetadata {
        ByokProviderMetadata {
            provider: self,
            slug: self.slug(),
            label: self.label(),
            official_host: self.official_host(),
            auth_header_name: self.auth_header_name(),
            uses_bearer_prefix: self.uses_bearer_prefix(),
            env_var_names: self.env_var_names().to_vec(),
            supports_realtime: self.supports_realtime(),
            supports_stt: true,
            supports_tts: true,
            default_voice: self.default_voice(),
            default_realtime_model: self.default_realtime_model(),
            default_stt_model: self.default_stt_model(),
            default_tts_model: self.default_tts_model(),
            consumer_oauth_proxying_allowed: CONSUMER_OAUTH_PROXYING_ALLOWED,
            curated_voices: self.curated_voices(),
        }
    }

    /// Resolves the pinned official HTTPS/WSS endpoint URL for `kind`.
    pub fn direct_endpoint_url(
        self,
        kind: ByokDirectEndpointKind,
        voice_override: Option<&str>,
        model_override: Option<&str>,
    ) -> Result<String, LiveVoiceDomainError> {
        let voice = match voice_override.map(str::trim).filter(|v| !v.is_empty()) {
            Some(v) if is_safe_voice_id(v) => v,
            Some(_) => {
                return Err(LiveVoiceDomainError::invalid_input(
                    "voice",
                    "voice identifier contains disallowed characters",
                ));
            }
            None => self.default_voice(),
        };
        let check_model = |default_model: &'static str| -> Result<&str, LiveVoiceDomainError> {
            match model_override.map(str::trim).filter(|m| !m.is_empty()) {
                Some(m) if is_safe_model_id(m) => Ok(m),
                Some(_) => Err(LiveVoiceDomainError::invalid_input(
                    "model",
                    "model identifier contains disallowed characters",
                )),
                None => Ok(default_model),
            }
        };

        let url = match (self, kind) {
            (Self::Elevenlabs, ByokDirectEndpointKind::Stt) => {
                "https://api.elevenlabs.io/v1/speech-to-text".to_owned()
            }
            (Self::Elevenlabs, ByokDirectEndpointKind::Tts) => {
                format!("https://api.elevenlabs.io/v1/text-to-speech/{voice}/stream")
            }
            (Self::Elevenlabs, ByokDirectEndpointKind::Voices) => {
                "https://api.elevenlabs.io/v1/voices".to_owned()
            }
            (Self::Elevenlabs, ByokDirectEndpointKind::Realtime) => {
                return Err(LiveVoiceDomainError::invalid_input(
                    "endpoint",
                    "ElevenLabs supports modular STT/TTS only, not direct realtime WebRTC/WS",
                ));
            }
            (Self::Openai, ByokDirectEndpointKind::Realtime) => {
                "https://api.openai.com/v1/realtime/calls".to_owned()
            }
            (Self::Openai, ByokDirectEndpointKind::Stt) => {
                "https://api.openai.com/v1/audio/transcriptions".to_owned()
            }
            (Self::Openai, ByokDirectEndpointKind::Tts) => {
                "https://api.openai.com/v1/audio/speech".to_owned()
            }
            (Self::Gemini, ByokDirectEndpointKind::Realtime) => {
                "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent".to_owned()
            }
            (Self::Gemini, ByokDirectEndpointKind::Stt) => {
                let m = check_model(DEFAULT_GEMINI_STT_MODEL)?;
                format!("https://generativelanguage.googleapis.com/v1beta/models/{m}:generateContent")
            }
            (Self::Gemini, ByokDirectEndpointKind::Tts) => {
                let m = check_model(DEFAULT_GEMINI_TTS_MODEL)?;
                format!("https://generativelanguage.googleapis.com/v1beta/models/{m}:generateContent")
            }
            (Self::Xai, ByokDirectEndpointKind::Realtime) => {
                "wss://api.x.ai/v1/realtime".to_owned()
            }
            (Self::Xai, ByokDirectEndpointKind::Stt) => {
                "https://api.x.ai/v1/audio/transcriptions".to_owned()
            }
            (Self::Xai, ByokDirectEndpointKind::Tts) => "https://api.x.ai/v1/tts".to_owned(),
            (Self::Openai | Self::Gemini | Self::Xai, ByokDirectEndpointKind::Voices) => {
                return Err(LiveVoiceDomainError::invalid_input(
                    "endpoint",
                    "provider uses curated voice catalog rather than a remote voices endpoint",
                ));
            }
        };
        validate_official_provider_url(self, &url)?;
        Ok(url)
    }
}

/// Returns canonical metadata for all 4 BYOK Live Voice providers.
pub fn byok_provider_catalog() -> Vec<ByokProviderMetadata> {
    ALL_BYOK_PROVIDERS
        .into_iter()
        .map(ByokProvider::metadata)
        .collect()
}

/// Validates a model identifier matching host `byok_http.rs` / `modular_tts.rs` constraints.
pub fn is_safe_model_id(model: &str) -> bool {
    !model.is_empty()
        && model != "."
        && model != ".."
        && model.len() <= 128
        && model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// Validates a voice identifier matching host `modular_tts.rs::is_safe_voice`.
pub fn is_safe_voice_id(voice: &str) -> bool {
    !voice.is_empty()
        && voice.len() <= 64
        && voice
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
