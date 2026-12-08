//! The model GOAT's background text generation runs on (thread titles, commit and PR text), ported from GOAT 1's
//! `resolveTextGenerationRoute` as lifted into GOAT 2 (packages/v1/shared/src/serverSettingsTextGeneration.ts:327-375,
//! candidate order :52-84, default model :112-143, defaults packages/v1/contracts/src/model.ts:142-168 @6a58c05b5a).
//! #4245: with the Codex provider turned off, the saved default `codex` / `gpt-6-luna` stayed the background model and
//! every title failed. As in v1, the saved choice runs when it can; otherwise the first ready provider in v1's order runs
//! its light text model.
//!
//! Adapted: v1's per-project overrides, quota windows, legacy textGenerators and memory purposes have no GOAT 2 fields
//! yet, so readiness is [selection_ready] (v1 isTextGenerationEligible's provider checks) plus the
//! provider being startable on this host. v1 matches a saved Codex model by family and aliases; GOAT 2 matches the slug.

use goat2_contracts::{ModelSelection, ServerProviderEntry};

/// v1 TEXT_GENERATION_FALLBACK_DRIVERS: default instances (instance id = driver) in this order, then every other
/// instance of these drivers.
const FALLBACK_DRIVERS: [&str; 9] = [
    "codex",
    "claudeAgent",
    "cursor",
    "grok",
    "muse",
    "pi",
    "omo",
    "opencode",
    "antigravity",
];

/// v1 DEFAULT_TEXT_GENERATION_MODEL_BY_PROVIDER (packages/v1/contracts/src/model.ts:157-168).
fn preferred_text_model(driver: &str) -> Option<&'static str> {
    Some(match driver {
        "codex" => "gpt-6-luna",
        "antigravity" => "antigravity-default",
        "claudeAgent" => "claude-haiku-5-5",
        "cursor" => "composer-2",
        "omo" => "default",
        "opencode" => "opencode/big-pickle",
        _ => return None,
    })
}

/// v1 configuredTextGenerationDefault: the preferred text model, else the driver's default model
/// (DEFAULT_MODEL_BY_PROVIDER, model.ts:142-155), else v1's DEFAULT_TEXT_GENERATION_MODEL.
fn configured_text_model(driver: &str) -> &'static str {
    preferred_text_model(driver).unwrap_or(match driver {
        "grok" => "grok-build",
        "muse" | "pi" | "fx" => "default",
        _ => "gpt-6-luna",
    })
}

/// v1 textGenerationDefaultModel: the preferred model when the catalog lists it, else the catalog's default, else (Codex)
/// its first current model, else the first model able to generate text, else the configured default.
pub(crate) fn text_generation_default_model(entry: &ServerProviderEntry) -> String {
    let capable: Vec<_> = entry
        .probe
        .models
        .iter()
        .filter(|m| !m.is_custom && m.supports_text_generation != Some(false))
        .collect();
    let preferred = preferred_text_model(&entry.driver).and_then(|slug| {
        capable.iter().find(|m| {
            m.slug == slug
                || m.aliases
                    .as_deref()
                    .unwrap_or_default()
                    .iter()
                    .any(|a| a == slug)
        })
    });
    preferred
        .or_else(|| capable.iter().find(|m| m.is_default == Some(true)))
        .or_else(|| {
            if entry.driver == "codex" {
                capable.iter().find(|m| m.is_legacy != Some(true))
            } else {
                None
            }
        })
        .or_else(|| capable.first())
        .map(|m| m.slug.clone())
        .unwrap_or_else(|| configured_text_model(&entry.driver).to_owned())
}

/// v1 textGenerationFallbackCandidates over this host's provider list.
fn candidates(providers: &[ServerProviderEntry]) -> Vec<&ServerProviderEntry> {
    let defaults = FALLBACK_DRIVERS.iter().filter_map(|driver| {
        providers
            .iter()
            .find(|p| p.instance_id.as_str() == *driver && p.driver == *driver)
    });
    let configured = providers.iter().filter(|p| {
        FALLBACK_DRIVERS.contains(&p.driver.as_str()) && p.instance_id.as_str() != p.driver
    });
    defaults.chain(configured).collect()
}

/// v1 resolveTextGenerationRoute: the saved selection when it can run, else the first ready fallback with its text
/// model (no options: v1's fallback carries none), else None. `startable` says whether this host can start an
/// instance (on, set up, with a driver: Providers::factory_for_start).
pub fn resolve_text_generation_route(
    saved: &ModelSelection,
    providers: &[ServerProviderEntry],
    startable: impl Fn(&str) -> bool,
) -> Option<ModelSelection> {
    if startable(saved.instance_id.as_str()) && selection_ready(saved, providers) {
        return Some(saved.clone());
    }
    candidates(providers)
        .into_iter()
        .filter(|entry| {
            entry.instance_id != saved.instance_id && startable(entry.instance_id.as_str())
        })
        .map(|entry| ModelSelection {
            instance_id: entry.instance_id.clone(),
            model: text_generation_default_model(entry),
            options: None,
        })
        .find(|selection| selection_ready(selection, providers))
}

/// Whether the saved text generation selection can run on these provider snapshots, following
/// GOAT 1's eligibility (packages/shared/src/serverSettingsTextGeneration.ts:270-300 @ 064e2b2814d):
/// the instance is enabled, installed, ready or warning, not unauthenticated (unknown auth is
/// allowed, as in v1), and the model is not marked unable to generate text (unknown capability is
/// allowed, as in v1: no GOAT 2 probe reports it yet). A model the catalog does not list counts only
/// while the catalog is still empty (v1 :169-172, "a runtime may dispatch a saved model before
/// discovery fills its catalog"); with a filled catalog v1 falls back to the catalog default
/// (:173-179), which GOAT 2's generator does not do, so readiness is false there instead of
/// advertising a model the provider no longer offers. (v1's awaitingFirstCheck, provider-level
/// capability and quota checks have no GOAT 2 probe fields yet.)
fn selection_ready(
    selection: &goat2_contracts::ModelSelection,
    providers: &[goat2_contracts::ServerProviderEntry],
) -> bool {
    use goat2_contracts::{ServerProviderAuthStatus, ServerProviderState};
    providers.iter().any(|provider| {
        let models = &provider.probe.models;
        let listed = models.iter().find(|model| model.slug == selection.model);
        provider.instance_id == selection.instance_id
            && provider.enabled
            && provider.probe.installed
            && matches!(
                provider.probe.status,
                ServerProviderState::Ready | ServerProviderState::Warning
            )
            && provider.probe.auth.status != ServerProviderAuthStatus::Unauthenticated
            && match listed {
                Some(model) => model.supports_text_generation != Some(false),
                None => models.is_empty(),
            }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(
        instance: &str,
        driver: &str,
        enabled: bool,
        models: serde_json::Value,
    ) -> ServerProviderEntry {
        let mut value: serde_json::Value = serde_json::from_str(include_str!(
            "../../goat2-contracts/tests/fixtures/server_provider_entry/codex.json"
        ))
        .unwrap();
        value["instanceId"] = instance.into();
        value["driver"] = driver.into();
        value["enabled"] = enabled.into();
        value["probe"] = serde_json::json!({
            "installed": true, "version": null, "status": "ready",
            "auth": {"status": "authenticated"}, "models": models,
            "checkedAt": "2026-01-01T00:00:00Z"
        });
        serde_json::from_value(value).unwrap()
    }

    fn model(slug: &str) -> serde_json::Value {
        serde_json::json!({"slug": slug, "name": slug, "isCustom": false})
    }

    fn saved() -> ModelSelection {
        goat2_contracts::default_text_generation_model_selection()
    }

    #[test]
    fn the_saved_model_runs_while_its_provider_can() {
        let providers = [
            entry(
                "codex",
                "codex",
                true,
                serde_json::json!([model("gpt-6-luna")]),
            ),
            entry(
                "claudeAgent",
                "claudeAgent",
                true,
                serde_json::json!([model("claude-haiku-5-5")]),
            ),
        ];
        assert_eq!(
            resolve_text_generation_route(&saved(), &providers, |_| true),
            Some(saved())
        );
    }

    /// #4245: Codex turned off, Claude on: titles run on Claude's light model instead of failing.
    #[test]
    fn a_turned_off_saved_provider_falls_back_to_the_first_ready_one() {
        let providers = [
            entry(
                "codex",
                "codex",
                false,
                serde_json::json!([model("gpt-6-luna")]),
            ),
            entry(
                "cursor",
                "cursor",
                true,
                serde_json::json!([model("auto"), model("composer-2")]),
            ),
            entry(
                "claudeAgent",
                "claudeAgent",
                true,
                serde_json::json!([model("claude-opus-5-5"), model("claude-haiku-5-5")]),
            ),
        ];
        let startable = |id: &str| id != "codex";
        let route =
            resolve_text_generation_route(&saved(), &providers, startable).expect("a fallback");
        assert_eq!(route.instance_id.as_str(), "claudeAgent");
        assert_eq!(route.model, "claude-haiku-5-5");
        assert_eq!(route.options, None);
    }

    #[test]
    fn nothing_ready_is_no_route() {
        let providers = [entry("codex", "codex", false, serde_json::json!([]))];
        assert_eq!(
            resolve_text_generation_route(&saved(), &providers, |_| false),
            None
        );
    }

    #[test]
    fn a_configured_instance_comes_after_every_default_instance() {
        let providers = [
            entry(
                "claude-work",
                "claudeAgent",
                true,
                serde_json::json!([model("claude-haiku-5-5")]),
            ),
            entry(
                "opencode",
                "opencode",
                true,
                serde_json::json!([model("opencode/big-pickle")]),
            ),
        ];
        let route = resolve_text_generation_route(&saved(), &providers, |id| id != "codex")
            .expect("a fallback");
        assert_eq!(route.instance_id.as_str(), "opencode");
    }

    #[test]
    fn the_default_text_model_follows_the_catalog() {
        let listed_default = entry(
            "cursor",
            "cursor",
            true,
            serde_json::json!([model("auto"), {"slug": "gpt-x", "name": "x", "isCustom": false, "isDefault": true}]),
        );
        assert_eq!(text_generation_default_model(&listed_default), "gpt-x");
        let empty = entry("grok", "grok", true, serde_json::json!([]));
        assert_eq!(text_generation_default_model(&empty), "grok-build");
        let unable = entry(
            "claudeAgent",
            "claudeAgent",
            true,
            serde_json::json!([{"slug": "claude-haiku-5-5", "name": "h", "isCustom": false, "supportsTextGeneration": false}, model("claude-opus-5-5")]),
        );
        assert_eq!(text_generation_default_model(&unable), "claude-opus-5-5");
    }

    /// Review R1 P2 (wiring): readiness follows GOAT 1 eligibility and fails closed on a saved model
    /// the filled catalog does not list (GOAT 2 has no catalog-default fallback).
    #[test]
    fn selection_readiness_follows_v1_and_rejects_unlisted_models() {
        let entry =
            |models: serde_json::Value, auth: &str| -> goat2_contracts::ServerProviderEntry {
                let mut value: serde_json::Value = serde_json::from_str(include_str!(
                    "../../goat2-contracts/tests/fixtures/server_provider_entry/codex.json"
                ))
                .unwrap();
                value["instanceId"] = "codex".into();
                value["enabled"] = true.into();
                value["probe"] = serde_json::json!({
                    "installed": true, "version": null, "status": "ready",
                    "auth": {"status": auth}, "models": models,
                    "checkedAt": "2026-01-01T00:00:00Z"
                });
                serde_json::from_value(value).unwrap()
            };
        let model = |slug: &str, supports: Option<bool>| {
            let mut m = serde_json::json!({"slug": slug, "name": slug, "isCustom": false});
            if let Some(flag) = supports {
                m["supportsTextGeneration"] = flag.into();
            }
            m
        };
        let selection = goat2_contracts::ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-6-luna".into(),
            options: None,
        };
        // Listed with unknown capability and unknown auth: ready, as in v1.
        assert!(selection_ready(
            &selection,
            &[entry(
                serde_json::json!([model("gpt-6-luna", None)]),
                "unknown"
            )]
        ));
        // Empty catalog (discovery not finished): ready, as in v1.
        assert!(selection_ready(
            &selection,
            &[entry(serde_json::json!([]), "authenticated")]
        ));
        // Filled catalog that does not list the saved model: not ready.
        assert!(!selection_ready(
            &selection,
            &[entry(
                serde_json::json!([model("gpt-6.1-terra", None)]),
                "authenticated"
            )]
        ));
        // Explicitly unable, or unauthenticated: not ready.
        assert!(!selection_ready(
            &selection,
            &[entry(
                serde_json::json!([model("gpt-6-luna", Some(false))]),
                "authenticated"
            )]
        ));
        assert!(!selection_ready(
            &selection,
            &[entry(
                serde_json::json!([model("gpt-6-luna", None)]),
                "unauthenticated"
            )]
        ));
    }
}
