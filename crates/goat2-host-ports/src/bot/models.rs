//! A bot's default model, resolved against the live provider catalog (owner fix: the main bot's
//! default `gpt-6-astra` is not in every Codex catalog, so its composer showed no effort control).
//!
//! Lifted from GOAT v1 (goat origin/dev 916b5ccc1b2): `packages/shared/src/model.ts`
//! resolveSelectableModel (exact slug, then name, then catalog aliases, then the static
//! `MODEL_SLUG_ALIASES_BY_PROVIDER` table from `packages/contracts/src/model.ts:170`) and
//! `apps/web/src/modelSelection.ts` resolveAppModelSelectionForInstance (else the catalog's
//! default, else its first model). Added (owner): before the catalog default, the newest model
//! of the same family (the slug without its version, `gpt-6-astra` -> `gpt-6.2-astra`). With no
//! catalog, or a catalog without models, the selection stays and the UI shows v1's unavailable
//! state.
//!
//! No silent downgrade (Clean-Slate Bot PRD v3, safety invariant 1): a family match is never an
//! older version than the one selected, and a bot whose model a person selected, or whose thread
//! has started, is never moved to the catalog default, to another provider, or to a model that
//! would drop its options. Such a bot keeps its selection (profile and thread untouched) and the
//! pass reports a [ModelRefusal]. Only an unstarted bot whose model the host picked by itself
//! (the main bot's first start) still follows the catalog default or the best other provider.

use goat2_contracts::{
    ModelSelection, ProviderInstanceId, ProviderOptionDescriptor, ProviderOptionRole,
    ProviderOptionSelection, ProviderOptionSelectionValue, ServerProviderEntry,
    ServerProviderModel, ServerProviderState,
};

const CHECKING_STATUS_MESSAGE: &str = "Checking status…";

/// The option ids providers give their reasoning effort (`reasoningEffort` Codex, `effort` Claude,
/// `thought_level`, ...), also read by [crate::core::instructions::extract_reasoning_effort].
pub fn is_reasoning_option_id(id: &str) -> bool {
    matches!(
        id,
        "reasoningEffort" | "effort" | "thinkingLevel" | "reasoning_effort" | "thought_level"
    )
}

/// An option id whose text value is the model's effort: [is_reasoning_option_id] plus Pi's
/// `thinking` (`goat2-engine-sdk` pi/probe.rs), kept out of the cross-provider remap above.
pub fn is_effort_option_id(id: &str) -> bool {
    id == "thinking" || is_reasoning_option_id(id)
}

/// Filter and remap model `options` against a target model's `optionDescriptors`:
/// - Keeps options whose `id` and value type/choice are supported by `descriptors`.
/// - Remaps reasoning-effort option IDs across providers (e.g. `reasoningEffort` <-> `effort` /
///   `thinkingLevel`) when the target model declares a `role: reasoning` select descriptor
///   supporting that value.
/// - Drops provider-specific or unsupported options/values (e.g. Codex-only `serviceTier` or
///   `xhigh` on a model that only offers `low`/`medium`/`high`) so the target engine never
///   rejects stale options from a previous provider.
pub fn sanitize_options_for_descriptors(
    options: Option<&[ProviderOptionSelection]>,
    descriptors: &[ProviderOptionDescriptor],
) -> Option<Vec<ProviderOptionSelection>> {
    let options = options?;
    let mut sanitized: Vec<ProviderOptionSelection> = Vec::new();
    for opt in options {
        let mut matched: Option<ProviderOptionSelection> = None;
        for desc in descriptors {
            match desc {
                ProviderOptionDescriptor::Select {
                    id,
                    options: choices,
                    ..
                } if id == &opt.id => {
                    if let ProviderOptionSelectionValue::Text(val) = &opt.value
                        && let Some(choice) = choices
                            .iter()
                            .find(|c| c.id == *val)
                            .or_else(|| choices.iter().find(|c| c.id.eq_ignore_ascii_case(val)))
                    {
                        matched = Some(ProviderOptionSelection {
                            id: id.clone(),
                            value: ProviderOptionSelectionValue::Text(choice.id.clone()),
                        });
                    }
                    break;
                }
                ProviderOptionDescriptor::Boolean { id, .. } if id == &opt.id => {
                    if matches!(opt.value, ProviderOptionSelectionValue::Flag(_)) {
                        matched = Some(opt.clone());
                    }
                    break;
                }
                _ => {}
            }
        }
        if matched.is_none()
            && is_reasoning_option_id(&opt.id)
            && let ProviderOptionSelectionValue::Text(val) = &opt.value
        {
            for desc in descriptors {
                if let ProviderOptionDescriptor::Select {
                    id,
                    options: choices,
                    role: Some(ProviderOptionRole::Reasoning),
                    ..
                } = desc
                    && let Some(choice) = choices
                        .iter()
                        .find(|c| c.id == *val)
                        .or_else(|| choices.iter().find(|c| c.id.eq_ignore_ascii_case(val)))
                {
                    matched = Some(ProviderOptionSelection {
                        id: id.clone(),
                        value: ProviderOptionSelectionValue::Text(choice.id.clone()),
                    });
                    break;
                }
            }
        }
        if let Some(item) = matched
            && !sanitized.iter().any(|existing| existing.id == item.id)
        {
            sanitized.push(item);
        }
    }
    (!sanitized.is_empty()).then_some(sanitized)
}

/// Sanitize a `ModelSelection`'s `options` against `providers` for its target instance and model,
/// returning the sanitized selection and the ids of dropped options.
pub fn sanitize_selection_options_reporting_with(
    providers: Option<&[ServerProviderEntry]>,
    selection: &ModelSelection,
    cross_provider: bool,
) -> (ModelSelection, Vec<String>) {
    let mut out = selection.clone();
    let Some(opts) = out.options.as_deref() else {
        return (out, Vec::new());
    };
    if opts.is_empty() {
        out.options = None;
        return (out, Vec::new());
    }
    let Some(list) = providers else {
        return (out, Vec::new());
    };
    let model = list
        .iter()
        .find(|e| e.instance_id == selection.instance_id)
        .and_then(|e| e.probe.models.iter().find(|m| m.slug == selection.model));
    let dropped = match model
        .and_then(|m| m.capabilities.as_ref())
        .and_then(|c| c.option_descriptors.as_deref())
    {
        Some(descriptors) => {
            let dropped = dropped_options(Some(opts), descriptors);
            out.options = sanitize_options_for_descriptors(Some(opts), descriptors);
            dropped
        }
        None if cross_provider && model.is_some() => {
            let dropped = opts.iter().map(|o| o.id.clone()).collect();
            out.options = None;
            dropped
        }
        None => Vec::new(),
    };
    (out, dropped)
}

/// The catalog's preferred default model slug (explicit `isDefault`, else first model).
fn default_model_slug(models: &[ServerProviderModel]) -> Option<String> {
    models
        .iter()
        .find(|m| m.is_default == Some(true))
        .or_else(|| models.first())
        .map(|m| m.slug.clone())
}

/// Best enabled provider and default model from a live provider catalog:
/// 1. First enabled `Ready` provider with at least one model.
/// 2. Else first enabled non-`Disabled` provider with at least one model.
pub fn best_provider_selection(list: &[ServerProviderEntry]) -> Option<ModelSelection> {
    let entry = list
        .iter()
        .find(|e| {
            e.enabled && e.probe.status == ServerProviderState::Ready && !e.probe.models.is_empty()
        })
        .or_else(|| {
            list.iter().find(|e| {
                e.enabled
                    && e.probe.status != ServerProviderState::Disabled
                    && !e.probe.models.is_empty()
            })
        })?;
    let model = default_model_slug(&entry.probe.models)?;
    Some(ModelSelection {
        instance_id: entry.instance_id.clone(),
        model,
        options: None,
    })
}

pub fn is_checking_status(entry: &ServerProviderEntry) -> bool {
    entry.enabled
        && entry.probe.status == ServerProviderState::Warning
        && entry.probe.message.as_deref() == Some(CHECKING_STATUS_MESSAGE)
}

/// v1 MODEL_SLUG_ALIASES_BY_PROVIDER (Codex and Cursor rows; Claude and OpenCode have none).
fn static_alias(driver: &str, slug: &str) -> Option<&'static str> {
    Some(match (driver, slug) {
        ("codex", "gpt-5-codex") => "gpt-5.4",
        ("codex", "5.4") => "gpt-5.4",
        ("codex", "5.3") => "gpt-5.3-codex",
        ("codex", "gpt-5.3") => "gpt-5.3-codex",
        ("codex", "5.3-spark") => "gpt-5.3-codex-spark",
        ("codex", "gpt-5.3-spark") => "gpt-5.3-codex-spark",
        ("cursor", "composer") => "composer-2",
        ("cursor", "composer-1.5") => "composer-1.5",
        ("cursor", "composer-1") => "composer-1.5",
        ("cursor", "opus-4.6-thinking") => "claude-opus-4-6",
        ("cursor", "opus-4.6") => "claude-opus-4-6",
        ("cursor", "sonnet-4.6-thinking") => "claude-sonnet-4-6",
        ("cursor", "sonnet-4.6") => "claude-sonnet-4-6",
        ("cursor", "opus-4.5-thinking") => "claude-opus-4-5",
        ("cursor", "opus-4.5") => "claude-opus-4-5",
        _ => return None,
    })
}

/// v1 resolveSelectableModel: the catalog model the selection names, if any.
pub fn selectable(models: &[ServerProviderModel], driver: &str, selected: &str) -> Option<String> {
    let wanted = selected.trim();
    if wanted.is_empty() {
        return None;
    }
    let lower = wanted.to_lowercase();
    models
        .iter()
        .find(|m| m.slug == wanted)
        .or_else(|| models.iter().find(|m| m.name.to_lowercase() == lower))
        .or_else(|| {
            models.iter().find(|m| {
                m.aliases
                    .as_ref()
                    .is_some_and(|a| a.iter().any(|x| x.to_lowercase() == lower))
            })
        })
        .or_else(|| {
            let normalized = static_alias(driver, wanted)?;
            models.iter().find(|m| m.slug == normalized)
        })
        .map(|m| m.slug.clone())
}

/// A slug's family (its words without version numbers) and its version.
pub fn family(slug: &str) -> (String, Vec<u32>) {
    let mut words = Vec::new();
    let mut version = Vec::new();
    for word in slug.split('-') {
        let parts: Option<Vec<u32>> = word.split('.').map(|p| p.parse().ok()).collect();
        match parts {
            Some(nums) if !word.is_empty() && version.is_empty() => version = nums,
            _ => words.push(word),
        }
    }
    (words.join("-"), version)
}

/// The newest catalog model of the selection's family whose version is `at_least` or
/// `below` the selected one.
fn newest_of_family(
    models: &[ServerProviderModel],
    selected: &str,
    at_least: bool,
) -> Option<String> {
    let (want, version) = family(selected.trim());
    if version.is_empty() || want.is_empty() {
        return None;
    }
    models
        .iter()
        .map(|m| (family(&m.slug), &m.slug))
        .filter(|((f, v), _)| *f == want && !v.is_empty() && (*v >= version) == at_least)
        .max_by(|((_, a), _), ((_, b), _)| a.cmp(b))
        .map(|(_, slug)| slug.clone())
}

/// The newest catalog model of the selection's family, never an older version than the one
/// selected (owner fix: `gpt-6-astra` -> `gpt-6.2-astra`; `gpt-6.3-astra` never becomes
/// `gpt-6.2-astra`).
pub fn same_family(models: &[ServerProviderModel], selected: &str) -> Option<String> {
    newest_of_family(models, selected, true)
}

/// Whether `candidate` is an older version of `selected`'s family (`gpt-6.2-astra` for
/// `gpt-6.3-astra`), however it was found: slug, name, alias or catalog default.
fn older_in_family(selected: &str, candidate: &str) -> bool {
    let (want, version) = family(selected.trim());
    let (found, found_version) = family(candidate.trim());
    !want.is_empty()
        && !version.is_empty()
        && found == want
        && !found_version.is_empty()
        && found_version < version
}

/// The model a selection runs as in this catalog without substituting anything: the model it
/// names (slug, name, alias) or a same-or-newer version of its family, never an older version
/// of its family (even when a catalog alias or name points there). None = it is unavailable.
pub fn resolve(models: &[ServerProviderModel], driver: &str, selected: &str) -> Option<String> {
    selectable(models, driver, selected)
        .filter(|model| !older_in_family(selected, model))
        .or_else(|| same_family(models, selected))
}

/// Why a bot keeps its default model instead of being moved to another one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelRefusal {
    /// The catalog only has older versions of the selected model's family.
    Downgrade {
        selected: String,
        newest_available: String,
    },
    /// The selected model is not in the catalog and nothing of its family is the same or newer;
    /// `fallback` is the catalog default it would otherwise have become.
    ModelUnavailable {
        selected: String,
        fallback: Option<String>,
    },
    /// The model the selection resolves to does not offer these options of the selection.
    OptionsDropped { model: String, dropped: Vec<String> },
    /// The selection's provider is missing, turned off or lists no models; `fallback` is the
    /// provider it would otherwise have moved to.
    ProviderUnavailable {
        instance_id: ProviderInstanceId,
        fallback: Option<ProviderInstanceId>,
    },
}

impl std::fmt::Display for ModelRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Downgrade {
                selected,
                newest_available,
            } => write!(
                f,
                "{selected} is not available here; only the older {newest_available} is, and a model is never downgraded on its own"
            ),
            Self::ModelUnavailable { selected, .. } => write!(
                f,
                "{selected} is not available here; the selected model is kept until it is available or another model is picked"
            ),
            Self::OptionsDropped { model, dropped } => write!(
                f,
                "{model} does not offer {}; the selected options are kept",
                dropped.join(", ")
            ),
            Self::ProviderUnavailable { instance_id, .. } => write!(
                f,
                "provider {instance_id} is not available here; the selected provider is kept"
            ),
        }
    }
}

/// The ids of the options in `options` that `descriptors` cannot carry with the same value,
/// including one that maps onto the same target option as an earlier one with another value
/// (`reasoningEffort: high` and `effort: low` both landing on `effort`).
pub fn dropped_options(
    options: Option<&[ProviderOptionSelection]>,
    descriptors: &[ProviderOptionDescriptor],
) -> Vec<String> {
    let mut kept: Vec<ProviderOptionSelection> = Vec::new();
    let mut dropped = Vec::new();
    for opt in options.unwrap_or_default() {
        let mapped = sanitize_options_for_descriptors(Some(std::slice::from_ref(opt)), descriptors)
            .and_then(|mapped| mapped.into_iter().next());
        match mapped {
            Some(mapped) => match kept.iter().find(|k| k.id == mapped.id) {
                Some(earlier) if earlier.value == mapped.value => {}
                Some(_) => dropped.push(opt.id.clone()),
                None => kept.push(mapped),
            },
            None => dropped.push(opt.id.clone()),
        }
    }
    dropped
}

/// Why nothing in `models` may stand in for `selected`.
fn unavailable(models: &[ServerProviderModel], selected: &str) -> ModelRefusal {
    match newest_of_family(models, selected, false) {
        Some(newest_available) => ModelRefusal::Downgrade {
            selected: selected.to_owned(),
            newest_available,
        },
        None => ModelRefusal::ModelUnavailable {
            selected: selected.to_owned(),
            fallback: default_model_slug(models),
        },
    }
}

/// The selection a bot's default runs as in one provider's catalog.
///
/// `may_substitute` is true only for an unstarted bot whose model the host picked by itself: it
/// alone may become the catalog default (or, when that is an older version of its family, the
/// first model that is not) or lose options the new model lacks. Every other bot keeps its
/// selection unless the catalog has the model it names (or a same-or-newer version of its
/// family) with all of its options.
pub fn resolve_selection(
    models: &[ServerProviderModel],
    driver: &str,
    selection: &ModelSelection,
    may_substitute: bool,
) -> Result<ModelSelection, ModelRefusal> {
    let model = match resolve(models, driver, &selection.model) {
        Some(model) => model,
        None if may_substitute => {
            let allowed: Vec<&ServerProviderModel> = models
                .iter()
                .filter(|m| !older_in_family(&selection.model, &m.slug))
                .collect();
            match allowed
                .iter()
                .find(|m| m.is_default == Some(true))
                .or_else(|| allowed.first())
            {
                Some(m) => m.slug.clone(),
                None => return Err(unavailable(models, &selection.model)),
            }
        }
        None => return Err(unavailable(models, &selection.model)),
    };
    let mut next = selection.clone();
    if let Some(descriptors) = models
        .iter()
        .find(|m| m.slug == model)
        .and_then(|m| m.capabilities.as_ref())
        .and_then(|c| c.option_descriptors.as_deref())
    {
        let dropped = dropped_options(selection.options.as_deref(), descriptors);
        if !dropped.is_empty() && !may_substitute {
            return Err(ModelRefusal::OptionsDropped { model, dropped });
        }
        next.options = sanitize_options_for_descriptors(selection.options.as_deref(), descriptors);
    }
    next.model = model;
    Ok(next)
}

/// What a reconciliation pass does with one bot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Keep,
    Refused(ModelRefusal),
    /// Same provider, another model or options (resolved by [resolve_selection]).
    Resolve {
        old: ModelSelection,
        next: ModelSelection,
    },
    /// An unstarted host-picked bot moves to the best available provider.
    Move {
        old: ModelSelection,
        next: ModelSelection,
    },
}
