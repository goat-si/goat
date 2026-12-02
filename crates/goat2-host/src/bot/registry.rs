//! Bot registry: one `bots/<botId>.json` per bot (`BotProfile`), loaded at start; the main bot
//! GOAT is created on first start (decision 2026-11-28).
//!
//! Lifted from GOAT v1 (goat origin/dev 916b5ccc1b2) `channels/ChannelBotProfiles.ts` (profile
//! fields, update keeps unspecified fields) and `ChannelBotHome.ts` (one main bot). Moved here
//! unchanged from `core/commands.rs` (lane E agreed the boundary).

use std::sync::Arc;

use goat2_contracts::{
    BotFace, BotId, BotProfile, BotRole, ModelSelection, ProviderInstanceId, ThreadKind,
};

use crate::api::CardUpdate;
use crate::core::Host;
use crate::core::commands::{
    DEFAULT_CODEX_MODEL, NewThread, create_thread, engine_config, start_runtime_mode,
};
use crate::store::StoreError;
use crate::util::new_id;

/// The bot folder (`<dataDir>/bots/<botId>/`: notes, session record).
pub fn bot_dir(data_dir: &std::path::Path, bot_id: &BotId) -> std::path::PathBuf {
    data_dir.join("bots").join(bot_id.as_str())
}

fn bots_dir(host: &Host) -> std::path::PathBuf {
    host.options().data_dir.join("bots")
}

/// `BotFace.goat` is read but never used (owner decision, PRD Part 6 appearance,
/// goat2-design 2fd48f1): the main bot shows GOAT 1's face chosen by its role, member bots show
/// their shape and colour, so the host always stores the flag false (on create, update and load;
/// old data still loads).
pub fn face_for(_role: &BotRole, mut face: BotFace) -> BotFace {
    face.goat = false;
    face
}

/// v1 BOT_INSTRUCTIONS_MAX_BYTES: the bot store refuses instructions over 16384 UTF-8 bytes
/// before writing (contracts check the 16384-character limit; JSON Schema cannot count bytes).
pub fn instructions_fit(text: Option<&str>) -> bool {
    text.is_none_or(|t| t.len() <= goat2_contracts::limits::BOT_INSTRUCTIONS_MAX_BYTES)
}

/// One profile change at a time per process (read, change, save and broadcast together), so
/// update_bot, change_thread and the catalog reconcile never write over each other.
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

pub(crate) fn save_bot(host: &Host, profile: &BotProfile) -> Result<(), StoreError> {
    if !is_safe_bot_id(&profile.bot_id) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid bot identifier",
        )
        .into());
    }
    let dir = bots_dir(host);
    std::fs::create_dir_all(&dir)?;
    let tmp = dir.join(format!("{}.{}.json.tmp", profile.bot_id, new_id("w")));
    std::fs::write(
        &tmp,
        serde_json::to_vec_pretty(profile).map_err(std::io::Error::other)?,
    )?;
    std::fs::rename(tmp, dir.join(format!("{}.json", profile.bot_id)))?;
    Ok(())
}

pub(crate) fn create_bot(
    host: &Host,
    name: String,
    purpose: String,
    face: BotFace,
    model_selection: ModelSelection,
    role: BotRole,
) -> Result<BotProfile, StoreError> {
    let bot_id = if role == BotRole::Main {
        BotId::new("goat")
    } else {
        BotId::new(new_id("bot"))
    };
    let card = create_thread(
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
            // A bot thread has no parent: the owner's default (full-access, docs/DECISIONS.md).
            engine: engine_config(
                &model_selection,
                start_runtime_mode(None, None),
                host.options().default_cwd.clone(),
            ),
        },
    )?;
    let face = face_for(&role, face);
    let _write = WRITES.lock().expect("bot writes");
    let profile = BotProfile {
        bot_id,
        name,
        purpose,
        face,
        role,
        session_thread_id: card.id,
        default_model_selection: model_selection,
        instructions: None,
        archived_at: None,
    };
    save_bot(host, &profile)?;
    host.inner.bots.lock().expect("bots").push(profile.clone());
    let _ = host
        .inner
        .cards_tx
        .send(CardUpdate::BotChanged(Arc::new(profile.clone())));
    Ok(profile)
}

/// Replace a bot's profile (v1 ChannelBotProfiles update: fields not given stay). Saved, then
/// broadcast as `bot_changed`.
pub(crate) fn update_bot(
    host: &Host,
    bot_id: &BotId,
    change: impl FnOnce(&mut BotProfile),
) -> Result<Option<BotProfile>, StoreError> {
    update_bot_if(host, bot_id, |b| {
        change(b);
        true
    })
}

/// [update_bot] when `change` returns true on the current profile (decided under the write
/// lock); false leaves the profile as it is (returned unchanged).
pub(crate) fn update_bot_if(
    host: &Host,
    bot_id: &BotId,
    change: impl FnOnce(&mut BotProfile) -> bool,
) -> Result<Option<BotProfile>, StoreError> {
    let _write = WRITES.lock().expect("bot writes");
    let Some(mut profile) = host.bot(bot_id) else {
        return Ok(None);
    };
    if !change(&mut profile) {
        return Ok(Some(profile));
    }
    profile.face = face_for(&profile.role, profile.face.clone());
    save_bot(host, &profile)?;
    {
        let mut bots = host.inner.bots.lock().expect("bots");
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
pub(crate) fn delete_bot(host: &Host, bot_id: &BotId) -> Result<Option<BotProfile>, StoreError> {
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
    // Also remove canonical unified bot notes (`memory/bots/<id>/`) and its derived search index
    // partition so deleted bots never leave orphaned notes on disk or in search results.
    if let Ok(notes_file) = host
        .inner
        .memory
        .bot_notes()
        .canonical_notes_path(bot_id.as_str())
        && let Some(notes_dir) = notes_file.parent()
    {
        match std::fs::remove_dir_all(notes_dir) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
    }
    if let Err(err) = host
        .inner
        .memory
        .bot_notes()
        .remove_bot_index(bot_id.as_str())
    {
        tracing::warn!(bot = %bot_id, %err, "failed to remove deleted bot notes search index partition");
    }
    {
        let mut bots = host.inner.bots.lock().expect("bots");
        bots.retain(|b| &b.bot_id != bot_id);
    }
    let _ = host.inner.cards_tx.send(CardUpdate::BotRemoved {
        bot_id: bot_id.clone(),
    });
    Ok(Some(profile))
}

/// The bot whose session thread this is.
pub(crate) fn bot_of_thread(host: &Host, thread: &goat2_contracts::ThreadId) -> Option<BotProfile> {
    host.inner
        .bots
        .lock()
        .expect("bots")
        .iter()
        .find(|b| &b.session_thread_id == thread)
        .cloned()
}

/// Whether `thread` is a bot's own session thread (memory only, nothing cloned: called for
/// every append in Host::publish).
pub(crate) fn is_bot_thread(host: &Host, thread: &goat2_contracts::ThreadId) -> bool {
    host.inner
        .bots
        .lock()
        .expect("bots")
        .iter()
        .any(|b| &b.session_thread_id == thread)
}

/// Initial model selection for the main bot GOAT on first start:
/// 1. First enabled `Ready` provider with models in the live provider catalog (default or first model).
/// 2. Else first enabled non-disabled provider with models in the live catalog.
/// 3. Fall back to `codex` / `DEFAULT_CODEX_MODEL` only when no catalog is loaded yet or no
///    enabled provider has models (`models::reconcile` moves an unstarted fallback bot once the
///    catalog arrives).
pub(crate) fn initial_main_bot_selection(host: &Host) -> ModelSelection {
    if let Some(list) = host.inner.providers.current()
        && let Some(selection) = super::models::best_provider_selection(&list)
    {
        return selection;
    }
    ModelSelection {
        instance_id: ProviderInstanceId::new("codex"),
        model: DEFAULT_CODEX_MODEL.to_owned(),
        options: None,
    }
}

/// Load `bots/*.json`; create the main bot GOAT on first start.
pub(crate) fn load_bots(host: &Host) -> Result<(), StoreError> {
    let dir = bots_dir(host);
    let mut bots = Vec::new();
    // Profiles that exist but cannot be read or parsed: never replaced (a damaged main bot's
    // profile would otherwise be overwritten by a new main bot, losing its thread).
    let mut unreadable: Vec<std::path::PathBuf> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let parsed = std::fs::read(&path)
                .map_err(|e| e.to_string())
                .and_then(|bytes| {
                    serde_json::from_slice::<BotProfile>(&bytes).map_err(|e| e.to_string())
                });
            let mut profile = match parsed {
                Ok(profile) => profile,
                Err(err) => {
                    tracing::error!(path = %path.display(), %err, "a bot profile cannot be read; it is left as it is");
                    unreadable.push(path);
                    continue;
                }
            };
            {
                let face = face_for(&profile.role, profile.face.clone());
                if face != profile.face {
                    // Older data with the flag set: stored false from now on (owner b794ff3).
                    profile.face = face;
                    if let Err(err) = save_bot(host, &profile) {
                        tracing::warn!(bot = %profile.bot_id, %err, "bot face not rewritten");
                    }
                }
                bots.push(profile);
            }
        }
    }
    bots.sort_by(|a, b| {
        (a.role != BotRole::Main, &a.name).cmp(&(b.role != BotRole::Main, &b.name))
    });
    let has_main = bots.iter().any(|b| b.role == BotRole::Main);
    *host.inner.bots.lock().expect("bots") = bots;
    if !has_main && !unreadable.is_empty() {
        // It may be the main bot's own profile: creating a main bot now would overwrite it.
        tracing::error!(
            unreadable = unreadable.len(),
            "no readable main bot profile, but some profiles cannot be read: no main bot is created until they are fixed"
        );
    } else if !has_main {
        let initial = initial_main_bot_selection(host);
        create_bot(
            host,
            "GOAT".to_owned(),
            "Your main bot".to_owned(),
            BotFace {
                shape: "goat".to_owned(),
                color: "#0169CC".to_owned(),
                goat: false,
            },
            initial,
            BotRole::Main,
        )?;
    }
    Ok(())
}
