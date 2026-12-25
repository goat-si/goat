//! Bot registry: one `bots/<botId>.json` per bot (`BotProfile`), loaded at start; the main bot
//! GOAT is created on first start (decision 2026-11-28).
//!
//! Lifted from GOAT v1 (goat origin/dev 916b5ccc1b2) `channels/ChannelBotProfiles.ts` (profile
//! fields, update keeps unspecified fields) and `ChannelBotHome.ts` (one main bot). Moved here
//! unchanged from `core/commands.rs` (lane E agreed the boundary).

use std::sync::Arc;

use goat2_contracts::{
    BotFace, BotId, BotProfile, BotRole, ModelSelection, ProviderInstanceId, ThreadCard, ThreadId,
    ThreadKind,
};
use serde::{Deserialize, Serialize};

use crate::api::CardUpdate;
use crate::core::Host;
use crate::core::commands::{
    DEFAULT_CODEX_MODEL, NewThread, create_thread, engine_config, start_runtime_mode,
};
use crate::store::StoreError;
use crate::util::new_id;

/// Persisted `bots/<botId>.json` record: the contract `BotProfile` flattened alongside
/// host-private deferred-switch state so mid-turn switches survive host restarts while staying
/// backward-compatible with plain `BotProfile` files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BotRecord {
    #[serde(flatten)]
    profile: BotProfile,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending_deferred_switch: Option<ModelSelection>,
    /// Who chose `profile.default_model_selection` (absent in files written before it existed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model_chosen_by: Option<ModelChooser>,
}

/// Who chose a bot's default model. Only a model the host picked by itself may be replaced by
/// another model or provider when it is unavailable (see [crate::bot::models]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "by")]
pub(crate) enum ModelChooser {
    /// The host picked `selection` (the main bot's first start, or a catalog reconciliation that
    /// moved such a pick). It holds only while the profile still names exactly this selection.
    Host { selection: ModelSelection },
    /// A person picked it: on create, `update_bot`, or a thread model change.
    Person,
}

/// The main bot's first-start selection when no catalog is loaded yet.
fn boot_fallback_selection() -> ModelSelection {
    ModelSelection {
        instance_id: ProviderInstanceId::new("codex"),
        model: DEFAULT_CODEX_MODEL.to_owned(),
        options: None,
    }
}

/// Whether the host picked `bot`'s current default model by itself (nobody selected it).
/// Profiles written before the provenance existed count as host-picked only for the main bot
/// still on the first-start fallback (`codex` / `DEFAULT_CODEX_MODEL`, no options). An
/// unreadable profile counts as selected by a person.
pub(crate) fn default_model_chosen_by_host(host: &Host, bot: &BotProfile) -> bool {
    let _write = WRITES.lock().expect("bot writes");
    let Ok(record) = read_bot_record(&bot_path(host, &bot.bot_id)) else {
        return false;
    };
    if record.profile.default_model_selection != bot.default_model_selection {
        return false;
    }
    match record.model_chosen_by {
        Some(ModelChooser::Host { selection }) => selection == bot.default_model_selection,
        Some(ModelChooser::Person) => false,
        None => {
            bot.role == BotRole::Main && bot.default_model_selection == boot_fallback_selection()
        }
    }
}

/// The bot folder (`<dataDir>/bots/<botId>/`: notes, session record).
pub fn bot_dir(data_dir: &std::path::Path, bot_id: &BotId) -> std::path::PathBuf {
    data_dir.join("bots").join(bot_id.as_str())
}

fn bots_dir(host: &Host) -> std::path::PathBuf {
    host.options().data_dir.join("bots")
}

fn bot_path(host: &Host, bot_id: &BotId) -> std::path::PathBuf {
    bots_dir(host).join(format!("{bot_id}.json"))
}

fn read_bot_record(path: &std::path::Path) -> Result<BotRecord, String> {
    std::fs::read(path)
        .map_err(|e| e.to_string())
        .and_then(|bytes| serde_json::from_slice::<BotRecord>(&bytes).map_err(|e| e.to_string()))
}

/// Authoritative model selection derived from a thread card's engine state.
pub(crate) fn thread_selection(card: &ThreadCard) -> ModelSelection {
    let mut selection = card.engine.model_selection.clone();
    selection.instance_id = card.engine.provider_instance_id.clone();
    selection
}

fn bot_id_for_thread(host: &Host, thread: &ThreadId) -> Option<BotId> {
    bot_of_thread(host, thread).map(|b| b.bot_id).or_else(|| {
        host.inner
            .store
            .card(thread)
            .filter(|c| c.kind == ThreadKind::Bot)
            .and_then(|c| c.bot_id)
    })
}

/// `BotFace.goat` is read but never used: the main bot shows its role mark, member bots show
/// their shape and colour, so the host always stores the flag false (on create, update and load;
/// old data still loads).
pub fn face_for(_role: &BotRole, mut face: BotFace) -> BotFace {
    face.goat = false;
    face
}

// `instructions_fit` lives in goat2-host-ports (the MCP router validates bot instructions with it too).
pub use goat2_host_ports::bot::registry::instructions_fit;

/// One profile change at a time per process (read, change, save and broadcast together), so
/// update_bot, change_thread, deferred switch persistence, and startup/catalog reconciliation
/// never write over each other.
static WRITES: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Validate that a `bot_id` is a single normal path segment so `<dataDir>/bots/<botId>` can
/// never traverse outside the bots directory.
pub(crate) fn is_safe_bot_id(bot_id: &BotId) -> bool {
    let s = bot_id.as_str();
    if s.is_empty() || s.contains('\0') || s.contains('/') || s.contains('\\') {
        return false;
    }
    let mut components = std::path::Path::new(s).components();
    matches!(components.next(), Some(std::path::Component::Normal(_)))
        && components.next().is_none()
}

fn save_bot_record(host: &Host, record: &BotRecord) -> Result<(), StoreError> {
    if !is_safe_bot_id(&record.profile.bot_id) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid bot identifier",
        )
        .into());
    }
    let dir = bots_dir(host);
    std::fs::create_dir_all(&dir)?;
    let tmp = dir.join(format!(
        "{}.{}.json.tmp",
        record.profile.bot_id,
        new_id("w")
    ));
    let bytes = serde_json::to_vec_pretty(record).map_err(std::io::Error::other)?;
    std::fs::write(&tmp, bytes)
        .and_then(|()| std::fs::rename(&tmp, dir.join(format!("{}.json", record.profile.bot_id))))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })?;
    Ok(())
}

/// Read any persisted pending deferred provider switch for a bot thread from `bots/<botId>.json`.
/// Safe to call during startup settlement before `load_bots` fills the bot profiles (`host.inner.bot.lock_bots()`).
pub fn persisted_pending_deferred_switch(host: &Host, card: &ThreadCard) -> Option<ModelSelection> {
    if card.kind != ThreadKind::Bot {
        return None;
    }
    let bot_id = card
        .bot_id
        .clone()
        .or_else(|| bot_of_thread(host, &card.id).map(|b| b.bot_id))?;
    let _write = WRITES.lock().expect("bot writes");
    // The pending switch is the session thread's: a chat tab (#4246) switches on its own.
    read_bot_record(&bot_path(host, &bot_id))
        .ok()
        .filter(|record| record.profile.session_thread_id == card.id)
        .and_then(|record| record.pending_deferred_switch)
}

/// Persist or clear the pending deferred provider switch in `bots/<botId>.json`.
pub(crate) fn set_pending_deferred_switch(
    host: &Host,
    thread: &ThreadId,
    pending: Option<ModelSelection>,
) -> Result<(), StoreError> {
    let _write = WRITES.lock().expect("bot writes");
    let Some(bot_id) = bot_id_for_thread(host, thread) else {
        return Ok(());
    };
    let path = bot_path(host, &bot_id);
    if !path.exists() {
        return Ok(());
    }
    let mut record = match read_bot_record(&path) {
        Ok(record) => record,
        Err(err) => {
            tracing::warn!(
                bot = %bot_id,
                %err,
                "cannot update pending deferred switch on unreadable bot profile"
            );
            return Ok(());
        }
    };
    // A chat tab's (#4246) switch never touches the bot's record.
    if &record.profile.session_thread_id != thread || record.pending_deferred_switch == pending {
        return Ok(());
    }
    record.pending_deferred_switch = pending;
    save_bot_record(host, &record)
}

/// Clear any persisted pending deferred switch and align `bots/<botId>.json` (and in-memory
/// `BotProfile`) with the bot thread's active selection after a deferred switch is applied,
/// cancelled, or dropped.
pub(crate) fn sync_bot_after_deferred_switch(
    host: &Host,
    thread: &ThreadId,
    active_selection: ModelSelection,
) -> Result<(), StoreError> {
    let _write = WRITES.lock().expect("bot writes");
    let Some(bot_id) = bot_id_for_thread(host, thread) else {
        return Ok(());
    };
    let path = bot_path(host, &bot_id);
    if !path.exists() {
        return Ok(());
    }
    let mut record = match read_bot_record(&path) {
        Ok(record) => record,
        Err(err) => {
            tracing::warn!(
                bot = %bot_id,
                %err,
                "cannot reconcile unreadable bot profile after deferred switch"
            );
            return Ok(());
        }
    };
    // A chat tab (#4246) has its own model: its switch is not the bot's default.
    if &record.profile.session_thread_id != thread {
        return Ok(());
    }
    let had_pending = record.pending_deferred_switch.is_some();
    let active_selection = active_selection.without_persistence();
    let profile_changed = record.profile.default_model_selection != active_selection;
    if !had_pending && !profile_changed {
        return Ok(());
    }
    // A pending switch whose target provider is turned off or gone is dropped by the thread's
    // actor with the thread's own selection as `active_selection`. That is no new choice: the
    // person's selection stays the bot's default and its pending switch stays recorded, so the
    // catalog pass finishes it once the provider is back (no silent downgrade, PRD v3 invariant
    // 1). A person who picks another provider meanwhile replaces it ([update_bot_if]).
    if let Some(pending) = record.pending_deferred_switch.as_ref()
        && pending.instance_id != active_selection.instance_id
        && !target_enabled(host, pending)
    {
        tracing::warn!(
            bot = %bot_id,
            %thread,
            pending_instance = %pending.instance_id,
            pending_model = %pending.model,
            thread_instance = %active_selection.instance_id,
            "bot default kept: its deferred provider switch waits for provider {} to be available",
            pending.instance_id
        );
        return Ok(());
    }
    record.pending_deferred_switch = None;
    record.profile.default_model_selection = active_selection;
    save_bot_record(host, &record)?;
    if profile_changed {
        let updated_in_memory = {
            let mut bots = host.inner.bot.lock_bots().expect("bots");
            if let Some(slot) = bots.iter_mut().find(|b| b.bot_id == bot_id) {
                *slot = record.profile.clone();
                true
            } else {
                false
            }
        };
        if updated_in_memory {
            let _ = host
                .inner
                .cards_tx
                .send(CardUpdate::BotChanged(Arc::new(record.profile)));
        }
    }
    Ok(())
}

/// Whether a selection's provider instance is configured and turned on.
fn target_enabled(host: &Host, selection: &ModelSelection) -> bool {
    host.inner
        .providers
        .instance(selection.instance_id.as_str())
        .is_some_and(|i| i.enabled)
}

#[cfg(any(test, feature = "test-support"))]
pub fn create_bot(
    host: &Host,
    name: String,
    purpose: String,
    face: BotFace,
    model_selection: ModelSelection,
    role: BotRole,
) -> Result<BotProfile, StoreError> {
    create_bot_chosen_by(
        host,
        name,
        purpose,
        face,
        model_selection,
        role,
        ModelChooser::Person,
    )
}

#[cfg(any(test, feature = "test-support"))]
pub fn test_create_bot(
    host: &Host,
    name: String,
    purpose: String,
    face: BotFace,
    model_selection: ModelSelection,
    role: BotRole,
) -> Result<BotProfile, StoreError> {
    create_bot_chosen_by(
        host,
        name,
        purpose,
        face,
        model_selection,
        role,
        ModelChooser::Person,
    )
}

/// [create_bot] recording who chose `model_selection`.
fn create_bot_chosen_by(
    host: &Host,
    name: String,
    purpose: String,
    face: BotFace,
    model_selection: ModelSelection,
    role: BotRole,
    chosen_by: ModelChooser,
) -> Result<BotProfile, StoreError> {
    let bot_id = if role == BotRole::Main {
        BotId::new("goat")
    } else {
        BotId::new(new_id("bot"))
    };
    create_bot_with_id_chosen_by(
        host,
        bot_id,
        name,
        purpose,
        face,
        model_selection,
        role,
        None,
        chosen_by,
        None,
    )
}

/// A proposal uses a durable ID so a retry after a partially completed create reuses its bot.
#[allow(clippy::too_many_arguments)]
pub fn create_bot_with_id(
    host: &Host,
    bot_id: BotId,
    name: String,
    purpose: String,
    face: BotFace,
    model_selection: ModelSelection,
    role: BotRole,
    instructions: Option<String>,
) -> Result<BotProfile, StoreError> {
    create_bot_with_id_chosen_by(
        host,
        bot_id,
        name,
        purpose,
        face,
        model_selection,
        role,
        instructions,
        ModelChooser::Person,
        None,
    )
}

/// [create_bot] for a member bot a person creates with a chosen runtime mode (#4407): its thread
/// starts with that mode (absent = the host default), so no other mode is ever live for it.
pub(crate) fn create_member_bot_with_runtime_mode(
    host: &Host,
    name: String,
    purpose: String,
    face: BotFace,
    model_selection: ModelSelection,
    runtime_mode: Option<goat2_contracts::RuntimeMode>,
) -> Result<BotProfile, StoreError> {
    create_bot_with_id_chosen_by(
        host,
        BotId::new(new_id("bot")),
        name,
        purpose,
        face,
        model_selection,
        BotRole::Member,
        None,
        ModelChooser::Person,
        runtime_mode,
    )
}

#[allow(clippy::too_many_arguments)]
fn create_bot_with_id_chosen_by(
    host: &Host,
    bot_id: BotId,
    name: String,
    purpose: String,
    face: BotFace,
    model_selection: ModelSelection,
    role: BotRole,
    instructions: Option<String>,
    chosen_by: ModelChooser,
    runtime_mode: Option<goat2_contracts::RuntimeMode>,
) -> Result<BotProfile, StoreError> {
    if role != BotRole::Main
        && let Some(existing) = host.bot(&bot_id)
    {
        return Ok(existing);
    }
    // The main bot's id is fixed: never write over a profile with it (a Pool join's archive).
    if role == BotRole::Main && (host.bot(&bot_id).is_some() || bot_path(host, &bot_id).exists()) {
        let taken = std::io::Error::new(std::io::ErrorKind::AlreadyExists, "main bot id taken");
        return Err(taken.into());
    }
    let existing_card = host
        .store()
        .cards()
        .into_iter()
        .find(|c| c.bot_id.as_ref() == Some(&bot_id));
    let card = if let Some(card) = existing_card {
        card
    } else {
        create_thread(
            host,
            None,
            NewThread {
                project_id: None,
                kind: ThreadKind::Bot,
                title: name.clone(),
                bot_id: Some(bot_id.clone()),
                parent: None,
                launched_by: None,
                side_chat_of: None,
                // A bot thread has no parent: the mode chosen for the bot, else the owner's default
                // (full-access, docs/DECISIONS.md). It runs with it from its first event.
                engine: engine_config(
                    &model_selection,
                    start_runtime_mode(runtime_mode.clone(), None),
                    host.options().default_cwd.clone(),
                ),
                bot_work_kind: None,
            },
        )?
    };
    let face = face_for(&role, face);
    let _write = WRITES.lock().expect("bot writes");
    let profile = BotProfile {
        default_work_machine_id: None,
        fast_routing: None,
        cache_policy: None,
        runtime_mode,
        tools: None,
        connectors: None,
        bot_id,
        name,
        purpose,
        face,
        role,
        session_thread_id: card.id,
        default_model_selection: model_selection.without_persistence(),
        instructions,
        archived_at: None,
        exclude_shared_memory: false,
        capabilities: None,
        trust_origin: Default::default(),
        approved_fallbacks: Vec::new(),
        final_confirm: false,
        chat_tabs: Vec::new(),
    };
    save_bot_record(
        host,
        &BotRecord {
            profile: profile.clone(),
            pending_deferred_switch: None,
            model_chosen_by: Some(chosen_by),
        },
    )?;
    host.inner
        .bot
        .lock_bots()
        .expect("bots")
        .push(profile.clone());
    let _ = host
        .inner
        .cards_tx
        .send(CardUpdate::BotChanged(Arc::new(profile.clone())));
    Ok(profile)
}

/// Register an already durably installed Hub profile. A partial installation can be
/// resumed after startup loaded some of its records. Never replace a local profile.
pub fn register_hub_profiles(host: &Host, profiles: &[BotProfile]) -> Result<(), String> {
    let _write = WRITES.lock().map_err(|_| "bot write lock")?;
    let mut bots = host
        .inner
        .bot
        .lock_bots()
        .map_err(|_| "bot registry lock")?;
    for profile in profiles {
        if !is_safe_bot_id(&profile.bot_id)
            || read_bot_record(&bot_path(host, &profile.bot_id))
                .ok()
                .is_none_or(|r| r.profile != *profile)
            || bots
                .iter()
                .any(|b| b.bot_id == profile.bot_id && b != profile)
        {
            return Err("Hub profile conflict".into());
        }
        for thread in std::iter::once(&profile.session_thread_id)
            .chain(profile.chat_tabs.iter().map(|t| &t.thread_id))
        {
            if host.store().card(thread).is_none_or(|c| {
                c.kind != ThreadKind::Bot || c.bot_id.as_ref() != Some(&profile.bot_id)
            }) {
                return Err("missing Hub conversation".into());
            }
        }
    }
    for profile in profiles {
        if !bots.iter().any(|b| b.bot_id == profile.bot_id) {
            bots.push(profile.clone());
            let _ = host
                .inner
                .cards_tx
                .send(CardUpdate::BotChanged(Arc::new(profile.clone())));
        }
    }
    Ok(())
}

/// Replace a bot's profile (fields not given stay). Saved, then broadcast as `bot_changed`.
pub fn update_bot(
    host: &Host,
    bot_id: &BotId,
    change: impl FnOnce(&mut BotProfile),
) -> Result<Option<BotProfile>, StoreError> {
    update_bot_selecting(host, bot_id, false, change)
}

/// [update_bot]; `model_selected` = a person chose the default model in this change, so it
/// counts as theirs even when it equals the current (host-picked) one.
pub(crate) fn update_bot_selecting(
    host: &Host,
    bot_id: &BotId,
    model_selected: bool,
    change: impl FnOnce(&mut BotProfile),
) -> Result<Option<BotProfile>, StoreError> {
    update_bot_record_if(
        host,
        bot_id,
        |b| {
            change(b);
            true
        },
        Writer::Person { model_selected },
    )
}

/// [update_bot] when `change` returns true on the current profile (decided under the write
/// lock); false leaves the profile as it is (returned unchanged). A changed default model counts
/// as picked by a person.
pub fn update_bot_if(
    host: &Host,
    bot_id: &BotId,
    change: impl FnOnce(&mut BotProfile) -> bool,
) -> Result<Option<BotProfile>, StoreError> {
    update_bot_record_if(
        host,
        bot_id,
        change,
        Writer::Person {
            model_selected: false,
        },
    )
}

/// Write a catalog reconciliation: the default model becomes `next` while the profile still
/// holds `old`. A host-picked default stays host-picked (as `next`); a person's stays theirs.
pub(crate) fn update_bot_default_from_catalog(
    host: &Host,
    bot_id: &BotId,
    old: &ModelSelection,
    next: &ModelSelection,
) -> Result<Option<BotProfile>, StoreError> {
    update_bot_record_if(
        host,
        bot_id,
        |b| {
            if b.default_model_selection != *old {
                return false;
            }
            b.default_model_selection = next.clone();
            true
        },
        Writer::Catalog { next },
    )
}

/// Who writes a profile change, deciding the default model's provenance.
#[derive(Clone, Copy)]
enum Writer<'a> {
    /// A person (or a path acting on a person's command). A changed default model, or one the
    /// person chose in this change (`model_selected`), becomes theirs; a changed default on
    /// another provider than a pending deferred switch replaces that switch.
    Person { model_selected: bool },
    /// A catalog reconciliation moving the default to `next`: a host pick stays a host pick.
    Catalog { next: &'a ModelSelection },
}

/// [update_bot_if] with `writer` deciding the provenance and pending switch.
fn update_bot_record_if(
    host: &Host,
    bot_id: &BotId,
    change: impl FnOnce(&mut BotProfile) -> bool,
    writer: Writer<'_>,
) -> Result<Option<BotProfile>, StoreError> {
    let _write = WRITES.lock().expect("bot writes");
    let Some(mut profile) = host.bot(bot_id) else {
        return Ok(None);
    };
    let old_selection = profile.default_model_selection.clone();
    if !change(&mut profile) {
        return Ok(Some(profile));
    }
    profile.face = face_for(&profile.role, profile.face.clone());
    let stored = read_bot_record(&bot_path(host, bot_id)).ok();
    let mut pending_deferred_switch = stored
        .as_ref()
        .and_then(|r| r.pending_deferred_switch.clone());
    let mut model_chosen_by = stored.and_then(|r| r.model_chosen_by);
    // A deferred switch belongs to this thread. Only its ordinary options are defaults.
    let requested = profile.default_model_selection;
    profile.default_model_selection = requested.without_persistence();
    let changed = profile.default_model_selection != old_selection;
    model_chosen_by = match writer {
        Writer::Person { model_selected } if changed || model_selected => {
            Some(ModelChooser::Person)
        }
        Writer::Catalog { next } if changed => match model_chosen_by {
            Some(ModelChooser::Host { .. }) => Some(ModelChooser::Host {
                selection: next.clone(),
            }),
            other => other,
        },
        _ => model_chosen_by,
    };
    if let Some(pending) = pending_deferred_switch.as_ref()
        && changed
    {
        if pending.instance_id == profile.default_model_selection.instance_id {
            pending_deferred_switch = Some(requested);
        } else if matches!(writer, Writer::Person { .. }) {
            // The person picked another provider since: the old pending switch is superseded.
            pending_deferred_switch = None;
        }
    }
    save_bot_record(
        host,
        &BotRecord {
            profile: profile.clone(),
            pending_deferred_switch,
            model_chosen_by,
        },
    )?;
    {
        let mut bots = host.inner.bot.lock_bots().expect("bots");
        if let Some(slot) = bots.iter_mut().find(|b| &b.bot_id == bot_id) {
            *slot = profile.clone();
        }
    }
    let _ = host
        .inner
        .cards_tx
        .send(CardUpdate::BotChanged(Arc::new(profile.clone())));
    Ok(Some(profile))
}

/// Permanently remove an archived member bot's profile file, data directory, and in-memory
/// entry under the profile write lock, then broadcast `bot_removed`.
pub fn delete_bot(host: &Host, bot_id: &BotId) -> Result<Option<BotProfile>, StoreError> {
    if !is_safe_bot_id(bot_id) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid bot identifier",
        )
        .into());
    }
    let _write = WRITES.lock().expect("bot writes");
    let Some(profile) = host.bot(bot_id) else {
        return Ok(None);
    };
    if profile.role == BotRole::Main {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "the main bot cannot be deleted",
        )
        .into());
    }
    if profile.archived_at.is_none() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "archive the bot before deleting it",
        )
        .into());
    }
    let dir = bots_dir(host);
    let profile_path = dir.join(format!("{}.json", bot_id.as_str()));
    match std::fs::remove_file(&profile_path) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err.into()),
    }
    let folder = bot_dir(&host.options().data_dir, bot_id);
    match std::fs::remove_dir_all(&folder) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err.into()),
    }
    {
        let mut bots = host.inner.bot.lock_bots().expect("bots");
        bots.retain(|b| &b.bot_id != bot_id);
    }
    let _ = host.inner.cards_tx.send(CardUpdate::BotRemoved {
        bot_id: bot_id.clone(),
    });
    Ok(Some(profile))
}

/// The bot whose chat this is: its session thread or one of its chat tabs (#4246). For a chat
/// tab the profile is the bot as seen from that chat: `session_thread_id` names the tab, so the
/// brief, memory ceiling, notes and recent conversation follow the chat the person is in. Use
/// [primary_bot_of_thread] where only the bot's own session thread counts, and never save or
/// broadcast the returned profile (read the stored one with `host.bot`).
pub fn bot_of_thread(host: &Host, thread: &goat2_contracts::ThreadId) -> Option<BotProfile> {
    host.inner
        .bot
        .lock_bots()
        .expect("bots")
        .iter()
        .find(|b| b.owns_chat(thread))
        .map(|b| {
            let mut view = b.clone();
            view.session_thread_id = thread.clone();
            view
        })
}

/// The bot whose own session thread (its first tab) this is; None for a chat tab.
#[cfg(any(test, feature = "test-support"))]
pub fn test_primary_bot_of_thread(
    host: &Host,
    thread: &goat2_contracts::ThreadId,
) -> Option<BotProfile> {
    primary_bot_of_thread(host, thread)
}

pub(crate) fn primary_bot_of_thread(
    host: &Host,
    thread: &goat2_contracts::ThreadId,
) -> Option<BotProfile> {
    host.inner
        .bot
        .lock_bots()
        .expect("bots")
        .iter()
        .find(|b| &b.session_thread_id == thread)
        .cloned()
}

/// Whether `thread` is one of a bot's chats, its session thread or a chat tab (memory only,
/// nothing cloned: called for every append in Host::publish).
pub fn is_bot_thread(host: &Host, thread: &goat2_contracts::ThreadId) -> bool {
    host.inner
        .bot
        .lock_bots()
        .expect("bots")
        .iter()
        .any(|b| b.owns_chat(thread))
}

/// Initial model selection for the main bot GOAT on first start:
/// 1. First enabled `Ready` provider with models in the live provider catalog (default or first model).
/// 2. Else first enabled non-disabled provider with models in the live catalog.
/// 3. Fall back to `codex` / `DEFAULT_CODEX_MODEL` only when no catalog is loaded yet or no
///    enabled provider has models (`models::reconcile` moves an unstarted fallback bot once the
///    catalog arrives).
pub fn initial_main_bot_selection(host: &Host) -> ModelSelection {
    if let Some(list) = host.inner.providers.current()
        && let Some(selection) = super::models::best_provider_selection(&list)
    {
        return selection;
    }
    boot_fallback_selection()
}

/// Load `bots/*.json`, reconcile each bot's persisted provider/model and deferred-switch state
/// against its active thread card, and create the main bot GOAT on first start.
pub(crate) fn load_bots(host: &Host) -> Result<(), StoreError> {
    let dir = bots_dir(host);
    super::pool::remember_role_from_env(host);
    let mut bots = Vec::new();
    // Profiles that exist but cannot be read or parsed: never replaced (a damaged main bot's
    // profile would otherwise be overwritten by a new main bot, losing its thread).
    let mut unreadable: Vec<std::path::PathBuf> = Vec::new();
    let has_main = {
        let _write = WRITES.lock().expect("bot writes");
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_none_or(|e| e != "json") {
                    continue;
                }
                let mut record = match read_bot_record(&path) {
                    Ok(record) => record,
                    Err(err) => {
                        tracing::error!(path = %path.display(), %err, "a bot profile cannot be read; it is left as it is");
                        unreadable.push(path);
                        continue;
                    }
                };
                let mut dirty = false;
                let face = face_for(&record.profile.role, record.profile.face.clone());
                if face != record.profile.face {
                    record.profile.face = face;
                    dirty = true;
                }
                if let Some(card) = host.inner.store.card(&record.profile.session_thread_id) {
                    let active = thread_selection(&card).without_persistence();
                    if let Some(pending) = record.pending_deferred_switch.clone() {
                        let same_provider = card.engine.provider_instance_id == pending.instance_id;
                        if same_provider {
                            // Either the deferred switch already landed on the thread or targets
                            // the thread's current provider: clear pending state and match thread.
                            // A pending switch only names the thread's provider once it landed
                            // (the switch writes provider and model together); a different model
                            // there was written to the thread after it (the thread is written
                            // before the profile), so the thread holds the newer choice.
                            record.pending_deferred_switch = None;
                            if record.profile.default_model_selection != active {
                                record.profile.default_model_selection = active;
                            }
                            dirty = true;
                        } else {
                            // Cross-provider deferred switch still pending: keep it and align the
                            // profile to it, so startup reconciliation / the thread actor applies
                            // it cleanly. A target provider turned off or removed before the
                            // restart does not drop it (no silent downgrade, PRD v3 invariant 1):
                            // the person's selection stays the default and the switch is
                            // finished once the provider is back.
                            if !target_enabled(host, &pending) {
                                tracing::warn!(
                                    bot = %record.profile.bot_id,
                                    thread = %record.profile.session_thread_id,
                                    pending_instance = %pending.instance_id,
                                    pending_model = %pending.model,
                                    thread_instance = %active.instance_id,
                                    "bot default kept: its deferred provider switch waits for provider {} to be available",
                                    pending.instance_id
                                );
                            }
                            let default = pending.without_persistence();
                            if record.profile.default_model_selection != default {
                                record.profile.default_model_selection = default;
                                dirty = true;
                            }
                        }
                    } else if record.profile.default_model_selection != active {
                        // No deferred switch is pending, yet the persisted profile disagrees with
                        // the active thread card: reconcile the profile to the thread's real state.
                        tracing::warn!(
                            bot = %record.profile.bot_id,
                            thread = %record.profile.session_thread_id,
                            profile_instance = %record.profile.default_model_selection.instance_id,
                            profile_model = %record.profile.default_model_selection.model,
                            thread_instance = %active.instance_id,
                            thread_model = %active.model,
                            "reconciling bot profile selection with active thread state"
                        );
                        record.profile.default_model_selection = active;
                        dirty = true;
                    }
                }
                if dirty && let Err(err) = save_bot_record(host, &record) {
                    tracing::warn!(bot = %record.profile.bot_id, %err, "reconciled bot profile not rewritten");
                }
                bots.push(record.profile);
            }
        }
        bots.sort_by(|a, b| {
            (a.role != BotRole::Main, &a.name).cmp(&(b.role != BotRole::Main, &b.name))
        });
        let has_main = bots.iter().any(|b| b.role == BotRole::Main);
        *host.inner.bot.lock_bots().expect("bots") = bots;
        has_main
    };
    if !has_main && !unreadable.is_empty() {
        // It may be the main bot's own profile: creating a main bot now would overwrite it.
        tracing::error!(
            unreadable = unreadable.len(),
            "no readable main bot profile, but some profiles cannot be read: no main bot is created until they are fixed"
        );
    } else if !has_main && let Some(why) = super::pool::blocks_local_main(host) {
        tracing::warn!(why, "no main bot is created on this machine");
    } else if !has_main {
        create_initial_main(host)?;
    }
    Ok(())
}

/// Retry a skipped first start only after the control record proves this
/// machine is still an unclaimed founder. Keep damaged or archived data intact.
pub fn retry_initial_main(host: &Host) -> Result<(), String> {
    if let Some(reason) = super::pool::blocks_local_main(host) {
        return Err(reason.into());
    }
    match std::fs::read_dir(bots_dir(host)) {
        Ok(entries) => {
            for entry in entries {
                let path = entry.map_err(|e| e.to_string())?.path();
                if path.extension().is_some_and(|ext| ext == "json") {
                    let record = read_bot_record(&path)?;
                    if record.profile.role == BotRole::Main {
                        return Err("main profile already exists".into());
                    }
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => return Err(e.to_string()),
    }
    create_initial_main(host).map_err(|e| e.to_string())
}

fn create_initial_main(host: &Host) -> Result<(), StoreError> {
    let initial = initial_main_bot_selection(host);
    create_bot_chosen_by(
        host,
        "GOAT".to_owned(),
        "Your main bot".to_owned(),
        BotFace {
            shape: "goat".to_owned(),
            color: "#0169CC".to_owned(),
            goat: false,
            image_url: None,
            image_crop: None,
        },
        initial.clone(),
        BotRole::Main,
        ModelChooser::Host { selection: initial },
    )
    .map(drop)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::time::{Duration, Instant};

    use goat2_contracts::{ClientFrame, ProviderProbeResult, ServerProviderModel};

    use super::*;
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::EngineFactory;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;

    fn probe_ready(slug: &str) -> ProviderProbeResult {
        let models: Vec<ServerProviderModel> = serde_json::from_value(serde_json::json!([{
            "slug": slug,
            "name": slug.to_uppercase(),
            "isCustom": false,
            "isDefault": true,
            "capabilities": null,
        }]))
        .unwrap();
        serde_json::from_value(serde_json::json!({
            "installed": true,
            "version": "1.0",
            "status": "ready",
            "auth": { "status": "authenticated" },
            "models": models,
            "checkedAt": "2026-12-02T00:00:00Z",
        }))
        .unwrap()
    }

    async fn open_host(dir: &std::path::Path, engines: Vec<(&str, FakeEngine)>) -> Host {
        let (store, report) = LaneAStore::open(dir).unwrap();
        let stall = StallRecorder::open(dir).unwrap();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            ..HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into())
        };
        let factories: BTreeMap<String, Arc<dyn EngineFactory>> = engines
            .into_iter()
            .map(|(k, e)| (k.to_owned(), Arc::new(e) as Arc<dyn EngineFactory>))
            .collect();
        let settled: Vec<ThreadId> = report
            .settled
            .iter()
            .map(|s| ThreadId::new(s.thread_id.clone()))
            .collect();
        let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&settled).await.unwrap();
        host
    }

    async fn eventually(what: &str, f: impl Fn() -> bool) {
        let start = Instant::now();
        while !f() {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "timed out waiting for: {what}"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[test]
    fn bot_record_json_is_backward_compatible_with_plain_bot_profile() {
        let profile = BotProfile {
            default_work_machine_id: None,
            fast_routing: None,
            cache_policy: None,
            runtime_mode: None,
            tools: None,
            connectors: None,
            bot_id: BotId::new("goat"),
            name: "GOAT".into(),
            purpose: "Main".into(),
            face: BotFace {
                shape: "goat".into(),
                color: "#0169CC".into(),
                goat: false,
                image_url: None,
                image_crop: None,
            },
            role: BotRole::Main,
            session_thread_id: ThreadId::new("t-main"),
            default_model_selection: ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-6.1-terra".into(),
                options: None,
            },
            instructions: Some("Keep replies concise.".into()),
            archived_at: None,
            exclude_shared_memory: false,
            capabilities: None,
            trust_origin: Default::default(),
            approved_fallbacks: Vec::new(),
            final_confirm: false,
            chat_tabs: Vec::new(),
        };

        // Plain BotProfile JSON deserializes as BotRecord with no pending switch.
        let plain_json = serde_json::to_vec(&profile).unwrap();
        let decoded: BotRecord = serde_json::from_slice(&plain_json).unwrap();
        assert_eq!(decoded.profile, profile);
        assert_eq!(decoded.pending_deferred_switch, None);

        // BotRecord without pending_deferred_switch omits the extra key on disk.
        let record_without_pending = serde_json::to_value(&decoded).unwrap();
        assert!(
            record_without_pending
                .get("pendingDeferredSwitch")
                .is_none()
        );

        // BotRecord with pending_deferred_switch round-trips and still parses as BotProfile.
        let pending = ModelSelection {
            instance_id: ProviderInstanceId::new("claudeAgent"),
            model: "claude-sonnet-4-6".into(),
            options: None,
        };
        let with_pending = BotRecord {
            profile: profile.clone(),
            pending_deferred_switch: Some(pending.clone()),
            model_chosen_by: None,
        };
        let bytes = serde_json::to_vec_pretty(&with_pending).unwrap();
        let round_tripped: BotRecord = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(round_tripped.profile, profile);
        assert_eq!(round_tripped.pending_deferred_switch, Some(pending));
        let as_profile: BotProfile = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(as_profile, profile);
    }

    #[tokio::test]
    async fn startup_load_bots_reconciles_mismatched_profile_to_active_thread_state() {
        let dir = tempfile::tempdir().unwrap();
        let codex = FakeEngine::new(FakeScript::default());
        codex.set_probe(Ok(probe_ready("gpt-6.1-terra")));
        let claude = FakeEngine::new(FakeScript::default());
        claude.set_probe(Ok(probe_ready("claude-sonnet-4-6")));

        let host1 = open_host(
            dir.path(),
            vec![("codex", codex.clone()), ("claudeAgent", claude.clone())],
        )
        .await;
        let main = host1
            .bots_snapshot()
            .into_iter()
            .find(|b| b.role == BotRole::Main)
            .unwrap();
        let tid = main.session_thread_id.clone();
        let expected_active = thread_selection(&host1.store().card(&tid).unwrap());
        host1.shutdown().await;
        drop(host1);

        // Corrupt bots/goat.json to point at a mismatched provider/model with no pending switch.
        let path = dir.path().join("bots/goat.json");
        let mut stale_profile: BotProfile =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        stale_profile.default_model_selection = ModelSelection {
            instance_id: ProviderInstanceId::new("claudeAgent"),
            model: "claude-sonnet-4-6".into(),
            options: None,
        };
        std::fs::write(&path, serde_json::to_vec_pretty(&stale_profile).unwrap()).unwrap();

        // Restart: load_bots reconciles profile back to the active thread's real provider/model.
        let host2 = open_host(dir.path(), vec![("codex", codex), ("claudeAgent", claude)]).await;
        let reloaded = host2
            .bots_snapshot()
            .into_iter()
            .find(|b| b.role == BotRole::Main)
            .unwrap();
        assert_eq!(reloaded.default_model_selection, expected_active);
        let persisted = read_bot_record(&path).unwrap();
        assert_eq!(persisted.profile.default_model_selection, expected_active);
        assert_eq!(persisted.pending_deferred_switch, None);
        assert_eq!(
            thread_selection(&host2.store().card(&tid).unwrap()),
            expected_active
        );
        host2.shutdown().await;
    }

    #[tokio::test]
    async fn mid_turn_restart_with_pending_deferred_switch_applies_before_queued_followup() {
        let dir = tempfile::tempdir().unwrap();
        let codex1 = FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        });
        codex1.set_probe(Ok(probe_ready("gpt-6.1-terra")));
        let claude1 = FakeEngine::new(FakeScript::default());
        claude1.set_probe(Ok(probe_ready("claude-sonnet-4-6")));

        let host1 = open_host(
            dir.path(),
            vec![("codex", codex1.clone()), ("claudeAgent", claude1.clone())],
        )
        .await;
        host1
            .command(ClientFrame::RefreshProviders {
                cwd: None,
                req_id: "r".into(),
                client_request_id: "rp-1".into(),
                instance_id: None,
                refresh_models: None,
                machine: None,
            })
            .await
            .unwrap();
        let main = host1
            .bots_snapshot()
            .into_iter()
            .find(|b| b.role == BotRole::Main)
            .unwrap();
        let tid = main.session_thread_id.clone();

        // Start a turn on codex and leave it active.
        host1
            .command(ClientFrame::SendInput {
                machine: None,
                context_records: None,
                req_id: "r".into(),
                client_request_id: "in-1".into(),
                thread_id: tid.clone(),
                text: "in-flight codex turn".into(),
                mode: goat2_contracts::InputMode::Followup,
                attachments: None,
                workspace_strategy: None,
                expected_pool_owner: None,
                model_override: None,
                quoted_message: None,
            })
            .await
            .unwrap();
        eventually("codex turn active", || codex1.active_turn(&tid).is_some()).await;

        // Request a cross-provider bot switch while busy -> deferred and persisted on disk.
        let target = ModelSelection {
            instance_id: ProviderInstanceId::new("claudeAgent"),
            model: "claude-sonnet-4-6".into(),
            options: None,
        };
        host1
            .command(ClientFrame::UpdateBot {
                default_work_machine_id: None,
                fast_routing: None,
                cache_policy: None,
                runtime_mode: None,
                final_confirm: None,
                machine: None,
                tools: None,
                connectors: None,
                req_id: "r".into(),
                client_request_id: "ub-defer".into(),
                bot_id: main.bot_id.clone(),
                name: None,
                purpose: None,
                face: None,
                default_model_selection: Some(target.clone()),
                instructions: None,
                exclude_shared_memory: None,
                capabilities: None,
                approved_fallbacks: None,
                expected_pool_owner: None,
            })
            .await
            .unwrap();
        let path = dir.path().join("bots/goat.json");
        let persisted_before = read_bot_record(&path).unwrap();
        assert_eq!(
            persisted_before.pending_deferred_switch,
            Some(target.clone())
        );
        assert_eq!(
            host1
                .store()
                .card(&tid)
                .unwrap()
                .engine
                .provider_instance_id
                .as_str(),
            "codex"
        );

        // Queue a follow-up message behind the finishing turn before the restart.
        host1
            .command(ClientFrame::SendInput {
                machine: None,
                context_records: None,
                req_id: "r".into(),
                client_request_id: "in-2".into(),
                thread_id: tid.clone(),
                text: "must run on claude after restart".into(),
                mode: goat2_contracts::InputMode::Steer,
                attachments: None,
                workspace_strategy: None,
                expected_pool_owner: None,
                model_override: None,
                quoted_message: None,
            })
            .await
            .unwrap();

        // Simulate abrupt mid-turn host stop/restart (shut down host while turn is active, then
        // reopen the store and host with fresh engines).
        host1.shutdown().await;
        drop(host1);

        let codex2 = FakeEngine::new(FakeScript::default());
        codex2.set_probe(Ok(probe_ready("gpt-6.1-terra")));
        let claude2 = FakeEngine::new(FakeScript::default());
        claude2.set_probe(Ok(probe_ready("claude-sonnet-4-6")));
        let host2 = open_host(
            dir.path(),
            vec![("codex", codex2.clone()), ("claudeAgent", claude2.clone())],
        )
        .await;

        // Deferred switch must apply BEFORE the queued follow-up starts, so claude2 handles it and
        // codex2 never runs a turn.
        eventually("queued follow-up ran on claude after restart", || {
            !claude2.turn_texts(&tid).is_empty()
                && host2.store().card(&tid).unwrap().status == goat2_contracts::ThreadStatus::Idle
        })
        .await;
        assert!(
            codex2.turn_texts(&tid).is_empty(),
            "queued follow-up must not start on stale codex provider after restart"
        );
        assert_eq!(thread_selection(&host2.store().card(&tid).unwrap()), target);
        let persisted_after = read_bot_record(&path).unwrap();
        assert_eq!(persisted_after.profile.default_model_selection, target);
        assert_eq!(persisted_after.pending_deferred_switch, None);
        host2.shutdown().await;
    }

    #[tokio::test]
    async fn mid_turn_restart_keeps_pending_deferred_switch_for_disabled_provider_until_it_is_back()
    {
        let dir = tempfile::tempdir().unwrap();
        let codex1 = FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        });
        codex1.set_probe(Ok(probe_ready("gpt-6.1-terra")));
        let claude1 = FakeEngine::new(FakeScript::default());
        claude1.set_probe(Ok(probe_ready("claude-sonnet-4-6")));

        let host1 = open_host(
            dir.path(),
            vec![("codex", codex1.clone()), ("claudeAgent", claude1.clone())],
        )
        .await;
        host1
            .command(ClientFrame::RefreshProviders {
                cwd: None,
                req_id: "r".into(),
                client_request_id: "rp-dis".into(),
                instance_id: None,
                refresh_models: None,
                machine: None,
            })
            .await
            .unwrap();
        let main = host1
            .bots_snapshot()
            .into_iter()
            .find(|b| b.role == BotRole::Main)
            .unwrap();
        let tid = main.session_thread_id.clone();

        host1
            .command(ClientFrame::SendInput {
                machine: None,
                context_records: None,
                req_id: "r".into(),
                client_request_id: "dis-in-1".into(),
                thread_id: tid.clone(),
                text: "running on codex".into(),
                mode: goat2_contracts::InputMode::Followup,
                attachments: None,
                workspace_strategy: None,
                expected_pool_owner: None,
                model_override: None,
                quoted_message: None,
            })
            .await
            .unwrap();
        eventually("codex active", || codex1.active_turn(&tid).is_some()).await;

        host1
            .command(ClientFrame::UpdateBot {
                default_work_machine_id: None,
                fast_routing: None,
                cache_policy: None,
                runtime_mode: None,
                final_confirm: None,
                machine: None,
                tools: None,
                connectors: None,
                req_id: "r".into(),
                client_request_id: "ub-defer-dis".into(),
                bot_id: main.bot_id.clone(),
                name: None,
                purpose: None,
                face: None,
                default_model_selection: Some(ModelSelection {
                    instance_id: ProviderInstanceId::new("claudeAgent"),
                    model: "claude-sonnet-4-6".into(),
                    options: None,
                }),
                instructions: None,
                exclude_shared_memory: None,
                capabilities: None,
                approved_fallbacks: None,
                expected_pool_owner: None,
            })
            .await
            .unwrap();
        let path = dir.path().join("bots/goat.json");
        assert!(
            read_bot_record(&path)
                .unwrap()
                .pending_deferred_switch
                .is_some()
        );
        host1.shutdown().await;
        drop(host1);

        // Disable claudeAgent before restarting the host.
        std::fs::write(
            dir.path().join("provider-instances.json"),
            serde_json::to_vec_pretty(&serde_json::json!([
                { "instanceId": "codex", "driver": "codex", "enabled": true },
                { "instanceId": "claudeAgent", "driver": "claudeAgent", "enabled": false }
            ]))
            .unwrap(),
        )
        .unwrap();

        let codex2 = FakeEngine::new(FakeScript::default());
        codex2.set_probe(Ok(probe_ready("gpt-6.1-terra")));
        let claude2 = FakeEngine::new(FakeScript::default());
        claude2.set_probe(Ok(probe_ready("claude-sonnet-4-6")));
        let host2 = open_host(
            dir.path(),
            vec![("codex", codex2.clone()), ("claudeAgent", claude2.clone())],
        )
        .await;
        let chosen = ModelSelection {
            instance_id: ProviderInstanceId::new("claudeAgent"),
            model: "claude-sonnet-4-6".into(),
            options: None,
        };
        // The thread keeps running Codex (its turns finish there, which is where the thread's
        // actor tries the switch and drops it for the turned-off provider) ...
        eventually("settled turn and queued work done on codex", || {
            host2.store().card(&tid).unwrap().status == goat2_contracts::ThreadStatus::Idle
        })
        .await;
        host2
            .command(ClientFrame::SendInput {
                machine: None,
                context_records: None,
                req_id: "r".into(),
                client_request_id: "dis-in-2".into(),
                thread_id: tid.clone(),
                text: "still on codex".into(),
                mode: goat2_contracts::InputMode::Followup,
                attachments: None,
                workspace_strategy: None,
                expected_pool_owner: None,
                model_override: None,
                quoted_message: None,
            })
            .await
            .unwrap();
        eventually("turn ran on codex", || {
            codex2
                .turn_texts(&tid)
                .iter()
                .any(|t| t.contains("still on codex"))
                && host2.store().card(&tid).unwrap().status == goat2_contracts::ThreadStatus::Idle
        })
        .await;
        assert_eq!(
            host2
                .store()
                .card(&tid)
                .unwrap()
                .engine
                .provider_instance_id
                .as_str(),
            "codex"
        );
        // ... while the person's Claude pick stays the default and its switch stays pending.
        let bot_after = host2
            .bots_snapshot()
            .into_iter()
            .find(|b| b.role == BotRole::Main)
            .unwrap();
        assert_eq!(bot_after.default_model_selection, chosen);
        let persisted = read_bot_record(&path).unwrap();
        assert_eq!(persisted.profile.default_model_selection, chosen);
        assert_eq!(persisted.pending_deferred_switch, Some(chosen.clone()));

        // Turned back on: the catalog pass finishes the switch.
        host2
            .command(
                serde_json::from_value::<ClientFrame>(serde_json::json!({
                    "type": "set_provider_instance", "reqId": "r", "clientRequestId": "re-enable",
                    "instanceId": "claudeAgent", "driver": "claudeAgent", "enabled": true
                }))
                .unwrap(),
            )
            .await
            .unwrap();
        host2
            .command(ClientFrame::RefreshProviders {
                cwd: None,
                req_id: "r".into(),
                client_request_id: "rp-re-enable".into(),
                instance_id: None,
                refresh_models: None,
                machine: None,
            })
            .await
            .unwrap();
        eventually("switch finished on claude", || {
            thread_selection(&host2.store().card(&tid).unwrap()) == chosen
                && read_bot_record(&path)
                    .unwrap()
                    .pending_deferred_switch
                    .is_none()
        })
        .await;
        assert_eq!(
            host2
                .bots_snapshot()
                .into_iter()
                .find(|b| b.role == BotRole::Main)
                .unwrap()
                .default_model_selection,
            chosen
        );
        host2.shutdown().await;
    }
}
