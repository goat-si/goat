//! Comprehensive unit tests for `goat2_client_core::domains::live_voice`.

use std::collections::BTreeMap;

use serde_json::json;

use super::byok::{
    ALL_BYOK_PROVIDERS, ByokDirectEndpointKind, ByokProvider, build_byok_key_delete_request,
    build_byok_key_put_request, build_byok_providers_request, build_byok_settings_put_request,
    build_byok_tts_request, build_byok_voices_request, build_direct_provider_auth_spec,
    byok_provider_catalog, validate_byok_api_key, validate_official_provider_url,
};
use super::protocol::{
    LIVE_V2_CAPABILITIES_ALIAS_PATH, LIVE_V2_CAPABILITIES_PATH, LIVE_V2_SESSIONS_ALIAS_PATH,
    LIVE_V2_SESSIONS_PATH, LiveV2Code, LiveV2Format, LiveV2Offer, LiveV2StartRequest,
    LiveVoiceHearingProvider, LiveVoiceHttpMethod, LiveVoiceSettingsPayload,
    LiveVoiceSpeakingProvider, VOICE_PREWARM_PATH, VOICE_TRANSCRIBE_PATH, VoicePrewarmRequest,
    VoiceTranscribeRequest, build_live_v2_capabilities_request, build_live_v2_start_request,
    build_voice_prewarm_request, build_voice_transcribe_request, is_live_v2_usable,
    live_v2_error_cause, live_v2_target_ref, normalize_live_v2_route_path,
    parse_byok_config_snapshot, parse_live_v2_capabilities, parse_live_v2_start_refusal,
    parse_live_v2_started, parse_voice_prewarm_response, parse_voice_transcribe_response,
};
use super::{CONSUMER_OAUTH_PROXYING_ALLOWED, LiveVoiceDomainError};

#[test]
fn byok_provider_catalog_covers_all_four_providers_with_safe_metadata() {
    const { assert!(!CONSUMER_OAUTH_PROXYING_ALLOWED) };
    let catalog = byok_provider_catalog();
    assert_eq!(catalog.len(), 4);
    assert_eq!(
        catalog.iter().map(|m| m.provider).collect::<Vec<_>>(),
        ALL_BYOK_PROVIDERS
    );
    assert_eq!(ByokProvider::parse_slug("grok"), Some(ByokProvider::Xai));
    assert_eq!(
        ByokProvider::parse_slug("google"),
        Some(ByokProvider::Gemini)
    );
    assert_eq!(ByokProvider::parse_slug("unknown"), None);
    for meta in catalog {
        assert!(!meta.consumer_oauth_proxying_allowed);
        let account = meta.provider == ByokProvider::Elevenlabs;
        assert_eq!(meta.curated_voices.is_empty(), account);
        assert_eq!(meta.default_voice.is_empty(), account);
        assert!(!meta.official_host.is_empty());
    }
}

#[test]
fn byok_auth_guard_accepts_valid_keys_and_redacts_all_debug_surfaces() {
    let cases = [
        (
            ByokProvider::Openai,
            "sk-proj-1234567890abcdefghij",
            "authorization",
            "Bearer sk-proj-1234567890abcdefghij",
            ByokDirectEndpointKind::Realtime,
        ),
        (
            ByokProvider::Elevenlabs,
            "sk_1234567890abcdef1234567890abcdef",
            "xi-api-key",
            "sk_1234567890abcdef1234567890abcdef",
            ByokDirectEndpointKind::Tts,
        ),
        (
            ByokProvider::Elevenlabs,
            "0123456789abcdef0123456789abcdef",
            "xi-api-key",
            "0123456789abcdef0123456789abcdef",
            ByokDirectEndpointKind::Stt,
        ),
        (
            ByokProvider::Gemini,
            "AIzaSyD-1234567890abcdefghijklm",
            "x-goog-api-key",
            "AIzaSyD-1234567890abcdefghijklm",
            ByokDirectEndpointKind::Realtime,
        ),
        (
            ByokProvider::Gemini,
            "AQ.Abcdef1234567890abcdefghijklm",
            "x-goog-api-key",
            "AQ.Abcdef1234567890abcdefghijklm",
            ByokDirectEndpointKind::Tts,
        ),
        (
            ByokProvider::Xai,
            "xai-1234567890abcdefghij1234567890",
            "authorization",
            "Bearer xai-1234567890abcdefghij1234567890",
            ByokDirectEndpointKind::Realtime,
        ),
    ];

    for (provider, sample, expected_header, expected_val, endpoint) in cases {
        let key = validate_byok_api_key(provider, sample).expect("valid key");
        assert!(!format!("{key:?}").contains(sample));
        assert!(format!("{key:?}").contains("<redacted-api-key>"));

        let header = key.auth_header();
        assert_eq!(header.name(), expected_header);
        assert_eq!(header.expose_value(), expected_val);
        assert!(!format!("{header:?}").contains(sample));

        let voice = (endpoint == ByokDirectEndpointKind::Tts).then_some("custom_id");
        let direct =
            build_direct_provider_auth_spec(provider, endpoint, sample, voice, None).expect("spec");
        assert!(!format!("{direct:?}").contains(sample));

        let put_req = build_byok_key_put_request(provider, sample).expect("put key");
        assert_eq!(put_req.method, LiveVoiceHttpMethod::Put);
        assert!(put_req.contains_secret);
        assert!(!format!("{put_req:?}").contains(sample));
        assert!(format!("{put_req:?}").contains("<redacted-secret-body>"));
    }
}

#[test]
fn byok_auth_guard_rejects_consumer_oauth_header_injection_and_cross_provider_keys() {
    let oauth_samples = [
        "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.signaturevalue12345",
        "sess-abcdef1234567890abcdef123456",
        "ya29.a0AfH6SMC1234567890abcdefghijk",
        "1//04abcdef1234567890abcdefghijklm",
        "rt_abcdef1234567890abcdefghijklm",
        "at_abcdef1234567890abcdefghijklm",
        "AQ.Abcdef1234567890abcdefghijklm",
        "Bearer sk-proj-1234567890abcdefghij",
        "__Secure-next-auth.session-token=abc",
    ];
    for sample in oauth_samples {
        let err = validate_byok_api_key(ByokProvider::Openai, sample).expect_err("must reject");
        assert!(
            matches!(
                err,
                LiveVoiceDomainError::AuthRejected {
                    code: "consumer_oauth_forbidden",
                    ..
                }
            ),
            "unexpected error for {sample}: {err:?}"
        );
    }

    // Header injection & cross-provider keys
    assert!(matches!(
        validate_byok_api_key(ByokProvider::Openai, "sk-proj-1234567890\r\nX-Evil: 1"),
        Err(LiveVoiceDomainError::AuthRejected {
            code: "invalid_characters",
            ..
        })
    ));
    assert!(matches!(
        validate_byok_api_key(ByokProvider::Openai, "AIzaSyD-1234567890abcdefghijklm"),
        Err(LiveVoiceDomainError::AuthRejected {
            code: "invalid_provider_format",
            ..
        })
    ));
    assert!(matches!(
        validate_byok_api_key(ByokProvider::Elevenlabs, "sk-proj-1234567890abcdefghij"),
        Err(LiveVoiceDomainError::AuthRejected {
            code: "invalid_provider_format",
            ..
        })
    ));
    assert!(matches!(
        validate_byok_api_key(ByokProvider::Xai, "sk_1234567890abcdef1234567890abcdef"),
        Err(LiveVoiceDomainError::AuthRejected {
            code: "invalid_provider_format",
            ..
        })
    ));
}

#[test]
fn official_provider_url_guard_enforces_exact_hosts_tls_and_no_secret_query() {
    assert!(
        validate_official_provider_url(
            ByokProvider::Openai,
            "https://api.openai.com/v1/realtime/calls"
        )
        .is_ok()
    );
    assert!(validate_official_provider_url(
        ByokProvider::Gemini,
        "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent"
    )
    .is_ok());
    assert!(
        validate_official_provider_url(ByokProvider::Xai, "wss://api.x.ai/v1/realtime").is_ok()
    );
    let endpoint = |kind| ByokProvider::Elevenlabs.direct_endpoint_url(kind, None, None);
    assert_eq!(
        endpoint(ByokDirectEndpointKind::Voices).unwrap(),
        "https://api.elevenlabs.io/v1/voices"
    );
    assert!(endpoint(ByokDirectEndpointKind::Tts).is_err());

    for bad_url in [
        "http://api.openai.com/v1/realtime/calls",
        "ws://api.x.ai/v1/realtime",
        "https://api.openai.com.evil.com/v1/realtime/calls",
        "https://evil.api.openai.com/v1/realtime/calls",
        "https://user:pass@api.openai.com/v1/realtime/calls",
        "https://api.openai.com:8443/v1/realtime/calls",
        "https://api.openai.com/v1/../admin",
        "https://api.openai.com/v1/realtime/calls?api_key=sk-12345678901234567890",
        "https://api.openai.com/v1/realtime/calls?xi-api-key=secret",
        "https://api.openai.com/v1/realtime/calls#frag",
        "https://127.0.0.1/v1/realtime/calls",
    ] {
        assert!(
            validate_official_provider_url(ByokProvider::Openai, bad_url).is_err(),
            "must reject {bad_url}"
        );
    }
}

#[test]
fn byok_pen_http_builders_and_snapshot_parser_enforce_invariants() {
    assert_eq!(
        build_byok_providers_request().path,
        "/api/speech/live/providers"
    );
    assert_eq!(
        build_byok_key_delete_request(ByokProvider::Xai).path,
        "/api/speech/live/providers/xai/key"
    );
    assert_eq!(
        build_byok_voices_request(ByokProvider::Elevenlabs).path,
        "/api/speech/live/providers/elevenlabs/voices"
    );

    let mut voices = BTreeMap::new();
    voices.insert("grok".to_owned(), "eve".to_owned());
    let settings_req = build_byok_settings_put_request(&LiveVoiceSettingsPayload {
        hearing_provider: LiveVoiceHearingProvider::Elevenlabs,
        speaking_provider: LiveVoiceSpeakingProvider::Xai,
        voices,
        models: BTreeMap::new(),
    })
    .expect("valid settings");
    assert!(
        settings_req
            .body_json
            .as_deref()
            .is_some_and(|b| b.contains("\"xai\":\"eve\""))
    );

    let tts = build_byok_tts_request(
        "Hello GOAT",
        Some(ByokProvider::Openai),
        Some("marin"),
        None,
    )
    .expect("tts");
    assert_eq!(tts.path, "/api/speech/live/tts");
    assert!(build_byok_tts_request("   ", None, None, None).is_err());

    let bad_snap = json!({
        "consumerOauthProxyingAllowed": true,
        "providers": [],
        "settings": {}
    })
    .to_string();
    assert!(matches!(
        parse_byok_config_snapshot(200, &bad_snap),
        Err(LiveVoiceDomainError::AuthRejected {
            code: "consumer_oauth_forbidden",
            ..
        })
    ));
}

#[test]
fn route_normalization_target_ref_and_voice_http_parsers_match_host_contracts() {
    assert_eq!(
        normalize_live_v2_route_path(LIVE_V2_CAPABILITIES_ALIAS_PATH).expect("alias"),
        LIVE_V2_CAPABILITIES_PATH
    );
    assert_eq!(
        normalize_live_v2_route_path(LIVE_V2_SESSIONS_ALIAS_PATH).expect("alias"),
        LIVE_V2_SESSIONS_PATH
    );
    assert_eq!(
        normalize_live_v2_route_path("/api/voice/live-v2/ws/sess_01").expect("ws alias"),
        "/ws/speech/live/v2/sess_01"
    );
    assert!(normalize_live_v2_route_path("/api/voice/live-v2/ws/..").is_err());
    assert!(normalize_live_v2_route_path("/api/unknown").is_err());

    assert_eq!(
        live_v2_target_ref("thr_1", None).as_deref(),
        Some("thread:thr_1")
    );
    assert_eq!(
        live_v2_target_ref("", Some("bot_1")).as_deref(),
        Some("bot:bot_1")
    );
    assert_eq!(
        live_v2_target_ref("thr_1", Some("bot_1")).as_deref(),
        Some("bot:bot_1:thread:thr_1")
    );
    assert_eq!(live_v2_target_ref("bad:id", None), None);
    assert_eq!(live_v2_target_ref(" ", None), None);

    // Capabilities & Start
    assert_eq!(
        build_live_v2_capabilities_request().path,
        LIVE_V2_CAPABILITIES_PATH
    );
    let caps_json = json!({
        "canType": true,
        "canSaveSummary": false,
        "workScopes": ["thread"],
        "playbackFeedback": true,
        "observations": ["thread"],
        "transports": ["codex_webrtc", "xai_pcm"],
        "providers": ["codex", "xai"]
    })
    .to_string();
    let caps = parse_live_v2_capabilities(200, &caps_json).expect("caps");
    assert!(is_live_v2_usable(&caps));

    let start_req = build_live_v2_start_request(&LiveV2StartRequest {
        target_ref: "thread:thr_1".to_owned(),
        media: LiveV2Offer::XaiPcm {
            format: LiveV2Format::Pcm16,
            sample_rate_hz: 24_000,
        },
        model: Some("grok-voice-latest".to_owned()),
        voice: Some("eve".to_owned()),
        locale: Some("ko-KR".to_owned()),
    })
    .expect("start req");
    assert_eq!(start_req.path, LIVE_V2_SESSIONS_PATH);

    let started_json = json!({
        "sessionId": "sess-9",
        "epoch": "ep-9",
        "scopeRevision": 2,
        "acceptedFeatures": {
            "canType": true,
            "canSaveSummary": true,
            "workScopes": ["thread"],
            "playbackFeedback": true,
            "observations": []
        },
        "media": { "kind": "xai_pcm", "format": "pcm16", "sampleRateHz": 24000 },
        "expiresAt": 1900000000000_i64
    })
    .to_string();
    let started = parse_live_v2_started(201, &started_json).expect("started");
    assert_eq!(started.session_id, "sess-9");

    assert_eq!(
        parse_live_v2_start_refusal(409, r#"{"code":"limit"}"#),
        "limit"
    );
    assert_eq!(parse_live_v2_start_refusal(403, "forbidden"), "not_allowed");
    assert_eq!(live_v2_error_cause(LiveV2Code::UserEnd), None);
    assert_eq!(
        live_v2_error_cause(LiveV2Code::Revoked),
        Some("not_allowed")
    );

    // Prewarm & Transcribe
    let prewarm = build_voice_prewarm_request(&VoicePrewarmRequest {
        thread_id: Some("thr_1".to_owned()),
        ..Default::default()
    })
    .expect("prewarm");
    assert_eq!(prewarm.path, VOICE_PREWARM_PATH);
    let prewarm_resp =
        parse_voice_prewarm_response(200, r#"{"ok":true,"ready":true}"#).expect("prewarm ok");
    assert!(prewarm_resp.ok && prewarm_resp.ready);

    let transcribe = build_voice_transcribe_request(&VoiceTranscribeRequest {
        audio_base64: "UklGRg==".to_owned(),
        mime_type: Some("audio/wav".to_owned()),
        sample_rate_hz: Some(16_000),
        duration_ms: Some(1250.0),
        locale: Some("ko-KR".to_owned()),
        provider_instance_id: None,
        cwd: None,
        thread_id: Some("thr_1".to_owned()),
    })
    .expect("transcribe");
    assert_eq!(transcribe.path, VOICE_TRANSCRIBE_PATH);
    let tr_resp = parse_voice_transcribe_response(200, r#"{"text":"  안녕 GOAT  "}"#)
        .expect("transcribe resp");
    assert_eq!(tr_resp.text, "안녕 GOAT");

    // Reject invalid transcribe mime/sampleRate/base64 padding
    assert!(
        build_voice_transcribe_request(&VoiceTranscribeRequest {
            audio_base64: "====".to_owned(),
            mime_type: Some("audio/wav".to_owned()),
            sample_rate_hz: Some(16_000),
            duration_ms: Some(500.0),
            locale: None,
            provider_instance_id: None,
            cwd: None,
            thread_id: None,
        })
        .is_err()
    );
    assert!(
        build_voice_transcribe_request(&VoiceTranscribeRequest {
            audio_base64: "UklGRg==".to_owned(),
            mime_type: Some("audio/mpeg".to_owned()),
            sample_rate_hz: Some(16_000),
            duration_ms: Some(500.0),
            locale: None,
            provider_instance_id: None,
            cwd: None,
            thread_id: None,
        })
        .is_err()
    );
}
