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
//!
//! Auto: a saved selection equal to the contract default (what a settings file without the field reads as, and what
//! Settings' reset writes) first runs the lightweight Auto chain Memory Dreaming shares (goat2-host-kit
//! `lightweight_model`, [auto_route]). Any other saved selection is a pin and runs as above.

use goat2_contracts::{ModelSelection, ServerProviderEntry, ServerProviderModel};
use goat2_host_kit::lightweight_model::{self as light, AutoCandidate, AutoChoice};

/// v1 TEXT_GENERATION_FALLBACK_DRIVERS: default instances (instance id = driver) in this order, then every other
/// instance of these drivers.
const FALLBACK_DRIVERS: [&str; 10] = [
    "codex",
    "claudeAgent",
    "cursor",
    "grok",
    "muse",
    "pi",
    "omo",
    "mhc",
    "opencode",
    "antigravity",
];

/// v1 configuredTextGenerationDefault: the driver's text model, else its default model, else the default text model
/// (packages/contracts/src/model.ts, mirrored in goat2-host-kit `lightweight_model`).
fn configured_text_model(driver: &str) -> &'static str {
    light::text_generation_model(driver)
        .or_else(|| light::default_model(driver))
        .unwrap_or(light::DEFAULT_TEXT_GENERATION_MODEL)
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
    let preferred = light::text_generation_model(&entry.driver).and_then(|slug| {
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
    if *saved == goat2_contracts::default_text_generation_model_selection()
        && let Some(route) = auto_route(saved, providers, &startable)
    {
        return Some(route);
    }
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

/// Auto: the shared lightweight ranker (goat2-host-kit `lightweight_model::pick_auto`) over what every ready
/// fallback provider can run now: the text models its catalog lists (not legacy, custom or non-chat), or its text
/// model while discovery has not filled the catalog yet (as [selection_ready] allows). Drivers that keep the model
/// configured in that tool stay out. No prices reach this route, so among light models v1's provider order and the
/// catalog order decide. Only a chain step or a light model counts; with neither, None leaves the choice to v1's
/// order. The saved default's options (its low effort) go with any spelling of its chain model on its instance;
/// another pick carries none, like v1's fallback.
fn auto_route(
    saved: &ModelSelection,
    providers: &[ServerProviderEntry],
    startable: &impl Fn(&str) -> bool,
) -> Option<ModelSelection> {
    let pool: Vec<(&ServerProviderEntry, &str, &[String])> = candidates(providers)
        .into_iter()
        .filter(|entry| {
            startable(entry.instance_id.as_str())
                && provider_ready(entry)
                && !light::keeps_configured_model(&entry.driver)
        })
        .flat_map(|entry| {
            let models = &entry.probe.models;
            let listed = models.iter().filter(|m| auto_text_model(m)).map(move |m| {
                let aliases: &[String] = m.aliases.as_deref().unwrap_or(&[]);
                (entry, m.slug.as_str(), aliases)
            });
            let pending = models
                .is_empty()
                .then(|| (entry, configured_text_model(&entry.driver), &[][..]));
            listed.chain(pending)
        })
        .collect();
    let ranked: Vec<AutoCandidate<'_>> = pool
        .iter()
        .enumerate()
        .map(|(position, &(entry, model_id, aliases))| AutoCandidate {
            driver: &entry.driver,
            instance_id: entry.instance_id.as_str(),
            model_id,
            aliases,
            cost_rank: u32::try_from(position).ok(),
            ..AutoCandidate::default()
        })
        .collect();
    let (at, choice) = light::pick_auto(&ranked)?;
    let (candidate, &(entry, model, _)) = (ranked.get(at)?, pool.get(at)?);
    if choice == AutoChoice::LowestTier && !candidate.is_lightweight() {
        return None;
    }
    let saved_step = |index| {
        light::chain_step(candidate.driver, candidate.instance_id, &saved.model, &[])
            .is_some_and(|(step, _)| step == index)
    };
    let keeps_options = entry.instance_id == saved.instance_id
        && (model == saved.model
            || matches!(choice, AutoChoice::Chain { index, .. } if saved_step(index)));
    Some(ModelSelection {
        instance_id: entry.instance_id.clone(),
        model: model.to_owned(),
        options: if keeps_options {
            saved.options.clone()
        } else {
            None
        },
    })
}

/// A listed model Auto may run for text: built in, current, able to generate text and a chat model.
fn auto_text_model(model: &ServerProviderModel) -> bool {
    !model.is_custom
        && model.is_legacy != Some(true)
        && model.supports_text_generation != Some(false)
        && light::is_chat_model_id(&model.slug)
}

/// v1 isTextGenerationEligible's provider checks: enabled, installed, ready or warning, not unauthenticated.
fn provider_ready(provider: &ServerProviderEntry) -> bool {
    use goat2_contracts::{ServerProviderAuthStatus, ServerProviderState};
    provider.enabled
        && provider.probe.installed
        && matches!(
            provider.probe.status,
            ServerProviderState::Ready | ServerProviderState::Warning
        )
        && provider.probe.auth.status != ServerProviderAuthStatus::Unauthenticated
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
    providers.iter().any(|provider| {
        let models = &provider.probe.models;
        let listed = models.iter().find(|model| model.slug == selection.model);
        provider.instance_id == selection.instance_id
            && provider_ready(provider)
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
        // A pinned selection that cannot run falls back in v1's order.
        let route =
            resolve_text_generation_route(&pinned("codex", "gpt-6.1-terra"), &providers, |id| {
                id != "codex"
            })
            .expect("a fallback");
        assert_eq!(route.instance_id.as_str(), "opencode");
        // Auto matches the chain by driver, so a configured Claude instance's haiku comes first.
        assert_eq!(
            route_of(&saved(), &providers, &["codex"]),
            Some(("claude-work".into(), "claude-haiku-5-5".into()))
        );
    }

    fn pinned(instance: &str, model: &str) -> ModelSelection {
        ModelSelection {
            instance_id: instance.into(),
            model: model.into(),
            options: None,
        }
    }

    /// The route as (instance, model), with the instances in `off` not startable.
    fn route_of(
        saved: &ModelSelection,
        providers: &[ServerProviderEntry],
        off: &[&str],
    ) -> Option<(String, String)> {
        resolve_text_generation_route(saved, providers, |id| !off.contains(&id))
            .map(|s| (s.instance_id.as_str().to_owned(), s.model))
    }

    /// Codex, Claude, Cursor and Antigravity, each listing its light model after a heavier one.
    fn auto_pool() -> Vec<ServerProviderEntry> {
        vec![
            entry(
                "codex",
                "codex",
                true,
                serde_json::json!([model("gpt-6.1-terra"), model("gpt-6-luna")]),
            ),
            entry(
                "claudeAgent",
                "claudeAgent",
                true,
                serde_json::json!([model("claude-opus-5-5"), model("claude-haiku-5-5")]),
            ),
            entry(
                "cursor",
                "cursor",
                true,
                serde_json::json!([model("auto"), model("composer-2")]),
            ),
            entry(
                "antigravity",
                "antigravity",
                true,
                serde_json::json!([model("gemini-4-neon"), model("gemini-4-hydrogen")]),
            ),
        ]
    }

    /// Auto (the saved selection is the default an unset field reads as) walks the shared lightweight
    /// chain: gpt-6-luna, then claude-haiku-5-5, then gemini-4-hydrogen.
    #[test]
    fn auto_walks_the_shared_lightweight_chain() {
        let pool = auto_pool();
        assert_eq!(
            resolve_text_generation_route(&saved(), &pool, |_| true),
            Some(saved()),
            "luna runs as the saved default, with its low effort"
        );
        assert_eq!(
            route_of(&saved(), &pool, &["codex"]),
            Some(("claudeAgent".into(), "claude-haiku-5-5".into()))
        );
        let without_codex: Vec<_> = pool[1..].to_vec();
        assert_eq!(
            route_of(&saved(), &without_codex, &[]),
            Some(("claudeAgent".into(), "claude-haiku-5-5".into()))
        );
        // v1's order alone would run Cursor's composer-2 here.
        assert_eq!(
            route_of(&saved(), &pool, &["codex", "claudeAgent"]),
            Some(("antigravity".into(), "gemini-4-hydrogen".into()))
        );
        let only_later: Vec<_> = pool[2..].to_vec();
        assert_eq!(
            route_of(&saved(), &only_later, &[]),
            Some(("antigravity".into(), "gemini-4-hydrogen".into()))
        );
    }

    /// After the chain, Auto takes the first light model in v1's provider order and catalog order, never a
    /// legacy, custom, non-text or non-chat one (no prices reach this route, so ids never decide).
    #[test]
    fn auto_takes_the_lowest_tier_light_model_after_the_chain() {
        let pool = [
            entry(
                "cursor",
                "cursor",
                true,
                serde_json::json!([
                    model("auto"),
                    model("composer-2"),
                    model("gpt-5.4-mini"),
                    model("gemini-3-flash"),
                    {"slug": "claude-3-haiku", "name": "h", "isCustom": false, "isLegacy": true},
                    {"slug": "acme-nano", "name": "n", "isCustom": true},
                    {"slug": "aaa-flash", "name": "f", "isCustom": false, "supportsTextGeneration": false},
                    model("gpt-4o-mini-tts")
                ]),
            ),
            entry(
                "grok",
                "grok",
                true,
                serde_json::json!([model("grok-build")]),
            ),
            entry(
                "opencode",
                "opencode",
                true,
                serde_json::json!([model("anthropic/claude-haiku-4-5")]),
            ),
        ];
        // v1's order alone would run Cursor's composer-2.
        assert_eq!(
            route_of(&saved(), &pool, &[]),
            Some(("cursor".into(), "gpt-5.4-mini".into()))
        );
        // A later provider's light model comes next, whatever its id.
        assert_eq!(
            route_of(&saved(), &pool, &["cursor"]),
            Some(("opencode".into(), "anthropic/claude-haiku-4-5".into()))
        );
    }

    /// Drivers whose text model keeps the model configured in that tool (OmO, Pi, Muse) stay out of Auto; v1's
    /// order runs them with that model.
    #[test]
    fn auto_leaves_drivers_that_keep_their_configured_model_to_v1_order() {
        let pool = [
            entry(
                "cursor",
                "cursor",
                true,
                serde_json::json!([model("auto"), model("composer-2")]),
            ),
            entry(
                "pi",
                "pi",
                true,
                serde_json::json!([model("gemini-3-flash")]),
            ),
            entry(
                "omo",
                "omo",
                true,
                serde_json::json!([model("gpt-5.4-mini")]),
            ),
        ];
        assert_eq!(
            route_of(&saved(), &pool, &[]),
            Some(("cursor".into(), "composer-2".into()))
        );
        assert_eq!(
            route_of(&saved(), &pool[1..], &[]),
            Some(("pi".into(), "gemini-3-flash".into()))
        );
    }

    /// Codex listing Luna under another spelling (a dated slug with the alias, a vendor prefix) still runs it with
    /// the default's low effort.
    #[test]
    fn auto_keeps_the_default_effort_for_another_spelling_of_luna() {
        for listed in [
            serde_json::json!({"slug": "gpt-6-luna-2026-12", "name": "l", "isCustom": false, "aliases": ["gpt-6-luna"]}),
            model("openai.gpt-6-luna"),
        ] {
            let slug = listed["slug"].as_str().unwrap().to_owned();
            let pool = [
                entry(
                    "codex",
                    "codex",
                    true,
                    serde_json::json!([model("gpt-6.1-terra"), listed]),
                ),
                entry(
                    "claudeAgent",
                    "claudeAgent",
                    true,
                    serde_json::json!([model("claude-haiku-5-5")]),
                ),
            ];
            assert_eq!(
                resolve_text_generation_route(&saved(), &pool, |_| true),
                Some(ModelSelection {
                    model: slug,
                    ..saved()
                })
            );
        }
    }

    /// With no chain or light model anywhere, Auto keeps v1's order and its per-driver text model.
    #[test]
    fn auto_without_a_light_model_keeps_v1_order() {
        let pool = [
            entry(
                "cursor",
                "cursor",
                true,
                serde_json::json!([model("auto"), model("composer-2")]),
            ),
            entry(
                "opencode",
                "opencode",
                true,
                serde_json::json!([model("opencode/big-pickle")]),
            ),
        ];
        assert_eq!(
            route_of(&saved(), &pool, &[]),
            Some(("cursor".into(), "composer-2".into()))
        );
    }

    /// Before discovery fills Codex's catalog, Auto still runs the saved default there, as before.
    #[test]
    fn auto_runs_luna_while_codex_discovery_is_pending() {
        let pool = [
            entry("codex", "codex", true, serde_json::json!([])),
            entry(
                "claudeAgent",
                "claudeAgent",
                true,
                serde_json::json!([model("claude-haiku-5-5")]),
            ),
        ];
        assert_eq!(
            resolve_text_generation_route(&saved(), &pool, |_| true),
            Some(saved())
        );
    }

    /// A pinned selection runs as saved even when the Auto chain's first model is ready, and when it
    /// cannot run the fallback keeps v1's order (Cursor before Antigravity).
    #[test]
    fn a_pinned_selection_runs_as_saved_and_falls_back_in_v1_order() {
        let pool = auto_pool();
        let opus = ModelSelection {
            options: Some(vec![goat2_contracts::ProviderOptionSelection {
                id: "effort".into(),
                value: goat2_contracts::ProviderOptionSelectionValue::Text("high".into()),
            }]),
            ..pinned("claudeAgent", "claude-opus-5-5")
        };
        assert_eq!(
            resolve_text_generation_route(&opus, &pool, |_| true),
            Some(opus.clone())
        );
        assert_eq!(
            route_of(&opus, &pool, &["codex", "claudeAgent"]),
            Some(("cursor".into(), "composer-2".into()))
        );
        // The same model as the default but another effort is a pin too.
        let luna_high = ModelSelection {
            options: Some(vec![goat2_contracts::ProviderOptionSelection {
                id: "reasoningEffort".into(),
                value: goat2_contracts::ProviderOptionSelectionValue::Text("high".into()),
            }]),
            ..pinned("codex", "gpt-6-luna")
        };
        assert_eq!(
            route_of(&luna_high, &pool, &["codex", "claudeAgent"]),
            Some(("cursor".into(), "composer-2".into()))
        );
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
