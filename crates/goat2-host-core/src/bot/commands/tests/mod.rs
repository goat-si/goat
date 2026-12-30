mod auto_roster;
mod lifecycle;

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
