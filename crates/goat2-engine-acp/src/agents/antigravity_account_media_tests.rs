use super::*;
use serde_json::json;
#[test]
fn video_input_capabilities_survive_catalog_and_live_config_refreshes() {
    let accounts = AntigravityAccounts::default();
    let profile = Path::new("/antigravity-video-caps");
    let model_opt = json!({
        "id": "model",
        "type": "select",
        "currentValue": "gemini-4-neon",
        "options": [
            {"value": "gemini-4-neon", "name": "Gemini 4 Neon"},
            {"value": "claude-sonnet", "name": "Claude Sonnet"},
        ]
    });
    let setup = SessionSetup {
        config_options: vec![model_opt.clone()],
        ..SessionSetup::default()
    };
    accounts.session_started_with_capabilities(
        profile,
        &setup,
        false,
        Some("1.6.0"),
        true,
        PromptMedia {
            embedded_context: true,
            audio: true,
        },
    );
    let assert_video_caps = |label: &str| {
        let Some(ObservedAccount::SignedIn { models, .. }) = accounts.observed(profile) else {
            panic!("{label}: expected SignedIn");
        };
        let gemini = models.iter().find(|m| m.slug == "gemini-4-neon").unwrap();
        let claude = models.iter().find(|m| m.slug == "claude-sonnet").unwrap();
        for (model, expected) in [(gemini, true), (claude, false)] {
            let caps = model.capabilities.as_ref().unwrap();
            assert_eq!(
                caps.input_modalities.as_ref().unwrap().audio,
                expected.then_some(true),
                "{label}"
            );
            assert_eq!(caps.audio_input.is_some(), expected, "{label}");
            if let Some(audio) = caps.audio_input.as_ref() {
                assert!(
                    !audio.mime_types.contains(&"audio/aiff".to_owned()),
                    "{label}"
                );
            }
        }
        let video = gemini
            .capabilities
            .as_ref()
            .and_then(|c| c.video_input.as_ref())
            .unwrap_or_else(|| panic!("{label}: gemini must keep video_input"));
        assert_eq!(
            video.max_bytes,
            super::super::antigravity_prompt::ANTIGRAVITY_MAX_VIDEO_ATTACHMENT_BYTES
        );
        assert_eq!(
            video.max_total_bytes,
            super::super::antigravity_prompt::ANTIGRAVITY_MAX_TOTAL_INLINE_MEDIA_BYTES
        );
        assert!(video.mime_types.contains(&"video/mp4".to_owned()));
        assert!(video.mime_types.contains(&"video/quicktime".to_owned()));
        assert!(
            claude
                .capabilities
                .as_ref()
                .and_then(|c| c.video_input.as_ref())
                .is_none(),
            "{label}: claude must not advertise video_input"
        );
    };
    assert_video_caps("after session_started_with_capabilities");
    accounts.observe_catalog_thinking(profile, std::slice::from_ref(&model_opt));
    assert_video_caps("after observe_catalog_thinking");
    accounts.config_options_updated(profile, std::slice::from_ref(&model_opt));
    assert_video_caps("after config_options_updated");

    // Runtime without embeddedContext must advertise None honestly.
    let profile_no_embed = Path::new("/antigravity-no-embed");
    accounts.session_started_with_capabilities(
        profile_no_embed,
        &setup,
        false,
        Some("1.6.0"),
        true,
        PromptMedia::default(),
    );
    let Some(ObservedAccount::SignedIn { models, .. }) = accounts.observed(profile_no_embed) else {
        panic!("expected SignedIn");
    };
    assert!(models.iter().all(|m| {
        m.capabilities
            .as_ref()
            .and_then(|c| c.video_input.as_ref())
            .is_none()
    }));
}
