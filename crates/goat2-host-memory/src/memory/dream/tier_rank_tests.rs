//! Tier 1 `Auto` model ranking: non-chat filtering, context-window floor, input-cost ordering and
//! the lightweight keyword fallback, with the fail-closed consent / isolation checks unchanged.

use super::*;

fn model(id: &str) -> DreamModelDescriptor {
    DreamModelDescriptor {
        id: id.to_owned(),
        is_lightweight: false,
        cost_rank: None,
    }
}

fn provider(id: &str, models: Vec<DreamModelDescriptor>) -> DreamProviderCandidate {
    DreamProviderCandidate {
        provider_instance_id: id.to_owned(),
        driver_kind: "claudeAgent".to_owned(),
        authenticated: true,
        ready: true,
        supports_tool_disabled_isolation: true,
        models,
    }
}

fn consent(ids: &[&str]) -> DreamModelConsentConfig {
    DreamModelConsentConfig {
        authorized_providers: ids.iter().map(|s| (*s).to_owned()).collect(),
        ..DreamModelConsentConfig::default()
    }
}

fn chosen(res: &DreamModelResolution) -> (String, String, String) {
    match &res.tier {
        DreamExecutionTier::Tier1AutoProvider {
            provider_instance_id,
            model_id,
            selection_reason,
            ..
        } => (
            provider_instance_id.clone(),
            model_id.clone(),
            selection_reason.clone(),
        ),
        other => panic!("expected Tier 1, got {other:?} ({:?})", res.fallback_reason),
    }
}

#[test]
fn red_first_lightweight_keywords_match_whole_tokens_only() {
    for id in [
        "gemini-2.5-pro",
        "gemini-3-pro-preview",
        "minimax-m2",
        "claude-sonnet-4-5",
    ] {
        assert!(!is_lightweight_model_id(id), "{id} must not be lightweight");
    }
    for id in [
        "gpt-4o-mini",
        "gemini-2.0-flash-lite",
        "claude-haiku-4-5",
        "gpt-3.5-turbo",
        "grok-4-fast",
        "model-highspeed",
        "o4-mini",
    ] {
        assert!(is_lightweight_model_id(id), "{id} must be lightweight");
    }
}

#[test]
fn red_first_auto_skips_non_chat_model_ids() {
    let pool = vec![provider(
        "p1",
        vec![
            model("text-embedding-3-small"),
            model("gpt-4o-mini-tts"),
            model("whisper-1"),
            model("whisperlarge-v3"),
            model("gpt-4o-mini-transcribe"),
            model("gpt-image-1"),
            model("omni-moderation-latest"),
            model("rerank-lite-1"),
            model("gpt-4o-audio-preview"),
            model("audioonly-mini"),
            model("text-to-speech-fast"),
            model("chat-large"),
        ],
    )];
    let res = resolve_dream_model(&DreamModelPolicy::Auto, &consent(&["p1"]), &pool, None);
    assert_eq!(chosen(&res).1, "chat-large");
}

#[test]
fn red_first_auto_falls_back_to_tier0_when_only_non_chat_models_exist() {
    let pool = vec![provider(
        "p1",
        vec![model("text-embedding-3-small"), model("whisper-1")],
    )];
    let res = resolve_dream_model(&DreamModelPolicy::Auto, &consent(&["p1"]), &pool, None);
    assert_eq!(res.tier, DreamExecutionTier::Tier0Deterministic);
    assert_eq!(
        res.fallback_reason.as_deref(),
        Some("no_eligible_model_in_authorized_pool")
    );
}

#[test]
fn red_first_active_non_chat_model_is_never_reused() {
    let pool = vec![
        provider("active", Vec::new()),
        provider("other", vec![model("chat-pro")]),
    ];
    let hint = DreamActiveProviderHint {
        provider_instance_id: "active".to_owned(),
        model_id: Some("text-embedding-3-large".to_owned()),
    };
    let res = resolve_dream_model(
        &DreamModelPolicy::Auto,
        &consent(&["active", "other"]),
        &pool,
        Some(&hint),
    );
    assert_eq!(chosen(&res).0, "other");
}

#[test]
fn chat_models_stay_eligible() {
    for id in [
        "gpt-4o",
        "gemini-2.5-flash",
        "claude-haiku-4-5",
        "llama-3.2-90b-vision-instruct",
        "pixtral-large-latest",
        "mistral-small-latest",
        "grok-4-fast",
        "deepseek-chat",
    ] {
        let pool = vec![provider("p1", vec![model(id)])];
        let res = resolve_dream_model(&DreamModelPolicy::Auto, &consent(&["p1"]), &pool, None);
        assert_eq!(chosen(&res).1, id, "{id} must stay eligible");
    }
}

#[test]
fn fail_closed_checks_still_win_over_cost_and_keywords() {
    // The only lightweight chat model sits on an unauthorized provider and on a provider without
    // tool isolation; neither may be chosen.
    let mut not_isolated = provider("iso-off", vec![model("chat-mini")]);
    not_isolated.supports_tool_disabled_isolation = false;
    let pool = vec![
        provider("unauthorized", vec![model("chat-mini")]),
        not_isolated,
        provider("authorized", vec![model("chat-pro")]),
    ];
    let res = resolve_dream_model(
        &DreamModelPolicy::Auto,
        &consent(&["authorized", "iso-off"]),
        &pool,
        None,
    );
    assert_eq!(chosen(&res).0, "authorized");
    let none = resolve_dream_model(&DreamModelPolicy::Auto, &consent(&[]), &pool, None);
    assert_eq!(none.tier, DreamExecutionTier::Tier0Deterministic);
}
