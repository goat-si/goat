//! Bot commands from the UI (contracts step 2): `update_bot`, `list_bot_notes`, `write_bot_notes`,
//! `mark_read`. The core command handler (dedupe by clientRequestId) calls in here.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use goat2_contracts::{BotFace, BotId, BotRole, LogEvent, ModelSelection, ThreadChanged, ThreadId};
use serde::{Deserialize, Serialize};

use super::{attention, mcp::NOTES_LOCK, notes, registry};
use crate::api::{CommandReply, CommandValue, Reason, command_error};
use crate::core::Host;
use crate::core::actor::{Msg, QueueEdit};

pub(crate) mod roster;

const ARCHIVED_ROUTINES_FILE: &str = "archived-routines.json";

/// Per-bot async lifecycle lock serializing `archive_bot`, `restore_bot`, and `delete_bot`
/// across await points so concurrent lifecycle transitions can never interleave.
static BOT_LIFECYCLE_LOCKS: LazyLock<
    std::sync::Mutex<HashMap<BotId, Arc<tokio::sync::Mutex<()>>>>,
> = LazyLock::new(Default::default);

pub async fn lock_bot_lifecycle(bot_id: &BotId) -> tokio::sync::OwnedMutexGuard<()> {
    let lock = {
        let mut map = BOT_LIFECYCLE_LOCKS
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        map.entry(bot_id.clone())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    };
    lock.lock_owned().await
}

fn cleanup_bot_lifecycle_lock(bot_id: &BotId, guard: tokio::sync::OwnedMutexGuard<()>) {
    let mut map = BOT_LIFECYCLE_LOCKS
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    drop(guard);
    if let Some(entry) = map.get(bot_id)
        && Arc::strong_count(entry) == 1
    {
        map.remove(bot_id);
    }
}

fn is_false(v: &bool) -> bool {
    !*v
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ArchivedRoutines {
    #[serde(default)]
    paused_task_ids: Vec<String>,
    /// True when `archive_bot` itself placed a stop-hold on the bot's session thread queue.
    #[serde(default, skip_serializing_if = "is_false")]
    held_queue_by_archive: bool,
    /// The bot's chat tabs (#4246) whose queues `archive_bot` itself held; restore releases them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    held_tab_queues: Vec<ThreadId>,
}

fn archived_routines_path(host: &Host, bot_id: &BotId) -> Option<std::path::PathBuf> {
    if !registry::is_safe_bot_id(bot_id) {
        return None;
    }
    Some(registry::bot_dir(&host.options().data_dir, bot_id).join(ARCHIVED_ROUTINES_FILE))
}

fn load_archived_routines(host: &Host, bot_id: &BotId) -> ArchivedRoutines {
    let Some(path) = archived_routines_path(host, bot_id) else {
        return ArchivedRoutines::default();
    };
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
        Err(_) => ArchivedRoutines::default(),
    }
}

#[allow(clippy::result_large_err)]
fn save_archived_routines(
    host: &Host,
    bot_id: &BotId,
    routines: &ArchivedRoutines,
) -> Result<(), crate::api::CommandError> {
    let Some(path) = archived_routines_path(host, bot_id) else {
        return Err(command_error(
            Reason::InvalidRequest,
            "invalid bot identifier",
        ));
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
    }
    let tmp = path.with_extension(format!("{}.tmp", crate::util::new_id("w")));
    let bytes = serde_json::to_vec_pretty(routines)
        .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
    std::fs::write(&tmp, bytes).map_err(|e| command_error(Reason::Internal, e.to_string()))?;
    std::fs::rename(&tmp, &path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        command_error(Reason::Internal, e.to_string())
    })?;
    Ok(())
}

fn remove_archived_routines(host: &Host, bot_id: &BotId) {
    if let Some(path) = archived_routines_path(host, bot_id) {
        let _ = std::fs::remove_file(path);
    }
}

/// Unarchive a bot's session thread (and any cascade-archived side chats) directly without going
/// through the external `ArchiveThread` guard so `restore_bot` can safely unarchive before
/// clearing `archived_at` on the bot profile.
#[allow(clippy::result_large_err)]
fn unarchive_bot_session_thread(
    host: &Host,
    thread_id: &ThreadId,
) -> Result<(), crate::api::CommandError> {
    let store = &host.inner.store;
    let Some(card) = store.card(thread_id) else {
        return Ok(());
    };
    let Some(archived_at) = card.archived_at else {
        return Ok(());
    };
    let clear = || {
        vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
            archived_at: Some(None),
            ..Default::default()
        }))]
    };
    for side in store.cards().into_iter().filter(|side| {
        side.side_chat_of.as_ref() == Some(thread_id)
            && side.archived_at.as_deref() == Some(archived_at.as_str())
    }) {
        host.append(&side.id, clear())
            .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
    }
    host.append(thread_id, clear())
        .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
    Ok(())
}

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
    /// `update_bot.tools` ([super::tools]); None = unchanged.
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
    capabilities: Option<goat2_contracts::bot::BotSessionCapabilities>,
    exclude_shared_memory: Option<bool>,
) {
    if let Some(capabilities) = capabilities {
        bot.capabilities = Some(capabilities);
        bot.exclude_shared_memory = !capabilities.personal_memory;
    }
    if let Some(exclude) = exclude_shared_memory {
        bot.exclude_shared_memory = exclude;
        if let Some(caps) = bot.capabilities.as_mut() {
            if exclude {
                caps.personal_memory = false;
            } else if capabilities.is_none() {
                caps.personal_memory = true;
            }
        }
    }
    if bot.capabilities.is_some_and(|caps| !caps.personal_memory)
        || !super::capabilities::effective_bot_capabilities(bot).personal_memory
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
#[allow(clippy::result_large_err)]
pub(crate) async fn apply_bot_model_selection(
    host: &Host,
    thread_id: &ThreadId,
    selection: &ModelSelection,
) -> Result<ModelSelection, crate::api::CommandError> {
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
    if cross_provider {
        if let Some(other) = host
            .inner
            .providers
            .model_elsewhere(&wanted, &selection.model)
        {
            let (to, theirs) = crate::core::commands::provider_names(host, &wanted, &other);
            return Err(command_error(
                Reason::InvalidRequest,
                format!(
                    "{} is a {theirs} model; pick a {to} model.",
                    selection.model
                ),
            ));
        }
    } else if let Some(other) = host
        .inner
        .providers
        .model_elsewhere(&current, &selection.model)
    {
        let (own, theirs) = crate::core::commands::provider_names(host, &current, &other);
        return Err(command_error(
            Reason::InvalidRequest,
            format!(
                "{} is a {theirs} model; pick a {own} model.",
                selection.model
            ),
        ));
    }

    // Sanitize/remap provider-specific options against the target model's optionDescriptors
    // before writing to either the thread log or the bot profile.
    // With the bot model policy on, options the model does not offer are refused, not dropped.
    let selection = super::model_policy::explicit_pick(host, selection, cross_provider)
        .map_err(|u| super::model_policy::command_refusal(&u))?;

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
            Err(err) => return Err(command_error(Reason::Internal, err.to_string())),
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
/// `BotChanged`. Rejects archived or unknown bots just like [`update_bot`].
#[allow(clippy::result_large_err)]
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
#[allow(clippy::result_large_err)]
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
    if let Some(tools) = &change.tools {
        if !host.options().bot_tools_enabled {
            return Err(command_error(
                Reason::NotAllowed,
                "bot tool limits are not turned on on this host",
            ));
        }
        super::tools::check(tools).map_err(|e| command_error(Reason::InvalidRequest, e))?;
    }
    let bot = host
        .roster_bot(bot_id)
        .ok_or_else(|| command_error(Reason::BotNotFound, "bot not found"))?;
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
    let mut candidate = host
        .roster_bot(bot_id)
        .ok_or_else(|| command_error(Reason::BotNotFound, "bot not found"))?;
    let before_caps = super::capabilities::effective_bot_capabilities(&candidate);
    let before_explicit = candidate.capabilities.is_some();
    apply_memory_capabilities(&mut candidate, change.capabilities, exclude_shared_memory);
    let after_caps = super::capabilities::effective_bot_capabilities(&candidate);
    let caps_narrowed = !before_caps.is_subset_of(after_caps);
    let caps_changed = before_caps != super::capabilities::effective_bot_capabilities(&candidate)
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
        if let Some(tools) = change.tools {
            tools_narrowed |= goat2_contracts::BotTools::narrowed(b.tools.as_ref(), Some(&tools));
            let skills = |t: Option<&goat2_contracts::BotTools>| t.map(|t| t.skills.clone());
            skills_changed |= skills(b.tools.as_ref()) != skills(Some(&tools));
            b.tools = Some(tools);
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
    .map_err(|e| command_error(Reason::Internal, e.to_string()))?
    .ok_or_else(|| command_error(Reason::BotNotFound, "bot not found"))?;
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
        super::tools::stop_for_capabilities(host, &updated)
            .await
            .map_err(|message| command_error(Reason::NotAvailable, message))?;
    } else if tools_narrowed {
        super::tools::stop_running(host, &updated).await;
    }
    // B-14: a driver keeps a session to the skill limits it started with, so an idle session of
    // this bot's work started under other limits is not used again.
    if skills_changed {
        super::tools::retire_idle_sessions(host, &updated).await;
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
            .map_err(|e| command_error(Reason::Internal, e.to_string()))?
            .ok_or_else(|| command_error(Reason::BotNotFound, "bot not found"))?
        }
        None => updated,
    };
    Ok(CommandValue {
        bot_id: Some(updated.bot_id.clone()),
        thread_id: Some(updated.session_thread_id.clone()),
        bot: Some(Box::new(updated)),
        ..Default::default()
    })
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
) -> Result<(), crate::api::CommandError> {
    match mode {
        Some(goat2_contracts::RuntimeMode::Unknown(other)) => Err(command_error(
            Reason::InvalidRequest,
            format!("unknown runtime mode {other}"),
        )),
        _ => Ok(()),
    }
}

/// Moves the bot's own thread to `mode` through its actor (as `change_thread` does), unless it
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
pub(crate) async fn apply_bot_runtime_mode(
    host: &Host,
    thread_id: &goat2_contracts::ThreadId,
    mode: &goat2_contracts::RuntimeMode,
) -> Result<(), crate::api::CommandError> {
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

#[allow(clippy::result_large_err)] // the contracts CommandError, as core/commands.rs change()
fn notes_path(host: &Host, bot_id: &BotId) -> Result<std::path::PathBuf, crate::api::CommandError> {
    host.roster_bot(bot_id)
        .ok_or_else(|| command_error(Reason::BotNotFound, "bot not found"))?;
    Ok(notes::resolved_notes_path(
        &host.options().data_dir,
        bot_id.as_str(),
    ))
}

pub(crate) async fn list_bot_notes(host: &Host, bot_id: &BotId) -> CommandReply {
    let path = notes_path(host, bot_id)?;
    let listed = tokio::task::spawn_blocking(move || notes::list(&path))
        .await
        .map_err(|e| command_error(Reason::Internal, e.to_string()))?
        .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
    Ok(CommandValue {
        bot_id: Some(bot_id.clone()),
        notes: Some(Box::new(listed)),
        ..Default::default()
    })
}

pub(crate) async fn write_bot_notes(
    host: &Host,
    bot_id: &BotId,
    text: String,
    expected_revision: Option<String>,
) -> CommandReply {
    let bot = host
        .roster_bot(bot_id)
        .ok_or_else(|| command_error(Reason::BotNotFound, "bot not found"))?;
    if bot.archived_at.is_some() {
        return Err(command_error(
            Reason::NotAllowed,
            "this bot is archived; restore it before editing its notes",
        ));
    }
    let path = notes::resolved_notes_path(&host.options().data_dir, bot_id.as_str());
    // Synchronous under the lock: a dropped request cannot leave the write running unlocked.
    let written = {
        let _writer = NOTES_LOCK.lock().expect("notes lock");
        notes::write(&path, &text, expected_revision.as_deref())
    };
    match written {
        Ok(()) => {}
        Err(notes::WriteError::Changed) => {
            return Err(command_error(
                Reason::NotesChanged,
                "the notes changed since you opened them; reload and edit again",
            ));
        }
        Err(notes::WriteError::TooLarge) => {
            return Err(command_error(
                Reason::PayloadTooLarge,
                "notes are larger than 256 KiB",
            ));
        }
        Err(notes::WriteError::Io(e)) => {
            return Err(command_error(Reason::Internal, e.to_string()));
        }
    }
    let listed = tokio::task::spawn_blocking(move || notes::list(&path))
        .await
        .map_err(|e| command_error(Reason::Internal, e.to_string()))?
        .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
    Ok(CommandValue {
        bot_id: Some(bot_id.clone()),
        notes: Some(Box::new(listed)),
        ..Default::default()
    })
}

/// Marks the threads read and sends their cards again. Returns the threads this host does not have.
pub(crate) fn mark_read(host: &Host, reading: attention::Reading) -> Vec<ThreadId> {
    let (marked, missing) = attention::mark_read(host, reading);
    // A subscriber whose link was down now (a phone, another machine's card link) resumes from a
    // cursor this cardSeq-less change is at or past: it is sent again then (ws cards_answer).
    // Recorded before the publish, so a subscriber starting between the two cannot miss both.
    host.note_read_refreshed(&marked);
    // Published under each thread's publish lock, so never after a delete's CardRemoved.
    host.publish_refreshed_many(&marked);
    missing
}

/// Archive a member bot: marks `archived_at` FIRST so concurrent inputs/firings fail closed,
/// then stops active runs, cancels queued inputs, pauses bound scheduled tasks (persisting their
/// IDs recoverably before pausing), and archives its session thread (kept read-only).
/// Fails closed for the main bot.
pub async fn archive_bot(host: &Host, bot_id: &BotId) -> CommandReply {
    let _lifecycle = lock_bot_lifecycle(bot_id).await;
    let stamp = crate::util::now_rfc3339();
    roster::edit(
        host,
        roster::Edit::Archive(bot_id, &stamp),
        archive_local(host, bot_id, &stamp),
    )
    .await
}

async fn archive_local(host: &Host, bot_id: &BotId, stamp: &str) -> CommandReply {
    let bot = host
        .bot(bot_id)
        .ok_or_else(|| command_error(Reason::BotNotFound, "bot not found"))?;
    if bot.role == BotRole::Main {
        return Err(command_error(
            Reason::NotAllowed,
            "the main bot cannot be archived",
        ));
    }
    if !registry::is_safe_bot_id(bot_id) {
        return Err(command_error(
            Reason::InvalidRequest,
            "invalid bot identifier",
        ));
    }

    let thread_id = bot.session_thread_id.clone();

    // 1. Mark archived_at FIRST (atomic save + BotChanged broadcast) so no concurrent send,
    //    MCP thread_send, or scheduled firing can sneak in while we drain active work.
    let updated = registry::update_bot_if(host, bot_id, |b| {
        if b.archived_at.is_none() {
            b.archived_at = Some(stamp.to_owned());
            true
        } else {
            false
        }
    })
    .map_err(|e| command_error(Reason::Internal, e.to_string()))?
    .ok_or_else(|| command_error(Reason::BotNotFound, "bot not found"))?;

    // 2. Stop any active run and cancel queued inputs on the bot's session thread.
    //    Track whether archive_bot itself placed the queue hold so restore_bot does not clobber
    //    a hold the user had set manually prior to archiving.
    let mut stored = load_archived_routines(host, bot_id);
    let mut stored_dirty = false;
    if host.inner.store.card(&thread_id).is_some() {
        let was_held = host.is_queue_held(&thread_id);
        let _ = crate::core::commands::ask(host, &thread_id, |tx| Msg::Stop {
            hold: true,
            fence: None,
            reply: Some(tx),
        })
        .await;
        if !was_held && host.is_queue_held(&thread_id) && !stored.held_queue_by_archive {
            stored.held_queue_by_archive = true;
            stored_dirty = true;
        }
        if let Some(fold) = host.inner.store.fold(&thread_id) {
            for queued in fold.queued_inputs {
                let input_id = queued.input_id;
                let _ = crate::core::commands::ask(host, &thread_id, |tx| {
                    Msg::Queue(
                        QueueEdit::Cancel {
                            input_id,
                            expected_queue_revision: None,
                        },
                        tx,
                    )
                })
                .await;
            }
        }
    }

    // 2b. The bot's chat tabs (#4246) stop the same way: their runs end, their queues are held
    //    and emptied, and restore releases only the holds archiving placed. Sends to them are
    //    refused while the bot is archived (bot_of_thread finds the bot through every tab).
    for tab in &bot.chat_tabs {
        let tab_id = &tab.thread_id;
        if host.inner.store.card(tab_id).is_none() {
            continue;
        }
        let was_held = host.is_queue_held(tab_id);
        let _ = crate::core::commands::ask(host, tab_id, |tx| Msg::Stop {
            hold: true,
            fence: None,
            reply: Some(tx),
        })
        .await;
        if !was_held && host.is_queue_held(tab_id) && !stored.held_tab_queues.contains(tab_id) {
            stored.held_tab_queues.push(tab_id.clone());
            stored_dirty = true;
        }
        if let Some(fold) = host.inner.store.fold(tab_id) {
            for queued in fold.queued_inputs {
                let input_id = queued.input_id;
                let _ = crate::core::commands::ask(host, tab_id, |tx| {
                    Msg::Queue(
                        QueueEdit::Cancel {
                            input_id,
                            expected_queue_revision: None,
                        },
                        tx,
                    )
                })
                .await;
            }
        }
    }

    // 3. Record enabled bound scheduled tasks BEFORE pausing them so a write failure or crash
    //    can never lose the list of routines paused by archiving; merge any late arrivals too.
    let enabled_before = host
        .scheduled_tasks()
        .list_tasks(None)
        .map_err(|e| command_error(Reason::Internal, e.to_string()))?
        .into_iter()
        .filter(|t| t.enabled && t.bound_thread_id.as_deref() == Some(thread_id.as_str()))
        .map(|t| t.scheduled_task_id);
    for task_id in enabled_before {
        if !stored.paused_task_ids.contains(&task_id) {
            stored.paused_task_ids.push(task_id);
            stored_dirty = true;
        }
    }
    if stored_dirty {
        save_archived_routines(host, bot_id, &stored)?;
    }

    let paused = host
        .scheduled_tasks()
        .pause_tasks_for_thread(thread_id.as_str())
        .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
    let mut merged_after = false;
    for task_id in paused {
        if !stored.paused_task_ids.contains(&task_id) {
            stored.paused_task_ids.push(task_id);
            merged_after = true;
        }
    }
    if merged_after {
        save_archived_routines(host, bot_id, &stored)?;
    }

    // 4. Archive the bot's session thread (kept read-only until restore).
    if host
        .inner
        .store
        .card(&thread_id)
        .is_some_and(|c| c.archived_at.is_none())
    {
        crate::core::commands::archive_thread(host, &thread_id, true)?;
    }

    Ok(CommandValue {
        bot_id: Some(updated.bot_id.clone()),
        thread_id: Some(updated.session_thread_id.clone()),
        bot: Some(Box::new(updated)),
        ..Default::default()
    })
}

/// Restore an archived bot: unarchives its session thread and resumes archive-paused scheduled
/// tasks FIRST, keeping `archived_at` intact on failure so retries heal cleanly, and clears
/// `archived_at` LAST. Even when `archived_at` is already `None`, drains any leftover
/// `archived-routines.json` and ensures the session thread is unarchived.
pub async fn restore_bot(host: &Host, bot_id: &BotId) -> CommandReply {
    let _lifecycle = lock_bot_lifecycle(bot_id).await;
    roster::edit(
        host,
        roster::Edit::Restore(bot_id),
        restore_local(host, bot_id),
    )
    .await
}

async fn restore_local(host: &Host, bot_id: &BotId) -> CommandReply {
    let bot = host
        .bot(bot_id)
        .ok_or_else(|| command_error(Reason::BotNotFound, "bot not found"))?;
    let thread_id = bot.session_thread_id.clone();

    // 1. Ensure the session thread is unarchived BEFORE clearing archived_at so any failure
    //    leaves the bot marked archived for a clean retry.
    unarchive_bot_session_thread(host, &thread_id)?;

    // 2. Resume archive-paused routines BEFORE clearing archived_at; if resuming any task fails,
    //    keep only the remaining unresumed IDs in archived-routines.json and return the error
    //    without clearing archived_at.
    let stored = load_archived_routines(host, bot_id);
    if !stored.paused_task_ids.is_empty() {
        let mut remaining = Vec::new();
        let mut first_err = None;
        for task_id in &stored.paused_task_ids {
            match host
                .scheduled_tasks()
                .resume_tasks_by_ids(std::slice::from_ref(task_id), thread_id.as_str())
            {
                Ok(_) => {}
                Err(err) => {
                    remaining.push(task_id.clone());
                    if first_err.is_none() {
                        first_err = Some(err);
                    }
                }
            }
        }
        if let Some(err) = first_err {
            let partial = ArchivedRoutines {
                paused_task_ids: remaining,
                held_queue_by_archive: stored.held_queue_by_archive,
                held_tab_queues: stored.held_tab_queues.clone(),
            };
            let _ = save_archived_routines(host, bot_id, &partial);
            return Err(command_error(Reason::Internal, err.to_string()));
        }
    }

    // 3. Release queue hold only if archive_bot itself placed it.
    if stored.held_queue_by_archive && host.inner.store.card(&thread_id).is_some() {
        let _ = crate::core::commands::ask(host, &thread_id, Msg::ResumeQueue).await;
    }
    for tab_id in &stored.held_tab_queues {
        if host.inner.store.card(tab_id).is_some() {
            let _ = crate::core::commands::ask(host, tab_id, Msg::ResumeQueue).await;
        }
    }
    remove_archived_routines(host, bot_id);

    // 4. Clear archived_at LAST (atomic save + BotChanged broadcast when transitioning).
    let updated = registry::update_bot_if(host, bot_id, |b| {
        if b.archived_at.is_some() {
            b.archived_at = None;
            true
        } else {
            false
        }
    })
    .map_err(|e| command_error(Reason::Internal, e.to_string()))?
    .ok_or_else(|| command_error(Reason::BotNotFound, "bot not found"))?;

    Ok(CommandValue {
        bot_id: Some(updated.bot_id.clone()),
        thread_id: Some(updated.session_thread_id.clone()),
        bot: Some(Box::new(updated)),
        ..Default::default()
    })
}

/// Permanently delete an archived member bot, its notes and session metadata, any scheduled tasks
/// bound to its session thread, and its session thread.
/// Fails closed for the main bot and for active (non-archived) member bots.
pub async fn delete_bot(host: &Host, bot_id: &BotId) -> CommandReply {
    let lifecycle = lock_bot_lifecycle(bot_id).await;
    let result = roster::edit(
        host,
        roster::Edit::Delete(bot_id),
        delete_local(host, bot_id),
    )
    .await;
    cleanup_bot_lifecycle_lock(bot_id, lifecycle);
    result
}

async fn delete_local(host: &Host, bot_id: &BotId) -> CommandReply {
    let bot = host
        .bot(bot_id)
        .ok_or_else(|| command_error(Reason::BotNotFound, "bot not found"))?;
    if bot.role == BotRole::Main {
        return Err(command_error(
            Reason::NotAllowed,
            "the main bot cannot be deleted",
        ));
    }
    if bot.archived_at.is_none() {
        return Err(command_error(
            Reason::NotAllowed,
            "archive the bot before deleting it",
        ));
    }
    if !registry::is_safe_bot_id(bot_id) {
        return Err(command_error(
            Reason::InvalidRequest,
            "invalid bot identifier",
        ));
    }

    // An accepted proposal still marked as making this bot would make it again after the delete.
    super::proposals::forget_creation(host, bot_id)
        .await
        .map_err(|e| command_error(Reason::Internal, e))?;

    let thread_id = bot.session_thread_id.clone();

    // Defensive check: never delete while a run is still active on the bot's session thread
    // or one of its chat tabs (#4246).
    let chats: Vec<ThreadId> = std::iter::once(thread_id.clone())
        .chain(bot.chat_tabs.iter().map(|t| t.thread_id.clone()))
        .collect();
    let running = chats.iter().any(|chat| {
        host.inner
            .store
            .fold(chat)
            .is_some_and(|f| f.active_run_id.is_some())
            || host
                .runtime_of(chat)
                .is_some_and(|rt| rt.active_run.is_some())
    });
    if running {
        return Err(command_error(
            Reason::ThreadRunning,
            "stop the bot's active run before deleting it",
        ));
    }

    // Delete any scheduled tasks bound to the bot's session thread.
    host.scheduled_tasks()
        .delete_tasks_for_thread(thread_id.as_str())
        .map_err(|e| command_error(Reason::Internal, e.to_string()))?;

    // Delete the bot's chat tabs (#4246), then its session thread, cleanly if they still exist.
    for chat in chats.iter().rev() {
        if host.inner.store.card(chat).is_some()
            && let Err(refusal) = host.delete_thread(chat).await
            && refusal.code != Reason::ThreadNotFound
        {
            return Err(command_error(refusal.code, refusal.message));
        }
    }

    // Permanently purge the bot's canonical Memory v2 files (`bots/<botId>/*`) via MemoryService
    // so whole-path tombstones replicate to Pen 2 peers, indexes/receipts are scrubbed, and the
    // derived bot-notes SQLite partition is removed cleanly.
    let bot_mem_prefix = format!("bots/{}/", bot_id.as_str());
    let mut bot_mem_paths: std::collections::BTreeSet<String> = host
        .inner
        .secrets
        .memory()
        .list_files(Some(bot_mem_prefix.clone()), true)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|entry| entry.path)
        .collect();
    let canonical_rel = format!("bots/{}/MEMORY.md", bot_id.as_str());
    if notes::canonical_notes_path(&host.options().data_dir, bot_id.as_str()).exists() {
        bot_mem_paths.insert(canonical_rel);
    }
    for rel_path in bot_mem_paths {
        if let Err(err) = host
            .inner
            .secrets
            .memory()
            .forget(goat2_memory::ForgetRequest {
                memory_id: None,
                sentence: None,
                source_id: None,
                path: Some(rel_path.clone()),
                actor: "bot-delete".to_owned(),
                caller_thread_id: None,
            })
            .await
        {
            tracing::warn!(bot = %bot_id, path = %rel_path, %err, "failed to purge deleted bot memory file");
        }
    }
    let _ = host
        .inner
        .secrets
        .memory()
        .remove_bot_notes_index(bot_id.as_str().to_owned())
        .await;
    if let Ok(bot_mem_dir) = goat2_memory::paths::resolve_no_symlinks(
        host.inner.secrets.memory().memory_root(),
        std::path::Path::new("bots").join(bot_id.as_str()).as_path(),
    ) && bot_mem_dir.exists()
    {
        let _ = std::fs::remove_dir_all(&bot_mem_dir);
    }

    // Remove profile file, legacy bot directory (session record, archived routines), memory
    // entry, and broadcast BotRemoved.
    registry::delete_bot(host, bot_id)
        .map_err(|e| command_error(Reason::Internal, e.to_string()))?
        .ok_or_else(|| command_error(Reason::BotNotFound, "bot not found"))?;

    Ok(CommandValue {
        bot_id: Some(bot.bot_id),
        thread_id: Some(thread_id),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    mod auto_roster;
    use std::sync::Arc;

    use crate::api::CardUpdate;
    use crate::core::{Host, HostOptions};
    use crate::stall::StallRecorder;

    /// Lane E (fence_card): a mark_read whose card was read before a delete must not publish a
    /// Refreshed after the delete's CardRemoved, or the deleted thread comes back in the UI.
    #[tokio::test]
    async fn a_refresh_racing_a_delete_publishes_nothing_after_the_removal() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let thread = host.bots_snapshot()[0].session_thread_id.clone();
        let mut rx = host.inner.cards_tx.subscribe();
        // mark_read has seen the card...
        let mark = goat2_contracts::ReadMark {
            thread_id: thread.clone(),
            seq: 1,
        };
        let (marked, missing) = super::attention::mark_read(
            &host,
            super::attention::Reading {
                marks: vec![mark],
                attended: true,
            },
        );
        assert_eq!((marked, missing), (vec![thread.clone()], vec![]));
        // ...then the thread is deleted before the refresh goes out.
        let (seq, deleted) = host.delete_published(&thread);
        assert!(deleted.is_ok() && seq.is_some());
        assert!(!host.publish_refreshed(&thread), "nothing to refresh");
        // The removal reaches cards_tx through the store's card relay task, so wait for it
        // (bounded) instead of reading the channel once; then drain what followed it.
        let mut after_removal = Vec::new();
        let mut removed = false;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        while !removed {
            let update = tokio::time::timeout_at(deadline, rx.recv())
                .await
                .expect("the removal reaches cards_tx")
                .expect("cards channel open");
            if let CardUpdate::Removed { ref thread_id, .. } = update {
                removed = thread_id == &thread;
            }
        }
        tokio::task::yield_now().await;
        while let Ok(update) = rx.try_recv() {
            match update {
                CardUpdate::Refreshed(card) if card.id == thread => after_removal.push(card),
                _ => {}
            }
        }
        assert!(after_removal.is_empty(), "a refresh followed the removal");
    }

    async fn open_test_host(dir: &std::path::Path) -> Host {
        let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
        let host = Host::open(
            HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            StallRecorder::open(dir).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        host
    }

    async fn run_cmd(host: &Host, frame: goat2_contracts::ClientFrame) -> crate::api::CommandReply {
        use crate::api::WsHost;
        Box::pin(host.command(frame)).await
    }

    async fn create_member_bot(host: &Host, key: &str, name: &str) -> goat2_contracts::BotProfile {
        let reply = run_cmd(
            host,
            goat2_contracts::ClientFrame::CreateBot {
                runtime_mode: None,
                final_confirm: None,
                machine: None,
                req_id: format!("req-{key}"),
                client_request_id: format!("cid-{key}"),
                name: name.into(),
                purpose: "Test helper".into(),
                face: goat2_contracts::BotFace {
                    shape: "circle".into(),
                    color: "#225588".into(),
                    goat: false,
                    image_url: None,
                    image_crop: None,
                },
                model_selection: goat2_contracts::ModelSelection {
                    instance_id: goat2_contracts::ProviderInstanceId::new("codex"),
                    model: "gpt-5".into(),
                    options: None,
                },
                approved_fallbacks: None,
            },
        )
        .await
        .expect("create member bot");
        let bot_id = reply.bot_id.expect("bot_id");
        host.bot(&bot_id).expect("member bot exists")
    }

    #[tokio::test]
    async fn default_work_machine_updates_preserve_and_clear() {
        let dir = tempfile::tempdir().unwrap();
        let host = open_test_host(dir.path()).await;
        let bot = create_member_bot(&host, "create", "Helper").await;
        assert_eq!(bot.default_work_machine_id, None);
        for (key, value, want) in [
            ("set", serde_json::json!("desk-1"), Some("desk-1")),
            ("other", serde_json::Value::Null, Some("desk-1")),
            ("clear", serde_json::Value::Null, None),
        ] {
            let mut patch = serde_json::json!({"type":"update_bot","reqId":key,"clientRequestId":key,"botId":bot.bot_id});
            if key == "other" {
                patch["name"] = serde_json::json!("Renamed");
            } else {
                patch["defaultWorkMachineId"] = value;
            }
            run_cmd(&host, serde_json::from_value(patch).unwrap())
                .await
                .unwrap();
            assert_eq!(
                host.bot(&bot.bot_id)
                    .unwrap()
                    .default_work_machine_id
                    .as_deref(),
                want
            );
        }
    }

    #[tokio::test]
    async fn main_bot_cannot_be_archived_or_deleted_and_unknown_bot_fails_not_found() {
        use crate::api::WsHost;
        let dir = tempfile::tempdir().unwrap();
        let host = open_test_host(dir.path()).await;
        let main_bot = host
            .bots_snapshot()
            .into_iter()
            .find(|b| b.role == goat2_contracts::BotRole::Main)
            .expect("main bot");

        let archive_err = host
            .command(goat2_contracts::ClientFrame::ArchiveBot {
                machine: None,
                req_id: "r-main-arch".into(),
                client_request_id: "c-main-arch".into(),
                bot_id: main_bot.bot_id.clone(),
            })
            .await
            .unwrap_err();
        assert_eq!(archive_err.reason, "not_allowed");
        assert!(host.bot(&main_bot.bot_id).unwrap().archived_at.is_none());

        let delete_err = host
            .command(goat2_contracts::ClientFrame::DeleteBot {
                machine: None,
                req_id: "r-main-del".into(),
                client_request_id: "c-main-del".into(),
                bot_id: main_bot.bot_id.clone(),
            })
            .await
            .unwrap_err();
        assert_eq!(delete_err.reason, "not_allowed");
        assert!(host.bot(&main_bot.bot_id).is_some());
        assert!(
            dir.path()
                .join("bots")
                .join(format!("{}.json", main_bot.bot_id))
                .exists()
        );

        // Restoring an already active main bot is an idempotent no-op.
        let restore_ok = host
            .command(goat2_contracts::ClientFrame::RestoreBot {
                machine: None,
                req_id: "r-main-rest".into(),
                client_request_id: "c-main-rest".into(),
                bot_id: main_bot.bot_id.clone(),
            })
            .await
            .expect("restore active main bot");
        assert_eq!(restore_ok.bot_id, Some(main_bot.bot_id.clone()));
        assert!(restore_ok.bot.unwrap().archived_at.is_none());

        // Unknown bot IDs fail with bot_not_found across all three commands.
        let missing = goat2_contracts::BotId::new("bot-does-not-exist");
        for (req_id, frame) in [
            (
                "archive",
                goat2_contracts::ClientFrame::ArchiveBot {
                    machine: None,
                    req_id: "r-miss-1".into(),
                    client_request_id: "c-miss-1".into(),
                    bot_id: missing.clone(),
                },
            ),
            (
                "restore",
                goat2_contracts::ClientFrame::RestoreBot {
                    machine: None,
                    req_id: "r-miss-2".into(),
                    client_request_id: "c-miss-2".into(),
                    bot_id: missing.clone(),
                },
            ),
            (
                "delete",
                goat2_contracts::ClientFrame::DeleteBot {
                    machine: None,
                    req_id: "r-miss-3".into(),
                    client_request_id: "c-miss-3".into(),
                    bot_id: missing.clone(),
                },
            ),
        ] {
            let err = host.command(frame).await.unwrap_err();
            assert_eq!(err.reason, "bot_not_found", "{req_id}");
        }

        // Unsafe path-traversal bot IDs are rejected safely.
        assert!(!super::registry::is_safe_bot_id(
            &goat2_contracts::BotId::new("../escape")
        ));
        assert!(!super::registry::is_safe_bot_id(
            &goat2_contracts::BotId::new("a/b")
        ));
        assert!(!super::registry::is_safe_bot_id(
            &goat2_contracts::BotId::new("")
        ));
    }

    #[tokio::test]
    async fn member_bot_archive_blocks_mutations_preserves_history_and_skips_routing() {
        let dir = tempfile::tempdir().unwrap();
        let host = open_test_host(dir.path()).await;
        let member = create_member_bot(&host, "member-arch", "Ops Bot").await;
        let bot_id = member.bot_id.clone();
        let thread_id = member.session_thread_id.clone();

        run_cmd(
            &host,
            goat2_contracts::ClientFrame::WriteBotNotes {
                req_id: "r-note-1".into(),
                client_request_id: "c-note-1".into(),
                bot_id: bot_id.clone(),
                text: "- 2026-12-01: Keep deployments green\n".into(),
                expected_revision: None,
            },
        )
        .await
        .expect("write note before archive");

        let mut rx = host.inner.cards_tx.subscribe();
        let archived_reply = run_cmd(
            &host,
            goat2_contracts::ClientFrame::ArchiveBot {
                machine: None,
                req_id: "r-arch-1".into(),
                client_request_id: "c-arch-1".into(),
                bot_id: bot_id.clone(),
            },
        )
        .await
        .expect("archive member bot");
        let archived_profile = archived_reply.bot.expect("archived bot profile");
        assert!(archived_profile.archived_at.is_some());
        assert_eq!(archived_reply.bot_id, Some(bot_id.clone()));
        assert_eq!(archived_reply.thread_id, Some(thread_id.clone()));
        assert!(
            host.inner
                .store
                .card(&thread_id)
                .expect("session thread kept")
                .archived_at
                .is_some()
        );

        let mut saw_archived_broadcast = false;
        while let Ok(update) = rx.try_recv() {
            if let CardUpdate::BotChanged(b) = update
                && b.bot_id == bot_id
                && b.archived_at.is_some()
            {
                saw_archived_broadcast = true;
            }
        }
        assert!(
            saw_archived_broadcast,
            "expected BotChanged broadcast on archive"
        );

        // Read-only history still works while archived.
        let notes = run_cmd(
            &host,
            goat2_contracts::ClientFrame::ListBotNotes {
                req_id: "r-notes-read".into(),
                client_request_id: "c-notes-read".into(),
                bot_id: bot_id.clone(),
            },
        )
        .await
        .expect("list_bot_notes still succeeds while archived");
        assert!(
            notes
                .notes
                .expect("notes")
                .notes
                .iter()
                .any(|n| n.text.contains("Keep deployments green"))
        );

        // Mutations on an archived bot are refused.
        for (label, frame) in [
            (
                "update_bot",
                goat2_contracts::ClientFrame::UpdateBot {
                    default_work_machine_id: None,
                    fast_routing: None,
                    cache_policy: None,
                    runtime_mode: None,
                    final_confirm: None,
                    machine: None,
                    tools: None,
                    connectors: None,
                    req_id: "r-upd-arch".into(),
                    client_request_id: "c-upd-arch".into(),
                    bot_id: bot_id.clone(),
                    name: Some("Renamed".into()),
                    purpose: None,
                    face: None,
                    default_model_selection: None,
                    instructions: None,
                    exclude_shared_memory: None,
                    capabilities: None,
                    approved_fallbacks: None,
                    expected_pool_owner: None,
                },
            ),
            (
                "write_bot_notes",
                goat2_contracts::ClientFrame::WriteBotNotes {
                    req_id: "r-wnote-arch".into(),
                    client_request_id: "c-wnote-arch".into(),
                    bot_id: bot_id.clone(),
                    text: "- 2026-12-01: Should fail\n".into(),
                    expected_revision: None,
                },
            ),
            (
                "send_input",
                goat2_contracts::ClientFrame::SendInput {
                    machine: None,
                    context_records: None,
                    req_id: "r-send-arch".into(),
                    client_request_id: "c-send-arch".into(),
                    thread_id: thread_id.clone(),
                    text: "hello archived bot".into(),
                    mode: goat2_contracts::InputMode::Followup,
                    attachments: None,
                    workspace_strategy: None,
                    expected_pool_owner: None,
                    model_override: None,
                    quoted_message: None,
                },
            ),
            (
                "resume_queue",
                goat2_contracts::ClientFrame::ResumeQueue {
                    machine: None,
                    req_id: "r-resq-arch".into(),
                    client_request_id: "c-resq-arch".into(),
                    thread_id: thread_id.clone(),
                    expected_queue_revision: None,
                },
            ),
            (
                "unarchive_thread",
                goat2_contracts::ClientFrame::ArchiveThread {
                    req_id: "r-unarch-thr".into(),
                    client_request_id: "c-unarch-thr".into(),
                    thread_id: thread_id.clone(),
                    archived: false,
                    machine: None,
                },
            ),
        ] {
            let err = run_cmd(&host, frame).await.unwrap_err();
            assert_eq!(err.reason, "not_allowed", "{label}");
        }

        // Routing skips archived bot parents.
        let worker_card = crate::core::commands::create_thread(
            &host,
            None,
            crate::core::commands::NewThread {
                project_id: None,
                kind: goat2_contracts::ThreadKind::Worker,
                title: "Worker".into(),
                bot_id: None,
                parent: Some(goat2_contracts::ParentRef {
                    thread_id: thread_id.clone(),
                    by_item_id: goat2_contracts::ItemId::new("item-worker-1"),
                    wake_policy: Default::default(),
                }),
                launched_by: None,
                side_chat_of: None,
                engine: crate::core::commands::engine_config(
                    &member.default_model_selection,
                    goat2_contracts::RuntimeMode::FullAccess,
                    "/tmp".into(),
                ),
                bot_work_kind: None,
            },
        )
        .expect("create worker");
        let req: goat2_contracts::RequestOpened = serde_json::from_value(serde_json::json!({
            "requestId": "req-worker-1",
            "runId": null,
            "itemId": null,
            "kind": "question",
            "summary": "Need decision"
        }))
        .expect("construct RequestOpened");
        super::super::routing::opened(host.clone(), worker_card.id.clone(), req.clone()).await;
        let item_id = super::super::decisions::item_id(&worker_card.id, &req);
        assert!(
            super::super::routing::route(&host, &item_id).is_none(),
            "archived bot parent must not receive routed worker decisions"
        );

        // Reloading Host from disk preserves archived_at.
        host.shutdown().await;
        drop(host);
        let host = open_test_host(dir.path()).await;
        let reloaded = host.bot(&bot_id).expect("bot survives restart");
        assert!(reloaded.archived_at.is_some());
        host.shutdown().await;
    }

    #[tokio::test]
    async fn member_bot_restore_resumes_only_archive_paused_routines_and_reenables_edits() {
        use crate::scheduled_tasks::{CreateTaskRequest, StoredNotificationPolicy, StoredSchedule};

        let dir = tempfile::tempdir().unwrap();
        let host = open_test_host(dir.path()).await;
        let member = create_member_bot(&host, "member-rest", "Routine Bot").await;
        let bot_id = member.bot_id.clone();
        let thread_id = member.session_thread_id.clone();

        // Attach two scheduled tasks to the bot's session thread: one enabled, one manually disabled.
        let enabled_task = host
            .scheduled_tasks()
            .create_task(CreateTaskRequest {
                project_id: "proj-1".into(),
                title: "Enabled routine".into(),
                prompt: "Check status".into(),
                enabled: true,
                bound_thread_id: Some(thread_id.as_str().to_owned()),
                fresh_session: false,
                schedule: StoredSchedule::Interval { every_ms: 60_000 },
                notification_policy: StoredNotificationPolicy::AllRuns,
                webhook_secret: None,
                webhook_signature_secret_ref: None,
                creator_model_selection: None,
                creator_runtime_mode: None,
                creator_cwd: None,
                ..Default::default()
            })
            .expect("create enabled task");
        let disabled_task = host
            .scheduled_tasks()
            .create_task(CreateTaskRequest {
                project_id: "proj-1".into(),
                title: "Disabled routine".into(),
                prompt: "Manual check".into(),
                enabled: false,
                bound_thread_id: Some(thread_id.as_str().to_owned()),
                fresh_session: false,
                schedule: StoredSchedule::Interval { every_ms: 60_000 },
                notification_policy: StoredNotificationPolicy::AllRuns,
                webhook_secret: None,
                webhook_signature_secret_ref: None,
                creator_model_selection: None,
                creator_runtime_mode: None,
                creator_cwd: None,
                ..Default::default()
            })
            .expect("create disabled task");

        run_cmd(
            &host,
            goat2_contracts::ClientFrame::ArchiveBot {
                machine: None,
                req_id: "r-arch-r".into(),
                client_request_id: "c-arch-r".into(),
                bot_id: bot_id.clone(),
            },
        )
        .await
        .expect("archive member bot");

        assert!(
            !host
                .scheduled_tasks()
                .get_task(&enabled_task.scheduled_task_id)
                .unwrap()
                .unwrap()
                .enabled
        );
        assert!(
            !host
                .scheduled_tasks()
                .get_task(&disabled_task.scheduled_task_id)
                .unwrap()
                .unwrap()
                .enabled
        );

        // Reload across restart, then restore.
        host.shutdown().await;
        drop(host);
        let host = open_test_host(dir.path()).await;

        let mut rx = host.inner.cards_tx.subscribe();
        let restored_reply = run_cmd(
            &host,
            goat2_contracts::ClientFrame::RestoreBot {
                machine: None,
                req_id: "r-rest-1".into(),
                client_request_id: "c-rest-1".into(),
                bot_id: bot_id.clone(),
            },
        )
        .await
        .expect("restore member bot");
        assert!(
            restored_reply
                .bot
                .expect("restored profile")
                .archived_at
                .is_none()
        );
        assert!(
            host.inner
                .store
                .card(&thread_id)
                .expect("session thread exists")
                .archived_at
                .is_none()
        );
        let mut saw_restored_broadcast = false;
        while let Ok(update) = rx.try_recv() {
            if let CardUpdate::BotChanged(b) = update
                && b.bot_id == bot_id
                && b.archived_at.is_none()
            {
                saw_restored_broadcast = true;
            }
        }
        assert!(
            saw_restored_broadcast,
            "expected BotChanged broadcast on restore"
        );

        assert!(
            host.scheduled_tasks()
                .get_task(&enabled_task.scheduled_task_id)
                .unwrap()
                .unwrap()
                .enabled,
            "routine paused by archive must be re-enabled on restore"
        );
        assert!(
            !host
                .scheduled_tasks()
                .get_task(&disabled_task.scheduled_task_id)
                .unwrap()
                .unwrap()
                .enabled,
            "manually disabled routine must remain disabled on restore"
        );

        // Editing, notes writing, and sending input work again after restore.
        for (label, frame) in [
            (
                "update_bot",
                goat2_contracts::ClientFrame::UpdateBot {
                    default_work_machine_id: None,
                    fast_routing: None,
                    cache_policy: None,
                    runtime_mode: None,
                    final_confirm: None,
                    machine: None,
                    tools: None,
                    connectors: None,
                    req_id: "r-upd-restored".into(),
                    client_request_id: "c-upd-restored".into(),
                    bot_id: bot_id.clone(),
                    name: Some("Routine Bot Restored".into()),
                    purpose: None,
                    face: None,
                    default_model_selection: None,
                    instructions: None,
                    exclude_shared_memory: None,
                    capabilities: None,
                    approved_fallbacks: None,
                    expected_pool_owner: None,
                },
            ),
            (
                "write_bot_notes",
                goat2_contracts::ClientFrame::WriteBotNotes {
                    req_id: "r-wnote-restored".into(),
                    client_request_id: "c-wnote-restored".into(),
                    bot_id: bot_id.clone(),
                    text: "- 2026-12-01: Restored and active\n".into(),
                    expected_revision: None,
                },
            ),
            (
                "send_input",
                goat2_contracts::ClientFrame::SendInput {
                    machine: None,
                    context_records: None,
                    req_id: "r-send-restored".into(),
                    client_request_id: "c-send-restored".into(),
                    thread_id: thread_id.clone(),
                    text: "hello restored bot".into(),
                    mode: goat2_contracts::InputMode::Followup,
                    attachments: None,
                    workspace_strategy: None,
                    expected_pool_owner: None,
                    model_override: None,
                    quoted_message: None,
                },
            ),
        ] {
            run_cmd(&host, frame)
                .await
                .unwrap_or_else(|e| panic!("{label} failed after restore: {e:?}"));
        }
        host.shutdown().await;
    }

    #[tokio::test]
    async fn member_bot_delete_requires_archive_and_removes_all_state_across_restart() {
        use crate::scheduled_tasks::{CreateTaskRequest, StoredNotificationPolicy, StoredSchedule};

        let dir = tempfile::tempdir().unwrap();
        let host = open_test_host(dir.path()).await;
        let member = create_member_bot(&host, "member-del", "Cleanup Bot").await;
        let bot_id = member.bot_id.clone();
        let thread_id = member.session_thread_id.clone();

        run_cmd(
            &host,
            goat2_contracts::ClientFrame::WriteBotNotes {
                req_id: "r-note-del".into(),
                client_request_id: "c-note-del".into(),
                bot_id: bot_id.clone(),
                text: "- 2026-12-01: Temporary note\n".into(),
                expected_revision: None,
            },
        )
        .await
        .expect("write note");

        let task = host
            .scheduled_tasks()
            .create_task(CreateTaskRequest {
                project_id: "proj-1".into(),
                title: "Bot routine".into(),
                prompt: "Check status".into(),
                enabled: true,
                bound_thread_id: Some(thread_id.as_str().to_owned()),
                fresh_session: false,
                schedule: StoredSchedule::Interval { every_ms: 60_000 },
                notification_policy: StoredNotificationPolicy::AllRuns,
                webhook_secret: None,
                webhook_signature_secret_ref: None,
                creator_model_selection: None,
                creator_runtime_mode: None,
                creator_cwd: None,
                ..Default::default()
            })
            .expect("create task");

        // Seed canonical bot notes so delete_bot proves canonical `<dataDir>/memory/bots/<id>/MEMORY.md`
        // is permanently purged (not left behind syncing to peers).
        let existing_rev = super::list_bot_notes(&host, &bot_id)
            .await
            .expect("list bot notes before seed")
            .notes
            .expect("notes")
            .revision;
        super::write_bot_notes(
            &host,
            &bot_id,
            "- 2026-12-01: Temporary bot note that must be purged on delete.\n".to_owned(),
            existing_rev,
        )
        .await
        .expect("seed bot notes before delete");
        let canonical_notes = crate::bot::notes::canonical_notes_path(dir.path(), bot_id.as_str());
        assert!(canonical_notes.exists());

        // Active member bot CANNOT be deleted directly (archive-first guard).
        let direct_delete_err = run_cmd(
            &host,
            goat2_contracts::ClientFrame::DeleteBot {
                machine: None,
                req_id: "r-del-active".into(),
                client_request_id: "c-del-active".into(),
                bot_id: bot_id.clone(),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(direct_delete_err.reason, "not_allowed");
        assert!(host.bot(&bot_id).is_some());
        assert!(
            dir.path()
                .join("bots")
                .join(format!("{bot_id}.json"))
                .exists()
        );

        // Archive first, then permanently delete.
        run_cmd(
            &host,
            goat2_contracts::ClientFrame::ArchiveBot {
                machine: None,
                req_id: "r-arch-del".into(),
                client_request_id: "c-arch-del".into(),
                bot_id: bot_id.clone(),
            },
        )
        .await
        .expect("archive before delete");

        let mut rx = host.inner.cards_tx.subscribe();
        let deleted_reply = run_cmd(
            &host,
            goat2_contracts::ClientFrame::DeleteBot {
                machine: None,
                req_id: "r-del-1".into(),
                client_request_id: "c-del-1".into(),
                bot_id: bot_id.clone(),
            },
        )
        .await
        .expect("delete archived member bot");
        assert_eq!(deleted_reply.bot_id, Some(bot_id.clone()));
        assert_eq!(deleted_reply.thread_id, Some(thread_id.clone()));

        // Verify profile file, bot directory, scheduled tasks, session thread, and memory are gone.
        assert!(host.bot(&bot_id).is_none());
        assert!(!host.bots_snapshot().iter().any(|b| b.bot_id == bot_id));
        assert!(
            !dir.path()
                .join("bots")
                .join(format!("{bot_id}.json"))
                .exists()
        );
        assert!(!dir.path().join("bots").join(bot_id.as_str()).exists());
        assert!(
            !canonical_notes.exists(),
            "delete_bot must purge canonical memory/bots/<id>/MEMORY.md"
        );
        assert!(
            !dir.path()
                .join("memory")
                .join("bots")
                .join(bot_id.as_str())
                .exists(),
            "delete_bot must remove canonical memory/bots/<id>/ directory"
        );
        assert!(host.inner.store.card(&thread_id).is_none());
        assert!(
            host.scheduled_tasks()
                .get_task(&task.scheduled_task_id)
                .unwrap()
                .is_none()
        );

        let mut saw_bot_removed = false;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        while !saw_bot_removed {
            let update = tokio::time::timeout_at(deadline, rx.recv())
                .await
                .expect("BotRemoved broadcast")
                .expect("cards channel open");
            if let CardUpdate::BotRemoved {
                bot_id: ref removed_id,
            } = update
            {
                saw_bot_removed = removed_id == &bot_id;
            }
        }
        assert!(saw_bot_removed);

        // Reloading Host from disk does NOT resurrect the deleted bot.
        host.shutdown().await;
        drop(host);
        let host = open_test_host(dir.path()).await;
        assert!(host.bot(&bot_id).is_none());
        assert!(host.inner.store.card(&thread_id).is_none());
        host.shutdown().await;
    }

    #[tokio::test]
    async fn restore_bot_self_heals_leftover_archived_routines_and_keeps_manual_hold() {
        use crate::scheduled_tasks::{CreateTaskRequest, StoredNotificationPolicy, StoredSchedule};

        let dir = tempfile::tempdir().unwrap();
        let host = open_test_host(dir.path()).await;
        let member = create_member_bot(&host, "member-heal", "Heal Bot").await;
        let bot_id = member.bot_id.clone();
        let thread_id = member.session_thread_id.clone();

        let task = host
            .scheduled_tasks()
            .create_task(CreateTaskRequest {
                project_id: "proj-1".into(),
                title: "Heal routine".into(),
                prompt: "Check".into(),
                enabled: true,
                bound_thread_id: Some(thread_id.as_str().to_owned()),
                fresh_session: false,
                schedule: StoredSchedule::Interval { every_ms: 60_000 },
                notification_policy: StoredNotificationPolicy::AllRuns,
                webhook_secret: None,
                webhook_signature_secret_ref: None,
                creator_model_selection: None,
                creator_runtime_mode: None,
                creator_cwd: None,
                ..Default::default()
            })
            .expect("create routine");

        // Place a manual queue hold BEFORE archiving to verify restore_bot respects it.
        host.set_queue_held(&thread_id, true);

        super::archive_bot(&host, &bot_id)
            .await
            .expect("archive member bot");
        assert!(
            !host
                .scheduled_tasks()
                .get_task(&task.scheduled_task_id)
                .unwrap()
                .unwrap()
                .enabled
        );
        let routines_file = super::archived_routines_path(&host, &bot_id).unwrap();
        assert!(routines_file.exists());
        assert!(
            !super::load_archived_routines(&host, &bot_id).held_queue_by_archive,
            "archive_bot must not claim ownership of a pre-existing manual queue hold"
        );

        // Simulate a partial prior restore where archived_at was cleared on the profile while
        // archived-routines.json and the archived session thread were left behind.
        super::registry::update_bot(&host, &bot_id, |b| b.archived_at = None)
            .expect("clear archived_at to simulate partial state");
        assert!(host.bot(&bot_id).unwrap().archived_at.is_none());
        assert!(
            host.inner
                .store
                .card(&thread_id)
                .unwrap()
                .archived_at
                .is_some()
        );

        // Calling restore_bot even on an already-active profile self-heals everything!
        let reply = super::restore_bot(&host, &bot_id)
            .await
            .expect("self-healing restore_bot");
        assert!(reply.bot.unwrap().archived_at.is_none());
        assert!(
            host.inner
                .store
                .card(&thread_id)
                .unwrap()
                .archived_at
                .is_none(),
            "session thread must be unarchived by self-healing restore"
        );
        assert!(
            host.scheduled_tasks()
                .get_task(&task.scheduled_task_id)
                .unwrap()
                .unwrap()
                .enabled,
            "leftover archived routine must be resumed by self-healing restore"
        );
        assert!(
            !routines_file.exists(),
            "archived-routines.json must be removed after draining"
        );
        assert!(
            host.is_queue_held(&thread_id),
            "pre-existing manual queue hold must not be cleared by restore_bot"
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn concurrent_restore_and_delete_serialize_under_lifecycle_lock() {
        let dir = tempfile::tempdir().unwrap();
        let host = open_test_host(dir.path()).await;
        let member = create_member_bot(&host, "member-race", "Race Bot").await;
        let bot_id = member.bot_id.clone();
        let thread_id = member.session_thread_id.clone();

        super::archive_bot(&host, &bot_id)
            .await
            .expect("archive before race");

        let (restore_res, delete_res) = tokio::join!(
            super::restore_bot(&host, &bot_id),
            super::delete_bot(&host, &bot_id),
        );

        match (restore_res, delete_res) {
            (Ok(_), Err(del_err)) => {
                // Restore won first -> bot is active, thread is intact, delete was rejected.
                assert_eq!(del_err.reason, "not_allowed");
                let bot = host.bot(&bot_id).expect("restored bot exists");
                assert!(bot.archived_at.is_none());
                assert!(
                    host.inner.store.card(&thread_id).is_some(),
                    "restored bot must still have its session thread"
                );
                // Clean up by archiving and deleting so we also test lifecycle lock cleanup.
                super::archive_bot(&host, &bot_id).await.unwrap();
                super::delete_bot(&host, &bot_id).await.unwrap();
            }
            (Err(rest_err), Ok(_)) => {
                // Delete won first -> bot and thread are gone, restore saw bot_not_found.
                assert_eq!(rest_err.reason, "bot_not_found");
                assert!(host.bot(&bot_id).is_none());
                assert!(host.inner.store.card(&thread_id).is_none());
            }
            (r, d) => panic!(
                "concurrent restore_bot and delete_bot violated serialization: restore={r:?}, delete={d:?}"
            ),
        }

        // Lifecycle lock map entry must be cleaned up after delete_bot completes.
        assert!(
            !super::BOT_LIFECYCLE_LOCKS
                .lock()
                .unwrap()
                .contains_key(&bot_id),
            "deleted bot's lifecycle lock entry should be removed"
        );
        host.shutdown().await;
    }

    /// The wire path Settings > Memory uses: `update_bot` with `excludeSharedMemory` isolates the
    /// bot, and `memory_effective_prompt` for that bot then previews only its own slot.
    #[tokio::test]
    async fn update_bot_frame_toggles_isolation_and_effective_prompt_follows_it() {
        use crate::api::WsHost;
        let dir = tempfile::tempdir().unwrap();
        let host = open_test_host(dir.path()).await;
        let member = create_member_bot(&host, "member-wire-iso", "Wire Isolated Bot").await;
        let mem_root = host.inner.secrets.memory().memory_root().to_path_buf();
        std::fs::write(mem_root.join("USER.md"), "- SHARED_USER_FACT_WIRE.\n").unwrap();
        std::fs::create_dir_all(mem_root.join("bots").join(member.bot_id.as_str())).unwrap();
        std::fs::write(
            mem_root
                .join("bots")
                .join(member.bot_id.as_str())
                .join("MEMORY.md"),
            "- BOT_ONLY_FACT_WIRE.\n",
        )
        .unwrap();

        let preview = |host: &crate::core::Host, n: u32| {
            let host = host.clone();
            let bot_id = member.bot_id.as_str().to_owned();
            async move {
                host.command(goat2_contracts::ClientFrame::MemoryEffectivePrompt {
                    machine: None,
                    req_id: format!("ep-{n}"),
                    client_request_id: format!("ep-{n}"),
                    bot_id: Some(bot_id),
                })
                .await
                .expect("effective prompt")
                .memory_effective_prompt
                .expect("preview")
            }
        };
        let shared = preview(&host, 1).await;
        assert!(!shared.exclude_shared_memory);
        assert!(shared.rendered.contains("SHARED_USER_FACT_WIRE"));
        assert!(shared.rendered.contains("BOT_ONLY_FACT_WIRE"));

        let reply = host
            .command(goat2_contracts::ClientFrame::UpdateBot {
                default_work_machine_id: None,
                fast_routing: None,
                cache_policy: None,
                runtime_mode: None,
                final_confirm: None,
                machine: None,
                tools: None,
                connectors: None,
                req_id: "ub-iso".into(),
                client_request_id: "ub-iso".into(),
                bot_id: member.bot_id.clone(),
                name: None,
                purpose: None,
                face: None,
                default_model_selection: None,
                instructions: None,
                exclude_shared_memory: Some(true),
                capabilities: None,
                approved_fallbacks: None,
                expected_pool_owner: None,
            })
            .await
            .expect("update_bot excludeSharedMemory");
        assert!(reply.bot.expect("bot in reply").exclude_shared_memory);
        assert!(host.bot(&member.bot_id).unwrap().exclude_shared_memory);

        let isolated = preview(&host, 2).await;
        assert!(isolated.exclude_shared_memory);
        assert!(!isolated.rendered.contains("SHARED_USER_FACT_WIRE"));
        assert!(isolated.rendered.contains("BOT_ONLY_FACT_WIRE"));
        let mut caps = goat2_contracts::bot::BotSessionCapabilities::PERSONAL_CAPABILITIES;
        caps.personal_memory = false;
        let generation_before = host
            .inner
            .secrets
            .memory()
            .policy_generation_for(&member.session_thread_id);
        let updated = host
            .command(goat2_contracts::ClientFrame::UpdateBot {
                default_work_machine_id: None,
                fast_routing: None,
                cache_policy: None,
                runtime_mode: None,
                final_confirm: None,
                machine: None,
                tools: None,
                connectors: None,
                req_id: "ub-caps".into(),
                client_request_id: "ub-caps".into(),
                bot_id: member.bot_id.clone(),
                name: None,
                purpose: None,
                face: None,
                default_model_selection: None,
                instructions: None,
                exclude_shared_memory: None,
                capabilities: Some(caps),
                approved_fallbacks: None,
                expected_pool_owner: None,
            })
            .await
            .unwrap()
            .bot
            .unwrap();
        assert!(updated.exclude_shared_memory);
        assert_eq!(updated.capabilities, Some(caps));
        let explicit = preview(&host, 3).await;
        assert_eq!(
            explicit.exclude_shared_memory,
            isolated.exclude_shared_memory
        );
        assert!(!explicit.rendered.contains("SHARED_USER_FACT_WIRE"));
        assert!(explicit.rendered.contains("BOT_ONLY_FACT_WIRE"));
        assert_ne!(
            host.inner
                .secrets
                .memory()
                .policy_generation_for(&member.session_thread_id),
            generation_before
        );
        let restored = super::set_bot_exclude_shared_memory(&host, &member.bot_id, false)
            .await
            .unwrap()
            .bot
            .unwrap();
        assert!(!restored.exclude_shared_memory);
        assert!(restored.capabilities.unwrap().personal_memory);
    }

    #[tokio::test]
    async fn set_bot_exclude_shared_memory_persists_broadcasts_and_rejects_archived() {
        let dir = tempfile::tempdir().unwrap();
        let host = open_test_host(dir.path()).await;
        let member = create_member_bot(&host, "member-iso", "Isolated Bot").await;
        assert!(!member.exclude_shared_memory);

        let mut rx = host.inner.cards_tx.subscribe();
        let updated = super::set_bot_exclude_shared_memory(&host, &member.bot_id, true)
            .await
            .expect("enable exclude_shared_memory");
        let bot_val = updated.bot.expect("bot in reply");
        assert!(bot_val.exclude_shared_memory);
        assert!(
            host.bot(&member.bot_id)
                .expect("bot in registry")
                .exclude_shared_memory
        );

        // Persisted JSON on disk carries excludeSharedMemory: true.
        let disk_path = dir
            .path()
            .join("bots")
            .join(format!("{}.json", member.bot_id));
        let disk_raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&disk_path).unwrap()).unwrap();
        assert_eq!(disk_raw["excludeSharedMemory"], serde_json::json!(true));

        // BotChanged broadcast reflects the new isolation setting.
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
        let mut saw_broadcast = false;
        while !saw_broadcast {
            let update = tokio::time::timeout_at(deadline, rx.recv())
                .await
                .expect("BotChanged broadcast")
                .expect("cards channel open");
            if let CardUpdate::BotChanged(b) = update
                && b.bot_id == member.bot_id
                && b.exclude_shared_memory
            {
                saw_broadcast = true;
            }
        }

        // Archived bot rejects isolation toggle.
        super::archive_bot(&host, &member.bot_id)
            .await
            .expect("archive bot");
        let err = super::set_bot_exclude_shared_memory(&host, &member.bot_id, false)
            .await
            .unwrap_err();
        assert_eq!(err.reason, "not_allowed");

        // Unknown bot fails not_found.
        let missing = super::set_bot_exclude_shared_memory(
            &host,
            &goat2_contracts::BotId::new("missing-bot"),
            true,
        )
        .await
        .unwrap_err();
        assert_eq!(missing.reason, "bot_not_found");

        host.shutdown().await;
    }

    #[tokio::test]
    async fn legacy_bot_notes_migrate_and_ui_list_write_delete_survives_restart() {
        let dir = tempfile::tempdir().unwrap();
        let host = open_test_host(dir.path()).await;
        let member = create_member_bot(&host, "member-mig-restart", "Migrated Bot").await;
        let bot_id = member.bot_id.clone();
        host.shutdown().await;
        drop(host);

        // Seed a legacy `<dataDir>/bots/<botId>/MEMORY.md` file before host restart.
        let legacy_path = crate::bot::notes::legacy_notes_path(dir.path(), bot_id.as_str());
        std::fs::create_dir_all(legacy_path.parent().unwrap()).unwrap();
        std::fs::write(
            &legacy_path,
            "- 2026-12-01: Keep this note across restart.\n- 2026-12-01: Delete this note permanently.\n",
        )
        .unwrap();

        // Reopen host -> UnifiedBotNotesStore::open auto-migrates legacy file to canonical path.
        let host2 = open_test_host(dir.path()).await;
        assert!(!legacy_path.exists());
        let listed = super::list_bot_notes(&host2, &bot_id)
            .await
            .expect("list_bot_notes after restart migration")
            .notes
            .expect("notes payload");
        assert!(
            listed
                .notes
                .iter()
                .any(|n| n.text.contains("Keep this note across restart."))
        );
        assert!(
            listed
                .notes
                .iter()
                .any(|n| n.text.contains("Delete this note permanently."))
        );

        // Delete one note via UI `write_bot_notes` with optimistic revision check.
        let updated = super::write_bot_notes(
            &host2,
            &bot_id,
            "- 2026-12-01: Keep this note across restart.\n".to_owned(),
            listed.revision,
        )
        .await
        .expect("write_bot_notes delete")
        .notes
        .expect("updated notes");
        assert!(
            updated
                .notes
                .iter()
                .any(|n| n.text.contains("Keep this note across restart."))
        );
        assert!(
            !updated
                .notes
                .iter()
                .any(|n| n.text.contains("Delete this note permanently."))
        );
        host2.shutdown().await;
        drop(host2);

        // Reopen host again -> deleted note must NEVER come back!
        let host3 = open_test_host(dir.path()).await;
        let listed_after = super::list_bot_notes(&host3, &bot_id)
            .await
            .expect("list_bot_notes after second restart")
            .notes
            .expect("notes payload");
        assert!(
            listed_after
                .notes
                .iter()
                .any(|n| n.text.contains("Keep this note across restart."))
        );
        assert!(
            !listed_after
                .notes
                .iter()
                .any(|n| n.text.contains("Delete this note permanently."))
        );
        host3.shutdown().await;
    }
}
