//! Thin UniFFI handle for `goat2_client_core::domains::live_voice` (`PAR-01`).
//!
//! ABI Diet Rule:
//! - Signed integers (`i32`/`i64`) ONLY on all UniFFI records, enums, and method signatures.
//! - Compact versioned JSON envelopes (`schema_version: 1`) on [`LiveVoiceSessionHandle`].
//! - Zero plaintext API keys stored in handle state or emitted in `Debug` / errors / snapshots.

use std::sync::{Arc, Mutex, MutexGuard};

use goat2_client_core::domains::live_voice::{
    ByokDirectEndpointKind, ByokProvider, CONSUMER_OAUTH_PROXYING_ALLOWED,
    LIVE_VOICE_SCHEMA_VERSION, LiveV2StartRequest, LiveVoiceDomainError, LiveVoiceEvent,
    LiveVoiceSession, LiveVoiceSettingsPayload, LiveVoiceState, VoicePrewarmRequest,
    VoiceTranscribeRequest, build_byok_key_delete_request, build_byok_key_put_request,
    build_byok_providers_request, build_byok_settings_put_request, build_byok_tts_request,
    build_byok_voices_request, build_live_v2_capabilities_request, build_live_v2_start_request,
    build_voice_prewarm_request, build_voice_transcribe_request, byok_provider_catalog,
    is_live_v2_usable, live_v2_target_ref, normalize_live_v2_route_path,
    parse_byok_config_snapshot, parse_byok_provider_voices, parse_live_v2_capabilities,
    parse_live_v2_started, parse_voice_prewarm_response, parse_voice_transcribe_response,
    validate_byok_api_key, validate_official_provider_url,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

/// Explicit Live Voice v2 session lifecycle state exported across UniFFI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiLiveVoiceState {
    Idle,
    Connecting,
    Listening,
    Thinking,
    Speaking,
    Interrupted,
    Reconnecting,
    Ended,
    Failed,
}

impl From<LiveVoiceState> for FfiLiveVoiceState {
    fn from(value: LiveVoiceState) -> Self {
        match value {
            LiveVoiceState::Idle => Self::Idle,
            LiveVoiceState::Connecting => Self::Connecting,
            LiveVoiceState::Listening => Self::Listening,
            LiveVoiceState::Thinking => Self::Thinking,
            LiveVoiceState::Speaking => Self::Speaking,
            LiveVoiceState::Interrupted => Self::Interrupted,
            LiveVoiceState::Reconnecting => Self::Reconnecting,
            LiveVoiceState::Ended => Self::Ended,
            LiveVoiceState::Failed => Self::Failed,
        }
    }
}

/// Compact versioned JSON envelope returned by [`LiveVoiceSessionHandle`] methods.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLiveVoiceEnvelope {
    pub schema_version: i32,
    pub revision: i64,
    pub state: FfiLiveVoiceState,
    pub payload_json: String,
}

/// Typed UniFFI error for [`LiveVoiceSessionHandle`] (never includes plaintext secrets).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiLiveVoiceError {
    #[error("invalid live voice input `{field}`: {reason}")]
    InvalidInput { field: String, reason: String },
    #[error("BYOK auth rejected ({code}): {reason}")]
    AuthRejected { code: String, reason: String },
    #[error("invalid live voice state transition from {from} on `{event}`: {reason}")]
    InvalidTransition {
        from: String,
        event: String,
        reason: String,
    },
    #[error("live voice protocol error ({code}): {reason}")]
    ProtocolError { code: String, reason: String },
    #[error("live voice serialization error: {reason}")]
    Serialization { reason: String },
    #[error("live voice session lock poisoned")]
    Poisoned,
}

impl From<LiveVoiceDomainError> for FfiLiveVoiceError {
    fn from(err: LiveVoiceDomainError) -> Self {
        match err {
            LiveVoiceDomainError::InvalidInput { field, reason } => {
                Self::InvalidInput { field, reason }
            }
            LiveVoiceDomainError::AuthRejected { code, reason } => Self::AuthRejected {
                code: code.to_owned(),
                reason,
            },
            LiveVoiceDomainError::InvalidTransition {
                from,
                event,
                reason,
            } => Self::InvalidTransition {
                from: from.to_owned(),
                event: event.to_owned(),
                reason,
            },
            LiveVoiceDomainError::ProtocolError { code, reason } => Self::ProtocolError {
                code: code.to_owned(),
                reason,
            },
        }
    }
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
enum ByokRequestCommand {
    Providers,
    SettingsPut {
        settings: LiveVoiceSettingsPayload,
    },
    KeyPut {
        provider: String,
        api_key: String,
    },
    KeyDelete {
        provider: String,
    },
    Voices {
        provider: String,
    },
    Tts {
        text: String,
        #[serde(default)]
        provider: Option<String>,
        #[serde(default)]
        voice: Option<String>,
        #[serde(default)]
        model: Option<String>,
    },
    DirectEndpointUrl {
        provider: String,
        endpoint_kind: ByokDirectEndpointKind,
        #[serde(default)]
        voice: Option<String>,
        #[serde(default)]
        model: Option<String>,
    },
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
enum VoiceHttpCommand {
    LiveV2Capabilities,
    LiveV2Start {
        request: LiveV2StartRequest,
    },
    VoicePrewarm {
        #[serde(default)]
        request: VoicePrewarmRequest,
    },
    VoiceTranscribe {
        request: VoiceTranscribeRequest,
    },
    NormalizeRoute {
        path: String,
    },
    TargetRef {
        thread_id: String,
        #[serde(default)]
        bot_id: Option<String>,
    },
}

fn parse_provider(raw: &str) -> Result<ByokProvider, FfiLiveVoiceError> {
    ByokProvider::parse_slug(raw).ok_or_else(|| FfiLiveVoiceError::InvalidInput {
        field: "provider".to_owned(),
        reason: "unknown BYOK provider".to_owned(),
    })
}

fn to_json_string<T: Serialize>(value: &T) -> Result<String, FfiLiveVoiceError> {
    serde_json::to_string(value).map_err(|_| FfiLiveVoiceError::Serialization {
        reason: "failed to serialize live voice JSON envelope".to_owned(),
    })
}

/// Shared Rust Live Voice v2 + BYOK session controller for iOS and Android.
#[derive(uniffi::Object)]
pub struct LiveVoiceSessionHandle {
    session: Mutex<LiveVoiceSession>,
}

impl LiveVoiceSessionHandle {
    fn lock_session(&self) -> Result<MutexGuard<'_, LiveVoiceSession>, FfiLiveVoiceError> {
        self.session.lock().map_err(|_| FfiLiveVoiceError::Poisoned)
    }

    fn envelope_from_session(
        session: &LiveVoiceSession,
        payload_json: String,
    ) -> FfiLiveVoiceEnvelope {
        FfiLiveVoiceEnvelope {
            schema_version: LIVE_VOICE_SCHEMA_VERSION,
            revision: session.revision(),
            state: session.state().into(),
            payload_json,
        }
    }

    fn apply_event_internal(
        &self,
        event: LiveVoiceEvent,
    ) -> Result<FfiLiveVoiceEnvelope, FfiLiveVoiceError> {
        let mut guard = self.lock_session()?;
        let transition = guard.apply(event)?;
        let payload_json = to_json_string(&transition)?;
        Ok(Self::envelope_from_session(&guard, payload_json))
    }
}

#[uniffi::export]
impl LiveVoiceSessionHandle {
    /// Creates a fresh idle Live Voice v2 session bound to `environment_id`.
    #[uniffi::constructor]
    pub fn new(environment_id: String) -> Arc<Self> {
        Arc::new(Self {
            session: Mutex::new(LiveVoiceSession::new(environment_id)),
        })
    }

    /// Returns the envelope schema version (`1`).
    pub fn schema_version(&self) -> i32 {
        LIVE_VOICE_SCHEMA_VERSION
    }

    /// Returns the current deterministic session state.
    pub fn state(&self) -> Result<FfiLiveVoiceState, FfiLiveVoiceError> {
        let guard = self.lock_session()?;
        Ok(guard.state().into())
    }

    /// Returns the monotonic state revision counter.
    pub fn revision(&self) -> Result<i64, FfiLiveVoiceError> {
        let guard = self.lock_session()?;
        Ok(guard.revision())
    }

    /// Returns a zero-secret JSON snapshot of session state, mic status, and transcript turns.
    pub fn snapshot_json(&self) -> Result<FfiLiveVoiceEnvelope, FfiLiveVoiceError> {
        let guard = self.lock_session()?;
        let snap = guard.snapshot();
        let payload_json = to_json_string(&snap)?;
        Ok(Self::envelope_from_session(&guard, payload_json))
    }

    /// Returns canonical BYOK provider catalog metadata for ElevenLabs, OpenAI, Gemini, and Grok.
    pub fn byok_provider_catalog_json(&self) -> Result<FfiLiveVoiceEnvelope, FfiLiveVoiceError> {
        let guard = self.lock_session()?;
        let payload = json!({
            "schemaVersion": LIVE_VOICE_SCHEMA_VERSION,
            "consumerOauthProxyingAllowed": CONSUMER_OAUTH_PROXYING_ALLOWED,
            "providers": byok_provider_catalog(),
        });
        let payload_json = to_json_string(&payload)?;
        Ok(Self::envelope_from_session(&guard, payload_json))
    }

    /// Ephemerally validates a BYOK API key against strict auth-guard rules without storing or
    /// echoing the plaintext key.
    pub fn validate_byok_key_json(
        &self,
        provider: String,
        raw_api_key: String,
    ) -> Result<FfiLiveVoiceEnvelope, FfiLiveVoiceError> {
        let parsed_provider = parse_provider(&provider)?;
        let validated = validate_byok_api_key(parsed_provider, &raw_api_key)?;
        let header = validated.auth_header();
        let payload = json!({
            "schemaVersion": LIVE_VOICE_SCHEMA_VERSION,
            "valid": true,
            "provider": parsed_provider.slug(),
            "label": parsed_provider.label(),
            "officialHost": parsed_provider.official_host(),
            "authHeaderName": header.name(),
            "usesBearerPrefix": parsed_provider.uses_bearer_prefix(),
            "consumerOauthProxyingAllowed": CONSUMER_OAUTH_PROXYING_ALLOWED,
        });
        drop(header);
        drop(validated);
        let guard = self.lock_session()?;
        let payload_json = to_json_string(&payload)?;
        Ok(Self::envelope_from_session(&guard, payload_json))
    }

    /// Validates that `url` strictly targets `provider`'s pinned official HTTPS/WSS host.
    pub fn validate_provider_url_json(
        &self,
        provider: String,
        url: String,
    ) -> Result<FfiLiveVoiceEnvelope, FfiLiveVoiceError> {
        let parsed_provider = parse_provider(&provider)?;
        let validated_url = validate_official_provider_url(parsed_provider, &url)?;
        let payload = json!({
            "schemaVersion": LIVE_VOICE_SCHEMA_VERSION,
            "valid": true,
            "provider": parsed_provider.slug(),
            "officialHost": parsed_provider.official_host(),
            "normalizedUrl": validated_url.as_str(),
        });
        let guard = self.lock_session()?;
        let payload_json = to_json_string(&payload)?;
        Ok(Self::envelope_from_session(&guard, payload_json))
    }

    /// Builds a validated BYOK Pen HTTP or direct-endpoint request envelope.
    pub fn build_byok_request_json(
        &self,
        request_json: String,
    ) -> Result<FfiLiveVoiceEnvelope, FfiLiveVoiceError> {
        let cmd: ByokRequestCommand =
            serde_json::from_str(&request_json).map_err(|_| FfiLiveVoiceError::InvalidInput {
                field: "request_json".to_owned(),
                reason: "invalid BYOK request command JSON".to_owned(),
            })?;
        let payload = match cmd {
            ByokRequestCommand::Providers => json!({
                "schemaVersion": LIVE_VOICE_SCHEMA_VERSION,
                "request": build_byok_providers_request(),
            }),
            ByokRequestCommand::SettingsPut { settings } => json!({
                "schemaVersion": LIVE_VOICE_SCHEMA_VERSION,
                "request": build_byok_settings_put_request(&settings)?,
            }),
            ByokRequestCommand::KeyPut { provider, api_key } => {
                let api_key = zeroize::Zeroizing::new(api_key);
                let p = parse_provider(&provider)?;
                let req = build_byok_key_put_request(p, api_key.as_str())?;
                json!({
                    "schemaVersion": LIVE_VOICE_SCHEMA_VERSION,
                    "containsSecret": req.contains_secret,
                    "request": {
                        "method": req.method,
                        "path": req.path,
                        "headers": req.headers,
                        "bodyJson": req.expose_body(),
                        "timeoutMs": req.timeout_ms,
                    }
                })
            }
            ByokRequestCommand::KeyDelete { provider } => {
                let p = parse_provider(&provider)?;
                json!({
                    "schemaVersion": LIVE_VOICE_SCHEMA_VERSION,
                    "request": build_byok_key_delete_request(p),
                })
            }
            ByokRequestCommand::Voices { provider } => {
                let p = parse_provider(&provider)?;
                json!({
                    "schemaVersion": LIVE_VOICE_SCHEMA_VERSION,
                    "request": build_byok_voices_request(p),
                })
            }
            ByokRequestCommand::Tts {
                text,
                provider,
                voice,
                model,
            } => {
                let p = match provider.as_deref() {
                    Some(raw) => Some(parse_provider(raw)?),
                    None => None,
                };
                json!({
                    "schemaVersion": LIVE_VOICE_SCHEMA_VERSION,
                    "request": build_byok_tts_request(&text, p, voice.as_deref(), model.as_deref())?,
                })
            }
            ByokRequestCommand::DirectEndpointUrl {
                provider,
                endpoint_kind,
                voice,
                model,
            } => {
                let p = parse_provider(&provider)?;
                let url =
                    p.direct_endpoint_url(endpoint_kind, voice.as_deref(), model.as_deref())?;
                json!({
                    "schemaVersion": LIVE_VOICE_SCHEMA_VERSION,
                    "provider": p.slug(),
                    "officialHost": p.official_host(),
                    "authHeaderName": p.auth_header_name(),
                    "usesBearerPrefix": p.uses_bearer_prefix(),
                    "url": url,
                })
            }
        };
        let guard = self.lock_session()?;
        let payload_json = to_json_string(&payload)?;
        Ok(Self::envelope_from_session(&guard, payload_json))
    }

    /// Builds `/api/speech/live/v2/*`, `/api/voice/prewarm`, `/api/voice/transcribe`, route
    /// normalization, or `targetRef` requests.
    pub fn build_voice_http_request_json(
        &self,
        request_json: String,
    ) -> Result<FfiLiveVoiceEnvelope, FfiLiveVoiceError> {
        let cmd: VoiceHttpCommand =
            serde_json::from_str(&request_json).map_err(|_| FfiLiveVoiceError::InvalidInput {
                field: "request_json".to_owned(),
                reason: "invalid voice HTTP request command JSON".to_owned(),
            })?;
        let payload = match cmd {
            VoiceHttpCommand::LiveV2Capabilities => json!({
                "schemaVersion": LIVE_VOICE_SCHEMA_VERSION,
                "request": build_live_v2_capabilities_request(),
            }),
            VoiceHttpCommand::LiveV2Start { request } => json!({
                "schemaVersion": LIVE_VOICE_SCHEMA_VERSION,
                "request": build_live_v2_start_request(&request)?,
            }),
            VoiceHttpCommand::VoicePrewarm { request } => json!({
                "schemaVersion": LIVE_VOICE_SCHEMA_VERSION,
                "request": build_voice_prewarm_request(&request)?,
            }),
            VoiceHttpCommand::VoiceTranscribe { request } => json!({
                "schemaVersion": LIVE_VOICE_SCHEMA_VERSION,
                "request": build_voice_transcribe_request(&request)?,
            }),
            VoiceHttpCommand::NormalizeRoute { path } => json!({
                "schemaVersion": LIVE_VOICE_SCHEMA_VERSION,
                "path": normalize_live_v2_route_path(&path)?,
            }),
            VoiceHttpCommand::TargetRef { thread_id, bot_id } => {
                let target_ref =
                    live_v2_target_ref(&thread_id, bot_id.as_deref()).ok_or_else(|| {
                        FfiLiveVoiceError::InvalidInput {
                            field: "target_ref".to_owned(),
                            reason: "invalid threadId or botId for Live v2 targetRef".to_owned(),
                        }
                    })?;
                json!({
                    "schemaVersion": LIVE_VOICE_SCHEMA_VERSION,
                    "targetRef": target_ref,
                })
            }
        };
        let guard = self.lock_session()?;
        let payload_json = to_json_string(&payload)?;
        Ok(Self::envelope_from_session(&guard, payload_json))
    }

    /// Parses Live v2, dictation (`/api/voice/prewarm`, `/api/voice/transcribe`), or BYOK HTTP
    /// responses with strict contract bounds.
    pub fn parse_voice_http_response_json(
        &self,
        kind: String,
        status_code: i32,
        body_json: String,
    ) -> Result<FfiLiveVoiceEnvelope, FfiLiveVoiceError> {
        let payload = match kind.trim() {
            "live_v2_capabilities" => {
                let caps = parse_live_v2_capabilities(status_code, &body_json)?;
                json!({
                    "schemaVersion": LIVE_VOICE_SCHEMA_VERSION,
                    "usable": is_live_v2_usable(&caps),
                    "capabilities": caps,
                })
            }
            "live_v2_started" => {
                let started = parse_live_v2_started(status_code, &body_json)?;
                json!({
                    "schemaVersion": LIVE_VOICE_SCHEMA_VERSION,
                    "started": started,
                })
            }
            "voice_prewarm" => {
                let prewarm = parse_voice_prewarm_response(status_code, &body_json)?;
                json!({
                    "schemaVersion": LIVE_VOICE_SCHEMA_VERSION,
                    "prewarm": prewarm,
                })
            }
            "voice_transcribe" => {
                let transcript = parse_voice_transcribe_response(status_code, &body_json)?;
                json!({
                    "schemaVersion": LIVE_VOICE_SCHEMA_VERSION,
                    "transcript": transcript,
                })
            }
            "byok_config_snapshot" => {
                let snapshot = parse_byok_config_snapshot(status_code, &body_json)?;
                json!({
                    "schemaVersion": LIVE_VOICE_SCHEMA_VERSION,
                    "snapshot": snapshot,
                })
            }
            "byok_provider_voices" => {
                let voices = parse_byok_provider_voices(status_code, &body_json)?;
                json!({
                    "schemaVersion": LIVE_VOICE_SCHEMA_VERSION,
                    "voices": voices,
                })
            }
            _ => {
                return Err(FfiLiveVoiceError::InvalidInput {
                    field: "kind".to_owned(),
                    reason: "unsupported voice HTTP response parser kind".to_owned(),
                });
            }
        };
        let guard = self.lock_session()?;
        let payload_json = to_json_string(&payload)?;
        Ok(Self::envelope_from_session(&guard, payload_json))
    }

    /// Applies one JSON-encoded `LiveVoiceEvent` to the full-duplex state machine.
    pub fn dispatch_event_json(
        &self,
        event_json: String,
    ) -> Result<FfiLiveVoiceEnvelope, FfiLiveVoiceError> {
        let event: LiveVoiceEvent =
            serde_json::from_str(&event_json).map_err(|_| FfiLiveVoiceError::InvalidInput {
                field: "event_json".to_owned(),
                reason: "invalid LiveVoiceEvent JSON".to_owned(),
            })?;
        self.apply_event_internal(event)
    }

    /// Triggers barge-in interruption on the active speaking/thinking turn.
    pub fn trigger_barge_in(
        &self,
        reason: Option<String>,
    ) -> Result<FfiLiveVoiceEnvelope, FfiLiveVoiceError> {
        self.apply_event_internal(LiveVoiceEvent::TriggerBargeIn {
            reason,
            expected_output_generation: None,
            expected_turn_id: None,
        })
    }

    /// Immediately tears down the microphone and ends any active session on app background.
    pub fn on_app_backgrounded(&self) -> Result<FfiLiveVoiceEnvelope, FfiLiveVoiceError> {
        self.apply_event_internal(LiveVoiceEvent::AppBackgrounded)
    }

    /// Immediately tears down the microphone and ends any active session on app inactive.
    pub fn on_app_inactive(&self) -> Result<FfiLiveVoiceEnvelope, FfiLiveVoiceError> {
        self.apply_event_internal(LiveVoiceEvent::AppInactive)
    }

    /// Ingests one raw Live v2 WebSocket server frame JSON string.
    pub fn ingest_server_frame(
        &self,
        raw_json: String,
        now_ms: i64,
    ) -> Result<FfiLiveVoiceEnvelope, FfiLiveVoiceError> {
        self.apply_event_internal(LiveVoiceEvent::IngestServerFrame { raw_json, now_ms })
    }

    /// Updates microphone mute state.
    pub fn set_muted(&self, muted: bool) -> Result<FfiLiveVoiceEnvelope, FfiLiveVoiceError> {
        self.apply_event_internal(LiveVoiceEvent::SetMuted { muted })
    }

    /// Cleanly terminates the current Live Voice session.
    pub fn end_session(
        &self,
        reason: Option<String>,
    ) -> Result<FfiLiveVoiceEnvelope, FfiLiveVoiceError> {
        self.apply_event_internal(LiveVoiceEvent::EndSession { reason })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn handle_catalog_and_byok_validation_never_leak_plaintext_keys() {
        let handle = LiveVoiceSessionHandle::new("env-mobile-1".to_owned());
        assert_eq!(handle.schema_version(), 1);
        assert_eq!(handle.state().expect("state"), FfiLiveVoiceState::Idle);

        let cat = handle.byok_provider_catalog_json().expect("catalog");
        assert_eq!(cat.schema_version, 1);
        let cat_val: Value = serde_json::from_str(&cat.payload_json).expect("json");
        assert_eq!(cat_val["consumerOauthProxyingAllowed"], false);
        assert_eq!(cat_val["providers"].as_array().expect("providers").len(), 4);

        let secret = "sk-proj-1234567890abcdefghij";
        let valid = handle
            .validate_byok_key_json("openai".to_owned(), secret.to_owned())
            .expect("valid key");
        assert!(!valid.payload_json.contains(secret));
        let valid_val: Value = serde_json::from_str(&valid.payload_json).expect("json");
        assert_eq!(valid_val["valid"], true);
        assert_eq!(valid_val["authHeaderName"], "authorization");

        // Snapshot after key validation must NEVER contain plaintext key
        let snap = handle.snapshot_json().expect("snap");
        assert!(!snap.payload_json.contains(secret));

        // Consumer OAuth JWT rejected without echoing token
        let jwt =
            "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.signaturevalue12345";
        let err = handle
            .validate_byok_key_json("openai".to_owned(), jwt.to_owned())
            .expect_err("must reject JWT");
        assert!(matches!(err, FfiLiveVoiceError::AuthRejected { .. }));
        assert!(!err.to_string().contains(jwt));

        // Official URL guard rejects lookalike host
        assert!(
            handle
                .validate_provider_url_json(
                    "xai".to_owned(),
                    "wss://api.x.ai/v1/realtime".to_owned(),
                )
                .is_ok()
        );
        assert!(
            handle
                .validate_provider_url_json(
                    "xai".to_owned(),
                    "wss://api.x.ai.evil.com/v1/realtime".to_owned(),
                )
                .is_err()
        );
    }

    #[test]
    fn handle_drives_full_duplex_barge_in_background_teardown_and_http_parsers() {
        let handle = LiveVoiceSessionHandle::new("env-mobile-1".to_owned());

        // Route normalization & voice dictation HTTP parsers
        let norm = handle
            .build_voice_http_request_json(
                json!({ "kind": "normalize_route", "path": "/api/voice/live-v2/sessions" })
                    .to_string(),
            )
            .expect("normalize");
        assert!(norm.payload_json.contains("/api/speech/live/v2/sessions"));

        let prewarm_resp = handle
            .parse_voice_http_response_json(
                "voice_prewarm".to_owned(),
                200,
                r#"{"ok":true,"ready":true}"#.to_owned(),
            )
            .expect("prewarm");
        assert!(prewarm_resp.payload_json.contains("\"ready\":true"));

        let transcribe_resp = handle
            .parse_voice_http_response_json(
                "voice_transcribe".to_owned(),
                200,
                r#"{"text":"  hello world  "}"#.to_owned(),
            )
            .expect("transcribe");
        assert!(transcribe_resp.payload_json.contains("\"hello world\""));

        // Connect -> Speaking -> Barge-in -> AppBackgrounded immediate mic teardown
        handle
            .dispatch_event_json(
                json!({
                    "type": "begin_connect",
                    "targetRef": "thread:thr_1",
                    "provider": "gemini",
                    "voice": "Kore"
                })
                .to_string(),
            )
            .expect("begin connect");
        handle
            .dispatch_event_json(
                json!({
                    "type": "session_started",
                    "started": {
                        "sessionId": "sess-ffi-1",
                        "epoch": "ep-ffi-1",
                        "scopeRevision": 1,
                        "acceptedFeatures": {
                            "canType": true,
                            "canSaveSummary": false,
                            "workScopes": ["thread"],
                            "playbackFeedback": true,
                            "observations": []
                        },
                        "media": { "kind": "gemini_pcm", "format": "pcm16", "sampleRateHz": 16000 },
                        "expiresAt": 1900000000000_i64
                    }
                })
                .to_string(),
            )
            .expect("session started");
        let conn = handle
            .dispatch_event_json(json!({ "type": "media_connected" }).to_string())
            .expect("media connected");
        assert_eq!(conn.state, FfiLiveVoiceState::Listening);

        let speak = handle
            .ingest_server_frame(
                json!({
                    "v": 2,
                    "sessionId": "sess-ffi-1",
                    "epoch": "ep-ffi-1",
                    "seq": 1,
                    "scopeRevision": 1,
                    "payload": {
                        "kind": "phase",
                        "turnId": "t-1",
                        "outputGeneration": "gen-1",
                        "input": "listening",
                        "output": "playing"
                    }
                })
                .to_string(),
                1_000,
            )
            .expect("speaking");
        assert_eq!(speak.state, FfiLiveVoiceState::Speaking);

        let barge = handle
            .trigger_barge_in(Some("user_spoke".to_owned()))
            .expect("barge in");
        assert_eq!(barge.state, FfiLiveVoiceState::Interrupted);
        assert!(barge.payload_json.contains("cut_local_audio"));

        let bg = handle.on_app_backgrounded().expect("backgrounded");
        assert_eq!(bg.state, FfiLiveVoiceState::Ended);
        assert!(bg.payload_json.contains("teardown_microphone"));
        assert!(bg.payload_json.contains("\"micActive\":false"));
        assert!(handle.revision().expect("rev") >= 5);
    }
}
