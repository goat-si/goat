//! Unified `ProviderCapabilityManifest` & 5-state `ProviderLoginState` derivation.

use goat2_contracts::{
    CatalogFreshness, ProviderAuthSource, ProviderCapabilities, ProviderCapabilityManifest,
    ProviderLoginState, ProviderPlanMode, ProviderProbeResult, RuntimeMode, ServerProviderAuth,
    ServerProviderAuthStatus, ServerProviderCli, ServerProviderState,
};

/// Drivers whose native runtime provides built-in Code Mode without host fallback.
pub fn supports_native_code_mode(driver: &str) -> bool {
    matches!(driver, "codex" | "opencode" | "opencode2" | "pi")
}

/// Infer the credential source from explicit auth metadata or driver/type hints.
pub fn derive_auth_source(driver: &str, auth: &ServerProviderAuth) -> Option<ProviderAuthSource> {
    if let Some(source) = auth.source {
        return Some(source);
    }
    let kind = auth
        .auth_type
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .to_ascii_lowercase();
    let label = auth
        .label
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .to_ascii_lowercase();
    if matches!(
        kind.as_str(),
        "bedrock" | "amazonbedrock" | "vertex" | "vertex-ai" | "foundry" | "gcp"
    ) || label.contains("bedrock")
        || label.contains("vertex")
        || label.contains("foundry")
    {
        return Some(ProviderAuthSource::CloudIam);
    }
    if matches!(
        kind.as_str(),
        "apikey" | "api_key" | "api-key" | "gemini-api-key" | "xai_api_key" | "env_var"
    ) || label.contains("api key")
    {
        return Some(ProviderAuthSource::ByokApiKey);
    }
    if matches!(kind.as_str(), "gateway" | "enterprise" | "agent-platform")
        || auth.endpoint.is_some()
    {
        return Some(ProviderAuthSource::EnterpriseGateway);
    }
    if matches!(
        kind.as_str(),
        "chatgpt" | "oauth" | "oauth-personal" | "oauth-business" | "claude.ai" | "claude_ai"
    ) || auth.email.is_some()
    {
        return Some(ProviderAuthSource::SubscriptionOauth);
    }
    if auth.status == ServerProviderAuthStatus::Authenticated {
        return Some(match driver {
            "opencode" | "pi" | "omo" | "mhc" => ProviderAuthSource::ByokApiKey,
            _ => ProviderAuthSource::SubscriptionOauth,
        });
    }
    None
}

/// Derive the explicit 5-state login/availability classification for a provider probe.
pub fn derive_login_state(probe: &ProviderProbeResult, driver: &str) -> ProviderLoginState {
    if let Some(explicit) = probe.auth.login_state {
        return explicit;
    }
    if !probe.installed || probe.cli == Some(ServerProviderCli::Missing) {
        return ProviderLoginState::NotInstalled;
    }
    let source = derive_auth_source(driver, &probe.auth);
    if probe.auth.status == ServerProviderAuthStatus::Authenticated {
        return match source {
            Some(ProviderAuthSource::ByokApiKey) => ProviderLoginState::ApiKey,
            _ => ProviderLoginState::SignedIn,
        };
    }
    if probe.auth.plan_required == Some(true) {
        return ProviderLoginState::SignedIn;
    }
    if probe.auth.status == ServerProviderAuthStatus::Unauthenticated
        || probe.auth.action.is_some()
        || probe.auth.expired == Some(true)
    {
        return ProviderLoginState::LoggedOut;
    }
    if probe.status == ServerProviderState::Error {
        return ProviderLoginState::Error;
    }
    if probe.status == ServerProviderState::Ready {
        return match source {
            Some(ProviderAuthSource::ByokApiKey) => ProviderLoginState::ApiKey,
            _ => ProviderLoginState::SignedIn,
        };
    }
    ProviderLoginState::LoggedOut
}

/// The runtime modes a driver has a mode of its own for. A mode it would run as another one is left out:
/// fx edits only after asking or by its own review, Pi and MHC have no mode that reviews by itself.
pub fn supported_runtime_modes(driver: &str) -> Vec<RuntimeMode> {
    let left_out = match driver {
        "fx" => Some(RuntimeMode::AutoAcceptEdits),
        "pi" | "mhc" => Some(RuntimeMode::Auto),
        _ => None,
    };
    [
        RuntimeMode::ApprovalRequired,
        RuntimeMode::AutoAcceptEdits,
        RuntimeMode::Auto,
        RuntimeMode::FullAccess,
    ]
    .into_iter()
    .filter(|mode| Some(mode) != left_out.as_ref())
    .collect()
}

/// Build the unified `ProviderCapabilityManifest` attached to `ServerProviderEntry`.
pub fn build_capability_manifest(
    driver: &str,
    caps: &ProviderCapabilities,
    probe: &ProviderProbeResult,
    plan_mode: &ProviderPlanMode,
) -> ProviderCapabilityManifest {
    let login_state = derive_login_state(probe, driver);
    let auth_source = derive_auth_source(driver, &probe.auth);
    let catalog_freshness = probe.catalog_freshness.unwrap_or_else(|| {
        if probe.status == ServerProviderState::Ready && !probe.models.is_empty() {
            CatalogFreshness::Live
        } else if !probe.models.is_empty() {
            CatalogFreshness::CuratedFallback
        } else {
            CatalogFreshness::Live
        }
    });

    let mut supports_image_input = false;
    let mut supports_audio_input = false;
    let mut supports_video_input = false;
    let mut supports_pdf_input = false;
    let mut supports_image_generation = false;
    let mut supports_video_generation = false;
    let mut supports_web_search = false;
    let mut max_context_window_tokens: Option<u64> = None;

    for model in &probe.models {
        let Some(mc) = model.capabilities.as_ref() else {
            continue;
        };
        supports_audio_input |= mc.audio_input.is_some();
        if mc.video_input.is_some() {
            supports_video_input = true;
        }
        if let Some(inputs) = mc.input_modalities.as_ref() {
            if inputs.image == Some(true) {
                supports_image_input = true;
            }
            if inputs.audio == Some(true) {
                supports_audio_input = true;
            }
            if inputs.pdf == Some(true) {
                supports_pdf_input = true;
            }
            if inputs.video == Some(true) {
                supports_video_input = true;
            }
        }
        if let Some(outputs) = mc.output_modalities.as_ref() {
            if outputs.image_gen == Some(true) || outputs.image_edit == Some(true) {
                supports_image_generation = true;
            }
            if outputs.video_gen == Some(true) || outputs.video_edit == Some(true) {
                supports_video_generation = true;
            }
        }
        if mc.supports_web_search == Some(true) {
            supports_web_search = true;
        }
        if let Some(ctx) = mc.context_window_tokens {
            max_context_window_tokens =
                Some(max_context_window_tokens.map_or(ctx, |prev| prev.max(ctx)));
        }
    }

    ProviderCapabilityManifest {
        login_state,
        auth_source,
        plan_tier: probe
            .auth
            .plan_tier
            .clone()
            .or_else(|| probe.auth.label.clone()),
        plan_required: probe.auth.plan_required == Some(true),
        catalog_freshness,
        supports_plan_mode: plan_mode.supported,
        supports_native_code_mode: supports_native_code_mode(driver),
        supports_mcp_tools: caps.tools.supports_mcp_tools,
        supports_subagents: caps.subagents.supports_subagents,
        supports_model_switch_in_session: caps.sessions.supports_model_switch_in_session,
        supports_runtime_mode_switch_in_session: caps
            .sessions
            .supports_runtime_mode_switch_in_session,
        supports_native_resume: caps.turns.supports_native_resume == Some(true),
        supports_active_steering: caps.turns.supports_active_steering,
        supports_fork: caps.threads.can_fork_thread,
        supports_image_input,
        supports_audio_input,
        supports_video_input,
        supports_pdf_input,
        supports_image_generation,
        supports_video_generation,
        supports_web_search,
        max_context_window_tokens,
        supported_runtime_modes: supported_runtime_modes(driver),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{ModelCapabilities, ModelInputModalities, ServerProviderModel};

    fn base_probe() -> ProviderProbeResult {
        ProviderProbeResult {
            installed: true,
            version: Some("1.0.0".into()),
            installed_version: None,
            cli: Some(ServerProviderCli::Present),
            binary_path: None,
            status: ServerProviderState::Ready,
            auth: ServerProviderAuth::with_status(ServerProviderAuthStatus::Authenticated),
            provider_sources: None,
            models: Vec::new(),
            slash_commands: None,
            skills: None,
            checked_at: "2026-12-11T00:00:00Z".into(),
            message: None,
            catalog_freshness: Some(CatalogFreshness::Live),
            catalog_fetched_at: None,
        }
    }

    #[test]
    fn derives_all_five_login_states() {
        let mut p = base_probe();
        assert_eq!(
            derive_login_state(&p, "codex"),
            ProviderLoginState::SignedIn
        );

        p.auth.auth_type = Some("apiKey".into());
        assert_eq!(derive_login_state(&p, "codex"), ProviderLoginState::ApiKey);

        p.auth = ServerProviderAuth::with_status(ServerProviderAuthStatus::Unauthenticated);
        p.status = ServerProviderState::Error;
        assert_eq!(
            derive_login_state(&p, "codex"),
            ProviderLoginState::LoggedOut
        );

        p.auth = ServerProviderAuth::with_status(ServerProviderAuthStatus::Unknown);
        p.status = ServerProviderState::Error;
        assert_eq!(derive_login_state(&p, "codex"), ProviderLoginState::Error);

        p.installed = false;
        p.cli = Some(ServerProviderCli::Missing);
        assert_eq!(
            derive_login_state(&p, "codex"),
            ProviderLoginState::NotInstalled
        );
    }

    #[test]
    fn a_driver_offers_only_the_modes_it_runs_as_such() {
        let modes = |driver: &str| -> Vec<String> {
            let modes = supported_runtime_modes(driver);
            modes.iter().map(|mode| mode.as_str().to_owned()).collect()
        };
        let all = [
            "approval-required",
            "auto-accept-edits",
            "auto",
            "full-access",
        ];
        for driver in [
            "codex",
            "claudeAgent",
            "grok",
            "antigravity",
            "muse",
            "acpRegistry",
            "omo",
        ] {
            assert_eq!(modes(driver), all, "{driver}");
        }
        assert_eq!(modes("fx"), ["approval-required", "auto", "full-access"]);
        for driver in ["pi", "mhc"] {
            let expected = ["approval-required", "auto-accept-edits", "full-access"];
            assert_eq!(modes(driver), expected, "{driver}");
        }
    }

    #[test]
    fn manifest_aggregates_model_context_and_modalities() {
        let mut p = base_probe();
        p.models.push(ServerProviderModel {
            slug: "m1".into(),
            name: "M1".into(),
            short_name: None,
            sub_provider: None,
            aliases: None,
            badge: None,
            is_custom: false,
            is_default: Some(true),
            is_legacy: None,
            supports_text_generation: None,
            capabilities: Some(ModelCapabilities {
                audio_input: Some(goat2_contracts::AudioInputCapabilities {
                    max_bytes: 10,
                    max_total_bytes: 20,
                    mime_types: vec!["audio/wav".into()],
                }),
                context_window_tokens: Some(1_000_000),
                input_modalities: Some(ModelInputModalities {
                    image: Some(true),
                    pdf: Some(true),
                    ..Default::default()
                }),
                supports_web_search: Some(true),
                ..Default::default()
            }),
        });
        let caps = crate::engine::codex::codex_capabilities();
        let manifest = build_capability_manifest(
            "codex",
            &caps,
            &p,
            &ProviderPlanMode {
                supported: true,
                reason: None,
            },
        );
        assert_eq!(manifest.login_state, ProviderLoginState::SignedIn);
        assert!(manifest.supports_plan_mode);
        assert!(manifest.supports_native_code_mode);
        assert!(manifest.supports_image_input);
        assert!(manifest.supports_pdf_input);
        assert!(manifest.supports_audio_input);
        assert!(manifest.supports_web_search);
        assert_eq!(manifest.max_context_window_tokens, Some(1_000_000));
    }
}
