//! B-13 Part A on the host: the opt-in fast route of a bot turn
//! ([goat2_host_ports::bot::fast_route]). Host-core asks through
//! `BotRuntime::fast_route` before a turn starts, only when the turn would run on the thread's own
//! model; the classifier ([super::fast_tier::classify_fast_tier]) and the quick-message hint
//! ([super::frame_turn]) are unchanged.

use goat2_contracts::{
    InputId, ModelSelection, ProviderOptionDescriptor, QueuedInput, RunId, ServerProviderEntry,
    ThreadCard, ThreadId, ThreadKind,
};
use goat2_host_ports::bot::fast_route::{
    self, CatalogModel, CatalogOption, EFFORT_OPTION_ID, FastRoute, FastRouteLatch, FastRouteTurn,
};

use super::{HostBots, fast_tier, from_person, model_policy};
use crate::core::Host;

/// Latches a route the provider refused before anything ran (it is never picked again in this
/// host process); `input`'s retry runs once on the thread's own model.
pub(crate) fn refused(
    state: &super::BotState,
    thread: &ThreadId,
    input: Option<&InputId>,
    route: &FastRoute,
) {
    if let Some(input) = input {
        state
            .fast_route_primary_once
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(thread.clone(), input.clone());
    }
    let key = FastRouteLatch::key(route);
    if state
        .fast_route_latch
        .latch(&route.selection.instance_id, &key)
    {
        tracing::info!(target: "goat2_host_core::bot",
            instance = %route.selection.instance_id,
            %key,
            "fast route refused by the provider; latched"
        );
    }
}

fn effort_of(selection: &ModelSelection) -> Option<String> {
    selection
        .options
        .iter()
        .flatten()
        .find(|o| o.id == EFFORT_OPTION_ID)
        .and_then(|o| match &o.value {
            goat2_contracts::ProviderOptionSelectionValue::Text(t) => Some(t.clone()),
            goat2_contracts::ProviderOptionSelectionValue::Flag(_) => None,
        })
}

/// The catalog of `entry`'s models as the routing reads it; a model the host's model check
/// refuses now is marked refused.
pub fn catalog_of(list: &[ServerProviderEntry], entry: &ServerProviderEntry) -> Vec<CatalogModel> {
    let now = model_policy::now_ms();
    entry
        .probe
        .models
        .iter()
        .map(|m| {
            let caps = m.capabilities.as_ref();
            let probe = ModelSelection {
                instance_id: entry.instance_id.clone(),
                model: m.slug.clone(),
                options: None,
            };
            CatalogModel {
                slug: m.slug.clone(),
                is_custom: m.is_custom,
                refused: model_policy::classify(Some(list), &probe, None, now).is_err(),
                context_window_tokens: caps.and_then(|c| c.context_window_tokens),
                options: caps
                    .and_then(|c| c.option_descriptors.as_ref())
                    .into_iter()
                    .flatten()
                    .map(|d| match d {
                        ProviderOptionDescriptor::Select { id, options, .. } => CatalogOption {
                            id: id.clone(),
                            choices: Some(options.iter().map(|o| o.id.clone()).collect()),
                        },
                        ProviderOptionDescriptor::Boolean { id, .. } => CatalogOption {
                            id: id.clone(),
                            choices: None,
                        },
                    })
                    .collect(),
            }
        })
        .collect()
}

/// The fast route of the turn about to start on `card` (see the module docs), or None to keep
/// `primary`. `briefed`: the turn carries the session brief.
pub(crate) fn fast_route(
    host: &Host,
    card: &ThreadCard,
    batch: &[QueuedInput],
    briefed: bool,
    primary: &ModelSelection,
) -> Option<FastRoute> {
    if card.kind != ThreadKind::Bot {
        return None;
    }
    let [q] = batch else {
        return None;
    };
    // The one retry after a refused fast route runs on the thread's own model.
    let mut once = host
        .bot_services()
        .fast_route_primary_once
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if once.get(&card.id) == Some(&q.input_id) {
        once.remove(&card.id);
        return None;
    }
    drop(once);
    let bot = super::registry::bot_of_thread(host, &card.id)?;
    let config = bot.fast_routing.clone().filter(|c| c.enabled)?;
    let own = &card.engine.model_selection;
    let default = &bot.default_model_selection;
    let usage = card.context_usage.as_deref();
    let ratio = usage.and_then(|u| {
        u.max_tokens
            .filter(|max| *max > 0)
            .map(|max| u.used_tokens as f64 / max as f64)
    });
    let mut signals = fast_tier::FastTierInput {
        text: &q.text,
        attachments: q.attachments.len() + q.context_records.len(),
        from_person: from_person(q),
        prior_turn_used_tools: false,
        context_usage_ratio: ratio,
        used_tokens: usage.map(|u| u.used_tokens),
    };
    let mut tier = fast_tier::classify_fast_tier(&signals);
    let mut turn = FastRouteTurn {
        tier,
        text: &q.text,
        from_person: signals.from_person,
        briefed,
        model_pinned: q.model_override.is_some()
            || own.instance_id != default.instance_id
            || own.model != default.model,
        effort_pinned: effort_of(own) != effort_of(default),
        used_tokens: signals.used_tokens,
    };
    // Cheap rules first; the log is read only for a turn every other rule lets through.
    if fast_route::skip_reason(&config, &turn).is_some() {
        return None;
    }
    // No run exists yet: every finished run on the page is a prior one.
    if super::prior_turn_used_tools(host, &card.id, &RunId::new(String::new())) {
        signals.prior_turn_used_tools = true;
        tier = fast_tier::classify_fast_tier(&signals);
        turn.tier = tier;
    }
    let list = host.providers_service().current()?;
    let entry = list.iter().find(|e| e.instance_id == primary.instance_id)?;
    let catalog = catalog_of(&list, entry);
    let latch = &host.bot_services().fast_route_latch;
    let route = fast_route::resolve_fast_route(
        &config,
        &turn,
        primary,
        &entry.instance_id,
        &catalog,
        |instance, model| latch.is_latched(instance, model),
    )?;
    // An effort fallback the provider refused before is latched under its own key.
    if latch.is_latched(&primary.instance_id, &FastRouteLatch::key(&route)) {
        return None;
    }
    tracing::info!(target: "goat2_host_core::bot",
        bot = %bot.bot_id,
        thread = %card.id,
        kind = ?route.kind,
        model = %route.selection.model,
        "bot turn fast route"
    );
    Some(route)
}
