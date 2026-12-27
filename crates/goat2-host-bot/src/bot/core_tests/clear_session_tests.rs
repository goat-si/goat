//! Integration tests for `/clear` (`clear_session`), Bot Session Reset, and Bot Memory Reset
//! (`reset_bot_memory`). Moved from host-core: the hosts run the bot services (briefs).

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    BotId, ClientFrame, InputMode, LogEvent, ModelSelection, ProviderInstanceId, RuntimeMode,
    SessionClearReason, ThreadId, ThreadKind, ThreadStatus,
};

use crate::api::WsHost;
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeCall, FakeEngine, FakeScript};

fn seed_bot_and_global_memory(data_dir: &Path) {
    let mem_root = data_dir.join("memory");
    std::fs::create_dir_all(mem_root.join("bots/goat/episodic/2026-12-11")).unwrap();
    std::fs::create_dir_all(mem_root.join("bots/other-bot")).unwrap();
    std::fs::write(
        mem_root.join("MEMORY.md"),
        "# Global Rules\n- GlobalRuleKeepMarker101\n",
    )
    .unwrap();
    std::fs::write(
        mem_root.join("USER.md"),
        "# User Profile\n- UserProfileKeepMarker202\n",
    )
    .unwrap();
    std::fs::write(
        mem_root.join("bots/goat/MEMORY.md"),
        "# GOAT Bot Memory\n- GoatBotSecretNote303\n",
    )
    .unwrap();
    std::fs::write(
        mem_root.join("bots/goat/episodic/2026-12-11/dev-1.md"),
        "# 2026-12-11\n- GoatBotEpisodic404\n",
    )
    .unwrap();
    std::fs::write(
        mem_root.join("bots/other-bot/MEMORY.md"),
        "# Other Bot Memory\n- OtherBotKeepMarker505\n",
    )
    .unwrap();
}

/// Host options with the bot services installed.
fn bot_options(data_dir: &Path) -> HostOptions {
    let mut opts = HostOptions::new(data_dir.to_path_buf(), 1, "t".into(), "/tmp".into());
    opts.bot_runtime = Some(crate::BotService::FACTORY);
    opts
}

async fn open_host(data_dir: &Path) -> (Host, Arc<FakeEngine>) {
    seed_bot_and_global_memory(data_dir);
    let fake = Arc::new(FakeEngine::new(FakeScript {
        auto_finish: true,
        ..Default::default()
    }));
    let mut caps = crate::engine::codex::codex_capabilities();
    caps.sessions.supports_provider_switching_via_handoff = true;
    fake.set_capabilities(caps);
    let (store, _) = crate::store::LaneAStore::open(data_dir).unwrap();
    let host = Host::open(
        bot_options(data_dir),
        Arc::new(store),
        fake.clone(),
        crate::stall::StallRecorder::open(data_dir).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    host.command(ClientFrame::SetProviderInstance {
        req_id: "r-prov".into(),
        client_request_id: "c-prov-codex-2".into(),
        instance_id: ProviderInstanceId::new("codex-2"),
        driver: "codex".into(),
        acp_agent_id: None,
        enabled: true,
        display_name: Some("Codex Account 2".into()),
        config: Default::default(),
        environment: Vec::new(),
        create_only: false,
        machine: None,
    })
    .await
    .unwrap();
    host.memory_service().rebuild_index().await.unwrap();
    (host, fake)
}

async fn wait_for(deadline: Duration, mut pred: impl FnMut() -> bool) -> bool {
    let start = tokio::time::Instant::now();
    while start.elapsed() < deadline {
        if pred() {
            return true;
        }
        // discipline-allow: test-fixed-sleep polling interval inside bounded wait_for predicate loop
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    pred()
}

async fn start_user_thread(host: &Host, label: &str) -> ThreadId {
    host.command(ClientFrame::StartThread {
        additional_workspace_roots: None,
        context_records: None,
        interaction_mode: None,
        attachments: None,
        machine: None,
        req_id: "r".into(),
        client_request_id: format!("{label}-create"),
        kind: ThreadKind::User,
        title: Some(label.into()),
        bot_id: None,
        parent: None,
        side_chat_of: None,
        model_selection: Some(ModelSelection {
            instance_id: ProviderInstanceId::new("codex"),
            model: "gpt-5".into(),
            options: None,
        }),
        runtime_mode: Some(RuntimeMode::FullAccess),
        cwd: Some("/tmp".into()),
        text: None,
        mode: None,
        workspace_strategy: None,
        project_id: None,
    })
    .await
    .unwrap()
    .thread_id
    .unwrap()
}

async fn send_message(host: &Host, thread: &ThreadId, key: &str, text: &str) {
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: format!("{thread}-{key}"),
        thread_id: thread.clone(),
        text: text.into(),
        mode: InputMode::Followup,
        attachments: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
        workspace_strategy: None,
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn clear_session_rotates_provider_session_emits_divider_and_blocks_pre_clear_handoff_leak() {
    let dir = tempfile::tempdir().unwrap();
    let (host, fake) = open_host(dir.path()).await;
    let thread = start_user_thread(&host, "clear-regular").await;

    // 1. Run a turn before /clear containing a secret canary token.
    send_message(&host, &thread, "m1", "PRE_CLEAR_SECRET_CANARY_9991").await;
    assert!(
        wait_for(Duration::from_secs(5), || {
            host.store()
                .card(&thread)
                .is_some_and(|c| c.status == ThreadStatus::Idle && c.engine_ref.is_some())
        })
        .await,
        "first turn must finish with an engine_ref"
    );
    let old_ref = host.store().card(&thread).unwrap().engine_ref.unwrap();

    // 2. Execute /clear (clear_session).
    let cleared = host
        .command(ClientFrame::ClearSession {
            req_id: "r-clear".into(),
            client_request_id: "c-clear-1".into(),
            thread_id: thread.clone(),
            reason: Some(SessionClearReason::UserClear),
            machine: None,
        })
        .await
        .expect("clear_session must succeed")
        .session_cleared
        .expect("session_cleared payload");
    assert_eq!(cleared.thread_id, thread);
    assert_eq!(cleared.reason, SessionClearReason::UserClear);

    // Card engine_ref is cleared and durable log holds SessionCleared while preserving prior lines.
    let card_after_clear = host.store().card(&thread).unwrap();
    assert!(
        card_after_clear.engine_ref.is_none(),
        "clear_session must clear card.engine_ref"
    );
    let (lines, _) = host.store().read_page(&thread, u64::MAX, 100).unwrap();
    assert!(
        lines.iter().any(|l| matches!(
            &l.event,
            LogEvent::InputAccepted(i) if i.text.contains("PRE_CLEAR_SECRET_CANARY_9991")
        )),
        "prior transcript must stay preserved in goat.jsonl"
    );
    assert!(
        lines.iter().any(|l| matches!(
            &l.event,
            LogEvent::SessionCleared(sc) if sc.reason == SessionClearReason::UserClear
        )),
        "session.cleared divider must be persisted"
    );

    // 3. Switch provider AFTER /clear -> verify handoff sends ZERO pre-/clear messages!
    let turn_calls_before = fake.calls().len();
    host.command(ClientFrame::ChangeThread {
        req_id: "r-switch".into(),
        client_request_id: "c-switch-1".into(),
        thread_id: thread.clone(),
        machine: None,
        model_selection: Some(ModelSelection {
            instance_id: ProviderInstanceId::new("codex-2"),
            model: "gpt-5".into(),
            options: None,
        }),
        runtime_mode: None,
        interaction_mode: None,
        follow_up_mode: None,
    })
    .await
    .expect("provider switch after /clear must succeed");

    send_message(&host, &thread, "m2", "POST_CLEAR_FRESH_PROMPT_1112").await;
    assert!(
        wait_for(Duration::from_secs(5), || {
            let calls = fake.calls();
            calls.len() > turn_calls_before
                && host
                    .store()
                    .card(&thread)
                    .is_some_and(|c| c.status == ThreadStatus::Idle && c.engine_ref.is_some())
        })
        .await,
        "post-clear turn on new provider must complete"
    );

    let new_ref = host.store().card(&thread).unwrap().engine_ref.unwrap();
    assert_ne!(
        new_ref.id, old_ref.id,
        "post-clear turn must run on a brand-new provider session"
    );

    // Inspect EVERY call after /clear: zero resume of old_ref and zero pre-clear canary leak!
    let post_calls = &fake.calls()[turn_calls_before..];
    for call in post_calls {
        match call {
            FakeCall::Start { resume, .. } => {
                assert!(
                    resume.is_none(),
                    "post-clear session start must have resume == None, got {resume:?}"
                );
            }
            FakeCall::Turn { texts, .. } => {
                let joined = texts.join("\n");
                assert!(
                    joined.contains("POST_CLEAR_FRESH_PROMPT_1112"),
                    "expected new prompt in turn text: {joined}"
                );
                assert!(
                    !joined.contains("PRE_CLEAR_SECRET_CANARY_9991"),
                    "pre-/clear user message leaked into post-clear context: {joined}"
                );
            }
            _ => {}
        }
    }
}

#[tokio::test]
async fn bot_session_reset_clears_bot_context_tail_while_keeping_bot_memory_and_config() {
    let dir = tempfile::tempdir().unwrap();
    let (host, fake) = open_host(dir.path()).await;
    let main_bot = host.bot(&BotId::new("goat")).expect("main bot");
    let bot_thread = main_bot.session_thread_id.clone();

    // 1. Send a pre-clear message to the bot.
    send_message(&host, &bot_thread, "b1", "BOT_PRE_CLEAR_CANARY_7771").await;
    assert!(
        wait_for(Duration::from_secs(5), || {
            host.store()
                .card(&bot_thread)
                .is_some_and(|c| c.status == ThreadStatus::Idle && c.engine_ref.is_some())
        })
        .await,
        "bot turn 1 must finish"
    );
    let old_ref = host.store().card(&bot_thread).unwrap().engine_ref.unwrap();

    // 2. Reset bot session.
    let reset = host
        .command(ClientFrame::ClearSession {
            req_id: "r-bot-clear".into(),
            client_request_id: "c-bot-clear-1".into(),
            thread_id: bot_thread.clone(),
            reason: Some(SessionClearReason::BotSessionReset),
            machine: None,
        })
        .await
        .expect("bot clear_session")
        .session_cleared
        .unwrap();
    assert_eq!(reset.reason, SessionClearReason::BotSessionReset);

    // Bot durable memory and profile stay 100% intact.
    assert!(host.bot(&BotId::new("goat")).is_some());
    assert!(
        dir.path().join("memory/bots/goat/MEMORY.md").exists(),
        "bot session reset must NOT wipe durable bot memory"
    );

    // 3. Next bot message must start a fresh engine session whose brief contains ZERO pre-clear tail!
    let calls_before = fake.calls().len();
    send_message(&host, &bot_thread, "b2", "BOT_POST_CLEAR_PROMPT_8882").await;
    assert!(
        wait_for(Duration::from_secs(5), || {
            let calls = fake.calls();
            calls.len() > calls_before
                && host
                    .store()
                    .card(&bot_thread)
                    .is_some_and(|c| c.status == ThreadStatus::Idle && c.engine_ref.is_some())
        })
        .await,
        "bot turn 2 must finish"
    );
    let new_ref = host.store().card(&bot_thread).unwrap().engine_ref.unwrap();
    assert_ne!(
        new_ref.id, old_ref.id,
        "bot must start a fresh provider session"
    );

    let turn_texts: Vec<String> = fake.calls()[calls_before..]
        .iter()
        .filter_map(|c| match c {
            FakeCall::Turn { texts, .. } => Some(texts.join("\n")),
            _ => None,
        })
        .collect();
    assert!(!turn_texts.is_empty(), "expected a post-reset bot turn");
    for text in &turn_texts {
        assert!(text.contains("BOT_POST_CLEAR_PROMPT_8882"));
        assert!(
            !text.contains("BOT_PRE_CLEAR_CANARY_7771"),
            "pre-reset bot message leaked into fresh bot brief tail: {text}"
        );
    }
}

#[tokio::test]
async fn reset_bot_memory_wipes_only_target_bot_and_withdraws_live_session_memory() {
    let dir = tempfile::tempdir().unwrap();
    let (host, fake) = open_host(dir.path()).await;
    let main_bot = host.bot(&BotId::new("goat")).expect("main bot");
    let bot_thread = main_bot.session_thread_id.clone();

    // Start a live bot session so it holds injected bot memory.
    send_message(&host, &bot_thread, "m1", "Hello bot before memory wipe").await;
    assert!(
        wait_for(Duration::from_secs(5), || {
            host.store()
                .card(&bot_thread)
                .is_some_and(|c| c.status == ThreadStatus::Idle && c.engine_ref.is_some())
        })
        .await,
        "bot turn must finish with a live session"
    );
    let old_ref = host.store().card(&bot_thread).unwrap().engine_ref.unwrap();

    // Execute reset_bot_memory for "goat".
    let res = host
        .command(ClientFrame::ResetBotMemory {
            expected_pool_owner: None,
            req_id: "r-mem-reset".into(),
            client_request_id: "c-mem-reset-1".into(),
            bot_id: BotId::new("goat"),
            machine: None,
        })
        .await
        .expect("reset_bot_memory must succeed")
        .bot_memory_reset
        .expect("bot_memory_reset payload");

    assert_eq!(res.bot_id.as_str(), "goat");
    assert!(
        res.removed_files
            .contains(&"bots/goat/MEMORY.md".to_owned())
    );
    assert!(
        res.removed_files
            .contains(&"bots/goat/episodic/2026-12-11/dev-1.md".to_owned())
    );
    assert!(
        res.sessions_invalidated >= 1,
        "live bot session must be invalidated"
    );

    // Target bot memory is gone; global & other bot memory remain untouched.
    assert!(!dir.path().join("memory/bots/goat/MEMORY.md").exists());
    assert!(
        !dir.path()
            .join("memory/bots/goat/episodic/2026-12-11/dev-1.md")
            .exists()
    );
    assert!(dir.path().join("memory/MEMORY.md").exists());
    assert!(dir.path().join("memory/USER.md").exists());
    assert!(dir.path().join("memory/bots/other-bot/MEMORY.md").exists());

    // Live session must receive EngineSession::withdraw_memory!
    assert!(
        wait_for(Duration::from_secs(5), || !fake.withdrawals().is_empty()).await,
        "reset_bot_memory must trigger withdraw_memory on live bot session"
    );

    // Next turn on the bot MUST rotate to a fresh session and contain ZERO wiped bot memory!
    let starts_before = fake.start_instructions().len();
    let calls_before = fake.calls().len();
    send_message(
        &host,
        &bot_thread,
        "m2",
        "What do you remember about me now?",
    )
    .await;
    assert!(
        wait_for(Duration::from_secs(5), || {
            let calls = fake.calls();
            calls.len() > calls_before
                && host
                    .store()
                    .card(&bot_thread)
                    .is_some_and(|c| c.status == ThreadStatus::Idle && c.engine_ref.is_some())
        })
        .await,
        "post-memory-reset turn must finish"
    );
    let new_ref = host.store().card(&bot_thread).unwrap().engine_ref.unwrap();
    assert_ne!(
        new_ref.id, old_ref.id,
        "bot must rotate to a fresh provider session after memory reset"
    );
    for instr in fake.start_instructions()[starts_before..].iter().flatten() {
        let joined = format!("{instr:?}");
        assert!(
            !joined.contains("GoatBotSecretNote303"),
            "wiped bot memory leaked into new session instructions"
        );
    }
    for call in &fake.calls()[calls_before..] {
        if let FakeCall::Turn { texts, .. } = call {
            let joined = texts.join("\n");
            assert!(
                !joined.contains("GoatBotSecretNote303"),
                "wiped bot memory leaked into new session brief: {joined}"
            );
        }
    }
}

#[tokio::test]
async fn reset_bot_memory_invalidates_stopped_session_across_host_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (host, _fake) = open_host(dir.path()).await;
    let bot_thread = host
        .bot(&BotId::new("goat"))
        .expect("main bot")
        .session_thread_id;

    // 1. Run a turn so `card.engine_ref` is durably persisted.
    send_message(&host, &bot_thread, "r1", "Before restart and memory wipe").await;
    assert!(
        wait_for(Duration::from_secs(5), || {
            host.store()
                .card(&bot_thread)
                .is_some_and(|c| c.status == ThreadStatus::Idle && c.engine_ref.is_some())
        })
        .await,
        "turn 1 must finish"
    );
    let old_ref = host.store().card(&bot_thread).unwrap().engine_ref.unwrap();

    // 2. Shut down the host completely (no live sessions remain).
    host.shutdown().await;
    drop(host);

    // 3. Reopen the host (stopped session) and run `reset_bot_memory` while NO actor is live.
    let fake2 = Arc::new(FakeEngine::new(FakeScript {
        auto_finish: true,
        ..Default::default()
    }));
    let (store2, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host2 = Host::open(
        bot_options(dir.path()),
        Arc::new(store2),
        fake2.clone(),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host2.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host2.start(&[]).await.unwrap();

    let res = host2
        .command(ClientFrame::ResetBotMemory {
            expected_pool_owner: None,
            req_id: "r-stopped-reset".into(),
            client_request_id: "c-stopped-reset-1".into(),
            bot_id: BotId::new("goat"),
            machine: None,
        })
        .await
        .expect("reset_bot_memory on stopped session")
        .bot_memory_reset
        .unwrap();
    assert!(
        res.sessions_invalidated >= 1,
        "stopped bot thread with durable engine_ref must be counted as invalidated"
    );

    // 4. Next turn MUST start with `resume == None` and a brand-new `engine_ref`!
    send_message(&host2, &bot_thread, "r2", "After restart and memory wipe").await;
    assert!(
        wait_for(Duration::from_secs(5), || {
            host2.store().card(&bot_thread).is_some_and(|c| {
                c.status == ThreadStatus::Idle
                    && c.engine_ref.as_ref().is_some_and(|r| r.id != old_ref.id)
            })
        })
        .await,
        "post-restart turn must rotate to a brand-new engine session"
    );
    for call in fake2.calls() {
        if let FakeCall::Start { resume, .. } = call {
            assert!(
                resume.is_none(),
                "stopped session must NOT resume pre-wipe engine_ref after host restart: {resume:?}"
            );
        }
    }
    host2.shutdown().await;
}

#[tokio::test]
async fn fork_history_stops_at_ancestor_clear_boundary_without_leaking_grandparent() {
    let dir = tempfile::tempdir().unwrap();
    let (host, _fake) = open_host(dir.path()).await;

    // 1. Grandparent thread has a secret pre-clear message.
    let gp = start_user_thread(&host, "grandparent").await;
    send_message(&host, &gp, "gp1", "GRANDPARENT_PRE_CLEAR_LEAK_5551").await;
    assert!(
        wait_for(Duration::from_secs(5), || {
            host.store()
                .card(&gp)
                .is_some_and(|c| c.status == ThreadStatus::Idle && c.engine_ref.is_some())
        })
        .await
    );

    // 2. Fork grandparent -> parent.
    let parent = host
        .command(ClientFrame::ForkThread {
            capabilities: None,
            req_id: "r-f1".into(),
            client_request_id: "c-f1".into(),
            thread_id: gp.clone(),
            parent: None,
            run_id: None,
            title: None,
            worktree: None,
            machine: None,
        })
        .await
        .expect("fork parent")
        .thread_id
        .unwrap();

    // 3. Run /clear on parent, then send a post-clear message on parent.
    host.command(ClientFrame::ClearSession {
        req_id: "r-c1".into(),
        client_request_id: "c-c1".into(),
        thread_id: parent.clone(),
        reason: Some(SessionClearReason::UserClear),
        machine: None,
    })
    .await
    .expect("clear parent");
    send_message(&host, &parent, "p2", "PARENT_POST_CLEAR_VISIBLE_6662").await;
    assert!(
        wait_for(Duration::from_secs(5), || {
            host.store()
                .card(&parent)
                .is_some_and(|c| c.status == ThreadStatus::Idle && c.engine_ref.is_some())
        })
        .await
    );

    // 4. Fork parent -> child, run a turn on child (no /clear on child), then fork child -> grandchild.
    //    Inspect portable_context for grandchild: MUST exercise the ancestor loop through `parent`,
    //    stop at `parent`'s /clear boundary, and leak ZERO `gp` pre-clear messages!
    let child = host
        .command(ClientFrame::ForkThread {
            capabilities: None,
            req_id: "r-f2".into(),
            client_request_id: "c-f2".into(),
            thread_id: parent.clone(),
            parent: None,
            run_id: None,
            title: None,
            worktree: None,
            machine: None,
        })
        .await
        .expect("fork child")
        .thread_id
        .unwrap();
    send_message(&host, &child, "ch1", "CHILD_VISIBLE_7773").await;
    assert!(
        wait_for(Duration::from_secs(5), || {
            host.store()
                .card(&child)
                .is_some_and(|c| c.status == ThreadStatus::Idle && c.engine_ref.is_some())
        })
        .await
    );

    let grandchild = host
        .command(ClientFrame::ForkThread {
            capabilities: None,
            req_id: "r-f3".into(),
            client_request_id: "c-f3".into(),
            thread_id: child.clone(),
            parent: None,
            run_id: None,
            title: None,
            worktree: None,
            machine: None,
        })
        .await
        .expect("fork grandchild")
        .thread_id
        .unwrap();

    let gc_card = host.store().card(&grandchild).unwrap();
    let fork_link = gc_card
        .forked_from
        .expect("grandchild must have forked_from");
    let (source_lines, _) = host
        .store()
        .read_page(&fork_link.thread_id, u64::MAX, 200)
        .unwrap();
    let portable = goat2_host_ports::core::fork::history::portable_context(
        host.store().as_ref(),
        &fork_link,
        &source_lines,
        Some(32_000),
    )
    .expect("portable_context");
    assert!(
        portable.contains("PARENT_POST_CLEAR_VISIBLE_6662")
            && portable.contains("CHILD_VISIBLE_7773"),
        "expected post-clear parent and child messages in grandchild portable context: {portable}"
    );
    assert!(
        !portable.contains("GRANDPARENT_PRE_CLEAR_LEAK_5551"),
        "grandparent pre-clear message leaked past ancestor /clear boundary: {portable}"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn reset_bot_memory_recovers_in_progress_fence_on_host_startup() {
    let dir = tempfile::tempdir().unwrap();
    let bot_thread = {
        let (host, _fake) = open_host(dir.path()).await;
        let bot_thread = host
            .bot(&BotId::new("goat"))
            .expect("main bot")
            .session_thread_id;
        host.shutdown().await;
        drop(host);
        bot_thread
    };

    // Seed bot memory + legacy notes + simulate a crash immediately after `begin_reset`
    // (`in_progress == true` BEFORE memory store wipe or legacy cleanup ran).
    let bot_mem = dir.path().join("memory/bots/goat/MEMORY.md");
    std::fs::create_dir_all(bot_mem.parent().unwrap()).unwrap();
    std::fs::write(&bot_mem, "# Bot\n- CrashMidResetSecret888\n").unwrap();
    let legacy_notes = dir.path().join("bots/goat/MEMORY.md");
    std::fs::create_dir_all(legacy_notes.parent().unwrap()).unwrap();
    std::fs::write(&legacy_notes, "# Legacy\n- LegacySecret999\n").unwrap();
    goat2_host_ports::core::bot_reset_fence::begin_reset(
        dir.path(),
        "goat",
        ["stale-ref-before-crash".to_owned()],
    )
    .expect("write in-progress fence");
    assert!(goat2_host_ports::core::bot_reset_fence::is_in_progress(
        dir.path(),
        "goat"
    ));

    // Reopening the host must automatically complete the interrupted reset, remove bot memory
    // and legacy notes, clear `in_progress`, and allow fresh bot turns cleanly.
    let (host2, fake2) = open_host(dir.path()).await;
    assert!(
        !goat2_host_ports::core::bot_reset_fence::is_in_progress(dir.path(), "goat"),
        "startup recovery must clear in_progress fence"
    );
    assert!(
        goat2_host_ports::core::bot_reset_fence::invalidates_ref(
            dir.path(),
            "goat",
            "stale-ref-before-crash"
        ),
        "startup recovery must preserve invalidated pre-crash engine refs"
    );
    assert!(!bot_mem.exists(), "startup recovery must wipe bot memory");
    assert!(
        !legacy_notes.exists(),
        "startup recovery must remove legacy bot notes"
    );

    send_message(&host2, &bot_thread, "recover-1", "Hello after recovery").await;
    assert!(
        wait_for(Duration::from_secs(5), || {
            !fake2.calls().is_empty()
                && host2
                    .store()
                    .card(&bot_thread)
                    .is_some_and(|c| c.status == ThreadStatus::Idle && c.engine_ref.is_some())
        })
        .await,
        "bot must not be wedged after startup crash recovery"
    );
    host2.shutdown().await;
}

/// Seeds a legacy conflict directory whose slug (`bots__goat__routines__daily.md`) cannot be
/// attributed to a single bot, so the memory store's reset preflight refuses before any mutation.
fn seed_ambiguous_goat_conflict(data_dir: &Path) {
    let conflict_dir = data_dir
        .join("memory")
        .join("conflicts")
        .join("bots__goat__routines__daily.md");
    std::fs::create_dir_all(&conflict_dir).unwrap();
    std::fs::write(
        conflict_dir.join("1000-0-peer.md"),
        "# Conflict\n- AmbiguousConflictKeep777\n",
    )
    .unwrap();
}

#[tokio::test]
async fn reset_bot_memory_refused_before_wipe_lifts_fence_and_bot_keeps_working() {
    let dir = tempfile::tempdir().unwrap();
    let bot_thread = {
        let (host, fake) = open_host(dir.path()).await;
        let bot_thread = host
            .bot(&BotId::new("goat"))
            .expect("main bot")
            .session_thread_id;
        seed_ambiguous_goat_conflict(dir.path());

        let refused = host
            .command(ClientFrame::ResetBotMemory {
                expected_pool_owner: None,
                req_id: "r-mem-reset-refused".into(),
                client_request_id: "c-mem-reset-refused".into(),
                bot_id: BotId::new("goat"),
                machine: None,
            })
            .await;
        assert!(
            refused.is_err(),
            "an ambiguous conflict must refuse the reset"
        );
        assert!(
            !goat2_host_ports::core::bot_reset_fence::is_in_progress(dir.path(), "goat"),
            "a reset refused before any memory change must lift its in_progress fence"
        );
        assert!(
            dir.path().join("memory/bots/goat/MEMORY.md").exists(),
            "a refused reset must not delete bot memory"
        );

        let calls_before = fake.calls().len();
        send_message(
            &host,
            &bot_thread,
            "after-refused",
            "Hello after refused reset",
        )
        .await;
        assert!(
            wait_for(Duration::from_secs(5), || {
                fake.calls().len() > calls_before
                    && host
                        .store()
                        .card(&bot_thread)
                        .is_some_and(|c| c.status == ThreadStatus::Idle && c.engine_ref.is_some())
            })
            .await,
            "the bot must keep answering after a refused memory reset"
        );
        host.shutdown().await;
        drop(host);
        bot_thread
    };

    // A restart must neither find a stuck fence nor finish the refused wipe on its own.
    let (host2, fake2) = open_host(dir.path()).await;
    assert!(!goat2_host_ports::core::bot_reset_fence::is_in_progress(
        dir.path(),
        "goat"
    ));
    assert!(
        dir.path()
            .join("memory/conflicts/bots__goat__routines__daily.md/1000-0-peer.md")
            .exists(),
        "startup must not touch the conflict the refused reset left alone"
    );
    let calls_before = fake2.calls().len();
    send_message(&host2, &bot_thread, "after-restart", "Hello after restart").await;
    assert!(
        wait_for(Duration::from_secs(5), || {
            fake2.calls().len() > calls_before
                && host2
                    .store()
                    .card(&bot_thread)
                    .is_some_and(|c| c.status == ThreadStatus::Idle && c.engine_ref.is_some())
        })
        .await,
        "the bot must answer after a restart that follows a refused reset"
    );
    host2.shutdown().await;
}

#[tokio::test]
async fn bot_turn_waits_without_starting_engines_while_reset_in_progress() {
    let dir = tempfile::tempdir().unwrap();
    let (host, fake) = open_host(dir.path()).await;
    let bot_thread = host
        .bot(&BotId::new("goat"))
        .expect("main bot")
        .session_thread_id;

    // A reset is in progress (its fence is up, the wipe has not finished yet).
    let epoch =
        goat2_host_ports::core::bot_reset_fence::begin_reset(dir.path(), "goat", Vec::new())
            .expect("write in-progress fence");
    let starts_before = fake.start_instructions().len();
    send_message(&host, &bot_thread, "during-reset", "Hello during reset").await;

    // Negative check over a bounded window: no provider session may start for the bot while the
    // fence is up (before the fix every start was shut down and retried at once).
    assert!(
        !wait_for(Duration::from_millis(1500), || {
            fake.start_instructions().len() > starts_before
        })
        .await,
        "a bot turn must not start provider sessions while its memory reset is in progress \
         (started {} times)",
        fake.start_instructions().len() - starts_before
    );
    assert!(
        host.store()
            .card(&bot_thread)
            .is_some_and(|c| c.engine_ref.is_none()),
        "the queued turn must not have run yet"
    );

    // The reset finishes: the queued turn runs on its own.
    goat2_host_ports::core::bot_reset_fence::finish_reset(dir.path(), "goat", epoch)
        .expect("finish fence");
    assert!(
        wait_for(Duration::from_secs(5), || {
            host.store()
                .card(&bot_thread)
                .is_some_and(|c| c.status == ThreadStatus::Idle && c.engine_ref.is_some())
        })
        .await,
        "the queued bot turn must run once the reset finishes"
    );
    assert_eq!(
        fake.start_instructions().len() - starts_before,
        1,
        "the queued turn must start exactly one provider session"
    );
    host.shutdown().await;
}

/// #5253 review P2: a session that finishes starting after a bot memory reset is stale and is shut
/// down unregistered. That shutdown may wait on the provider, so it must not hold the memory send
/// fence: a memory or capability change (`send_fence_pause`, bounded at 5 s) would otherwise be
/// refused for as long as the engine takes to stop.
#[tokio::test]
async fn a_stale_start_shuts_down_its_engine_without_holding_the_memory_send_fence() {
    let dir = tempfile::tempdir().unwrap();
    let (host, fake) = open_host(dir.path()).await;
    let bot_thread = host
        .bot(&BotId::new("goat"))
        .expect("main bot")
        .session_thread_id;
    fake.hold_starts(true);
    send_message(&host, &bot_thread, "held", "Hello while the start is held").await;
    assert!(
        wait_for(Duration::from_secs(10), || fake.starts_in_flight() == 1).await,
        "the bot session start waits for its engine"
    );
    tokio::time::timeout(
        Duration::from_secs(30),
        host.command(ClientFrame::ResetBotMemory {
            expected_pool_owner: None,
            req_id: "r-stale-start".into(),
            client_request_id: "c-stale-start".into(),
            bot_id: BotId::new("goat"),
            machine: None,
        }),
    )
    .await
    .expect("the reset does not wait for the held start")
    .expect("reset_bot_memory succeeds");
    // The engine started under the pre-reset memory: the actor shuts it down, and that shutdown
    // never finishes.
    fake.hang_shutdown(&bot_thread);
    fake.hold_starts(false);
    tokio::time::timeout(Duration::from_secs(10), fake.shutdown_hanging(&bot_thread))
        .await
        .expect("the stale session's shutdown began");
    let pause = host.memory_service().send_fence_pause().await;
    assert!(
        pause.is_some(),
        "a policy change was refused while a stale engine shutdown held the send fence"
    );
    // The actor still waits on the hanging shutdown, so the host is dropped with the runtime.
}

#[tokio::test]
async fn startup_recovery_keeps_the_fence_when_the_interrupted_wipe_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let bot_thread = {
        let (host, _fake) = open_host(dir.path()).await;
        let bot_thread = host
            .bot(&BotId::new("goat"))
            .expect("main bot")
            .session_thread_id;
        host.shutdown().await;
        drop(host);
        bot_thread
    };
    // A crash right after `begin_reset`, with a conflict the wipe's preflight refuses.
    seed_ambiguous_goat_conflict(dir.path());
    goat2_host_ports::core::bot_reset_fence::begin_reset(dir.path(), "goat", Vec::new())
        .expect("write in-progress fence");

    // Recovery cannot prove memory is untouched (the store may have replayed a partial wipe at
    // open), so the fence stays up and the bot waits without starting engines.
    let (host, fake) = open_host(dir.path()).await;
    assert!(
        goat2_host_ports::core::bot_reset_fence::is_in_progress(dir.path(), "goat"),
        "startup recovery must keep the fence when it cannot finish the wipe"
    );
    let starts_before = fake.start_instructions().len();
    send_message(&host, &bot_thread, "after-crash", "Hello after crash").await;
    assert!(
        !wait_for(Duration::from_millis(1500), || {
            fake.start_instructions().len() > starts_before
        })
        .await,
        "a fenced bot must not start provider sessions after startup recovery"
    );

    // A live retry refused the same way must not lift the fence the unfinished reset left: its
    // missing journal does not prove the earlier wipe left memory untouched.
    let retry = host
        .command(ClientFrame::ResetBotMemory {
            expected_pool_owner: None,
            req_id: "r-mem-reset-retry".into(),
            client_request_id: "c-mem-reset-retry".into(),
            bot_id: BotId::new("goat"),
            machine: None,
        })
        .await;
    assert!(
        retry.is_err(),
        "the retry must be refused by the same conflict"
    );
    assert!(
        goat2_host_ports::core::bot_reset_fence::is_in_progress(dir.path(), "goat"),
        "a refused retry must keep the fence of an unfinished earlier reset"
    );
    host.shutdown().await;
}
