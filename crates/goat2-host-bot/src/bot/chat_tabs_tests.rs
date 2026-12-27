use std::sync::Arc;

use goat2_contracts::{
    BotChatTabAction, BotId, ClientFrame, ModelSelection, ProviderInstanceId, ThreadId, ThreadKind,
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
            quoted_message: None,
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
async fn a_full_bot_with_all_open_tabs_refuses_and_deleting_one_frees_room() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    let bot = member(&host).await;
    const CAP: usize = 3;
    let mut ids = Vec::new();
    for i in 0..CAP {
        let current = host.bot(&bot.bot_id).unwrap();
        let (id, _) = super::open_with_max(&host, &current, Some(format!("Tab {i}")), None, CAP)
            .await
            .unwrap();
        ids.push(id);
    }
    // All CAP tabs are open: refuse without dropping any living tab.
    let current = host.bot(&bot.bot_id).unwrap();
    let refused = super::open_with_max(&host, &current, None, None, CAP)
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "not_allowed");
    assert!(
        refused
            .message
            .contains("open chats; close an old chat first")
    );
    for id in &ids {
        assert!(registry::bot_of_thread(&host, id).is_some());
    }

    // A tab whose thread was deleted manually frees its place and leaves the list.
    let first = ids[0].clone();
    host.delete_thread(&first).await.unwrap();
    let current = host.bot(&bot.bot_id).unwrap();
    let (fresh, stored) = super::open_with_max(&host, &current, None, None, CAP)
        .await
        .unwrap();
    assert_eq!(stored.chat_tabs.len(), CAP);
    assert!(stored.chat_tabs.iter().all(|t| t.thread_id != first));
    assert!(stored.owns_chat(&fresh));
    host.shutdown().await;
}

#[tokio::test]
async fn at_cap_open_evicts_oldest_idle_closed_tab_cleanly_and_skips_protected_tabs() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    let bot = member(&host).await;
    const CAP: usize = 3;
    let mut ids = Vec::new();
    for i in 0..CAP {
        let current = host.bot(&bot.bot_id).unwrap();
        let (id, _) = super::open_with_max(&host, &current, Some(format!("Tab {i}")), None, CAP)
            .await
            .unwrap();
        ids.push(id);
    }
    // Close ids[1] first (oldest closed), then ids[0] (newer closed); keep ids[2] open.
    // Assign deterministic timestamps so ordering does not depend on wall-clock granularity.
    registry::update_bot(&host, &bot.bot_id, |b| {
        b.chat_tabs[1].closed_at = Some("2026-12-20T01:00:00Z".into());
        b.chat_tabs[0].closed_at = Some("2026-12-20T02:00:00Z".into());
    })
    .unwrap();
    // Write a session brief record for ids[1] so we prove eviction cleans it too.
    let record = crate::bot::brief::SessionRecord {
        default_work_machine_id: None,
        engine_ref: None,
        identity: "evict-me".into(),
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
        started_at: "2026-12-20T00:00:00Z".into(),
        notes_section: None,
    };
    let view_oldest = registry::bot_of_thread(&host, &ids[1]).unwrap();
    crate::bot::brief::write_record(&host, &view_oldest, &record).unwrap();

    // An invalid model pick at cap must NEVER evict a closed tab.
    let current = host.bot(&bot.bot_id).unwrap();
    let bad_model = super::open_with_max(
        &host,
        &current,
        None,
        Some(ModelSelection {
            instance_id: ProviderInstanceId::new("missing-provider"),
            model: "m".into(),
            options: None,
        }),
        CAP,
    )
    .await
    .unwrap_err();
    assert_eq!(bad_model.reason, "invalid_request");
    assert!(host.store().card(&ids[1]).is_some());

    // Valid open at cap evicts ids[1] (oldest closed): deletes its thread & brief, leaves no orphan.
    let current = host.bot(&bot.bot_id).unwrap();
    let (t3, stored) = super::open_with_max(&host, &current, Some("Tab 3".into()), None, CAP)
        .await
        .unwrap();
    assert_eq!(stored.chat_tabs.len(), CAP);
    assert!(
        host.store().card(&ids[1]).is_none(),
        "evicted thread deleted"
    );
    assert!(
        registry::bot_of_thread(&host, &ids[1]).is_none(),
        "evicted tab leaves no orphan"
    );
    assert!(
        crate::bot::brief::read_record(&host, &view_oldest).is_none(),
        "evicted tab brief cleaned"
    );
    // Newer closed tab ids[0] stays intact and reopenable.
    assert_eq!(stored.last_closed_chat(), Some(&ids[0]));
    assert!(stored.owns_chat(&t3));

    // Now protect ids[0] by attaching a thread board file to it; with no other closed tab,
    // opening another chat must refuse and keep ids[0] intact.
    let board_file = host
        .board()
        .threads_root()
        .join(ids[0].as_str())
        .join("board")
        .join("board.jsonl");
    std::fs::create_dir_all(board_file.parent().unwrap()).unwrap();
    std::fs::write(&board_file, "{}\n").unwrap();

    let current = host.bot(&bot.bot_id).unwrap();
    let blocked = super::open_with_max(&host, &current, None, None, CAP)
        .await
        .unwrap_err();
    assert_eq!(blocked.reason, "not_allowed");
    assert!(host.store().card(&ids[0]).is_some());
    assert!(registry::bot_of_thread(&host, &ids[0]).is_some());

    // Closing ids[2] gives a safe idle closed tab; open skips protected ids[0] and evicts ids[2].
    tab(
        &host,
        "close-2",
        &bot.bot_id,
        BotChatTabAction::Close {
            thread_id: ids[2].clone(),
        },
    )
    .await
    .unwrap();
    let current = host.bot(&bot.bot_id).unwrap();
    let (t4, stored) = super::open_with_max(&host, &current, Some("Tab 4".into()), None, CAP)
        .await
        .unwrap();
    assert_eq!(stored.chat_tabs.len(), CAP);
    assert!(
        host.store().card(&ids[2]).is_none(),
        "safe closed tab evicted"
    );
    assert!(
        host.store().card(&ids[0]).is_some(),
        "protected closed tab kept"
    );
    assert!(stored.owns_chat(&t4));
    host.shutdown().await;
}

#[tokio::test]
async fn bot_can_open_more_than_32_chat_tabs_and_persist_them() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    let bot = member(&host).await;
    let mut ids = Vec::new();
    for i in 0..40 {
        let id = tab(&host, &format!("many-{i}"), &bot.bot_id, open(None))
            .await
            .unwrap_or_else(|e| panic!("open tab {i} failed: {}", e.message))
            .thread_id
            .unwrap();
        ids.push(id);
    }
    // Close 10 of them and verify both open and closed persist across restart.
    for (idx, id) in ids.iter().take(10).enumerate() {
        tab(
            &host,
            &format!("close-{idx}"),
            &bot.bot_id,
            BotChatTabAction::Close {
                thread_id: id.clone(),
            },
        )
        .await
        .unwrap();
    }
    assert_eq!(host.bot(&bot.bot_id).unwrap().chat_tabs.len(), 40);
    assert_eq!(host.bot(&bot.bot_id).unwrap().open_chats().len(), 31);
    host.shutdown().await;
    drop(host);
    let host = open_host(dir.path()).await;
    let restored = host.bot(&bot.bot_id).unwrap();
    assert_eq!(restored.chat_tabs.len(), 40);
    assert_eq!(restored.open_chats().len(), 31);
    assert_eq!(restored.last_closed_chat(), Some(&ids[9]));
    let reopened = tab(
        &host,
        "reopen-last",
        &bot.bot_id,
        BotChatTabAction::Reopen { thread_id: None },
    )
    .await
    .unwrap();
    assert_eq!(reopened.thread_id.as_ref(), Some(&ids[9]));
    assert_eq!(host.bot(&bot.bot_id).unwrap().open_chats().len(), 32);
    host.shutdown().await;
}

#[tokio::test]
async fn is_safe_to_evict_protects_open_requests_remote_children_and_unloaded_waits() {
    use goat2_contracts::{ChildRegistration, LogEvent, RequestOpened, ThreadChanged};

    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    let bot = member(&host).await;
    const CAP: usize = 3;
    let mut ids = Vec::new();
    for i in 0..CAP {
        let current = host.bot(&bot.bot_id).unwrap();
        let (id, _) = super::open_with_max(&host, &current, Some(format!("Tab {i}")), None, CAP)
            .await
            .unwrap();
        ids.push(id);
    }
    // Close all 3 tabs in deterministic order: ids[0] oldest, ids[1] middle, ids[2] newest.
    registry::update_bot(&host, &bot.bot_id, |b| {
        b.chat_tabs[0].closed_at = Some("2026-12-20T01:00:00.000Z".into());
        b.chat_tabs[1].closed_at = Some("2026-12-20T02:00:00.000Z".into());
        b.chat_tabs[2].closed_at = Some("2026-12-20T03:00:00.000Z".into());
    })
    .unwrap();

    // Protect ids[0] with an open inbox request (outlives active_run_id = None).
    let open_req: RequestOpened = serde_json::from_value(serde_json::json!({
        "requestId": "req-open-1",
        "kind": "question",
        "summary": "Need approval"
    }))
    .unwrap();
    host.store()
        .append(&ids[0], vec![LogEvent::RequestOpened(open_req)])
        .unwrap();

    // Protect ids[1] with a remote running child recorded only in Fold::running_child_registrations
    // (absent from local host.store().cards()).
    host.store()
        .append(
            &ids[1],
            vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                child_registration: Some(ChildRegistration {
                    child_thread_id: ThreadId::new("thr-remote-child-1"),
                    accepted_inputs_before: None,
                }),
                ..Default::default()
            }))],
        )
        .unwrap();

    // Fail closed when waits have not been loaded: even idle ids[2] must not be evicted.
    crate::bot::waits::set_loaded_for_test(&host, false);
    let current = host.bot(&bot.bot_id).unwrap();
    let refused_unloaded = super::open_with_max(&host, &current, None, None, CAP)
        .await
        .unwrap_err();
    assert_eq!(refused_unloaded.reason, "not_allowed");
    for id in &ids {
        assert!(
            host.store().card(id).is_some(),
            "nothing evicted while waits unloaded"
        );
    }

    // Restore loaded waits: open skips ids[0] (open_requests) and ids[1] (remote child) and
    // evicts idle ids[2].
    crate::bot::waits::set_loaded_for_test(&host, true);
    let current = host.bot(&bot.bot_id).unwrap();
    let (fresh, stored) = super::open_with_max(&host, &current, Some("Fresh".into()), None, CAP)
        .await
        .unwrap();
    assert_eq!(stored.chat_tabs.len(), CAP);
    assert!(
        host.store().card(&ids[0]).is_some(),
        "open request tab kept"
    );
    assert!(
        host.store().card(&ids[1]).is_some(),
        "remote child tab kept"
    );
    assert!(host.store().card(&ids[2]).is_none(), "idle tab evicted");
    assert!(stored.owns_chat(&fresh));
    host.shutdown().await;
}

#[tokio::test]
async fn eviction_orders_mixed_rfc3339_closed_at_chronologically() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    let bot = member(&host).await;
    const CAP: usize = 3;
    let mut ids = Vec::new();
    for i in 0..CAP {
        let current = host.bot(&bot.bot_id).unwrap();
        let (id, _) = super::open_with_max(&host, &current, Some(format!("Tab {i}")), None, CAP)
            .await
            .unwrap();
        ids.push(id);
    }
    // Chronological order:
    //   ids[0]: 2026-12-20T09:00:00+09:00 == 00:00:00Z (OLDEST, though ASCII-largest!)
    //   ids[2]: 2026-12-20T01:00:00Z      == 01:00:00Z (middle)
    //   ids[1]: 2026-12-20T01:00:00.500Z  == 01:00:00.500Z (NEWEST, though '.' < 'Z' in ASCII!)
    registry::update_bot(&host, &bot.bot_id, |b| {
        b.chat_tabs[0].closed_at = Some("2026-12-20T09:00:00+09:00".into());
        b.chat_tabs[1].closed_at = Some("2026-12-20T01:00:00.500Z".into());
        b.chat_tabs[2].closed_at = Some("2026-12-20T01:00:00Z".into());
    })
    .unwrap();

    let current = host.bot(&bot.bot_id).unwrap();
    assert_eq!(current.last_closed_chat(), Some(&ids[1]));

    let (_, stored) = super::open_with_max(&host, &current, Some("Tab 3".into()), None, CAP)
        .await
        .unwrap();
    assert!(
        host.store().card(&ids[0]).is_none(),
        "chronologically oldest (+09:00) evicted"
    );
    assert!(host.store().card(&ids[1]).is_some());
    assert!(host.store().card(&ids[2]).is_some());
    assert_eq!(stored.last_closed_chat(), Some(&ids[1]));
    host.shutdown().await;
}

#[tokio::test]
async fn restoring_soft_deleted_evicted_tab_reattaches_without_orphaning_and_respects_cap() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    let bot = member(&host).await;
    const CAP: usize = 3;
    let mut ids = Vec::new();
    for i in 0..CAP {
        let current = host.bot(&bot.bot_id).unwrap();
        let (id, _) = super::open_with_max(&host, &current, Some(format!("Tab {i}")), None, CAP)
            .await
            .unwrap();
        ids.push(id);
    }
    tab(
        &host,
        "close-0",
        &bot.bot_id,
        BotChatTabAction::Close {
            thread_id: ids[0].clone(),
        },
    )
    .await
    .unwrap();

    // Evict ids[0] via open_with_max at CAP: produces a 7-day soft-delete receipt.
    let current = host.bot(&bot.bot_id).unwrap();
    let (t3, _) = super::open_with_max(&host, &current, Some("Tab 3".into()), None, CAP)
        .await
        .unwrap();
    assert!(host.store().card(&ids[0]).is_none());
    let receipts = host.list_delete_receipts().unwrap();
    let evicted_receipt = receipts
        .iter()
        .find(|r| r.thread_id == ids[0])
        .expect("soft-delete receipt for evicted tab")
        .clone();

    // At cap (3 live tabs), restoring the evicted tab is refused cleanly with no orphan created.
    let at_cap = host
        .restore_deleted_thread_with_bot_tab_cap(&evicted_receipt.receipt_id, CAP)
        .await
        .unwrap_err();
    assert_eq!(at_cap.code, crate::api::Reason::NotAllowed);
    assert!(
        host.store().card(&ids[0]).is_none(),
        "no orphaned card on cap refusal"
    );

    // Delete t3 to free a slot; restoring ids[0] succeeds and re-attaches it to bot.chat_tabs.
    host.delete_thread(&t3).await.unwrap();
    let restored_card = host
        .restore_deleted_thread_with_bot_tab_cap(&evicted_receipt.receipt_id, CAP)
        .await
        .expect("restore evicted tab once room exists");
    assert_eq!(restored_card.id, ids[0]);
    let updated_bot = host.bot(&bot.bot_id).unwrap();
    assert!(
        updated_bot.owns_chat(&ids[0]),
        "restored tab re-attached to bot"
    );
    assert!(updated_bot.open_chats().contains(&ids[0]));
    assert!(registry::bot_of_thread(&host, &ids[0]).is_some());
    assert!(
        updated_bot
            .chat_tabs
            .iter()
            .all(|t| host.store().card(&t.thread_id).is_some()),
        "no dangling chat_tabs entries"
    );

    // Archiving the bot refuses restoring one of its deleted tabs without orphaning it.
    let t3_receipt = host
        .list_delete_receipts()
        .unwrap()
        .into_iter()
        .find(|r| r.thread_id == t3)
        .expect("soft-delete receipt for t3");
    host.delete_thread(&ids[1]).await.unwrap();
    run(
        &host,
        ClientFrame::ArchiveBot {
            machine: None,
            req_id: "r-arch".into(),
            client_request_id: "c-arch".into(),
            bot_id: bot.bot_id.clone(),
        },
    )
    .await
    .unwrap();
    let arch_err = host
        .restore_deleted_thread_with_bot_tab_cap(&t3_receipt.receipt_id, CAP)
        .await
        .unwrap_err();
    assert_eq!(arch_err.code, crate::api::Reason::NotAllowed);
    assert!(host.store().card(&t3).is_none());

    // Deleting the bot refuses restoring its deleted tab with BotNotFound and zero orphan.
    run(
        &host,
        ClientFrame::DeleteBot {
            machine: None,
            req_id: "r-del".into(),
            client_request_id: "c-del".into(),
            bot_id: bot.bot_id.clone(),
        },
    )
    .await
    .unwrap();
    let gone_err = host
        .restore_deleted_thread_with_bot_tab_cap(&t3_receipt.receipt_id, CAP)
        .await
        .unwrap_err();
    assert_eq!(gone_err.code, crate::api::Reason::BotNotFound);
    assert!(host.store().card(&t3).is_none());
    host.shutdown().await;
}
