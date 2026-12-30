use super::*;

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
    assert!(!super::super::registry::is_safe_bot_id(
        &goat2_contracts::BotId::new("../escape")
    ));
    assert!(!super::super::registry::is_safe_bot_id(
        &goat2_contracts::BotId::new("a/b")
    ));
    assert!(!super::super::registry::is_safe_bot_id(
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
    crate::bot::routing::opened(host.clone(), worker_card.id.clone(), req.clone()).await;
    let item_id = crate::bot::decisions::item_id(&worker_card.id, &req);
    assert!(
        crate::bot::routing::route(&host, &item_id).is_none(),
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
    let existing_rev = super::super::list_bot_notes(&host, &bot_id)
        .await
        .expect("list bot notes before seed")
        .notes
        .expect("notes")
        .revision;
    super::super::write_bot_notes(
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

    super::super::archive_bot(&host, &bot_id)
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
    let routines_file = super::super::archived_routines_path(&host, &bot_id).unwrap();
    assert!(routines_file.exists());
    assert!(
        !super::super::load_archived_routines(&host, &bot_id).held_queue_by_archive,
        "archive_bot must not claim ownership of a pre-existing manual queue hold"
    );

    // Simulate a partial prior restore where archived_at was cleared on the profile while
    // archived-routines.json and the archived session thread were left behind.
    super::super::registry::update_bot(&host, &bot_id, |b| b.archived_at = None)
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
    let reply = super::super::restore_bot(&host, &bot_id)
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

    super::super::archive_bot(&host, &bot_id)
        .await
        .expect("archive before race");

    let (restore_res, delete_res) = tokio::join!(
        super::super::restore_bot(&host, &bot_id),
        super::super::delete_bot(&host, &bot_id),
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
            super::super::archive_bot(&host, &bot_id).await.unwrap();
            super::super::delete_bot(&host, &bot_id).await.unwrap();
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
        !super::super::BOT_LIFECYCLE_LOCKS
            .lock()
            .unwrap()
            .contains_key(&bot_id),
        "deleted bot's lifecycle lock entry should be removed"
    );
    host.shutdown().await;
}
