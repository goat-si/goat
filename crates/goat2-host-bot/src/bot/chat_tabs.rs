//! Bot chat tabs (#4246): more chats of one bot beside its session thread, each a `bot` thread
//! of the same bot with its own provider and model ([goat2_contracts::BotProfile::chat_tabs]).
//! A tab shares the bot's identity, instructions, memory, tools and capabilities because every
//! bot lookup by thread ([super::registry::bot_of_thread]) finds the bot through any of its
//! chats. Its model is its card's engine: changing it never changes the bot's default
//! (`change_thread` takes the thread path for a tab), and a new tab starts on the bot's default
//! unless the person picked another model.
//!
//! GOAT 1 had one fixed conversation per bot (`sessionThreadId`); the tab bar follows Orca's
//! bot chats as the issue asks. Closing a tab keeps its thread, so reopening (most recently
//! closed first, like reopening a closed view) brings the conversation back.

use goat2_contracts::{
    BOT_CHAT_TABS_MAX, BotChatTab, BotChatTabAction, BotId, LogEvent, ModelSelection,
    ThreadChanged, ThreadKind,
};

use super::registry;
use crate::api::{CommandReply, CommandValue, Reason, command_error};
use crate::core::Host;
use crate::core::commands::{NewThread, create_thread, engine_config, start_runtime_mode};

/// `bot_chat_tab`: open, close or reopen one of a bot's chat tabs. Answers with the tab's thread
/// and the updated profile (also broadcast as `bot_changed`).
pub(crate) async fn bot_chat_tab(
    host: &Host,
    bot_id: &BotId,
    action: BotChatTabAction,
) -> CommandReply {
    let bot = host
        .roster_bot(bot_id)
        .ok_or_else(|| command_error(Reason::BotNotFound, "bot not found"))?;
    if bot.archived_at.is_some() {
        return Err(command_error(
            Reason::NotAllowed,
            "this bot is archived; restore it before changing its chats",
        ));
    }
    let (thread_id, updated) = match action {
        BotChatTabAction::Open {
            title,
            model_selection,
        } => open(host, &bot, title, model_selection)?,
        BotChatTabAction::Close { thread_id } => {
            if thread_id == bot.session_thread_id {
                return Err(command_error(
                    Reason::NotAllowed,
                    "the bot's first chat cannot be closed",
                ));
            }
            let now = crate::util::now_rfc3339();
            let updated = update_tabs(host, bot_id, |tabs| {
                let tab = tabs.iter_mut().find(|t| t.thread_id == thread_id)?;
                if tab.closed_at.is_none() {
                    tab.closed_at = Some(now);
                }
                Some(())
            })?;
            (thread_id, updated)
        }
        BotChatTabAction::Reopen { thread_id } => {
            let Some(thread_id) = thread_id.or_else(|| bot.last_closed_chat().cloned()) else {
                return Err(command_error(
                    Reason::ThreadNotFound,
                    "this bot has no closed chat to reopen",
                ));
            };
            if thread_id == bot.session_thread_id {
                return Err(command_error(
                    Reason::InvalidRequest,
                    "the bot's first chat is always open",
                ));
            }
            if host.store().card(&thread_id).is_none() {
                // Its thread is gone (deleted by hand): drop the tab so it is not offered again.
                let _ = update_tabs(host, bot_id, |tabs| {
                    let before = tabs.len();
                    tabs.retain(|t| t.thread_id != thread_id);
                    (tabs.len() != before).then_some(())
                });
                return Err(command_error(
                    Reason::ThreadNotFound,
                    "this chat's thread no longer exists",
                ));
            }
            let updated = update_tabs(host, bot_id, |tabs| {
                let tab = tabs.iter_mut().find(|t| t.thread_id == thread_id)?;
                tab.closed_at = None;
                Some(())
            })?;
            (thread_id, updated)
        }
    };
    Ok(CommandValue {
        bot_id: Some(updated.bot_id.clone()),
        thread_id: Some(thread_id),
        bot: Some(Box::new(updated)),
        ..Default::default()
    })
}

#[allow(clippy::result_large_err)] // reason: returns the contracts CommandError, like the other bot commands
fn open(
    host: &Host,
    bot: &goat2_contracts::BotProfile,
    title: Option<String>,
    model_selection: Option<ModelSelection>,
) -> Result<(goat2_contracts::ThreadId, goat2_contracts::BotProfile), crate::api::CommandError> {
    // A tab whose thread was deleted by hand no longer counts (and leaves the list below).
    let live = bot
        .chat_tabs
        .iter()
        .filter(|t| host.store().card(&t.thread_id).is_some())
        .count();
    if live >= BOT_CHAT_TABS_MAX {
        // Never drop a tab whose thread still exists: the bot would lose that thread (its brief,
        // archive and delete would no longer reach it).
        return Err(command_error(
            Reason::NotAllowed,
            format!(
                "a bot keeps at most {BOT_CHAT_TABS_MAX} more chats, open or closed; delete an old chat's thread first"
            ),
        ));
    }
    let picked = model_selection.is_some();
    let selection = model_selection.unwrap_or_else(|| bot.default_model_selection.clone());
    if picked {
        match host
            .providers_service()
            .instance(selection.instance_id.as_str())
        {
            None => {
                return Err(command_error(
                    Reason::InvalidRequest,
                    format!("No provider instance {}.", selection.instance_id),
                ));
            }
            Some(instance) if !instance.enabled => {
                return Err(command_error(
                    Reason::InvalidRequest,
                    format!(
                        "provider {} is turned off in settings",
                        selection.instance_id
                    ),
                ));
            }
            Some(_) => {}
        }
        if let Err(unavailable) = super::model_policy::explicit_pick(host, &selection, true) {
            return Err(super::model_policy::command_refusal(&unavailable));
        }
    }
    let selection = super::models::sanitize_selection_options(host, &selection, true);
    // The new chat runs as the bot's session thread runs now (its runtime mode), so a chat tab
    // never widens or narrows what the bot may do.
    let runtime_mode = host
        .store()
        .card(&bot.session_thread_id)
        .map(|card| card.engine.runtime_mode)
        .unwrap_or_else(|| start_runtime_mode(None, None));
    let person_title = title
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
        .map(|t| {
            goat2_contracts::text::clamp_chars(&t, goat2_contracts::limits::CARD_TITLE_MAX_CHARS)
        });
    let card = create_thread(
        host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::Bot,
            title: person_title.clone().unwrap_or_else(|| bot.name.clone()),
            bot_id: Some(bot.bot_id.clone()),
            parent: None,
            launched_by: None,
            side_chat_of: None,
            engine: engine_config(&selection, runtime_mode, host.options().default_cwd.clone()),
            bot_work_kind: None,
        },
    )
    .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
    if person_title.is_some() {
        // A person's title, which the automatic title never replaces (as `rename_thread`).
        host.append(
            &card.id,
            vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                title_source: Some(Some(goat2_contracts::TitleSource::Person)),
                ..Default::default()
            }))],
        )
        .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
    }
    let thread_id = card.id.clone();
    let updated = update_tabs(host, &bot.bot_id, |tabs| {
        tabs.retain(|t| host.store().card(&t.thread_id).is_some());
        tabs.push(BotChatTab {
            thread_id: thread_id.clone(),
            closed_at: None,
        });
        Some(())
    })?;
    Ok((thread_id, updated))
}

/// Change a bot's chat tabs under the profile write lock; `change` returns None when the tab is
/// not the bot's (answered `thread_not_found`).
#[allow(clippy::result_large_err)] // reason: returns the contracts CommandError, like the other bot commands
fn update_tabs(
    host: &Host,
    bot_id: &BotId,
    change: impl FnOnce(&mut Vec<BotChatTab>) -> Option<()>,
) -> Result<goat2_contracts::BotProfile, crate::api::CommandError> {
    let mut found = false;
    let updated = registry::update_bot_if(host, bot_id, |b| {
        let before = b.chat_tabs.clone();
        found = change(&mut b.chat_tabs).is_some();
        found && b.chat_tabs != before
    })
    .map_err(|e| command_error(Reason::Internal, e.to_string()))?
    .ok_or_else(|| command_error(Reason::BotNotFound, "bot not found"))?;
    if !found {
        return Err(command_error(
            Reason::ThreadNotFound,
            "not one of this bot's chats",
        ));
    }
    Ok(updated)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use goat2_contracts::{
        BotChatTabAction, BotId, ClientFrame, ModelSelection, ProviderInstanceId, ThreadId,
        ThreadKind,
    };

    use crate::api::{CommandReply, WsHost};
    use crate::bot::registry;
    use crate::core::{Host, HostOptions};
    use crate::stall::StallRecorder;

    async fn open_host(dir: &std::path::Path) -> Host {
        let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
        let host = Host::open(
            {
                let mut opts = HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into());
                opts.bot_runtime = Some(crate::BotService::FACTORY);
                opts
            },
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            StallRecorder::open(dir).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        host
    }

    async fn run(host: &Host, frame: ClientFrame) -> CommandReply {
        Box::pin(host.command(frame)).await
    }

    fn selection(model: &str) -> ModelSelection {
        ModelSelection {
            instance_id: ProviderInstanceId::new("codex"),
            model: model.into(),
            options: None,
        }
    }

    async fn member(host: &Host) -> goat2_contracts::BotProfile {
        let reply = run(
            host,
            ClientFrame::CreateBot {
                machine: None,
                req_id: "r-create".into(),
                client_request_id: "c-create".into(),
                name: "Writer".into(),
                purpose: "Writes".into(),
                face: goat2_contracts::BotFace {
                    shape: "circle".into(),
                    color: "#225588".into(),
                    goat: false,
                    image_url: None,
                    image_crop: None,
                },
                model_selection: selection("gpt-5"),
                approved_fallbacks: None,
                runtime_mode: None,
                final_confirm: None,
            },
        )
        .await
        .expect("create member bot");
        host.bot(&reply.bot_id.unwrap()).unwrap()
    }

    async fn tab(host: &Host, key: &str, bot: &BotId, action: BotChatTabAction) -> CommandReply {
        run(
            host,
            ClientFrame::BotChatTab {
                machine: None,
                expected_pool_owner: None,
                req_id: format!("r-{key}"),
                client_request_id: format!("c-{key}"),
                bot_id: bot.clone(),
                action,
            },
        )
        .await
    }

    fn open(title: Option<&str>) -> BotChatTabAction {
        BotChatTabAction::Open {
            title: title.map(str::to_owned),
            model_selection: None,
        }
    }

    fn open_ids(host: &Host, bot: &BotId) -> Vec<ThreadId> {
        host.bot(bot).unwrap().open_chats()
    }

    #[tokio::test]
    async fn chat_tabs_open_close_reopen_last_closed_first_and_survive_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let host = open_host(dir.path()).await;
        let bot = member(&host).await;
        let session = bot.session_thread_id.clone();
        assert!(
            bot.chat_tabs.is_empty(),
            "a bot starts with its one session thread"
        );

        let first = tab(&host, "o1", &bot.bot_id, open(Some("  Release notes  ")))
            .await
            .expect("open a chat tab");
        let t1 = first.thread_id.clone().unwrap();
        assert_ne!(t1, session);
        let card = host.store().card(&t1).expect("the tab's thread");
        assert_eq!(card.kind, ThreadKind::Bot);
        assert_eq!(card.bot_id.as_ref(), Some(&bot.bot_id));
        assert_eq!(card.title, "Release notes");
        assert_eq!(
            card.engine.model_selection.model, "gpt-5",
            "inherits the bot's default"
        );
        assert_eq!(first.bot.unwrap().chat_tabs.len(), 1);

        let t2 = tab(&host, "o2", &bot.bot_id, open(None))
            .await
            .unwrap()
            .thread_id
            .unwrap();
        assert_eq!(host.store().card(&t2).unwrap().title, "Writer");
        assert_eq!(
            open_ids(&host, &bot.bot_id),
            vec![session.clone(), t1.clone(), t2.clone()]
        );

        // Every chat is the bot's: identity, memory and tools follow; only the session is primary.
        let view = registry::bot_of_thread(&host, &t1).expect("a tab finds its bot");
        assert_eq!(view.bot_id, bot.bot_id);
        assert_eq!(view.session_thread_id, t1, "the bot as seen from the tab");
        assert!(registry::is_bot_thread(&host, &t2));
        assert!(registry::test_primary_bot_of_thread(&host, &t1).is_none());
        assert!(registry::test_primary_bot_of_thread(&host, &session).is_some());

        let refused = tab(
            &host,
            "c0",
            &bot.bot_id,
            BotChatTabAction::Close {
                thread_id: session.clone(),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(refused.reason, "not_allowed");
        let none_closed = tab(
            &host,
            "r0",
            &bot.bot_id,
            BotChatTabAction::Reopen { thread_id: None },
        )
        .await
        .unwrap_err();
        assert_eq!(none_closed.reason, "thread_not_found");

        tab(
            &host,
            "c1",
            &bot.bot_id,
            BotChatTabAction::Close {
                thread_id: t1.clone(),
            },
        )
        .await
        .unwrap();
        tab(
            &host,
            "c2",
            &bot.bot_id,
            BotChatTabAction::Close {
                thread_id: t2.clone(),
            },
        )
        .await
        .unwrap();
        assert_eq!(open_ids(&host, &bot.bot_id), vec![session.clone()]);
        assert!(host.store().card(&t1).is_some(), "closing keeps the thread");

        let back = tab(
            &host,
            "r1",
            &bot.bot_id,
            BotChatTabAction::Reopen { thread_id: None },
        )
        .await
        .unwrap();
        assert_eq!(
            back.thread_id.as_ref(),
            Some(&t2),
            "the last closed comes back first"
        );
        let back = tab(
            &host,
            "r2",
            &bot.bot_id,
            BotChatTabAction::Reopen { thread_id: None },
        )
        .await
        .unwrap();
        assert_eq!(back.thread_id.as_ref(), Some(&t1));
        assert_eq!(
            open_ids(&host, &bot.bot_id),
            vec![session.clone(), t1.clone(), t2.clone()],
            "tab order kept"
        );

        let stranger = tab(
            &host,
            "c3",
            &bot.bot_id,
            BotChatTabAction::Close {
                thread_id: ThreadId::new("t-other"),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(stranger.reason, "thread_not_found");

        host.shutdown().await;
        drop(host);
        let host = open_host(dir.path()).await;
        assert_eq!(
            open_ids(&host, &bot.bot_id),
            vec![session, t1, t2],
            "tabs are saved with the profile"
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn a_tab_keeps_its_own_model_and_never_moves_the_bot_default() {
        let dir = tempfile::tempdir().unwrap();
        let host = open_host(dir.path()).await;
        let bot = member(&host).await;
        let t1 = tab(&host, "o1", &bot.bot_id, open(None))
            .await
            .unwrap()
            .thread_id
            .unwrap();
        let change = |key: &str, thread: &ThreadId, model: &str| ClientFrame::ChangeThread {
            machine: None,
            interaction_mode: None,
            req_id: format!("r-{key}"),
            client_request_id: format!("c-{key}"),
            thread_id: thread.clone(),
            model_selection: Some(selection(model)),
            runtime_mode: None,
            follow_up_mode: None,
        };
        run(&host, change("m1", &t1, "gpt-5-mini"))
            .await
            .expect("change the tab's model");
        assert_eq!(
            host.store().card(&t1).unwrap().engine.model_selection.model,
            "gpt-5-mini"
        );
        let stored = host.bot(&bot.bot_id).unwrap();
        assert_eq!(
            stored.default_model_selection.model, "gpt-5",
            "the bot's default stays"
        );
        assert_eq!(
            host.store()
                .card(&bot.session_thread_id)
                .unwrap()
                .engine
                .model_selection
                .model,
            "gpt-5",
            "the session thread keeps its model"
        );
        // The session thread is still the bot's model picker (backward compatible).
        run(&host, change("m2", &bot.session_thread_id, "gpt-5-codex"))
            .await
            .unwrap();
        assert_eq!(
            host.bot(&bot.bot_id).unwrap().default_model_selection.model,
            "gpt-5-codex"
        );
        assert_eq!(
            host.store().card(&t1).unwrap().engine.model_selection.model,
            "gpt-5-mini"
        );

        // A picked model on an unknown provider is refused before a thread is made.
        let before = host.store().cards().len();
        let refused = tab(
            &host,
            "o2",
            &bot.bot_id,
            BotChatTabAction::Open {
                title: None,
                model_selection: Some(ModelSelection {
                    instance_id: ProviderInstanceId::new("no-such"),
                    model: "m".into(),
                    options: None,
                }),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(refused.reason, "invalid_request");
        assert_eq!(host.store().cards().len(), before);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn an_archived_bot_refuses_its_tabs_and_delete_removes_them() {
        let dir = tempfile::tempdir().unwrap();
        let host = open_host(dir.path()).await;
        let bot = member(&host).await;
        let t1 = tab(&host, "o1", &bot.bot_id, open(None))
            .await
            .unwrap()
            .thread_id
            .unwrap();
        run(
            &host,
            ClientFrame::ArchiveBot {
                machine: None,
                req_id: "r-a".into(),
                client_request_id: "c-a".into(),
                bot_id: bot.bot_id.clone(),
            },
        )
        .await
        .unwrap();
        let refused = tab(&host, "o2", &bot.bot_id, open(None)).await.unwrap_err();
        assert_eq!(refused.reason, "not_allowed");
        let send = run(
            &host,
            ClientFrame::SendInput {
                machine: None,
                context_records: None,
                req_id: "r-s".into(),
                client_request_id: "c-s".into(),
                thread_id: t1.clone(),
                text: "hello".into(),
                mode: goat2_contracts::InputMode::Followup,
                attachments: None,
                workspace_strategy: None,
                expected_pool_owner: None,
                model_override: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(
            send.reason, "not_allowed",
            "a tab of an archived bot takes no input"
        );
        run(
            &host,
            ClientFrame::DeleteBot {
                machine: None,
                req_id: "r-d".into(),
                client_request_id: "c-d".into(),
                bot_id: bot.bot_id.clone(),
            },
        )
        .await
        .unwrap();
        assert!(
            host.store().card(&t1).is_none(),
            "the bot's tabs go with it"
        );
        assert!(host.store().card(&bot.session_thread_id).is_none());
        host.shutdown().await;
    }

    #[tokio::test]
    async fn each_tab_keeps_its_own_brief_record() {
        let dir = tempfile::tempdir().unwrap();
        let host = open_host(dir.path()).await;
        let bot = member(&host).await;
        let t1 = tab(&host, "o1", &bot.bot_id, open(None))
            .await
            .unwrap()
            .thread_id
            .unwrap();
        let record = crate::bot::brief::SessionRecord {
            default_work_machine_id: None,
            engine_ref: None,
            identity: "tab".into(),
            rules: None,
            standing_notes: String::new(),
            exclude_shared_memory: false,
            final_confirm: false,
            capabilities: None,
            capabilities_explicit: None,
            tools: None,
            bot_memory_revision: None,
            delivered_notes: None,
            usage_at_brief: None,
            started_at: "2026-12-08T00:00:00Z".into(),
            notes_section: None,
        };
        let view = registry::bot_of_thread(&host, &t1).unwrap();
        crate::bot::brief::write_record(&host, &view, &record).unwrap();
        let primary = host.bot(&bot.bot_id).unwrap();
        assert!(
            crate::bot::brief::read_record(&host, &primary).is_none(),
            "a tab's brief never stands in for the session thread's"
        );
        assert_eq!(
            crate::bot::brief::read_record(&host, &view)
                .unwrap()
                .identity,
            "tab"
        );
        let tabs_dir = registry::bot_dir(&host.options().data_dir, &bot.bot_id).join("tabs");
        assert!(tabs_dir.read_dir().unwrap().count() == 1);
        assert!(
            !registry::bot_dir(&host.options().data_dir, &bot.bot_id)
                .join("session.json")
                .exists()
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn archive_holds_each_tab_queue_and_restore_releases_only_its_own_holds() {
        let dir = tempfile::tempdir().unwrap();
        let host = open_host(dir.path()).await;
        let bot = member(&host).await;
        let t1 = tab(&host, "o1", &bot.bot_id, open(None))
            .await
            .unwrap()
            .thread_id
            .unwrap();
        assert!(!host.is_queue_held(&t1));
        let lifecycle = |key: &str, archive: bool| {
            let (req_id, client_request_id) = (format!("r-{key}"), format!("c-{key}"));
            if archive {
                ClientFrame::ArchiveBot {
                    machine: None,
                    req_id,
                    client_request_id,
                    bot_id: bot.bot_id.clone(),
                }
            } else {
                ClientFrame::RestoreBot {
                    machine: None,
                    req_id,
                    client_request_id,
                    bot_id: bot.bot_id.clone(),
                }
            }
        };
        run(&host, lifecycle("a", true)).await.unwrap();
        assert!(
            host.is_queue_held(&t1),
            "archiving holds the tab's queue: nothing queued starts"
        );
        run(&host, lifecycle("r", false)).await.unwrap();
        assert!(
            !host.is_queue_held(&t1),
            "restore releases the hold archiving placed"
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn a_full_bot_refuses_a_new_chat_and_never_drops_a_living_tab() {
        let dir = tempfile::tempdir().unwrap();
        let host = open_host(dir.path()).await;
        let bot = member(&host).await;
        let mut ids = Vec::new();
        for i in 0..goat2_contracts::BOT_CHAT_TABS_MAX {
            let id = tab(&host, &format!("o{i}"), &bot.bot_id, open(None))
                .await
                .unwrap()
                .thread_id
                .unwrap();
            ids.push(id);
        }
        let first = ids[0].clone();
        tab(
            &host,
            "c0",
            &bot.bot_id,
            BotChatTabAction::Close {
                thread_id: first.clone(),
            },
        )
        .await
        .unwrap();
        let refused = tab(&host, "full", &bot.bot_id, open(None))
            .await
            .unwrap_err();
        assert_eq!(refused.reason, "not_allowed");
        assert!(
            registry::bot_of_thread(&host, &first).is_some(),
            "the closed tab stays the bot's"
        );
        // A tab whose thread was deleted frees its place and leaves the list.
        host.delete_thread(&first).await.unwrap();
        let fresh = tab(&host, "room", &bot.bot_id, open(None))
            .await
            .unwrap()
            .thread_id
            .unwrap();
        let stored = host.bot(&bot.bot_id).unwrap();
        assert_eq!(stored.chat_tabs.len(), goat2_contracts::BOT_CHAT_TABS_MAX);
        assert!(stored.chat_tabs.iter().all(|t| t.thread_id != first));
        assert!(stored.owns_chat(&fresh));
        host.shutdown().await;
    }
}
