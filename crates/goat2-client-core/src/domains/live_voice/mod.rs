//! Shared Rust Live Voice v2 + BYOK protocol, auth-guard, and full-duplex state machine (`PAR-01`).
//!
//! Disjoint lane ownership: `Wave-Arch-Rust-LiveVoice` owns
//! `crates/goat2-client-core/src/domains/live_voice/**` and
//! `crates/goat2-client-ffi/src/domains_parity_ffi/live_voice.rs`.
//!
//! Security invariants:
//! - `CONSUMER_OAUTH_PROXYING_ALLOWED == false` always: consumer OAuth tokens, JWTs,
//!   refresh tokens, and session cookies are rejected fail-closed.
//! - Plaintext BYOK API keys are NEVER persisted in session state, NEVER emitted in
//!   `Debug` output, and NEVER included in state snapshots or error messages.
//! - Official provider endpoints are pinned to exact HTTPS/WSS allowlisted hosts.

pub mod byok;
mod byok_auth;
pub mod protocol;
mod protocol_types;
pub mod state;
mod state_frames;
mod state_types;
mod voice_http;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_state;

use thiserror::Error;

/// Version tag stamped into every compact JSON envelope exchanged across UniFFI.
pub const LIVE_VOICE_SCHEMA_VERSION: i32 = 1;

/// Structural invariant: consumer OAuth token proxying is permanently forbidden.
pub const CONSUMER_OAUTH_PROXYING_ALLOWED: bool = false;

/// Domain-level error for Live Voice v2, dictation HTTP, BYOK validation, and state transitions.
///
/// Error messages NEVER include plaintext API keys or raw sensitive headers.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum LiveVoiceDomainError {
    #[error("invalid live voice input `{field}`: {reason}")]
    InvalidInput { field: String, reason: String },
    #[error("BYOK authentication rejected ({code}): {reason}")]
    AuthRejected { code: &'static str, reason: String },
    #[error("invalid live voice state transition from {from} on `{event}`: {reason}")]
    InvalidTransition {
        from: &'static str,
        event: &'static str,
        reason: String,
    },
    #[error("live voice protocol error ({code}): {reason}")]
    ProtocolError { code: &'static str, reason: String },
}

impl LiveVoiceDomainError {
    pub fn invalid_input(field: impl Into<String>, reason: impl Into<String>) -> Self {
        Self::InvalidInput {
            field: field.into(),
            reason: reason.into(),
        }
    }

    pub fn auth_rejected(code: &'static str, reason: impl Into<String>) -> Self {
        Self::AuthRejected {
            code,
            reason: reason.into(),
        }
    }

    pub fn invalid_transition(
        from: &'static str,
        event: &'static str,
        reason: impl Into<String>,
    ) -> Self {
        Self::InvalidTransition {
            from,
            event,
            reason: reason.into(),
        }
    }

    pub fn protocol_error(code: &'static str, reason: impl Into<String>) -> Self {
        Self::ProtocolError {
            code,
            reason: reason.into(),
        }
    }
}

pub use byok::{
    ALL_BYOK_PROVIDERS, ByokAuthHeader, ByokDirectEndpointKind, ByokDirectRequestSpec,
    ByokProvider, ByokProviderMetadata, ByokVoiceOption, RedactedHttpRequest, ValidatedByokApiKey,
    build_byok_key_delete_request, build_byok_key_put_request, build_byok_providers_request,
    build_byok_settings_put_request, build_byok_tts_request, build_byok_voices_request,
    build_direct_provider_auth_spec, byok_provider_catalog, is_safe_model_id, is_safe_voice_id,
    validate_byok_api_key, validate_official_provider_url,
};
pub use protocol::{
    LIVE_V2_CAPABILITIES_ALIAS_PATH, LIVE_V2_CAPABILITIES_PATH, LIVE_V2_SESSIONS_ALIAS_PATH,
    LIVE_V2_SESSIONS_PATH, LIVE_V2_WS_PATH_PREFIX, LiveV2AcceptedFeatures, LiveV2Capabilities,
    LiveV2Caption, LiveV2CaptionOp, LiveV2Code, LiveV2ControlKind, LiveV2InputPhase, LiveV2Media,
    LiveV2Offer, LiveV2OutputPhase, LiveV2Payload, LiveV2Phase, LiveV2Role, LiveV2ServerFrame,
    LiveV2SessionBinding, LiveV2StartRequest, LiveV2Started, LiveVoiceByokConfigSnapshot,
    LiveVoiceByokKeySource, LiveVoiceByokProviderStatus, LiveVoiceHearingProvider,
    LiveVoiceHttpMethod, LiveVoiceHttpRequest, LiveVoiceSettingsPayload, LiveVoiceSpeakingProvider,
    VOICE_PREWARM_PATH, VOICE_TRANSCRIBE_PATH, VoicePrewarmRequest, VoicePrewarmResponse,
    VoiceTranscribeRequest, VoiceTranscribeResponse, build_live_v2_capabilities_request,
    build_live_v2_control_frame, build_live_v2_start_request, build_voice_prewarm_request,
    build_voice_transcribe_request, is_live_v2_usable, live_v2_error_cause, live_v2_target_ref,
    normalize_live_v2_route_path, parse_byok_config_snapshot, parse_byok_provider_voices,
    parse_live_v2_capabilities, parse_live_v2_server_frame, parse_live_v2_start_refusal,
    parse_live_v2_started, parse_voice_prewarm_response, parse_voice_transcribe_response,
};
pub use state::{
    LiveVoiceAction, LiveVoiceEvent, LiveVoiceSession, LiveVoiceSessionSnapshot, LiveVoiceState,
    LiveVoiceTranscriptTurn, LiveVoiceTransitionResult,
};
