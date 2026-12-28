//! Moved from goat2-host-core `bot::capabilities` tests: the delegated local worker history
//! predicate checked against the briefs (`crate::bot::brief`), which live in this crate.

#[tokio::test]
async fn delegated_local_worker_history_predicate_is_strictly_fail_closed() {
    use crate::bot::brief::{
        DELEGATED_LOCAL_HISTORY_RULE, restricted_worker_prefix, worker_prefix_with_notes,
    };
    use crate::core::commands::NewThread;
    use goat2_contracts::bot::BotSessionCapabilities as Caps;
    use goat2_contracts::{
        Actor, BotRole, CreationSource, EngineConfig, InputAccepted, InputId, InputMode,
        InputSource, LogEvent, ModelSelection, ParentRef, QueuedInput, ThreadId, ThreadKind,
    };
    use goat2_host_core::bot::capabilities::{
        is_local_owner_delegated_worker_message, local_owner_worker_history_allowed,
    };

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let mut opts = crate::core::HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "t".into(),
        dir.path().to_string_lossy().into_owned(),
    );
    opts.bot_runtime = Some(crate::BotService::FACTORY);
    let host = crate::core::Host::open(
        opts,
        std::sync::Arc::new(store),
        std::sync::Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();

    let main_bot = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    let parent_id = main_bot.session_thread_id.clone();

    let make_worker = |id: &str, parent: ThreadId, ceiling: Option<Caps>| -> ThreadId {
        let tid = ThreadId::new(id);
        let nt = NewThread {
            kind: ThreadKind::Worker,
            bot_id: Some(main_bot.bot_id.clone()),
            parent: Some(ParentRef {
                thread_id: parent,
                by_item_id: goat2_contracts::ItemId::new("it-1"),
                wake_policy: Default::default(),
            }),
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            project_id: None,
            title: "worker".into(),
            engine: EngineConfig {
                additional_workspace_roots: None,
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-5".into(),
                    options: Default::default(),
                },
                runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
                interaction_mode: None,
                cwd: dir.path().to_string_lossy().into_owned(),
            },
        };
        crate::core::commands::create_thread_with_workspace_and_capabilities(
            &host,
            Some(tid.clone()),
            nt,
            None,
            ceiling,
        )
        .unwrap();
        tid
    };

    let worker_id = make_worker("thr_local_worker_1", parent_id.clone(), None);
    assert!(local_owner_worker_history_allowed(&host, &worker_id));

    // worker_prefix_with_notes includes DELEGATED_LOCAL_HISTORY_RULE; restricted_worker_prefix NEVER does.
    let (normal_prefix, _, _) =
        worker_prefix_with_notes(&host, &main_bot, "export logs", &worker_id);
    assert!(normal_prefix.contains(DELEGATED_LOCAL_HISTORY_RULE));
    let (restricted_prefix, _) =
        restricted_worker_prefix(&main_bot, "export logs", &worker_id, true);
    assert!(!restricted_prefix.contains(DELEGATED_LOCAL_HISTORY_RULE));
    assert!(
        restricted_prefix.contains(goat2_host_ports::bot::prompts::EXTERNAL_PERSONAL_DATA_RULE)
    );
    assert!(restricted_prefix.contains(goat2_host_ports::bot::prompts::FINAL_CONFIRM_RULE));
    // Local worker without personal memory (e.g. exclude_shared_memory) keeps owner rules and
    // honors bot.final_confirm instead of forcing external_boundary.
    let (local_restricted_prefix, _) =
        restricted_worker_prefix(&main_bot, "export logs", &worker_id, false);
    assert!(!local_restricted_prefix.contains(DELEGATED_LOCAL_HISTORY_RULE));
    assert!(
        local_restricted_prefix.contains(goat2_host_ports::bot::prompts::OWNER_PERSONAL_DATA_RULE)
    );
    assert!(!local_restricted_prefix.contains(goat2_host_ports::bot::prompts::FINAL_CONFIRM_RULE));

    let accept = |tid: &ThreadId,
                  input_id: &str,
                  client_req_id: &str,
                  source: InputSource,
                  created_by: Option<Actor>,
                  sender: Option<ThreadId>|
     -> QueuedInput {
        let iid = InputId::new(input_id);
        host.append(
            tid,
            vec![LogEvent::InputAccepted(InputAccepted {
                input_id: iid.clone(),
                from: source.clone(),
                mode: InputMode::Followup,
                text: "export logs".into(),
                attachments: vec![],
                context_records: vec![],
                client_request_id: client_req_id.into(),
                created_by: created_by.clone(),
                sender_thread_id: sender.clone(),
                creation_source: Some(CreationSource::Mcp),
                kind: None,
                source: None,
                request_hash: None,
                starts_run: true,
                model_override: None,
                quoted_message: None,
                trigger: None,
            })],
        )
        .unwrap();
        QueuedInput {
            input_id: iid,
            text: "export logs".into(),
            mode: InputMode::Followup,
            source,
            attachments: vec![],
            context_records: vec![],
            created_by,
            sender_thread_id: sender,
            creation_source: Some(CreationSource::Mcp),
            model_override: None,
            quoted_message: None,
        }
    };

    let worker_card = host.store().card(&worker_id).unwrap();

    // 1. Direct local parent delegation (`InputSource::System + Actor::Agent + parent_id`): ALLOWED.
    let ok_q = accept(
        &worker_id,
        "in-direct",
        "task-create-1",
        InputSource::System,
        Some(Actor::Agent),
        Some(parent_id.clone()),
    );
    assert!(is_local_owner_delegated_worker_message(
        &host,
        &worker_card,
        &ok_q
    ));

    // 2. Schedule / guard nudge (`InputSource::System + created_by: None`): DENIED.
    let sched_q = accept(
        &worker_id,
        "in-sched",
        "sched-1",
        InputSource::System,
        None,
        None,
    );
    assert!(!is_local_owner_delegated_worker_message(
        &host,
        &worker_card,
        &sched_q
    ));

    // 3. Foreign peer send (`remote-other` client_request_id): DENIED.
    let foreign_q = accept(
        &worker_id,
        "in-foreign",
        "remote-other:peer-1",
        InputSource::System,
        Some(Actor::Agent),
        Some(parent_id.clone()),
    );
    assert!(!is_local_owner_delegated_worker_message(
        &host,
        &worker_card,
        &foreign_q
    ));

    // 4. Non-parent peer agent (`sender_thread_id != parent`): DENIED.
    let peer_q = accept(
        &worker_id,
        "in-peer",
        "send-peer-1",
        InputSource::System,
        Some(Actor::Agent),
        Some(ThreadId::new("thr_other_peer")),
    );
    assert!(!is_local_owner_delegated_worker_message(
        &host,
        &worker_card,
        &peer_q
    ));

    // 5. Slack input source: DENIED.
    let slack_q = accept(
        &worker_id,
        "in-slack",
        "slack-1",
        InputSource::Slack {
            connection_id: "c1".into(),
            team_id: "t1".into(),
            team_name: None,
            channel_id: "ch1".into(),
            channel_name: None,
            thread_ts: Some("1.0".into()),
            message_ts: "1.0".into(),
            user_id: "u1".into(),
            user_name: None,
            is_direct_message: Some(false),
            reply_address: goat2_contracts::slack::ReplyAddress {
                channel_id: "ch1".into(),
                thread_ts: Some("1.0".into()),
                team_id: Some("t1".into()),
                reply_broadcast: false,
            },
        },
        Some(Actor::Agent),
        Some(parent_id.clone()),
    );
    assert!(!is_local_owner_delegated_worker_message(
        &host,
        &worker_card,
        &slack_q
    ));

    // 6. Worker with history=false ceiling: DENIED.
    let mut no_hist = Caps::PERSONAL_CAPABILITIES;
    no_hist.history = false;
    let restricted_worker = make_worker("thr_no_hist_worker", parent_id.clone(), Some(no_hist));
    assert!(!local_owner_worker_history_allowed(
        &host,
        &restricted_worker
    ));
    let restricted_card = host.store().card(&restricted_worker).unwrap();
    let no_hist_q = accept(
        &restricted_worker,
        "in-no-hist",
        "task-create-2",
        InputSource::System,
        Some(Actor::Agent),
        Some(parent_id),
    );
    assert!(!is_local_owner_delegated_worker_message(
        &host,
        &restricted_card,
        &no_hist_q
    ));
}
