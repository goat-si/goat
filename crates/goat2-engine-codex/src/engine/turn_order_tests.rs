// discipline-allow: test-bloat-ratio end-to-end actor wire tests for serviceTier pinning and debounced model/list refresh
//! Deadlines and frame order of the actor while a start waits, driven on the actor itself.

use super::test_actor::{TestActor, test_actor};
use super::*;
use goat2_contracts::{ModelSelection, ProviderInstanceId};

/// The actor and the far ends of its connection (dropped, they would close it).
fn quiet_actor() -> (
    TestActor,
    (tokio::io::DuplexStream, tokio::io::DuplexStream),
) {
    let (client_to_server, server_from_client) = tokio::io::duplex(64 * 1024);
    let (server_to_client, client_from_server) = tokio::io::duplex(64 * 1024);
    let (conn, inbound) = Connection::start_with(
        client_to_server,
        client_from_server,
        None,
        TransportConfig::default(),
    );
    (
        test_actor(conn, inbound),
        (server_from_client, server_to_client),
    )
}

fn compaction(phase: DispatchPhase) -> Dispatch {
    Dispatch {
        attempt: 1,
        inputs: Vec::new(),
        compact: true,
        goal_mutated: false,
        activate_goal: false,
        input: Vec::new(),
        settings: TurnSettings::new(
            ModelSelection {
                instance_id: ProviderInstanceId::from("codex"),
                model: "gpt-6".into(),
                options: None,
            },
            RuntimeMode::FullAccess,
        ),
        reply: None,
        phase,
        gate: None,
    }
}

fn waiting_on(turn: &str, until: Instant) -> DispatchPhase {
    DispatchPhase::Guarding {
        listed: true,
        quiet_wait: Some((turn.into(), until)),
        refused_steer: None,
        recheck: None,
        failed_reads: 0,
    }
}

fn notification(method: &str, params: Value) -> Inbound {
    Inbound::Notification(crate::protocol::server::parse_notification(method, params))
}

/// A compaction waited for stopped turn A when Codex named turn B: the wait for A ran out, nothing
/// cleared it, and the actor's timer was due again at once, forever (one core at 100%).
#[tokio::test(start_paused = true)]
async fn a_wait_for_a_turn_that_no_longer_runs_never_leaves_the_timer_due() {
    let (mut t, _ends) = quiet_actor();
    let actor = &mut t.actor;
    actor.stopped_turns.insert("turn-a".into());
    actor.native_running = Some("turn-a".into());
    actor.dispatch = Some(compaction(waiting_on(
        "turn-a",
        Instant::now() + Duration::from_secs(10),
    )));
    actor
        .on_inbound(notification(
            "turn/started",
            json!({"threadId": "thr-live", "turn": {"id": "turn-b", "status": "inProgress"}}),
        ))
        .await;
    assert_eq!(actor.native_running.as_deref(), Some("turn-b"));
    // One simulated minute of the actor's timer arm: it fires only when a deadline is due.
    let end = Instant::now() + Duration::from_secs(60);
    let mut wakes = 0;
    while actor.next_deadline() < end {
        tokio::time::sleep_until(actor.next_deadline()).await;
        actor.on_timer().await;
        wakes += 1;
        assert!(wakes <= 20, "the timer is due again at once: a busy loop");
    }
    assert!(
        actor.dispatch.is_some(),
        "the compaction still waits for turn B"
    );
}

/// The wait is still 10 seconds in all when a second stopped turn takes the first one's place.
#[tokio::test(start_paused = true)]
async fn a_second_stopped_turn_does_not_restart_the_ten_second_wait() {
    let (mut t, _ends) = quiet_actor();
    let actor = &mut t.actor;
    let at = Instant::now() + Duration::from_secs(4);
    actor.stopped_turns.insert("turn-a".into());
    actor.stopped_turns.insert("turn-b".into());
    actor.native_running = Some("turn-b".into());
    actor.dispatch = Some(compaction(waiting_on("turn-a", at)));
    actor.advance_dispatch().await;
    assert!(matches!(
        &actor.dispatch,
        Some(Dispatch { phase: DispatchPhase::Guarding { quiet_wait: Some((turn, until)), .. }, .. })
            if turn == "turn-b" && *until == at
    ));
    tokio::time::sleep_until(at).await;
    actor.on_timer().await;
    assert!(actor.dispatch.is_none(), "declined once the time was up");
}

/// A message that came in while the idle stop was getting ready goes to the process that is still there.
#[tokio::test]
async fn a_waiting_command_keeps_an_idle_process() {
    let (mut t, _ends) = quiet_actor();
    let (reply, _answer) = oneshot::channel();
    let message = Command::StartTurn {
        inputs: Vec::new(),
        settings: compaction(DispatchPhase::Sending).settings,
        gate: None,
        reply,
    };
    assert!(t.commands.send(message).is_ok());
    t.actor.idle_deadline = Some(Instant::now());
    t.actor.on_timer().await;
    assert!(!t.actor.exited, "it would refuse the message");
    assert!(t.actor.commands.try_recv().is_ok());
    t.actor.idle_deadline = Some(Instant::now());
    t.actor.on_timer().await;
    assert!(t.actor.exited, "nothing needs it any more");
}

/// Once compaction is acknowledged, frames that arrive behind held ones wait behind them.
#[tokio::test]
async fn frames_behind_held_ones_keep_their_order_while_a_compaction_turn_is_awaited() {
    let (mut t, _ends) = quiet_actor();
    let actor = &mut t.actor;
    actor.dispatch = Some(compaction(DispatchPhase::Sending));
    let child = |method: &str, status: &str| {
        notification(
            method,
            json!({"threadId": "child", "turn": {"id": "child-turn", "status": status}}),
        )
    };
    actor.on_inbound(child("turn/started", "inProgress")).await;
    assert_eq!(actor.early.len(), 1);
    if let Some(dispatch) = actor.dispatch.as_mut() {
        dispatch.phase = DispatchPhase::CompactWaiting {
            ticket: 1,
            deadline: Instant::now() + Duration::from_secs(30),
        };
    }
    actor.on_inbound(child("turn/completed", "completed")).await;
    actor
        .on_inbound(notification(
            "thread/archived",
            json!({"threadId": "child"}),
        ))
        .await;
    assert_eq!(actor.early.len(), 3, "nothing overtakes a held frame");
    assert!(!actor.subagents.is_archived("child"));
    actor
        .on_inbound(notification(
            "turn/started",
            json!({"threadId": "thr-live", "turn": {"id": "compact-turn", "status": "inProgress"}}),
        ))
        .await;
    assert!(actor.early.is_empty(), "the turn released them in order");
    assert!(actor.subagents.is_archived("child"));
}

/// With nothing held there is nothing to overtake: the frame applies at once.
#[tokio::test]
async fn an_archive_applies_at_once_when_no_frame_is_held() {
    let (mut t, _ends) = quiet_actor();
    let actor = &mut t.actor;
    actor.dispatch = Some(compaction(DispatchPhase::Sending));
    actor
        .on_inbound(notification(
            "thread/archived",
            json!({"threadId": "child"}),
        ))
        .await;
    assert!(actor.early.is_empty());
    assert!(actor.subagents.is_archived("child"));
}

fn prompt_input(id: &str, text: &str) -> EngineInput {
    EngineInput {
        kind: goat2_engine_api::EngineInputKind::Prompt,
        input_id: InputId::new(id),
        text: text.to_owned(),
        authored_text: Some(text.to_owned()),
        authored_range: Some(0..text.len()),
        source_range: Some(0..text.len()),
        native_skills: None,
        attachments: Vec::new(),
    }
}

#[tokio::test]
async fn actor_pins_default_service_tier_on_turn_start_and_settings_update_and_rejects_priority() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let (mut t, (server_from_client, mut server_to_client)) = quiet_actor();
    let actor = &mut t.actor;

    // 1. Fail-closed rejection on start_turn with priority / fastMode:true.
    let (reply_tx, reply_rx) = oneshot::channel();
    actor
        .start_turn(
            vec![prompt_input("in-1", "hello")],
            TurnSettings::new(
                ModelSelection {
                    instance_id: ProviderInstanceId::from("codex"),
                    model: "openai/GPT-6.3-Astra".into(),
                    options: Some(vec![goat2_contracts::ProviderOptionSelection {
                        id: "serviceTier".into(),
                        value: goat2_contracts::ProviderOptionSelectionValue::Text(
                            "priority".into(),
                        ),
                    }]),
                },
                RuntimeMode::FullAccess,
            ),
            None,
            reply_tx,
        )
        .await;
    assert!(
        matches!(
            reply_rx.await.unwrap(),
            TurnStartResult::Declined { ref reason } if reason.contains("service_tier_policy_denied")
        ),
        "start_turn must decline priority on gpt-6.3-astra"
    );

    // 2. Fail-closed rejection on set_config with fastMode:true.
    let (cfg_tx, cfg_rx) = oneshot::channel();
    actor
        .set_config(
            TurnSettings::new(
                ModelSelection {
                    instance_id: ProviderInstanceId::from("codex"),
                    model: "gpt-6.3-astra".into(),
                    options: Some(vec![goat2_contracts::ProviderOptionSelection {
                        id: "fastMode".into(),
                        value: goat2_contracts::ProviderOptionSelectionValue::Flag(true),
                    }]),
                },
                RuntimeMode::FullAccess,
            ),
            cfg_tx,
        )
        .await;
    assert!(
        matches!(cfg_rx.await.unwrap(), Err(EngineError::NotAllowed(_))),
        "set_config must reject fastMode:true on gpt-6.3-astra"
    );

    // 3. Explicit wire pinning on thread/settings/update when idle for gpt-6.3-astra (no options).
    let mut reader = BufReader::new(server_from_client);
    let (ok_tx, ok_rx) = oneshot::channel();
    actor
        .set_config(
            TurnSettings::new(
                ModelSelection {
                    instance_id: ProviderInstanceId::from("codex"),
                    model: "gpt-6.3-astra".into(),
                    options: None,
                },
                RuntimeMode::FullAccess,
            ),
            ok_tx,
        )
        .await;
    assert!(ok_rx.await.unwrap().is_ok());
    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(2), reader.read_line(&mut line))
        .await
        .expect("thread/settings/update read")
        .unwrap();
    let frame: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(frame["method"], methods::THREAD_SETTINGS_UPDATE);
    assert_eq!(frame["params"]["serviceTier"], json!("default"));

    // 4. Explicit wire pinning on turn/start when options are omitted.
    let (turn_tx, _turn_rx) = oneshot::channel();
    actor
        .start_turn(
            vec![prompt_input("in-2", "hi")],
            TurnSettings::new(
                ModelSelection {
                    instance_id: ProviderInstanceId::from("codex"),
                    model: "gpt-6.3-astra".into(),
                    options: None,
                },
                RuntimeMode::FullAccess,
            ),
            None,
            turn_tx,
        )
        .await;
    // Respond to config/read so actor proceeds to turn/start.
    line.clear();
    tokio::time::timeout(Duration::from_secs(2), reader.read_line(&mut line))
        .await
        .expect("config/read")
        .unwrap();
    let cfg_req: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(cfg_req["method"], methods::CONFIG_READ);
    let cfg_resp = json!({"id": cfg_req["id"], "result": {"config": {}}});
    server_to_client
        .write_all(format!("{cfg_resp}\n").as_bytes())
        .await
        .unwrap();
    if let Some(internal) = tokio::time::timeout(Duration::from_secs(2), actor.internal_rx.recv())
        .await
        .expect("internal config read")
    {
        actor.on_internal(internal).await;
    }
    line.clear();
    tokio::time::timeout(Duration::from_secs(2), reader.read_line(&mut line))
        .await
        .expect("turn/start")
        .unwrap();
    let turn_req: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(turn_req["method"], methods::TURN_START);
    assert_eq!(turn_req["params"]["serviceTier"], json!("default"));
}

#[tokio::test(start_paused = true)]
async fn actor_debounces_model_list_changed_into_single_cursor_null_refresh() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let (mut t, (server_from_client, mut server_to_client)) = quiet_actor();
    let actor = &mut t.actor;
    actor.options.catalog_refresh_debounce = Duration::from_millis(25);
    let mut reader = BufReader::new(server_from_client);

    // Burst of two model/list/changed notifications.
    actor
        .on_inbound(notification(
            methods::MODEL_LIST_CHANGED,
            json!({ "modelProvider": "openai" }),
        ))
        .await;
    actor
        .on_inbound(notification(
            methods::MODEL_LIST_CHANGED,
            json!({ "modelProvider": "openai" }),
        ))
        .await;
    assert!(actor.catalog_refresh.deadline().is_some());

    tokio::time::advance(Duration::from_millis(40)).await;
    actor.on_timer().await;

    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(2), reader.read_line(&mut line))
        .await
        .expect("model/list")
        .unwrap();
    let req: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(req["method"], methods::MODEL_LIST);
    assert_eq!(req["params"], json!({ "cursor": null }));

    let reply = json!({
        "id": req["id"],
        "result": {
            "nextCursor": null,
            "data": [{
                "id": "gpt-6.3-astra",
                "model": "gpt-6.3-astra",
                "displayName": "GPT-6.3-Astra",
                "description": "Updated",
                "hidden": false,
                "isDefault": true,
                "defaultReasoningEffort": "high",
                "supportedReasoningEfforts": [{"reasoningEffort": "high", "description": "High"}],
                "defaultServiceTier": "priority",
                "serviceTiers": [{"id": "priority", "name": "Priority", "description": "Fast"}]
            }]
        }
    });
    server_to_client
        .write_all(format!("{reply}\n").as_bytes())
        .await
        .unwrap();
    let internal = tokio::time::timeout(Duration::from_secs(2), actor.internal_rx.recv())
        .await
        .expect("catalog refreshed internal")
        .unwrap();
    actor.on_internal(internal).await;
    let cached = actor
        .model_catalog_cache
        .cached_models(&actor.instance)
        .expect("cached refreshed models");
    assert_eq!(cached.len(), 1);
    assert_eq!(cached[0].slug, "gpt-6.3-astra");
    assert_eq!(
        cached[0]
            .capabilities
            .as_ref()
            .and_then(|c| c.supports_fast_mode),
        None
    );
}

#[tokio::test]
async fn live_actor_exits_on_logout_grant_revocation_and_survives_same_grant_refresh() {
    let (t, _far_ends) = quiet_actor();
    let grants = Arc::clone(&t.grants);
    let mut events = t.events;
    let handle = tokio::spawn(t.actor.run());

    grants.on_token_refresh("codex", Some("acct-1"));
    grants.on_token_refresh("codex", Some("acct-1"));
    tokio::task::yield_now().await;
    assert!(
        !handle.is_finished(),
        "same-grant refresh preserves session"
    );

    grants.on_logout("codex");
    tokio::time::timeout(Duration::from_secs(2), handle)
        .await
        .expect("actor exits promptly after logout revocation")
        .expect("actor task ok");
    let mut saw_exit = false;
    while let Ok(ev) = events.try_recv() {
        if matches!(ev, EngineEvent::Exited { .. }) {
            saw_exit = true;
        }
    }
    assert!(saw_exit, "revoked session must emit EngineEvent::Exited");
}

#[test]
fn native_fork_pins_default_service_tier_and_rejects_priority_for_guarded_model() {
    use goat2_contracts::{
        EngineConfig, ProviderOptionSelection, ProviderOptionSelectionValue, RuntimeMode,
    };
    let make_spec = |options| goat2_engine_api::NativeForkSpec {
        request_id: "req-1".into(),
        source: EngineRef {
            driver: EngineDriver::Codex,
            id: "thr-src".into(),
        },
        source_turn: None,
        target_engine: EngineConfig {
            provider_instance_id: ProviderInstanceId::new("codex"),
            model_selection: ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "openai/gpt-6.3-astra".into(),
                options,
            },
            runtime_mode: RuntimeMode::FullAccess,
            interaction_mode: None,
            cwd: "/tmp".into(),
            additional_workspace_roots: None,
        },
        target_instance: goat2_engine_api::ProviderTarget {
            instance_id: ProviderInstanceId::new("codex"),
            launch: None,
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        },
        target_thread_id: ThreadId::from("thr-dst"),
    };
    let params = super::fork::build_fork_params(&make_spec(None)).expect("default tier allowed");
    assert_eq!(params.service_tier.as_deref(), Some("default"));
    let bad = make_spec(Some(vec![ProviderOptionSelection {
        id: "serviceTier".into(),
        value: ProviderOptionSelectionValue::Text("priority".into()),
    }]));
    assert!(matches!(
        super::fork::build_fork_params(&bad),
        Err(EngineError::NotAllowed(_))
    ));
}
