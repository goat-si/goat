//! Host-bound bot model reconciliation (pure catalog resolution lives in `goat2_host_ports::bot::models`).

use goat2_contracts::{BotProfile, ModelSelection, ServerProviderEntry};
#[cfg(test)]
use goat2_contracts::{
    ProviderOptionDescriptor, ProviderOptionSelection, ProviderOptionSelectionValue,
    ServerProviderModel,
};

use crate::core::Host;

pub use goat2_host_ports::bot::models::*;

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
    let current = host.inner.providers.current();
    sanitize_selection_options_reporting_with(current.as_deref(), selection, cross_provider)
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
