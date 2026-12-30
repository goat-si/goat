//! Bot profile update, model selection, capability policy, and runtime mode commands.

use goat2_contracts::{BotFace, BotId, ModelSelection, ThreadId};

use super::{bot_not_found, bot_reply, internal_err};
use crate::api::{CommandError, CommandReply, Reason, command_error};
use crate::bot::{capabilities, model_policy, registry, tools};
use crate::core::Host;

/// `update_bot` fields (None = unchanged; `instructions: Some("")` clears them).
#[derive(Default)]
pub(crate) struct BotChange {
    pub default_work_machine_id: Option<Option<String>>,
    pub name: Option<String>,
    pub purpose: Option<String>,
    pub face: Option<BotFace>,
    pub default_model_selection: Option<ModelSelection>,
    pub instructions: Option<String>,
    pub capabilities: Option<goat2_contracts::bot::BotSessionCapabilities>,
    /// `update_bot.tools` ([crate::bot::tools]); None = unchanged.
    pub tools: Option<goat2_contracts::BotTools>,
    pub connectors: Option<goat2_contracts::BotConnectorBindings>,
    /// Replaces `BotProfile.approved_fallbacks` when present.
    pub approved_fallbacks: Option<Vec<goat2_contracts::ApprovedFallback>>,
    /// `update_bot.runtimeMode`: the bot thread's runtime mode, applied to its own thread and
    /// saved as `BotProfile.runtime_mode`; None = unchanged.
    pub runtime_mode: Option<goat2_contracts::RuntimeMode>,
    pub final_confirm: Option<bool>,
    pub fast_routing: Option<goat2_contracts::BotFastRoutingConfig>,
    pub cache_policy: Option<goat2_contracts::BotCachePolicyConfig>,
}

fn apply_memory_capabilities(
    bot: &mut goat2_contracts::BotProfile,
    session_caps: Option<goat2_contracts::bot::BotSessionCapabilities>,
    exclude_shared_memory: Option<bool>,
) {
    if let Some(session_caps) = session_caps {
        bot.capabilities = Some(session_caps);
        bot.exclude_shared_memory = !session_caps.personal_memory;
    }
    if let Some(exclude) = exclude_shared_memory {
        bot.exclude_shared_memory = exclude;
        if let Some(caps) = bot.capabilities.as_mut() {
            if exclude {
                caps.personal_memory = false;
            } else if session_caps.is_none() {
                caps.personal_memory = true;
            }
        }
    }
    if bot.capabilities.is_some_and(|caps| !caps.personal_memory)
        || !capabilities::effective_bot_capabilities(bot).personal_memory
    {
        bot.exclude_shared_memory = true;
        if let Some(caps) = bot.capabilities.as_mut() {
            caps.personal_memory = false;
        }
    }
}

/// Validate and apply a bot's model/provider selection on its session thread:
/// - Validates the target provider exists & is enabled (when changing provider) and that the
///   chosen model does not belong exclusively to another provider.
/// - Same provider: updates `model_selection` via `ThreadChanged` (or via the actor on a started
///   thread so any pending deferred cross-provider switch is cancelled cleanly).
/// - Different provider on an unstarted bot thread: updates both `provider_instance_id` and
///   `model_selection` via `ThreadChanged` (falling through to `Msg::SwitchProvider` if an input
///   raced in and started the thread).
/// - Different provider on a started bot thread: switches across any enabled provider via
///   `Msg::SwitchProvider { defer_if_busy: true }` — immediate `LogEvent::ProviderSwitched`
///   (detaching `engine_ref` and arming context handoff) when idle, or deferred until the active
///   run finishes when running.
#[allow(clippy::result_large_err)] // reason: shared contracts CommandError reply type
pub(crate) async fn apply_bot_model_selection(
    host: &Host,
    thread_id: &ThreadId,
    selection: &ModelSelection,
) -> Result<ModelSelection, CommandError> {
    let Some(card) = host.inner.store.card(thread_id) else {
        return Err(command_error(Reason::ThreadNotFound, "thread not found"));
    };
    let current = card.engine.provider_instance_id.to_string();
    let wanted = selection.instance_id.to_string();
    let cross_provider = wanted != current;
    goat2_host_ports::control::settings::validate_provider_enabled_and_allowed_cmd(
        &host.inner.providers,
        &wanted,
    )?;
    if let Some(other) = host
        .inner
        .providers
        .model_elsewhere(&wanted, &selection.model)
    {
        let (target, theirs) = crate::core::commands::provider_names(host, &wanted, &other);
        return Err(command_error(
            Reason::InvalidRequest,
            format!(
                "{} is a {theirs} model; pick a {target} model.",
                selection.model
            ),
        ));
    }

    // Sanitize/remap provider-specific options against the target model's optionDescriptors
    // before writing to either the thread log or the bot profile.
    // With the bot model policy on, options the model does not offer are refused, not dropped.
    let selection = model_policy::explicit_pick(host, selection, cross_provider)
        .map_err(|u| model_policy::command_refusal(&u))?;

    let started = crate::core::commands::thread_started(host, &card);
    if !started {
        let provider_instance_id = cross_provider.then(|| selection.instance_id.clone());
        let appended = host.append(
            thread_id,
            vec![goat2_contracts::LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    model_selection: Some(selection.clone()),
                    provider_instance_id,
                    ..Default::default()
                },
            ))],
        );
        match appended {
            Ok(_) => return Ok(selection),
            Err(_)
                if cross_provider
                    && host
                        .inner
                        .store
                        .card(thread_id)
                        .is_some_and(|c| crate::core::commands::thread_started(host, &c)) =>
            {
                // An input landed between the unstarted check and append; fall through to the
                // started-thread actor path below.
            }
            Err(err) => return Err(internal_err(err)),
        }
    }

    let send_selection = selection.clone();
    crate::core::commands::ask(host, thread_id, |reply| {
        crate::core::actor::Msg::SwitchProvider {
            selection: send_selection,
            defer_if_busy: true,
            runtime_mode: None,
            follow_up_mode: None,
            reply,
        }
    })
    .await
    .map_err(|r| command_error(r.code, r.message))?;
    Ok(selection)
}

/// Updates a bot's `exclude_shared_memory` bidirectional isolation flag atomically and broadcasts
/// `BotChanged`. Rejects archived or unknown bots just like `update_bot`.
#[allow(clippy::result_large_err)] // reason: shared contracts CommandError reply type
pub async fn set_bot_exclude_shared_memory(
    host: &Host,
    bot_id: &BotId,
    exclude_shared_memory: bool,
) -> CommandReply {
    update_bot_with_memory_isolation(
        host,
        bot_id,
        BotChange::default(),
        Some(exclude_shared_memory),
    )
    .await
}

/// Applies [`BotChange`] alongside an optional `exclude_shared_memory` toggle.
#[allow(clippy::result_large_err)] // reason: shared contracts CommandError reply type
pub(crate) async fn update_bot_with_memory_isolation(
    host: &Host,
    bot_id: &BotId,
    change: BotChange,
    exclude_shared_memory: Option<bool>,
) -> CommandReply {
    if !registry::instructions_fit(change.instructions.as_deref()) {
        return Err(command_error(
            Reason::InvalidRequest,
            "bot instructions must fit in 16384 UTF-8 bytes",
        ));
    }
    if change.name.as_deref().is_some_and(|n| n.trim().is_empty()) {
        return Err(command_error(Reason::InvalidRequest, "a bot needs a name"));
    }
    check_bot_runtime_mode(change.runtime_mode.as_ref())?;
    // A runtime mode never rides with a policy change (capabilities, tools, memory isolation):
    // those stop running work, which can fail, so a mode change beside them could end with a
    // broader mode under the old, broader policy (#4407 review).
    if change.runtime_mode.is_some()
        && (change.capabilities.is_some()
            || change.tools.is_some()
            || change.connectors.is_some()
            || exclude_shared_memory.is_some())
    {
        return Err(command_error(
            Reason::InvalidRequest,
            "change the runtime mode in its own update, apart from capabilities, tools or memory isolation",
        ));
    }
    if let Some(bot_tools) = &change.tools {
        if !host.options().bot_tools_enabled {
            return Err(command_error(
                Reason::NotAllowed,
                "bot tool limits are not turned on on this host",
            ));
        }
        tools::check(bot_tools).map_err(|e| command_error(Reason::InvalidRequest, e))?;
    }
    let bot = host.roster_bot(bot_id).ok_or_else(bot_not_found)?;
    if bot.archived_at.is_some() {
        return Err(command_error(
            Reason::NotAllowed,
            "this bot is archived; restore it before editing",
        ));
    }
    // Backup models (the new list, or the kept one when only the model changes) are checked
    // against the bot's model after this change, before anything is written: a backup on the old
    // provider becomes one on another provider and needs the person's consent again.
    let (fast, cache) = (change.fast_routing.as_ref(), change.cache_policy.as_ref());
    goat2_contracts::validate_turn_economy(fast, cache)
        .map_err(|why| command_error(Reason::InvalidRequest, why))?;
    if change.approved_fallbacks.is_some() || change.default_model_selection.is_some() {
        let default = change
            .default_model_selection
            .as_ref()
            .unwrap_or(&bot.default_model_selection);
        let list = change
            .approved_fallbacks
            .as_deref()
            .unwrap_or(&bot.approved_fallbacks);
        goat2_contracts::validate_approved_fallbacks(default, list)
            .map_err(|why| command_error(Reason::InvalidRequest, backups_refused(&why)))?;
    }
    // A new default model moves the bot's own thread first (supporting seamless cross-provider
    // switches on both unstarted and started bot threads); the profile follows only once the
    // thread accepted (or cleanly deferred) it, so a refusal or failed write changes neither.
    let applied_selection = match &change.default_model_selection {
        Some(selection) => {
            Some(apply_bot_model_selection(host, &bot.session_thread_id, selection).await?)
        }
        None => None,
    };
    let mut tools_narrowed = false;
    let mut skills_changed = false;
    // The same fence protects provider memory sends and recipient admission checks. Holding it
    // across profile persistence prevents either seam from seeing a partially changed policy.
    let policy_fence = if change.capabilities.is_some()
        || exclude_shared_memory.is_some()
        || change.tools.is_some()
        || change.connectors.is_some()
    {
        Some(
            host.inner
                .secrets
                .memory()
                .send_fence_pause()
                .await
                .ok_or_else(|| {
                    command_error(
                        Reason::NotAvailable,
                        "a policy-protected send is still in progress",
                    )
                })?,
        )
    } else {
        None
    };
    let mut candidate = host.roster_bot(bot_id).ok_or_else(bot_not_found)?;
    let before_caps = capabilities::effective_bot_capabilities(&candidate);
    let before_explicit = candidate.capabilities.is_some();
    apply_memory_capabilities(&mut candidate, change.capabilities, exclude_shared_memory);
    let after_caps = capabilities::effective_bot_capabilities(&candidate);
    let caps_narrowed = !before_caps.is_subset_of(after_caps);
    let caps_changed = before_caps != capabilities::effective_bot_capabilities(&candidate)
        || before_explicit != candidate.capabilities.is_some();
    if caps_changed {
        host.inner
            .secrets
            .memory()
            .invalidate_capability_policy()
            .map_err(|e| command_error(Reason::Internal, e))?;
    }
    // A model sent here is the person's choice, even one equal to the host's own pick.
    let model_selected = applied_selection.is_some();
    let updated = registry::update_bot_selecting(host, bot_id, model_selected, |b| {
        if let Some(machine) = change.default_work_machine_id {
            b.default_work_machine_id = machine;
        }
        if let Some(name) = change.name {
            b.name = name;
        }
        if let Some(purpose) = change.purpose {
            b.purpose = purpose;
        }
        if let Some(face) = change.face {
            b.face = face;
        }
        if let Some(selection) = applied_selection {
            b.default_model_selection = selection;
        }
        if let Some(text) = change.instructions {
            b.instructions = (!text.trim().is_empty()).then_some(text);
        }
        apply_memory_capabilities(b, change.capabilities, exclude_shared_memory);
        if let Some(bot_tools) = change.tools {
            tools_narrowed |=
                goat2_contracts::BotTools::narrowed(b.tools.as_ref(), Some(&bot_tools));
            let skills = |t: Option<&goat2_contracts::BotTools>| t.map(|t| t.skills.clone());
            skills_changed |= skills(b.tools.as_ref()) != skills(Some(&bot_tools));
            b.tools = Some(bot_tools);
        }
        if let Some(c) = change.connectors {
            let (next, narrowed) =
                goat2_host_ports::connectors::scope::BotScopeEvaluator::apply_bindings_change(
                    b.connectors.as_ref(),
                    c,
                );
            tools_narrowed |= narrowed;
            b.connectors = Some(next);
        }
        if let Some(list) = change.approved_fallbacks {
            b.approved_fallbacks = list;
        }
        if let Some(on) = change.final_confirm {
            b.final_confirm = on;
        }
        b.fast_routing = change.fast_routing.clone().or(b.fast_routing.take());
        b.cache_policy = change.cache_policy.clone().or(b.cache_policy.take());
    })
    .map_err(internal_err)?
    .ok_or_else(bot_not_found)?;
    if change.cache_policy.is_some() {
        host.bot_runtime().cache_policy_changed(host, &updated);
    }
    if caps_changed {
        host.withdraw_live_memory(None);
    }
    drop(policy_fence);
    // v1 ChannelBotMembers.ts:693-704: the bot's running work stops once the narrower tools are
    // saved; its session is replaced on its next start (brief::SessionRecord::tools).
    if caps_narrowed {
        tools::stop_for_capabilities(host, &updated)
            .await
            .map_err(|message| command_error(Reason::NotAvailable, message))?;
    } else if tools_narrowed {
        tools::stop_running(host, &updated).await;
    }
    // B-14: a driver keeps a session to the skill limits it started with, so an idle session of
    // this bot's work started under other limits is not used again.
    if skills_changed {
        tools::retire_idle_sessions(host, &updated).await;
    }
    // The runtime mode moves the bot's own thread last, through its actor (as the chat's picker
    // does), once every other change of this update is saved; the profile then keeps the mode
    // the thread actually runs with.
    let updated = match &change.runtime_mode {
        Some(mode) => {
            apply_bot_runtime_mode(host, &updated.session_thread_id, mode).await?;
            registry::update_bot(host, bot_id, |b| {
                b.runtime_mode = thread_runtime_mode(host, &b.session_thread_id);
            })
            .map_err(internal_err)?
            .ok_or_else(bot_not_found)?
        }
        None => updated,
    };
    Ok(bot_reply(updated))
}

/// Why a bot's backup models refuse a change, for a person.
pub(crate) fn backups_refused(why: &str) -> String {
    format!("the bot's backup models do not fit this model: {why}; change or remove them first")
}

/// A bot's runtime mode must be one this host knows: an unknown one has no approval policy, so it
/// is refused before anything changes (a thread created by this host never runs one).
#[allow(clippy::result_large_err)] // reason: the contracts CommandError, as core/commands.rs change()
pub(crate) fn check_bot_runtime_mode(
    mode: Option<&goat2_contracts::RuntimeMode>,
) -> Result<(), CommandError> {
    match mode {
        Some(goat2_contracts::RuntimeMode::Unknown(other)) => Err(command_error(
            Reason::InvalidRequest,
            format!("unknown runtime mode {other}"),
        )),
        _ => Ok(()),
    }
}

/// The runtime mode a bot's thread runs with now. A profile saves this (never the mode a request
/// asked for), so concurrent changes settle on what the thread actually took.
pub(crate) fn thread_runtime_mode(
    host: &Host,
    thread_id: &goat2_contracts::ThreadId,
) -> Option<goat2_contracts::RuntimeMode> {
    host.store()
        .card(thread_id)
        .map(|card| card.engine.runtime_mode)
}

/// Moves the bot's own thread to `mode` through its actor (as `change_thread` does), unless it
/// already runs with it. Only the approval policy changes: capabilities, tools and memory
/// isolation stay as the profile sets them.
async fn apply_bot_runtime_mode(
    host: &Host,
    thread_id: &goat2_contracts::ThreadId,
    mode: &goat2_contracts::RuntimeMode,
) -> Result<(), CommandError> {
    let current = host
        .store()
        .card(thread_id)
        .map(|card| card.engine.runtime_mode);
    if current.as_ref() == Some(mode) {
        return Ok(());
    }
    crate::core::commands::change_maybe_serialized(
        host,
        thread_id,
        goat2_contracts::ThreadChanged {
            runtime_mode: Some(mode.clone()),
            ..Default::default()
        },
    )
    .await?;
    if let Some(desk) = host.cua_desk() {
        desk.bump_live_frames();
    }
    Ok(())
}
