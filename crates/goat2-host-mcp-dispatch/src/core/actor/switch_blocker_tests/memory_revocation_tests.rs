#[tokio::test]
async fn engine_start_injects_goat_scratch_into_launch_env() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let home = tmp.path().join("home");
    let root = tmp.path().join("repo");
    let wt = tmp.path().join("worktrees/repo/feat-scratch");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&wt).unwrap();

    let (store, _) = crate::store::LaneAStore::open(&data).unwrap();
    let fake = Arc::new(crate::engine::fake::FakeEngine::new(
        crate::engine::fake::FakeScript::default(),
    ));
    let mut opts =
        crate::core::HostOptions::new(data.clone(), 1, "t".into(), wt.display().to_string());
    opts.skills_home_dir = Some(home.clone());
    let host = crate::core::Host::open(
        opts,
        Arc::new(store),
        fake.clone(),
        crate::stall::StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();

    let tid = ThreadId::new("thr-engine-scratch");
    host.create(
        &tid,
        goat2_contracts::ThreadCreated {
            capability_ceiling: None,
            kind: ThreadKind::User,
            title: "Engine Scratch".into(),
            project_id: None,
            bot_id: None,
            parent: None,
            launched_by: None,
            side_chat_of: None,
            forked_from: None,
            engine_ref: None,
            workspace: Some(goat2_contracts::ThreadWorkspace {
                mode: goat2_contracts::ThreadEnvMode::Worktree,
                root: root.display().to_string(),
                worktree_path: Some(wt.display().to_string()),
                branch: Some("feat-scratch".into()),
                base_ref: Some("main".into()),
                managed: true,
                preparation: None,
                note: None,
                repository: None,
                same_repository: None,
            }),
            client_request_id: None,
            request_hash: None,
            engine: goat2_contracts::EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "codex".into(),
                model_selection: goat2_contracts::ModelSelection {
                    instance_id: "codex".into(),
                    model: "m".into(),
                    options: None,
                },
                runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
                cwd: wt.display().to_string(),
            },
            follow_up_mode: goat2_contracts::FollowUpMode::Steer,
            bot_work_kind: None,
 google_workspace_connectors: None,

        },
    )
    .unwrap();

    let _ack = crate::core::commands::ask(&host, &tid, |tx| {
        Msg::Input(
            NewInput {
                context_records: Vec::new(),
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                from: InputSource::User,
                kind: None,
                source: None,
                request_hash: None,
                mode: Some(InputMode::Followup),
                text: "check scratch".into(),
                attachments: Vec::new(),
                client_request_id: "engine-scratch-1".into(),
                caller_run: None,
                target_boundary: None,
                model_override: None,
                quoted_message: None, trigger: None,
            },
            tx,
        )
    })
    .await
    .unwrap();

    let deadline = Instant::now() + std::time::Duration::from_secs(10);
    while Instant::now() < deadline && fake.start_targets().is_empty() {
        // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let target = fake
        .start_targets()
        .into_iter()
        .next()
        .flatten()
        .expect("engine start target must be captured");
    let launch = target
        .launch
        .expect("engine launch spec must include GOAT_SCRATCH");
    let expected = crate::worktree::directory::resolve_worktree_scratch_dir(
        Some(&home),
        &data.join("worktrees"),
        &wt,
    )
    .unwrap();
    assert_eq!(
        launch.env.get("GOAT_SCRATCH").map(String::as_str),
        Some(expected.to_string_lossy().as_ref())
    );
    assert!(expected.is_dir());

    // Non-worktree threads (no worktree_path) must not create unmanaged scratch dirs.
    assert_eq!(
        resolve_thread_scratch_dir(None, home.to_str().unwrap(), Some(&home), &data),
        None
    );

    host.shutdown().await;
}

/// P0-01.8 review r1 P1: the bot brief's standing notes, gathered before the person turned
/// memory off, are taken out of the turn before it is sent.
#[tokio::test]
async fn a_bot_brief_drops_its_notes_when_memory_is_turned_off_before_the_send() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::FakeEngine;
    use goat2_contracts::{ClientFrame, InputMode};
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(FakeEngine::new(Default::default()));
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions {
            bot_runtime: Some(goat2_host_bot::BotService::FACTORY),
            ..HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into())
        },
        Arc::new(store),
        fake.clone(),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let main = host.bots_snapshot()[0].clone();
    // A legacy standing note, not yet migrated: the session's L1 does not carry it, so the
    // brief's Standing notes deliver it (the brief migrates it as it reads it).
    let legacy = crate::bot::notes::legacy_notes_path(dir.path(), main.bot_id.as_str());
    crate::bot::notes::append(&legacy, "NOTE_FENCED_BY_PAUSE", "2026-12-01", None, None).unwrap();
    let tid = main.session_thread_id.clone();
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    super::super::commands::MEMORY_TEST_PAUSE
        .lock()
        .unwrap()
        .insert(
            format!("recall-pause:{tid}"),
            super::super::commands::MergeTestPause {
                entered: entered_tx,
                release: release_rx,
            },
        );
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: "bot-notes-pause-1".into(),
        thread_id: tid.clone(),
        text: "deploy now please".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(10), entered_rx)
        .await
        .expect("the turn was prepared")
        .unwrap();
    host.secrets_state().memory().update_settings(false, false);
    release_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.active_turn(&tid).is_none() {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the turn started");
    let turn = fake.turn_texts(&tid)[0].clone();
    assert!(
        !turn.contains("NOTE_FENCED_BY_PAUSE"),
        "bot notes sent after memory was turned off: {turn}"
    );
    assert!(turn.contains("## Standing notes\n(none)"), "{turn}");
    assert!(turn.contains("deploy now please"), "{turn}");
    host.shutdown().await;
}

#[tokio::test]
async fn personal_memory_revocation_during_a_running_turn_withholds_shared_memory() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::FakeEngine;
    use goat2_contracts::{ClientFrame, InputMode};
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("memory")).unwrap();
    std::fs::write(
        dir.path().join("memory/USER.md"),
        "- SHARED_CAPABILITY_FENCE\n",
    )
    .unwrap();
    let fake = Arc::new(FakeEngine::new(Default::default()));
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        fake.clone(),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let main = host.bots_snapshot()[0].clone();
    let legacy = crate::bot::notes::legacy_notes_path(dir.path(), main.bot_id.as_str());
    crate::bot::notes::append(&legacy, "NOTE_CAPABILITY_FENCE", "2026-12-01", None, None).unwrap();
    let tid = main.session_thread_id.clone();
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    super::super::commands::MEMORY_TEST_PAUSE
        .lock()
        .unwrap()
        .insert(
            format!("recall-pause:{tid}"),
            super::super::commands::MergeTestPause {
                entered: entered_tx,
                release: release_rx,
            },
        );
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: "cap-fence-send".into(),
        thread_id: tid.clone(),
        text: "deploy now please".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(10), entered_rx)
        .await
        .expect("turn prepared")
        .unwrap();
    let initial = fake
        .start_instructions()
        .last()
        .cloned()
        .flatten()
        .unwrap()
        .append_system_prompt
        .unwrap();
    assert!(
        initial.contains("SHARED_CAPABILITY_FENCE"),
        "the initial session must carry the shared memory"
    );
    let mut caps = goat2_contracts::bot::BotSessionCapabilities::PERSONAL_CAPABILITIES;
    caps.personal_memory = false;
    let bot_id = main.bot_id.clone();
    let updating_host = host.clone();
    let update = tokio::spawn(async move {
        updating_host
            .command(ClientFrame::UpdateBot {
                default_work_machine_id: None,
                fast_routing: None,
                cache_policy: None,
                runtime_mode: None,
                machine: None,
                req_id: "cap-update".into(),
                client_request_id: "cap-update".into(),
                bot_id,
                name: None,
                purpose: None,
                face: None,
                default_model_selection: None,
                instructions: None,
                exclude_shared_memory: None,
                final_confirm: None,
                capabilities: Some(caps),
                tools: None,
                connectors: None,
                approved_fallbacks: None,
                expected_pool_owner: None,
            })
            .await
    });
    tokio::time::timeout(Duration::from_secs(10), async {
        while host
            .bot(&main.bot_id)
            .unwrap()
            .capabilities
            .is_none_or(|caps| caps.personal_memory)
        {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    release_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), update)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    // Queue the next message while the capability stop still holds the queue: accepted on an idle
    // thread it stays a queued follow-up and starts its own turn on the fresh session. Sent after
    // the resume, it could land while the replayed turn runs and be steered into it; a steer
    // racing that turn's end is held behind a resend request and never starts a fresh turn.
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "after-cap".into(),
        client_request_id: "after-cap".into(),
        thread_id: tid.clone(),
        text: "deploy after revocation".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    })
    .await
    .unwrap();
    host.command(ClientFrame::ResumeQueue {
        machine: None,
        req_id: "resume-after-cap".into(),
        client_request_id: "resume-after-cap".into(),
        thread_id: tid.clone(),
        expected_queue_revision: None,
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while !fake
            .turn_texts(&tid)
            .iter()
            .any(|text| text.contains("deploy after revocation"))
        {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("fresh turn started");
    let turns = fake.turn_texts(&tid);
    assert!(
        turns
            .iter()
            .all(|turn| !turn.contains("SHARED_CAPABILITY_FENCE"))
    );
    let turn = turns.last().unwrap().clone();
    let current = fake
        .start_instructions()
        .last()
        .cloned()
        .flatten()
        .unwrap()
        .append_system_prompt
        .unwrap();
    assert!(
        !current.contains("SHARED_CAPABILITY_FENCE"),
        "revoked shared memory remained in the current session"
    );
    assert!(
        current.contains("NOTE_CAPABILITY_FENCE") || turn.contains("NOTE_CAPABILITY_FENCE"),
        "bot-local note should remain available"
    );
    assert!(turn.contains("deploy after revocation"));
    host.shutdown().await;
}

/// P0-01.8 (v1 #3973): the user turns memory off while the per-turn recall runs (the await
/// before the send) or while the engine session is prepared: that memory is not sent. The
/// turn reaches the engine without `<recalled_memories>` and the session starts without the
/// `<goat_memory>` block. Holds at the test pause points after each gather.
#[tokio::test]
async fn memory_turned_off_before_the_send_is_not_sent() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::FakeEngine;
    use goat2_contracts::{
        ClientFrame, InputMode, ModelSelection, ProviderInstanceId, RuntimeMode,
    };
    use std::time::Duration;

    for at_start in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mem_root = dir.path().join("memory");
        std::fs::create_dir_all(mem_root.join("projects")).unwrap();
        std::fs::write(
            mem_root.join("USER.md"),
            "- Prefers Rust and strict gates.\n",
        )
        .unwrap();
        std::fs::write(
                mem_root.join("projects/goat2.md"),
                "---\nid: 01JE9ACTOR0000000000000002\nkind: project\n---\n\n## Current\n<!-- fact:goat2.sync observed:2026-12-01 src:user -->\n- Pen 2 memory sync mounts exclusively on /mesh/memory with PeerCapability::MemorySync.\n",
            )
            .unwrap();
        let fake = Arc::new(FakeEngine::new(Default::default()));
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            fake.clone(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        host.secrets_state().memory().rebuild_index().await.unwrap();
        let created = host
            .command(ClientFrame::StartThread {
                additional_workspace_roots: None,
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: "r".into(),
                client_request_id: "mem-off-create".into(),
                kind: ThreadKind::User,
                title: Some("Memory off".into()),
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
            .unwrap();
        let tid = created.thread_id.unwrap();
        let key = if at_start {
            format!("start-memory-pause:{tid}")
        } else {
            format!("recall-pause:{tid}")
        };
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        super::super::commands::MEMORY_TEST_PAUSE
            .lock()
            .unwrap()
            .insert(
                key,
                super::super::commands::MergeTestPause {
                    entered: entered_tx,
                    release: release_rx,
                },
            );
        host.command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r".into(),
            client_request_id: "mem-off-in-1".into(),
            thread_id: tid.clone(),
            text: "Where does Pen 2 memory sync mount?".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(10), entered_rx)
            .await
            .expect("the memory was gathered")
            .unwrap();
        // The person turns memory off (Settings), after the memory was gathered.
        let generation = host.secrets_state().memory().policy_generation();
        host.secrets_state().memory().update_settings(false, false);
        assert_ne!(
            host.secrets_state().memory().policy_generation(),
            generation
        );
        release_tx.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while fake.active_turn(&tid).is_none() {
                // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the turn started");
        let turn = fake.turn_texts(&tid)[0].clone();
        let instructions = fake.start_instructions()[0]
            .as_ref()
            .and_then(|i| i.append_system_prompt.clone())
            .unwrap_or_default();
        if at_start {
            assert!(
                !instructions.contains("<goat_memory") && !instructions.contains("Prefers Rust"),
                "session started with memory after it was turned off: {instructions}"
            );
        } else {
            // The session started before the change carried `<goat_memory>`: the turn goes
            // on a fresh session without it (coordinator decision 2026-12-04).
            assert!(instructions.contains("<goat_memory"), "{instructions}");
            assert_turn_on_a_fresh_session_without_memory(&fake, &tid);
            assert!(
                !turn.contains("<recalled_memories") && !turn.contains("/mesh/memory"),
                "turn sent recalled memory after memory was turned off: {turn}"
            );
            assert!(
                turn.contains("Where does Pen 2 memory sync mount?"),
                "{turn}"
            );
        }
        host.shutdown().await;
    }
}

/// P0-01.8: turning memory off while a provider write that carries memory is admitted (it
/// holds the send fence) waits for it; when it does not finish within the bound the change is
/// refused and nothing moves (going on unfenced could let it deliver after "off").
#[tokio::test]
async fn memory_off_is_refused_while_an_admitted_memory_write_does_not_finish() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::FakeEngine;
    use goat2_contracts::ClientFrame;

    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(FakeEngine::new(Default::default()));
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        fake,
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let memory_off = |id: &str| -> ClientFrame {
        serde_json::from_value(serde_json::json!({
            "type": "update_settings",
            "reqId": "r",
            "clientRequestId": id,
            "memoryEnabled": false
        }))
        .unwrap()
    };
    assert!(host.settings_store().get().memory_enabled);
    let generation = host.secrets_state().memory().policy_generation();
    let admitted = host.secrets_state().memory().send_fence_read().await;
    let refused = host.command(memory_off("off-1")).await;
    assert!(refused.is_err(), "{refused:?}");
    assert!(
        host.settings_store().get().memory_enabled,
        "nothing changed"
    );
    assert_eq!(
        host.secrets_state().memory().policy_generation(),
        generation
    );
    drop(admitted);
    host.command(memory_off("off-2")).await.unwrap();
    assert!(!host.settings_store().get().memory_enabled);
    assert_ne!(
        host.secrets_state().memory().policy_generation(),
        generation
    );
    host.shutdown().await;
}

/// P0-01.8 (v1 #3973), the engine half: memory turned off after the actor's own check, while
/// the engine holds the turn (or the session start) before its real provider write, is not
/// written: the engine's send gate refuses it under the memory send fence and the actor sends
/// the turn (starts the session) without that memory.
#[tokio::test]
async fn memory_turned_off_after_the_actor_check_is_not_written_by_the_engine() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::FakeEngine;
    use goat2_contracts::{
        ClientFrame, InputMode, ModelSelection, ProviderInstanceId, RuntimeMode,
    };
    use std::time::Duration;

    for at_start in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mem_root = dir.path().join("memory");
        std::fs::create_dir_all(mem_root.join("projects")).unwrap();
        std::fs::write(
            mem_root.join("USER.md"),
            "- Prefers Rust and strict gates.
",
        )
        .unwrap();
        std::fs::write(
            mem_root.join("projects/goat2.md"),
            "---
id: 01JE9ACTOR0000000000000003
kind: project
---

## Current
<!-- fact:goat2.sync observed:2026-12-01 src:user -->
- Pen 2 memory sync mounts exclusively on /mesh/memory with PeerCapability::MemorySync.
",
        )
        .unwrap();
        let fake = Arc::new(FakeEngine::new(Default::default()));
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            fake.clone(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        host.secrets_state().memory().rebuild_index().await.unwrap();
        let created = host
            .command(ClientFrame::StartThread {
                additional_workspace_roots: None,
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: "r".into(),
                client_request_id: "gate-create".into(),
                kind: ThreadKind::User,
                title: Some("Memory gate".into()),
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
            .unwrap();
        let tid = created.thread_id.unwrap();
        // The engine holds the write: after the actor checked the policy, before it writes.
        let turn_hold = (!at_start).then(|| fake.hold_all_turn_starts());
        if at_start {
            fake.hold_starts(true);
        }
        host.command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r".into(),
            client_request_id: "gate-in-1".into(),
            thread_id: tid.clone(),
            text: "Where does Pen 2 memory sync mount?".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while if at_start {
                fake.starts_in_flight() == 0
            } else {
                fake.turn_starts_held_by_all() == 0
            } {
                // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the engine holds the write");
        // The person turns memory off (Settings) while the engine holds the write.
        let memory_off: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "update_settings",
            "reqId": "r",
            "clientRequestId": "gate-memory-off",
            "memoryEnabled": false
        }))
        .unwrap();
        host.command(memory_off).await.unwrap();
        if let Some(hold) = turn_hold {
            hold.release();
        } else {
            fake.hold_starts(false);
        }
        tokio::time::timeout(Duration::from_secs(10), async {
            while fake.active_turn(&tid).is_none() {
                // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the turn started");
        let turn = fake.turn_texts(&tid)[0].clone();
        assert!(
            !turn.contains("<recalled_memories") && !turn.contains("/mesh/memory"),
            "at_start={at_start}: the engine wrote recalled memory after memory was turned off: {turn}"
        );
        assert!(
            turn.contains("Where does Pen 2 memory sync mount?"),
            "{turn}"
        );
        if at_start {
            let instructions = fake
                .start_instructions()
                .last()
                .cloned()
                .flatten()
                .and_then(|i| i.append_system_prompt)
                .unwrap_or_default();
            assert!(
                !instructions.contains("<goat_memory") && !instructions.contains("Prefers Rust"),
                "the session started with memory after it was turned off: {instructions}"
            );
        }
        assert_eq!(fake.refused_sends(), 1, "at_start={at_start}");
        if !at_start {
            assert_turn_on_a_fresh_session_without_memory(&fake, &tid);
        }
        host.shutdown().await;
    }
}
