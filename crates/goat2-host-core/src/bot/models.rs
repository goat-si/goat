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
    BotProfile, ModelSelection, ProviderInstanceId, ProviderOptionDescriptor, ProviderOptionRole,
    ProviderOptionSelection, ProviderOptionSelectionValue, ServerProviderEntry,
    ServerProviderModel, ServerProviderState,
};

use crate::core::Host;

const CHECKING_STATUS_MESSAGE: &str = "Checking status…";

/// The option ids providers give their reasoning effort (`reasoningEffort` Codex, `effort` Claude,
/// `thought_level`, ...), also read by [crate::core::instructions::extract_reasoning_effort].
pub(crate) fn is_reasoning_option_id(id: &str) -> bool {
    matches!(
        id,
        "reasoningEffort" | "effort" | "thinkingLevel" | "reasoning_effort" | "thought_level"
    )
}

/// An option id whose text value is the model's effort: [is_reasoning_option_id] plus Pi's
/// `thinking` (`goat2-engine-sdk` pi/probe.rs), kept out of the cross-provider remap above.
pub(crate) fn is_effort_option_id(id: &str) -> bool {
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

/// Sanitize a `ModelSelection`'s `options` against the live provider catalog for its target
/// instance and model. Leaves options untouched when no catalog is loaded yet.
pub fn sanitize_selection_options(
    host: &Host,
    selection: &ModelSelection,
    cross_provider: bool,
) -> ModelSelection {
    sanitize_selection_options_reporting(host, selection, cross_provider).0
}

/// [sanitize_selection_options] and the ids of the options it dropped (or could not carry with
/// the same value), for the bot model policy's strict explicit picks.
pub(crate) fn sanitize_selection_options_reporting(
    host: &Host,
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
    let Some(list) = host.inner.providers.current() else {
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
pub(crate) fn best_provider_selection(list: &[ServerProviderEntry]) -> Option<ModelSelection> {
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

pub(crate) fn is_checking_status(entry: &ServerProviderEntry) -> bool {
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
fn family(slug: &str) -> (String, Vec<u32>) {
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
fn dropped_options(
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
enum Decision {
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

fn decide(host: &Host, list: &[ServerProviderEntry], bot: &BotProfile) -> Decision {
    if bot.archived_at.is_some() {
        return Decision::Keep;
    }
    let selection = &bot.default_model_selection;
    let entry = list.iter().find(|e| e.instance_id == selection.instance_id);
    if entry.is_some_and(is_checking_status) {
        // Still probing an enabled provider: wait for its probe to finish before deciding.
        return Decision::Keep;
    }
    let card = host.inner.store.card(&bot.session_thread_id);
    // A bot without a thread card counts as started: nothing may be substituted for it.
    let started = card
        .as_ref()
        .is_none_or(|card| crate::core::commands::thread_started(host, card));
    let may_substitute = !started && super::registry::default_model_chosen_by_host(host, bot);
    match entry {
        Some(entry) if entry.enabled && !entry.probe.models.is_empty() => {
            match resolve_selection(
                &entry.probe.models,
                &entry.driver,
                selection,
                may_substitute,
            ) {
                Ok(next) if next == *selection => Decision::Keep,
                Ok(next) => Decision::Resolve {
                    old: selection.clone(),
                    next,
                },
                Err(refusal) => Decision::Refused(refusal),
            }
        }
        _ => {
            let fallback = best_provider_selection(list)
                .filter(|next| next.instance_id != selection.instance_id);
            let Some(card) = card.filter(|_| may_substitute) else {
                return Decision::Refused(ModelRefusal::ProviderUnavailable {
                    instance_id: selection.instance_id.clone(),
                    fallback: fallback.map(|next| next.instance_id),
                });
            };
            if card.engine.model_selection != *selection
                || card.engine.provider_instance_id != selection.instance_id
            {
                return Decision::Keep;
            }
            match fallback {
                Some(next) => Decision::Move {
                    old: selection.clone(),
                    next,
                },
                None => Decision::Keep,
            }
        }
    }
}

/// Log a refusal once per bot until its decision changes (passes run on every catalog change).
fn report(host: &Host, bot: &BotProfile, decision: &Decision) {
    static REPORTED: std::sync::Mutex<Vec<(String, ModelRefusal)>> =
        std::sync::Mutex::new(Vec::new());
    let key = format!(
        "{}\0{}",
        host.options().data_dir.display(),
        bot.bot_id.as_str()
    );
    let mut reported = REPORTED.lock().expect("reported refusals");
    let before = reported.iter().position(|(k, _)| *k == key);
    let Decision::Refused(refusal) = decision else {
        if let Some(at) = before {
            reported.swap_remove(at);
        }
        return;
    };
    match before {
        Some(at) if reported[at].1 == *refusal => return,
        Some(at) => reported[at].1 = refusal.clone(),
        None => reported.push((key, refusal.clone())),
    }
    tracing::warn!(
        bot = %bot.bot_id,
        instance = %bot.default_model_selection.instance_id,
        model = %bot.default_model_selection.model,
        refusal = ?refusal,
        "bot default model kept: {refusal}"
    );
}

/// Point every bot whose default model resolves differently in its provider's catalog at that
/// model: the profile's default and the bot thread's selection (when the thread still runs the
/// old default; a model a person picked on the thread is left alone). Only exact, alias and
/// same-or-newer family matches with every option kept are applied, except for an unstarted bot
/// whose model the host picked by itself, which also follows the catalog default.
///
/// When such an unstarted host-picked bot's provider is missing, disabled, or has no models (e.g.
/// Main Bot fell back to Codex at boot before the catalog arrived, while only Claude /
/// Antigravity / Grok is enabled), move it to the best available enabled provider's default
/// model. A started bot, or one whose model a person selected, is never moved: it keeps its
/// selection and the pass reports why ([ModelRefusal]).
///
/// With `probe_only` nothing is written: it answers whether a pass would change a bot. `only_bot`
/// limits the pass to one bot.
fn reconcile(host: &Host, probe_only: bool, only_bot: Option<&goat2_contracts::BotId>) -> bool {
    let Some(list) = host.inner.providers.current() else {
        return false;
    };
    for bot in host.bots_snapshot() {
        if only_bot.is_some_and(|id| *id != bot.bot_id) {
            continue;
        }
        let decision = decide(host, &list, &bot);
        if probe_only {
            report(host, &bot, &decision);
        }
        match decision {
            Decision::Keep | Decision::Refused(_) => {}
            Decision::Resolve { .. } | Decision::Move { .. } if probe_only => return true,
            Decision::Resolve { old, next } => {
                // The bot thread first, decided on its current card: only while it still runs
                // exactly the old default (a model or options a person picked since stay).
                let thread = &bot.session_thread_id;
                let moved = host.append_decided(thread, |card| {
                    if card.engine.model_selection == old {
                        vec![goat2_contracts::LogEvent::ThreadChanged(Box::new(
                            goat2_contracts::ThreadChanged {
                                model_selection: Some(next.clone()),
                                ..Default::default()
                            },
                        ))]
                    } else {
                        Vec::new()
                    }
                });
                if let Err(err) = moved {
                    // The profile keeps the old default, so the next catalog change tries again.
                    tracing::warn!(%thread, %err, "bot thread model not updated");
                    continue;
                }
                // Then the profile, only while it still holds the same old default.
                let updated = super::registry::update_bot_default_from_catalog(
                    host,
                    &bot.bot_id,
                    &old,
                    &next,
                );
                if let Err(err) = updated {
                    tracing::warn!(bot = %bot.bot_id, %err, "bot default model not updated");
                    continue;
                }
                tracing::info!(bot = %bot.bot_id, from = %old.model, to = %next.model, "bot default model resolved against the catalog");
            }
            Decision::Move { old, next } => {
                let thread = &bot.session_thread_id;
                let mut emitted = false;
                let moved = host.append_decided(thread, |card| {
                    if card.engine.model_selection == old
                        && card.engine.provider_instance_id == old.instance_id
                        && card.engine_ref.is_none()
                    {
                        emitted = true;
                        vec![goat2_contracts::LogEvent::ThreadChanged(Box::new(
                            goat2_contracts::ThreadChanged {
                                model_selection: Some(next.clone()),
                                provider_instance_id: Some(next.instance_id.clone()),
                                ..Default::default()
                            },
                        ))]
                    } else {
                        Vec::new()
                    }
                });
                if let Err(err) = moved {
                    tracing::warn!(%thread, %err, "unstarted bot provider not reconciled");
                    continue;
                }
                if !emitted {
                    continue;
                }
                let updated = super::registry::update_bot_default_from_catalog(
                    host,
                    &bot.bot_id,
                    &old,
                    &next,
                );
                if let Err(err) = updated {
                    tracing::warn!(bot = %bot.bot_id, %err, "bot default provider not updated");
                    continue;
                }
                tracing::info!(
                    bot = %bot.bot_id,
                    from_instance = %old.instance_id,
                    to_instance = %next.instance_id,
                    to_model = %next.model,
                    "unstarted bot provider reconciled against the catalog"
                );
            }
        }
    }
    false
}

/// Whether a bot's thread waits for a provider switch to its profile's default (e.g. one deferred
/// while a run was active, before the host shut down and settled that run) that can be made now.
fn deferred_switch_due(host: &Host, bot: &goat2_contracts::BotProfile) -> bool {
    let wanted = &bot.default_model_selection;
    bot.archived_at.is_none()
        && host
            .inner
            .store
            .card(&bot.session_thread_id)
            .is_some_and(|card| card.engine.provider_instance_id != wanted.instance_id)
        && host
            .inner
            .providers
            .instance(wanted.instance_id.as_str())
            .is_some_and(|instance| instance.enabled)
        && host
            .inner
            .providers
            .model_elsewhere(wanted.instance_id.as_str(), &wanted.model)
            .is_none()
}

/// The bots whose deferred provider switch can be finished now.
fn deferred_candidates(host: &Host) -> Vec<goat2_contracts::BotProfile> {
    host.bots_snapshot()
        .into_iter()
        .filter(|bot| deferred_switch_due(host, bot))
        .collect()
}

/// A person's deferred provider switch as it may be sent to the thread: the selection itself
/// (alias or same-or-newer family normalized, every option kept), `Ok(None)` while its provider
/// is still being probed, or why it waits. Without a catalog for the target (none loaded, no
/// entry, no models) the selection goes as it is: nothing is substituted or stripped.
pub(crate) fn deferred_selection(
    host: &Host,
    selection: &ModelSelection,
) -> Result<Option<ModelSelection>, ModelRefusal> {
    let Some(list) = host.inner.providers.current() else {
        return Ok(Some(selection.clone()));
    };
    match list.iter().find(|e| e.instance_id == selection.instance_id) {
        Some(entry) if is_checking_status(entry) => Ok(None),
        Some(entry) if !entry.probe.models.is_empty() => {
            resolve_selection(&entry.probe.models, &entry.driver, selection, false).map(Some)
        }
        _ => Ok(Some(selection.clone())),
    }
}

/// Finish deferred bot provider switches, then [reconcile] against the catalog. One pass runs at
/// a time. Each bot is decided under its thread's change fence (so a ChangeThread in flight on
/// that thread finishes first) and the command lock (so it never interleaves with update_bot or
/// create_bot), but the command lock is held only to decide and enqueue: the thread's actor runs
/// the switch and rechecks the decision when it reaches the mailbox. A pass with nothing to do
/// never takes the command lock.
async fn reconcile_locked(host: &Host) {
    let _pass = host.inner.bot.reconcile_pass().await;
    if host.is_shutting_down() {
        return;
    }
    for candidate in deferred_candidates(host) {
        let fence = crate::core::commands::change_fence(host, &candidate.session_thread_id);
        let _thread = fence.lock().await;
        let commands = host.inner.command_lock.lock("reconcile_bots").await;
        if host.is_shutting_down() {
            return;
        }
        let Some(bot) = host.bot(&candidate.bot_id) else {
            continue;
        };
        if bot.session_thread_id != candidate.session_thread_id || !deferred_switch_due(host, &bot)
        {
            continue;
        }
        let Some(card) = host.inner.store.card(&bot.session_thread_id) else {
            continue;
        };
        // Never stripped or substituted: a selection the target catalog cannot run as chosen
        // waits (pending switch, profile and thread untouched); [reconcile] reports why.
        let selection = match deferred_selection(host, &bot.default_model_selection) {
            Ok(Some(selection)) => selection,
            Ok(None) | Err(_) => continue,
        };
        let (reply, result) = tokio::sync::oneshot::channel();
        let sent = host.send(
            &bot.session_thread_id,
            crate::core::actor::Msg::ReconcileBotProvider {
                bot_id: bot.bot_id.clone(),
                selection,
                expected_profile: bot.default_model_selection.clone(),
                expected: super::registry::thread_selection(&card),
                reply,
            },
        );
        drop(commands);
        if !sent {
            tracing::warn!(bot = %bot.bot_id, thread = %bot.session_thread_id, "deferred bot provider switch not reconciled: thread actor unavailable");
            continue;
        }
        match result.await {
            Ok(Ok(())) => {}
            Ok(Err(err)) => tracing::warn!(
                bot = %bot.bot_id,
                thread = %bot.session_thread_id,
                reason = ?err,
                "deferred bot provider switch not reconciled on start"
            ),
            Err(_) => tracing::warn!(
                bot = %bot.bot_id,
                thread = %bot.session_thread_id,
                "deferred bot provider switch not reconciled: thread actor stopped"
            ),
        }
    }
    for bot in host.bots_snapshot() {
        if !reconcile(host, true, Some(&bot.bot_id)) {
            continue;
        }
        let fence = crate::core::commands::change_fence(host, &bot.session_thread_id);
        let _thread = fence.lock().await;
        let _commands = host.inner.command_lock.lock("reconcile_bots").await;
        if host.is_shutting_down() {
            return;
        }
        reconcile(host, false, Some(&bot.bot_id));
    }
}

/// Reconcile once soon (a bot was created after the catalog was published).
pub fn request(host: &Host) {
    let h = host.clone();
    let task = tokio::spawn(async move { reconcile_locked(&h).await });
    host.track(&task);
}

/// Reconcile now and whenever the provider list changes.
pub fn start(host: &Host) {
    // Subscribed first, so a list published during the first pass is not missed.
    let mut rx = host.inner.providers.subscribe();
    let h = host.clone();
    let task = tokio::spawn(async move {
        reconcile_locked(&h).await;
        while rx.changed().await.is_ok() {
            reconcile_locked(&h).await;
        }
    });
    host.track(&task);
}

#[cfg(test)]
#[path = "models_tests.rs"]
mod tests;

#[cfg(any(test, feature = "test-support"))]
pub fn test_is_checking_status(entry: &ServerProviderEntry) -> bool {
    is_checking_status(entry)
}
