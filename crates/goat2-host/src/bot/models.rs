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

/// Finish any deferred bot provider switch saved on disk before a restart (e.g. a switch made
/// while a run was active, before the host shut down and settled that run).
fn deferred_candidates(host: &Host) -> Vec<goat2_contracts::BotProfile> {
    host.bots_snapshot()
        .into_iter()
        .filter(|bot| {
            bot.archived_at.is_none()
                && host
                    .inner
                    .store
                    .card(&bot.session_thread_id)
                    .is_some_and(|card| {
                        card.engine.provider_instance_id != bot.default_model_selection.instance_id
                    })
                && host
                    .inner
                    .providers
                    .instance(bot.default_model_selection.instance_id.as_str())
                    .is_some_and(|instance| instance.enabled)
                && host
                    .inner
                    .providers
                    .model_elsewhere(
                        bot.default_model_selection.instance_id.as_str(),
                        &bot.default_model_selection.model,
                    )
                    .is_none()
        })
        .collect()
}

/// Serialize reconciliation passes, but hold command admission only while making decisions and
/// enqueueing actor work. The actor rechecks each decision when it reaches the mailbox.
async fn reconcile_locked(host: &Host) {
    let _pass = host.inner.bot_reconcile_lock.lock().await;
    if host.is_shutting_down()
        || (deferred_candidates(host).is_empty() && !reconcile(host, true, None))
    {
        return;
    }
    let candidates = deferred_candidates(host);
    for candidate in candidates {
        let fence = crate::core::commands::change_fence(host, &candidate.session_thread_id);
        let _thread = fence.lock().await;
        let commands = host.inner.command_lock.lock("reconcile_bots").await;
        if host.is_shutting_down() {
            return;
        }
        let Some(bot) = host.bot(&candidate.bot_id) else {
            continue;
        };
        let Some(card) = host.inner.store.card(&bot.session_thread_id) else {
            continue;
        };
        if bot.archived_at.is_some()
            || card.engine.provider_instance_id == bot.default_model_selection.instance_id
            || !host
                .inner
                .providers
                .instance(bot.default_model_selection.instance_id.as_str())
                .is_some_and(|instance| instance.enabled)
            || host
                .inner
                .providers
                .model_elsewhere(
                    bot.default_model_selection.instance_id.as_str(),
                    &bot.default_model_selection.model,
                )
                .is_some()
        {
            continue;
        }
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
            tracing::warn!(bot = %bot.bot_id, "deferred bot provider actor unavailable");
            continue;
        }
        match result.await {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                tracing::warn!(bot = %bot.bot_id, thread = %bot.session_thread_id, reason = ?err, "deferred bot provider switch not reconciled on start")
            }
            Err(_) => tracing::warn!(bot = %bot.bot_id, "deferred bot provider actor stopped"),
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
            // Wait for a quiet catalog window, consuming intermediate probe publications.
            loop {
                if tokio::time::timeout(std::time::Duration::from_millis(100), rx.changed())
                    .await
                    .is_err()
                {
                    break;
                }
                if rx.has_changed().is_err() {
                    return;
                }
            }
            reconcile_locked(&h).await;
        }
    });
    host.track(&task);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn no_op_reconcile_does_not_wait_for_command_lock() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            crate::core::HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            std::sync::Arc::new(store),
            std::sync::Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let _held = host.inner.command_lock.lock("test").await;
        tokio::time::timeout(std::time::Duration::from_secs(1), reconcile_locked(&host))
            .await
            .expect("a no-op reconciliation must not acquire the command lock");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn slow_reconcile_does_not_block_other_send_and_ignores_stale_decision() {
        use crate::api::WsHost;
        use crate::engine::{
            EngineFactory,
            fake::{FakeEngine, FakeScript},
        };
        use std::{collections::BTreeMap, sync::Arc, time::Duration};

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let factories: BTreeMap<String, Arc<dyn EngineFactory>> = ["codex", "claudeAgent"]
            .into_iter()
            .map(|name| {
                (
                    name.to_owned(),
                    Arc::new(FakeEngine::new(FakeScript::default())) as Arc<dyn EngineFactory>,
                )
            })
            .collect();
        let host = Host::open_with_factories(
            crate::core::HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            factories,
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let bot = host.bots_snapshot().into_iter().next().unwrap();
        let old = bot.default_model_selection.clone();
        let desired = ModelSelection {
            instance_id: "claudeAgent".into(),
            model: "test-model".into(),
            options: None,
        };
        super::super::registry::update_bot(&host, &bot.bot_id, |b| {
            b.default_model_selection = desired
        })
        .unwrap();
        let other: crate::api::Command = serde_json::from_value(serde_json::json!({
            "type":"start_thread", "reqId":"r", "clientRequestId":"other-start", "kind":"user", "modelSelection": old
        }))
        .unwrap();
        let other_id = host.command(other).await.unwrap().thread_id.unwrap();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        crate::core::commands::MEMORY_TEST_PAUSE
            .lock()
            .unwrap()
            .insert(
                format!("switch-pause:{}", bot.session_thread_id),
                crate::core::commands::MergeTestPause {
                    entered: entered_tx,
                    release: release_rx,
                },
            );
        let worker_host = host.clone();
        let worker = tokio::spawn(async move { reconcile_locked(&worker_host).await });
        tokio::time::timeout(Duration::from_secs(10), entered_rx)
            .await
            .unwrap()
            .unwrap();
        let other: crate::api::Command = serde_json::from_value(serde_json::json!({
            "type":"send_input", "reqId":"r", "clientRequestId":"other-send", "threadId":other_id, "text":"hello", "mode":"followup"
        })).unwrap();
        let sent = tokio::time::timeout(Duration::from_secs(2), host.command(other)).await;
        // A later profile edit supersedes the queued reconciliation without being overwritten.
        super::super::registry::update_bot(&host, &bot.bot_id, |b| {
            b.default_model_selection = old.clone();
            b.name = "Edited".into();
        })
        .unwrap();
        let _ = release_tx.send(());
        assert!(
            sent.expect("other thread send blocked by reconciliation")
                .is_ok()
        );
        worker.await.unwrap();
        let after = host.bot(&bot.bot_id).unwrap();
        assert_eq!(after.name, "Edited");
        assert_eq!(after.default_model_selection, old);
        assert_eq!(
            super::super::registry::thread_selection(
                &host.store().card(&bot.session_thread_id).unwrap()
            ),
            old
        );
        host.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn reconcile_preserves_newer_change_thread_pending_switch() {
        use crate::api::WsHost;
        use crate::engine::{
            EngineFactory,
            fake::{FakeEngine, FakeScript},
        };
        use std::{collections::BTreeMap, sync::Arc, time::Duration};

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let codex = FakeEngine::new(FakeScript {
            auto_finish: false,
            ..Default::default()
        });
        let factories: BTreeMap<String, Arc<dyn EngineFactory>> = [
            (
                "codex".into(),
                Arc::new(codex.clone()) as Arc<dyn EngineFactory>,
            ),
            (
                "claudeAgent".into(),
                Arc::new(FakeEngine::new(Default::default())) as Arc<dyn EngineFactory>,
            ),
            (
                "grok".into(),
                Arc::new(FakeEngine::new(Default::default())) as Arc<dyn EngineFactory>,
            ),
        ]
        .into_iter()
        .collect();
        let host = Host::open_with_factories(
            crate::core::HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            factories,
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let bot = host.bots_snapshot().into_iter().next().unwrap();
        let tid = bot.session_thread_id.clone();
        let send: crate::api::Command = serde_json::from_value(serde_json::json!({
            "type":"send_input", "reqId":"r", "clientRequestId":"race-start", "threadId":tid, "text":"busy", "mode":"followup"
        })).unwrap();
        host.command(send).await.unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while codex.active_turn(&tid).is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("bot turn started");
        let b = ModelSelection {
            instance_id: "claudeAgent".into(),
            model: "model-b".into(),
            options: None,
        };
        let c = ModelSelection {
            instance_id: "grok".into(),
            model: "model-c".into(),
            options: None,
        };
        let update: crate::api::Command = serde_json::from_value(serde_json::json!({
            "type":"update_bot", "reqId":"r", "clientRequestId":"race-b", "botId":bot.bot_id, "defaultModelSelection":b
        })).unwrap();
        host.command(update).await.unwrap();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        crate::core::commands::MEMORY_TEST_PAUSE
            .lock()
            .unwrap()
            .insert(
                format!("bot-profile-pause:{tid}"),
                crate::core::commands::MergeTestPause {
                    entered: entered_tx,
                    release: release_rx,
                },
            );
        let change: crate::api::Command = serde_json::from_value(serde_json::json!({
            "type":"change_thread", "reqId":"r", "clientRequestId":"race-c", "threadId":tid, "modelSelection":c
        })).unwrap();
        let changing_host = host.clone();
        let changing = tokio::spawn(async move { changing_host.command(change).await });
        tokio::time::timeout(Duration::from_secs(10), entered_rx)
            .await
            .unwrap()
            .unwrap();
        let worker_host = host.clone();
        let mut worker = tokio::spawn(async move { reconcile_locked(&worker_host).await });
        // On the old implementation the pass completes and restores B while C's profile write
        // is paused. The fixed implementation waits on ChangeThread's per-thread fence.
        let _ = tokio::time::timeout(Duration::from_millis(500), &mut worker).await;
        let pending = super::super::registry::persisted_pending_deferred_switch(
            &host,
            &host.store().card(&tid).unwrap(),
        );
        let _ = release_tx.send(());
        changing.await.unwrap().unwrap();
        if !worker.is_finished() {
            worker.await.unwrap();
        }
        assert_eq!(
            pending,
            Some(c.clone()),
            "reconciliation replaced the newer pending selection"
        );
        assert_eq!(host.bot(&bot.bot_id).unwrap().default_model_selection, c);
        assert!(codex.finish_turn(&tid, "done"));
        tokio::time::timeout(Duration::from_secs(10), async {
            while host.store().card(&tid).unwrap().engine.provider_instance_id != c.instance_id {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("newer switch applied after turn");
        host.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn queued_reconcile_does_not_switch_after_shutdown_begins() {
        use crate::engine::{
            EngineFactory,
            fake::{FakeEngine, FakeScript},
        };
        use std::{
            collections::BTreeMap,
            sync::{Arc, atomic::Ordering},
            time::Duration,
        };
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let factories: BTreeMap<String, Arc<dyn EngineFactory>> = ["codex", "claudeAgent"]
            .into_iter()
            .map(|name| {
                (
                    name.into(),
                    Arc::new(FakeEngine::new(FakeScript::default())) as Arc<dyn EngineFactory>,
                )
            })
            .collect();
        let host = Host::open_with_factories(
            crate::core::HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            factories,
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        let _reconcile = host.inner.bot_reconcile_lock.lock().await;
        let bot = host.bots_snapshot().into_iter().next().unwrap();
        let card = host.store().card(&bot.session_thread_id).unwrap();
        let original = super::super::registry::thread_selection(&card);
        let desired = ModelSelection {
            instance_id: "claudeAgent".into(),
            model: "test-model".into(),
            options: None,
        };
        super::super::registry::update_bot(&host, &bot.bot_id, |b| {
            b.default_model_selection = desired.clone()
        })
        .unwrap();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        crate::core::commands::MEMORY_TEST_PAUSE
            .lock()
            .unwrap()
            .insert(
                format!("switch-pause:{}", bot.session_thread_id),
                crate::core::commands::MergeTestPause {
                    entered: entered_tx,
                    release: release_rx,
                },
            );
        let (reply, result) = tokio::sync::oneshot::channel();
        assert!(host.send(
            &bot.session_thread_id,
            crate::core::actor::Msg::ReconcileBotProvider {
                bot_id: bot.bot_id,
                selection: desired.clone(),
                expected_profile: desired,
                expected: original.clone(),
                reply,
            }
        ));
        tokio::time::timeout(Duration::from_secs(10), entered_rx)
            .await
            .unwrap()
            .unwrap();
        host.inner.shutting_down.store(true, Ordering::SeqCst);
        let _ = release_tx.send(());
        tokio::time::timeout(Duration::from_secs(10), result)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(
            super::super::registry::thread_selection(
                &host.store().card(&bot.session_thread_id).unwrap()
            ),
            original
        );
        host.shutdown().await;
    }

    fn m(slug: &str, default: bool) -> ServerProviderModel {
        serde_json::from_value(serde_json::json!({
            "slug": slug, "name": slug.to_uppercase(), "isCustom": false, "isDefault": default, "capabilities": null
        }))
        .unwrap()
    }

    #[test]
    fn resolves_like_v1_then_by_family_then_default() {
        let catalog = vec![
            m("gpt-6.1-terra", true),
            m("gpt-6.2-astra", false),
            m("gpt-6.1-astra", false),
        ];
        assert_eq!(
            resolve(&catalog, "codex", "gpt-6.1-terra").as_deref(),
            Some("gpt-6.1-terra")
        );
        assert_eq!(
            resolve(&catalog, "codex", "GPT-6.2-ASTRA").as_deref(),
            Some("gpt-6.2-astra"),
            "by name"
        );
        assert_eq!(
            resolve(&catalog, "codex", "gpt-6-astra").as_deref(),
            Some("gpt-6.2-astra"),
            "newest of the family"
        );
        assert_eq!(
            resolve(&catalog, "codex", "gpt-5.5").as_deref(),
            Some("gpt-6.1-terra"),
            "catalog default"
        );
        assert_eq!(
            resolve(&[], "codex", "gpt-6-astra"),
            None,
            "no catalog: keep, shown unavailable"
        );
        let cursor = vec![m("composer-2", false), m("claude-opus-4-6", true)];
        assert_eq!(
            resolve(&cursor, "cursor", "composer").as_deref(),
            Some("composer-2"),
            "v1 Cursor alias"
        );
        let aliased = vec![m("gpt-5.4", false)];
        assert_eq!(
            resolve(&aliased, "codex", "gpt-5-codex").as_deref(),
            Some("gpt-5.4"),
            "v1 static alias"
        );
    }

    #[test]
    fn families() {
        assert_eq!(family("gpt-6.2-astra"), ("gpt-astra".into(), vec![6, 2]));
        assert_eq!(
            family("gpt-5.3-codex-spark"),
            ("gpt-codex-spark".into(), vec![5, 3])
        );
        assert_eq!(family("composer"), ("composer".into(), vec![]));
    }

    fn provider_entry(
        instance_id: &str,
        driver: &str,
        enabled: bool,
        status: &str,
        models: Vec<ServerProviderModel>,
    ) -> ServerProviderEntry {
        serde_json::from_value(serde_json::json!({
            "instanceId": instance_id,
            "driver": driver,
            "enabled": enabled,
            "capabilities": crate::engine::codex::codex_capabilities(),
            "probe": {
                "installed": true,
                "version": "1.0",
                "status": status,
                "auth": { "status": "authenticated" },
                "models": models,
                "checkedAt": "2026-12-01T00:00:00Z"
            }
        }))
        .unwrap()
    }

    #[test]
    fn best_provider_selection_prefers_enabled_ready_then_enabled_with_models() {
        let disabled_ready = provider_entry(
            "codex",
            "codex",
            false,
            "ready",
            vec![m("gpt-6.1-terra", true)],
        );
        let warning_with_models = provider_entry(
            "grok",
            "grok",
            true,
            "warning",
            vec![m("grok-4", false), m("grok-4-fast", true)],
        );
        let ready_empty = provider_entry("antigravity", "antigravity", true, "ready", vec![]);
        let ready_claude = provider_entry(
            "claudeAgent",
            "claudeAgent",
            true,
            "ready",
            vec![m("claude-haiku-4-5", false), m("claude-sonnet-4-6", true)],
        );

        let picked = best_provider_selection(&[
            disabled_ready.clone(),
            warning_with_models.clone(),
            ready_empty.clone(),
            ready_claude,
        ])
        .unwrap();
        assert_eq!(picked.instance_id.as_str(), "claudeAgent");
        assert_eq!(picked.model, "claude-sonnet-4-6");

        // Without any ready provider with models, fall back to enabled non-disabled with models.
        let fallback =
            best_provider_selection(&[disabled_ready.clone(), warning_with_models, ready_empty])
                .unwrap();
        assert_eq!(fallback.instance_id.as_str(), "grok");
        assert_eq!(fallback.model, "grok-4-fast");

        // No enabled provider with models -> None.
        assert!(best_provider_selection(&[disabled_ready]).is_none());
    }

    #[test]
    fn sanitize_options_remaps_reasoning_and_drops_unsupported_provider_options() {
        let target_descriptors: Vec<ProviderOptionDescriptor> =
            serde_json::from_value(serde_json::json!([
                {
                    "type": "select",
                    "id": "effort",
                    "label": "Effort",
                    "role": "reasoning",
                    "options": [
                        {"id": "low", "label": "Low"},
                        {"id": "medium", "label": "Medium", "isDefault": true},
                        {"id": "high", "label": "High"}
                    ]
                },
                {
                    "type": "boolean",
                    "id": "fastMode",
                    "label": "Fast Mode"
                }
            ]))
            .unwrap();

        let from_codex = vec![
            ProviderOptionSelection {
                id: "reasoningEffort".into(),
                value: ProviderOptionSelectionValue::Text("high".into()),
            },
            ProviderOptionSelection {
                id: "serviceTier".into(),
                value: ProviderOptionSelectionValue::Text("priority".into()),
            },
            ProviderOptionSelection {
                id: "fastMode".into(),
                value: ProviderOptionSelectionValue::Flag(true),
            },
        ];
        let sanitized =
            sanitize_options_for_descriptors(Some(&from_codex), &target_descriptors).unwrap();
        assert_eq!(
            sanitized,
            vec![
                ProviderOptionSelection {
                    id: "effort".into(),
                    value: ProviderOptionSelectionValue::Text("high".into()),
                },
                ProviderOptionSelection {
                    id: "fastMode".into(),
                    value: ProviderOptionSelectionValue::Flag(true),
                },
            ]
        );

        // Unsupported reasoning value (e.g. "xhigh") is dropped cleanly.
        let unsupported = vec![ProviderOptionSelection {
            id: "reasoningEffort".into(),
            value: ProviderOptionSelectionValue::Text("xhigh".into()),
        }];
        assert_eq!(
            sanitize_options_for_descriptors(Some(&unsupported), &target_descriptors),
            None
        );
    }

    #[test]
    fn sanitize_options_remaps_to_and_from_thought_level() {
        let thought_level_descriptors: Vec<ProviderOptionDescriptor> =
            serde_json::from_value(serde_json::json!([
                {
                    "type": "select",
                    "id": "thought_level",
                    "label": "Thought Level",
                    "role": "reasoning",
                    "options": [
                        {"id": "low", "label": "Low"},
                        {"id": "medium", "label": "Medium", "isDefault": true},
                        {"id": "high", "label": "High"}
                    ]
                }
            ]))
            .unwrap();
        let reasoning_effort_descriptors: Vec<ProviderOptionDescriptor> =
            serde_json::from_value(serde_json::json!([
                {
                    "type": "select",
                    "id": "reasoningEffort",
                    "label": "Reasoning Effort",
                    "role": "reasoning",
                    "options": [
                        {"id": "low", "label": "Low"},
                        {"id": "medium", "label": "Medium"},
                        {"id": "high", "label": "High"}
                    ]
                }
            ]))
            .unwrap();
        let effort_descriptors: Vec<ProviderOptionDescriptor> =
            serde_json::from_value(serde_json::json!([
                {
                    "type": "select",
                    "id": "effort",
                    "label": "Effort",
                    "role": "reasoning",
                    "options": [
                        {"id": "low", "label": "Low"},
                        {"id": "medium", "label": "Medium"},
                        {"id": "high", "label": "High"}
                    ]
                }
            ]))
            .unwrap();

        // reasoningEffort -> thought_level
        let from_reasoning_effort = vec![ProviderOptionSelection {
            id: "reasoningEffort".into(),
            value: ProviderOptionSelectionValue::Text("high".into()),
        }];
        assert_eq!(
            sanitize_options_for_descriptors(
                Some(&from_reasoning_effort),
                &thought_level_descriptors,
            ),
            Some(vec![ProviderOptionSelection {
                id: "thought_level".into(),
                value: ProviderOptionSelectionValue::Text("high".into()),
            }])
        );

        // thought_level -> reasoningEffort
        let from_thought_level = vec![ProviderOptionSelection {
            id: "thought_level".into(),
            value: ProviderOptionSelectionValue::Text("high".into()),
        }];
        assert_eq!(
            sanitize_options_for_descriptors(
                Some(&from_thought_level),
                &reasoning_effort_descriptors,
            ),
            Some(vec![ProviderOptionSelection {
                id: "reasoningEffort".into(),
                value: ProviderOptionSelectionValue::Text("high".into()),
            }])
        );

        // effort -> thought_level and thought_level -> effort
        let from_effort = vec![ProviderOptionSelection {
            id: "effort".into(),
            value: ProviderOptionSelectionValue::Text("medium".into()),
        }];
        assert_eq!(
            sanitize_options_for_descriptors(Some(&from_effort), &thought_level_descriptors),
            Some(vec![ProviderOptionSelection {
                id: "thought_level".into(),
                value: ProviderOptionSelectionValue::Text("medium".into()),
            }])
        );
        let from_thought_medium = vec![ProviderOptionSelection {
            id: "thought_level".into(),
            value: ProviderOptionSelectionValue::Text("medium".into()),
        }];
        assert_eq!(
            sanitize_options_for_descriptors(Some(&from_thought_medium), &effort_descriptors),
            Some(vec![ProviderOptionSelection {
                id: "effort".into(),
                value: ProviderOptionSelectionValue::Text("medium".into()),
            }])
        );
    }
}
