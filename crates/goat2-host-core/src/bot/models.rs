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

use goat2_contracts::{
    ModelSelection, ProviderOptionDescriptor, ProviderOptionRole, ProviderOptionSelection,
    ProviderOptionSelectionValue, ServerProviderEntry, ServerProviderModel, ServerProviderState,
};

use crate::core::Host;

const CHECKING_STATUS_MESSAGE: &str = "Checking status…";

fn is_reasoning_option_id(id: &str) -> bool {
    matches!(
        id,
        "reasoningEffort" | "effort" | "thinkingLevel" | "reasoning_effort" | "thought_level"
    )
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
pub(crate) fn sanitize_selection_options(
    host: &Host,
    selection: &ModelSelection,
    cross_provider: bool,
) -> ModelSelection {
    let mut out = selection.clone();
    let Some(opts) = out.options.as_deref() else {
        return out;
    };
    if opts.is_empty() {
        out.options = None;
        return out;
    }
    let Some(list) = host.inner.providers.current() else {
        return out;
    };
    let model = list
        .iter()
        .find(|e| e.instance_id == selection.instance_id)
        .and_then(|e| e.probe.models.iter().find(|m| m.slug == selection.model));
    match model
        .and_then(|m| m.capabilities.as_ref())
        .and_then(|c| c.option_descriptors.as_deref())
    {
        Some(descriptors) => {
            out.options = sanitize_options_for_descriptors(Some(opts), descriptors);
        }
        None if cross_provider && model.is_some() => {
            out.options = None;
        }
        None => {}
    }
    out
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

fn is_checking_status(entry: &ServerProviderEntry) -> bool {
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

/// The newest catalog model of the selection's family (owner fix).
pub fn same_family(models: &[ServerProviderModel], selected: &str) -> Option<String> {
    let (want, version) = family(selected.trim());
    if version.is_empty() || want.is_empty() {
        return None;
    }
    models
        .iter()
        .map(|m| (family(&m.slug), &m.slug))
        .filter(|((f, v), _)| *f == want && !v.is_empty())
        .max_by(|((_, a), _), ((_, b), _)| a.cmp(b))
        .map(|(_, slug)| slug.clone())
}

/// The model a selection runs as in this catalog; None = nothing fits (keep it, shown unavailable).
pub fn resolve(models: &[ServerProviderModel], driver: &str, selected: &str) -> Option<String> {
    selectable(models, driver, selected)
        .or_else(|| same_family(models, selected))
        .or_else(|| {
            models
                .iter()
                .find(|m| m.is_default == Some(true))
                .or_else(|| models.first())
                .map(|m| m.slug.clone())
        })
}

/// Point every bot whose default model is missing from its provider's catalog at the model it
/// resolves to: the profile's default and the bot thread's selection (when the thread still runs
/// the old default; a model a person picked on the thread is left alone).
///
/// When an unstarted bot's current provider is missing, disabled, or has no models (e.g. Main Bot
/// fell back to Codex at boot before the catalog arrived, while only Claude / Antigravity / Grok
/// is enabled), move that unstarted bot to the best available enabled provider's default model.
/// Started bots and enabled providers with models are never moved across providers.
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
        if bot.archived_at.is_some() {
            continue;
        }
        let selection = &bot.default_model_selection;
        let entry = list.iter().find(|e| e.instance_id == selection.instance_id);
        match entry {
            Some(entry) if entry.enabled && !entry.probe.models.is_empty() => {
                let Some(model) = resolve(&entry.probe.models, &entry.driver, &selection.model)
                else {
                    continue;
                };
                let old = selection.clone();
                let mut next = old.clone();
                next.model = model.clone();
                if let Some(descriptors) = entry
                    .probe
                    .models
                    .iter()
                    .find(|m| m.slug == next.model)
                    .and_then(|m| m.capabilities.as_ref())
                    .and_then(|c| c.option_descriptors.as_deref())
                {
                    next.options =
                        sanitize_options_for_descriptors(next.options.as_deref(), descriptors);
                }
                if next == old {
                    continue;
                }
                if probe_only {
                    return true;
                }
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
                let updated = super::registry::update_bot_if(host, &bot.bot_id, |b| {
                    if b.default_model_selection != old {
                        return false;
                    }
                    b.default_model_selection = next.clone();
                    true
                });
                if let Err(err) = updated {
                    tracing::warn!(bot = %bot.bot_id, %err, "bot default model not updated");
                    continue;
                }
                let old = old.model;
                tracing::info!(bot = %bot.bot_id, from = %old, to = %model, "bot default model resolved against the catalog");
            }
            // Still probing an enabled provider: wait for its probe to finish before deciding.
            Some(entry) if is_checking_status(entry) => continue,
            _ => {
                // Provider is missing, disabled, or has no models: move only if unstarted.
                let thread = &bot.session_thread_id;
                let Some(card) = host.inner.store.card(thread) else {
                    continue;
                };
                if crate::core::commands::thread_started(host, &card) {
                    continue;
                }
                let old = selection.clone();
                if card.engine.model_selection != old
                    || card.engine.provider_instance_id != old.instance_id
                {
                    continue;
                }
                let Some(next) = best_provider_selection(&list) else {
                    continue;
                };
                if next.instance_id == old.instance_id {
                    continue;
                }
                if probe_only {
                    return true;
                }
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
                let updated = super::registry::update_bot_if(host, &bot.bot_id, |b| {
                    if b.default_model_selection != old {
                        return false;
                    }
                    b.default_model_selection = next.clone();
                    true
                });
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

/// Finish deferred bot provider switches, then [reconcile] against the catalog. One pass runs at
/// a time. Each bot is decided under its thread's change fence (so a ChangeThread in flight on
/// that thread finishes first) and the command lock (so it never interleaves with update_bot or
/// create_bot), but the command lock is held only to decide and enqueue: the thread's actor runs
/// the switch and rechecks the decision when it reaches the mailbox. A pass with nothing to do
/// never takes the command lock.
async fn reconcile_locked(host: &Host) {
    let _pass = host.inner.bot_reconcile_lock.lock().await;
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
        let selection = sanitize_selection_options(host, &bot.default_model_selection, true);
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
pub(crate) fn request(host: &Host) {
    let h = host.clone();
    let task = tokio::spawn(async move { reconcile_locked(&h).await });
    host.track(&task);
}

/// Reconcile now and whenever the provider list changes.
pub(crate) fn start(host: &Host) {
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
