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
    ModelSelection, PERSISTENCE_MODE_OPTION, ProviderInstanceId, ProviderOptionDescriptor,
    ProviderOptionRole, ProviderOptionSelection, ProviderOptionSelectionValue, ServerProviderEntry,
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

/// An explicit opt-in requires the exact model on the executing provider. An old catalog
/// can never prevent a person from turning the mode off.
pub fn validate_persistence(
    providers: Option<&[ServerProviderEntry]>,
    selection: &ModelSelection,
) -> Result<(), &'static str> {
    let options = selection.options.as_deref().unwrap_or_default();
    validate_persistence_options(options)?;
    if selection.persistence_mode() != Some(true) {
        return Ok(());
    }
    let supported = providers
        .and_then(|list| list.iter().find(|e| e.instance_id == selection.instance_id))
        .filter(|e| {
            e.enabled
                && e.probe.installed
                && !is_checking_status(e)
                && !matches!(
                    e.probe.status,
                    ServerProviderState::Disabled | ServerProviderState::Error
                )
        })
        .is_some_and(|e| advertises_persistence(&e.driver, &e.probe.models, &selection.model));
    if !supported {
        return Err("The selected provider and model do not advertise persistence mode.");
    }
    Ok(())
}

fn advertises_persistence(driver: &str, models: &[ServerProviderModel], slug: &str) -> bool {
    driver == goat2_contracts::EngineDriver::Codex.driver_kind() && models.iter().find(|m| m.slug == slug)
        .and_then(|m| m.capabilities.as_ref())
        .and_then(|c| c.option_descriptors.as_deref())
        .is_some_and(|descriptors| {
            descriptors.iter().any(|d| {
                matches!(d, ProviderOptionDescriptor::Boolean { id, .. } if id == PERSISTENCE_MODE_OPTION)
            })
        })
}

/// Check before merging remote overrides so a duplicate cannot hide a malformed option.
pub fn validate_persistence_options(
    options: &[ProviderOptionSelection],
) -> Result<(), &'static str> {
    if !options
        .iter()
        .any(ProviderOptionSelection::is_persistence_option)
    {
        return Ok(());
    }
    let mut modes = options.iter().filter(|o| o.id == PERSISTENCE_MODE_OPTION);
    if modes
        .next()
        .is_some_and(|option| !matches!(option.value, ProviderOptionSelectionValue::Flag(_)))
        || modes.next().is_some()
        || options.iter().filter(|o| o.id == "reasoningEffort").count() > 1
    {
        return Err("Use a single boolean persistenceMode option.");
    }
    Ok(())
}

/// The session mode option and the empty choice under the names earlier builds saved.
const LEGACY_SESSION_MODE_OPTION: &str = "_t3/session-mode";
const LEGACY_EMPTY_CHOICE: &str = "_t3/empty";

/// `options` with a pick saved under the old session mode id last: the first of two equal ids wins.
fn earlier_names_last(
    options: &[ProviderOptionSelection],
) -> impl Iterator<Item = &ProviderOptionSelection> {
    let earlier = |o: &&ProviderOptionSelection| o.id == LEGACY_SESSION_MODE_OPTION;
    options
        .iter()
        .filter(move |o| !earlier(o))
        .chain(options.iter().filter(earlier))
}

/// `option` with the names earlier builds saved replaced by the ones probes report now.
fn with_current_names(option: &ProviderOptionSelection) -> ProviderOptionSelection {
    let mut option = option.clone();
    if option.id == LEGACY_SESSION_MODE_OPTION {
        option.id = "_goat2/session-mode".into();
    }
    if matches!(&option.value, ProviderOptionSelectionValue::Text(v) if v == LEGACY_EMPTY_CHOICE) {
        option.value = ProviderOptionSelectionValue::Text("_goat2/empty".into());
    }
    option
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
    for opt in earlier_names_last(options).map(with_current_names) {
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
    let entry =
        providers.and_then(|list| list.iter().find(|e| e.instance_id == selection.instance_id));
    let same_driver = entry.map_or(!cross_provider, |e| {
        e.driver == goat2_contracts::EngineDriver::Codex.driver_kind()
    });
    if !same_driver
        && opts
            .iter()
            .any(ProviderOptionSelection::is_persistence_option)
    {
        out = selection.without_persistence();
    }
    let model = entry.and_then(|e| e.probe.models.iter().find(|m| m.slug == selection.model));
    let descriptors = model
        .and_then(|m| m.capabilities.as_ref())
        .and_then(|c| c.option_descriptors.as_deref())
        .or_else(|| (cross_provider && model.is_some()).then_some(&[][..]));
    let Some(descriptors) = descriptors else {
        return (out, Vec::new());
    };
    let (options, dropped) = model_options(
        out.options.as_deref(),
        descriptors,
        same_driver && out.persistence_mode().is_some(),
    );
    out.options = options;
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
    model_options(options, descriptors, false).1
}

/// Preserve ordinary effort and the validated override together, including a disable
/// after a catalog downgrade. All other options follow the normal descriptor policy.
fn model_options(
    options: Option<&[ProviderOptionSelection]>,
    descriptors: &[ProviderOptionDescriptor],
    preserve_persistence: bool,
) -> (Option<Vec<ProviderOptionSelection>>, Vec<String>) {
    let mut kept: Vec<ProviderOptionSelection> = Vec::new();
    let mut dropped = Vec::new();
    for opt in earlier_names_last(options.unwrap_or_default()) {
        let mapped = if preserve_persistence
            && (opt.is_persistence_option()
                || (opt.id == "reasoningEffort"
                    && matches!(&opt.value, ProviderOptionSelectionValue::Text(v) if !v.is_empty())))
        {
            Some(opt.clone())
        } else {
            sanitize_options_for_descriptors(Some(std::slice::from_ref(opt)), descriptors)
                .and_then(|mapped| mapped.into_iter().next())
        };
        match mapped {
            Some(mapped) => match kept.iter().find(|k| k.id == mapped.id) {
                Some(earlier) if earlier.value == mapped.value => {}
                // The pick under the current id replaced it.
                Some(_) if opt.id == LEGACY_SESSION_MODE_OPTION => {}
                Some(_) => dropped.push(opt.id.clone()),
                None => kept.push(mapped),
            },
            None => dropped.push(opt.id.clone()),
        }
    }
    ((!kept.is_empty()).then_some(kept), dropped)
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
    if validate_persistence_options(selection.options.as_deref().unwrap_or_default()).is_err()
        || (selection.persistence_mode() == Some(true)
            && !advertises_persistence(driver, models, &selection.model))
    {
        return Err(ModelRefusal::OptionsDropped {
            model: selection.model.clone(),
            dropped: vec![PERSISTENCE_MODE_OPTION.into()],
        });
    }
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
        let (options, dropped) = model_options(
            selection.options.as_deref(),
            descriptors,
            driver == goat2_contracts::EngineDriver::Codex.driver_kind()
                && selection.persistence_mode().is_some(),
        );
        if !dropped.is_empty() && !may_substitute {
            return Err(ModelRefusal::OptionsDropped { model, dropped });
        }
        next.options = options;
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

/// Why this machine cannot run `selection`'s model, when its provider lists models and that one
/// is not among them (slug or alias). A remote launch may carry the sender's own selection
/// (its caller's model, inherited): PC1 (2026-12-07) accepted the Mac's
/// `codex` + `anthropic/claude-opus-5-5` (the Mac's Codex routes through OpenCodex) and Codex refused it only
/// at turn time ("not supported when using Codex with a ChatGPT account"). The local child resolver
/// refuses the same way (core::mcp_ops "Model ... is not advertised"). An instance this machine
/// does not list, an empty list, Codex's `default` and Antigravity's `<family>-<thinking>` names are
/// left to the provider.
pub fn unoffered_model(
    providers: Option<&[goat2_contracts::ServerProviderEntry]>,
    selection: &goat2_contracts::ModelSelection,
) -> Option<String> {
    if let Err(reason) = validate_persistence(providers, selection) {
        return Some(reason.into());
    }
    if selection.model == "default" {
        return None;
    }
    let entry = providers?
        .iter()
        .find(|e| e.instance_id == selection.instance_id)?;
    let models = &entry.probe.models;
    if models.is_empty() || entry.driver == "antigravity" {
        return None;
    }
    let offered = models.iter().any(|m| {
        m.slug == selection.model
            || m.aliases.as_ref().is_some_and(|a| {
                a.iter()
                    .any(|alias| alias.eq_ignore_ascii_case(&selection.model))
            })
    });
    if offered {
        return None;
    }
    let mut names: Vec<&str> = models.iter().map(|m| m.slug.as_str()).take(12).collect();
    if models.len() > names.len() {
        names.push("...");
    }
    Some(format!(
        "Model {} is not offered by provider {} on this machine (it offers {}); launch again with a modelSelection this machine lists (provider.list with host).",
        selection.model,
        selection.instance_id,
        names.join(", ")
    ))
}

#[cfg(test)]
#[path = "persistence_tests.rs"]
mod persistence_tests;
