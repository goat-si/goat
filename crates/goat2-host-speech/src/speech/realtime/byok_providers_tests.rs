//! End-to-end tests for Issue #6614: Live Voice BYOK providers (ElevenLabs, OpenAI, Gemini, Grok)
//! covering vault storage, settings persistence without secret leaks, transport activation, and HTTP routes.

use axum::http::StatusCode;
use goat2_contracts::{
    LiveV2Provider, LiveV2Transport, LiveVoiceAuthPolicy, LiveVoiceByokConfigSnapshot,
    LiveVoiceByokProvider, LiveVoiceHearingProvider, LiveVoiceKeySource, LiveVoiceMode,
    LiveVoiceSessionStartRequest, LiveVoiceSettings, LiveVoiceSpeakingProvider,
    LiveVoiceTransportKind,
};
use tokio::net::TcpListener;

use crate::speech::{SpeechService, router};

use super::byok_http::{
    LIVE_VOICE_PROVIDER_KEY_PATH, LIVE_VOICE_PROVIDERS_PATH, LIVE_VOICE_SETTINGS_PATH,
    set_provider_key, update_live_settings,
};

fn bare_service(dir: &std::path::Path) -> std::sync::Arc<SpeechService> {
    SpeechService::new_with_env(dir.to_owned(), "tok-6614".into(), None, None, None, None)
}

#[test]
fn issue_6614_elevenlabs_key_enables_composable_without_local_model_or_oauth() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let service = bare_service(tmp.path());

    // Initially: no local model, no BYOK key -> Composable unavailable.
    let before = service.live_voice().capabilities(&service);
    let comp_before = before
        .transports
        .iter()
        .find(|t| t.transport == LiveVoiceTransportKind::ComposablePipeline)
        .expect("composable entry");
    assert!(!comp_before.available);

    // User saves ElevenLabs API key -> stored in vault, auto-selects ElevenLabs for hearing/speaking.
    let raw_key = "sk_elevenlabs_6614_test_key_0123456789abcdef";
    let snap = set_provider_key(&service, "elevenlabs", raw_key).expect("save elevenlabs key");
    assert!(!snap.consumer_oauth_proxying_allowed);
    assert_eq!(
        snap.settings.hearing_provider,
        LiveVoiceHearingProvider::Elevenlabs
    );
    assert_eq!(
        snap.settings.speaking_provider,
        LiveVoiceSpeakingProvider::Elevenlabs
    );

    // Settings file on disk MUST NOT contain the raw key.
    let settings_json =
        std::fs::read_to_string(tmp.path().join("speech/settings.json")).expect("settings.json");
    assert!(!settings_json.contains(raw_key));
    assert!(!settings_json.contains("sk_elevenlabs"));

    // Snapshot MUST report vault source and never leak plaintext.
    let snap_json = serde_json::to_string(&snap).expect("serialize");
    assert!(!snap_json.contains(raw_key));
    let el = snap
        .providers
        .iter()
        .find(|p| p.provider == LiveVoiceByokProvider::Elevenlabs)
        .expect("elevenlabs status");
    assert!(el.has_stored_key);
    assert_eq!(el.key_source, LiveVoiceKeySource::Vault);
    assert!(el.ready);

    // Now ComposablePipeline is available via ExplicitApiKeyOnly!
    let after = service.live_voice().capabilities(&service);
    let comp_after = after
        .transports
        .iter()
        .find(|t| t.transport == LiveVoiceTransportKind::ComposablePipeline)
        .expect("composable entry");
    assert!(comp_after.available);
    assert_eq!(
        comp_after.auth_policy,
        LiveVoiceAuthPolicy::ExplicitApiKeyOnly
    );
    assert_eq!(
        comp_after.byok_providers,
        vec![LiveVoiceByokProvider::Elevenlabs]
    );
}

#[tokio::test]
async fn composable_session_starts_with_elevenlabs_hearing_without_local_backend() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let service = bare_service(tmp.path());
    set_provider_key(
        &service,
        "elevenlabs",
        "sk_elevenlabs_session_test_0123456789abcdef",
    )
    .expect("save key");

    let started = service
        .live_voice()
        .start_session(
            &service,
            LiveVoiceSessionStartRequest {
                mode: LiveVoiceMode::BotLive,
                transport: LiveVoiceTransportKind::ComposablePipeline,
                thread_id: None,
                bot_id: Some("bot-main".into()),
                voice: None,
                model: None,
                locale: Some("ko-KR".into()),
                sdp_offer: None,
                byok_provider: None,
                vad_enabled: Some(true),
                remote_audio: Some(true),
                initial_items: None,
            },
        )
        .await
        .expect("start composable session with ElevenLabs hearing");
    assert_eq!(
        started.transport,
        LiveVoiceTransportKind::ComposablePipeline
    );
    assert_eq!(started.auth_policy, LiveVoiceAuthPolicy::ExplicitApiKeyOnly);
    assert!(!started.consumer_oauth_proxying_allowed);

    let session = service
        .live_voice()
        .get_session(&started.session_id)
        .expect("session stored");
    assert_eq!(
        session.hearing_provider,
        LiveVoiceHearingProvider::Elevenlabs
    );
    let _ = service
        .live_voice()
        .stop_session(&started.session_id, "test_done")
        .await;
}

#[test]
fn openai_gemini_and_grok_vault_keys_activate_v1_and_v2_transports() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let service = bare_service(tmp.path());

    set_provider_key(&service, "openai", "sk-proj-6614openai1234567890abcdef")
        .expect("save openai");
    set_provider_key(&service, "gemini", "AIzaSyD6614gemini1234567890abcdefghij")
        .expect("save gemini");
    set_provider_key(&service, "xai", "xai-6614grok1234567890abcdefghijklmno").expect("save xai");

    let v1 = service.live_voice().capabilities(&service);
    let byok = v1
        .transports
        .iter()
        .find(|t| t.transport == LiveVoiceTransportKind::ByokRealtime)
        .expect("byok");
    assert!(byok.available);
    assert_eq!(byok.byok_providers, vec![LiveVoiceByokProvider::Openai]);

    let v2_caps = super::v2::capabilities(&service);
    assert!(v2_caps.transports.contains(&LiveV2Transport::OpenaiWebrtc));
    assert!(v2_caps.transports.contains(&LiveV2Transport::GeminiPcm));
    assert!(v2_caps.transports.contains(&LiveV2Transport::XaiPcm));
    assert!(v2_caps.providers.contains(&LiveV2Provider::Openai));
    assert!(v2_caps.providers.contains(&LiveV2Provider::Gemini));
    assert!(v2_caps.providers.contains(&LiveV2Provider::Xai));
}

#[tokio::test]
async fn http_endpoints_require_bearer_and_persist_settings_without_secret_leaks() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let service = bare_service(tmp.path());
    let app = router(service.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let base = format!("http://{addr}");
    let client = reqwest::Client::new();

    // Unauthenticated GET is rejected.
    let unauth = client
        .get(format!("{base}{LIVE_VOICE_PROVIDERS_PATH}"))
        .send()
        .await
        .expect("resp");
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // Authenticated PUT key for Grok works and returns masked snapshot.
    let grok_key = "xai-http1234567890abcdefghij12345678";
    let key_uri = format!(
        "{base}{}",
        LIVE_VOICE_PROVIDER_KEY_PATH.replace("{provider}", "xai")
    );
    let put_key = client
        .put(&key_uri)
        .bearer_auth("tok-6614")
        .header("content-type", "application/json")
        .body(format!(r#"{{"apiKey":"{grok_key}"}}"#))
        .send()
        .await
        .expect("resp");
    assert_eq!(put_key.status(), StatusCode::OK);
    let body_text = put_key.text().await.expect("body");
    assert!(!body_text.contains(grok_key));
    let snap: LiveVoiceByokConfigSnapshot = serde_json::from_str(&body_text).expect("snapshot");
    let xai = snap
        .providers
        .iter()
        .find(|p| p.provider == LiveVoiceByokProvider::Xai)
        .expect("xai");
    assert!(xai.has_stored_key);
    assert!(xai.ready);

    // Settings update persists voice choice cleanly.
    let mut next_settings = LiveVoiceSettings {
        hearing_provider: LiveVoiceHearingProvider::Xai,
        speaking_provider: LiveVoiceSpeakingProvider::Xai,
        ..Default::default()
    };
    next_settings.voices.insert("xai".into(), "ara".into());
    let put_settings = client
        .put(format!("{base}{LIVE_VOICE_SETTINGS_PATH}"))
        .bearer_auth("tok-6614")
        .json(&next_settings)
        .send()
        .await
        .expect("resp");
    assert_eq!(put_settings.status(), StatusCode::OK);

    // Invalid voice identifier is rejected.
    let mut bad = LiveVoiceSettings::default();
    bad.voices
        .insert("elevenlabs".into(), "../etc/passwd".into());
    assert!(update_live_settings(&service, bad).is_err());

    // DELETE revokes key.
    let del_key = client
        .delete(&key_uri)
        .bearer_auth("tok-6614")
        .send()
        .await
        .expect("resp");
    assert_eq!(del_key.status(), StatusCode::OK);
    let after: LiveVoiceByokConfigSnapshot = del_key.json().await.expect("snap");
    let xai_after = after
        .providers
        .iter()
        .find(|p| p.provider == LiveVoiceByokProvider::Xai)
        .expect("xai");
    assert!(!xai_after.has_stored_key);

    server.abort();
}
