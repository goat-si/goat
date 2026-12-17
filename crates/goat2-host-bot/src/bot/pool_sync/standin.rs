use super::*;

// ------------------------------------------------------------------ Stand-in

fn default_face() -> BotFace {
    BotFace {
        shape: "goat".to_owned(),
        color: "#0169CC".to_owned(),
        goat: false,
        image_url: None,
        image_crop: None,
    }
}

/// Replaces the stand-in's notes file with the replica's (an empty file when the main bot has
/// none: notes the person withdrew there never stay here). Notes the replica does not carry
/// (`memoryOmitted`: too large or unreadable there) are unknown, so the stand-in keeps its own.
fn seed_memory(host: &Host, replica: &PoolReplica) -> Result<(), String> {
    if replica.memory_omitted {
        tracing::warn!(target: "goat2_host_core::bot::pool_sync",
            "pool: the replica does not carry the main bot's notes; the stand-in keeps its own"
        );
        return Ok(());
    }
    let path = notes::resolved_notes_path(&host.options().data_dir, STANDIN_BOT_ID);
    let text = replica.memory.clone().unwrap_or_default();
    if replica.memory.is_none() && !path.exists() {
        return Ok(());
    }
    let _writer = NOTES_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let current = notes::list(&path).map_err(|e| e.to_string())?.revision;
    notes::write(&path, &text, current.as_deref()).map_err(|e| format!("{e:?}"))
}

/// Starts (`held`: this machine holds the brain while the main bot lives elsewhere) or stops the
/// stand-in. Answers whether it stands in now.
pub(super) async fn standin_step(
    host: &Host,
    journal: &JoinJournal,
    main: &MainRef,
    held: Option<&HeldBrain>,
) -> Result<bool, String> {
    let stands_in =
        journal.main_elsewhere() && pool_brain::brain_role(journal) == PoolRole::Desktop;
    match held {
        Some(h) if stands_in => activate(host, main, h.fence).await,
        _ => {
            deactivate(host).await?;
            Ok(false)
        }
    }
}

async fn activate(host: &Host, main: &MainRef, fence: u64) -> Result<bool, String> {
    let data_dir = host.options().data_dir.clone();
    let _one = host.bot_services().pool_sync.lock().await;
    let mut file = read_file(&data_dir).map_err(|e| e.to_string())?;
    let mut dirty = false;
    if file.floor < fence {
        // From now on no replica under an older lease replaces what this machine answers with.
        file.floor = fence;
        dirty = true;
    }
    let Some(replica) = file.replica.clone().filter(|r| r.bot_id == main.bot_id) else {
        if dirty {
            write_file(&data_dir, &file).map_err(|e| e.to_string())?;
        }
        drop(_one);
        deactivate(host).await?;
        tracing::warn!(target: "goat2_host_core::bot::pool_sync",
            main = %main.bot_id,
            "pool: this machine holds the brain but has no replica of the main bot; no stand-in answers"
        );
        return Ok(false);
    };
    let id = BotId::new(STANDIN_BOT_ID);
    let mark = mark_of(&replica);
    let profile = &replica.profile;
    let face = profile.face.clone().unwrap_or_else(default_face);
    let existing = host.bot(&id);
    if existing.is_none() {
        registry::create_bot_with_id(
            host,
            id.clone(),
            profile.name.clone(),
            profile.purpose.clone(),
            face.clone(),
            registry::initial_main_bot_selection(host),
            BotRole::Main,
            profile.instructions.clone(),
        )
        .map_err(|e| e.to_string())?;
    }
    if file.seeded != Some(mark) {
        seed_memory(host, &replica)?;
        let seeded = registry::update_bot_if(host, &id, |b| {
            b.name = profile.name.clone();
            b.purpose = profile.purpose.clone();
            b.instructions = profile.instructions.clone();
            b.default_work_machine_id = profile.default_work_machine_id.clone();
            b.face = registry::face_for(&BotRole::Main, face.clone());
            true
        })
        .map_err(|e| e.to_string())?
        .ok_or("the stand-in vanished")?;
        // Its next message starts a fresh session briefed with this replica.
        crate::bot::brief::forget_record(host, &seeded).map_err(|e| e.to_string())?;
        file.seeded = Some(mark);
        dirty = true;
    }
    if dirty {
        write_file(&data_dir, &file).map_err(|e| e.to_string())?;
    }
    drop(_one);
    let bot = host.bot(&id).ok_or("the stand-in vanished")?;
    if bot.role != BotRole::Main {
        // Main while archived first: it is fenced by its id either way, and sends wait for the
        // restore below.
        registry::update_bot_if(host, &id, |b| {
            let change = b.role != BotRole::Main;
            b.role = BotRole::Main;
            change
        })
        .map_err(|e| e.to_string())?;
    }
    if bot.archived_at.is_some() {
        crate::bot::commands::restore_bot(host, &id)
            .await
            .map_err(|e| e.message)?;
    }
    if existing.as_ref().is_none_or(|b| b.archived_at.is_some()) {
        tracing::info!(target: "goat2_host_core::bot::pool_sync", main = %main.bot_id, fence, "pool: the stand-in answers for the main bot");
    }
    Ok(true)
}

/// The stand-in becomes an archived member: its runs stop and its queue is held.
async fn deactivate(host: &Host) -> Result<(), String> {
    let id = BotId::new(STANDIN_BOT_ID);
    let Some(bot) = host.bot(&id) else {
        return Ok(());
    };
    if bot.role != BotRole::Main && bot.archived_at.is_some() {
        return Ok(());
    }
    if bot.role == BotRole::Main {
        registry::update_bot_if(host, &id, |b| {
            let change = b.role == BotRole::Main;
            b.role = BotRole::Member;
            change
        })
        .map_err(|e| e.to_string())?;
    }
    crate::bot::commands::archive_bot(host, &id)
        .await
        .map_err(|e| e.message)?;
    tracing::info!(target: "goat2_host_core::bot::pool_sync", "pool: the stand-in stopped answering; the brain is elsewhere");
    Ok(())
}

/// Hook (host start with the Pool off): a stand-in an earlier run left answering becomes an
/// archived member (its writes are refused meanwhile, `pool_brain::output_allowed`). A machine
/// that never stood in has none, so nothing runs.
pub(crate) fn retire_when_off(host: &Host) {
    let active = host
        .bot(&BotId::new(STANDIN_BOT_ID))
        .is_some_and(|b| b.role == BotRole::Main || b.archived_at.is_none());
    if !active {
        return;
    }
    let h = host.clone();
    let task = tokio::spawn(async move {
        if let Err(err) = deactivate(&h).await {
            tracing::warn!(target: "goat2_host_core::bot::pool_sync", %err, "pool: the stand-in was not retired with the Pool off");
        }
    });
    host.track(&task);
}

/// Hook (the session brief's recent conversation): for the stand-in, the replicated
/// conversation followed by its own; for the Pool main bot on its own machine after it took in a
/// stand-in's replica, that replica's conversation merged with its own. Oldest first (the brief
/// keeps the newest that fit its budget). None for any other bot, a chat tab, or the Pool off.
pub(crate) fn replicated_tail(
    host: &Host,
    bot: &BotProfile,
    exclude: &[InputId],
) -> Option<Vec<Said>> {
    let primary_chat = || {
        host.bot(&bot.bot_id)
            .is_some_and(|b| b.session_thread_id == bot.session_thread_id)
    };
    // A chat tab has its own conversation: only the primary chat continues the replicated one.
    if super::super::pool::automatic(host) || !primary_chat() {
        return None;
    }
    let replicated = if is_standin(&bot.bot_id) {
        read_file(&host.options().data_dir)
            .ok()
            .and_then(|f| f.replica)
            .map(|r| r.conversation)
            .unwrap_or_default()
    } else if bot.role == BotRole::Main && host.bot_services().pool_on.load(Ordering::Relaxed) {
        let journal = read_journal(&host.options().data_dir).ok()?;
        let (main, me) = (journal.main?, journal.machine?);
        if main.machine != me || main.bot_id != bot.bot_id.as_str() {
            return None;
        }
        absorbed_base(host, &main, &me)?.conversation
    } else {
        return None;
    };
    let (own, _) = read_messages(
        host,
        &bot.session_thread_id,
        exclude,
        POOL_REPLICA_MAX_MESSAGES,
        POOL_REPLICA_MAX_CONVERSATION_BYTES,
    );
    let (merged, _) = merge_messages(&replicated, own);
    Some(
        merged
            .into_iter()
            .map(|m| match m.role {
                PoolReplicaRole::Person => Said::Person(m.text),
                PoolReplicaRole::Bot => Said::Bot(m.text),
            })
            .collect(),
    )
}
