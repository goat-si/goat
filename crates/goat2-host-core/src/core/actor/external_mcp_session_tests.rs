use super::*;
use crate::api::WsHost;
use crate::core::HostOptions;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::engine::{EngineEvent, ExternalMcpTransport, ResolvedExternalMcpServer};
use crate::secrets::{ReferenceReader, SecretValue};
use crate::stall::StallRecorder;
use crate::store::{LaneAStore, ThreadStore};
use goat2_contracts::{McpSecretInput, McpServerInput, SecretReference};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

struct StaticRefReader {
    provider: String,
    reference: String,
    value: String,
}

async fn revocation_host() -> (
    tempfile::TempDir,
    Host,
    FakeEngine,
    goat2_contracts::BotProfile,
) {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    host.inner.secrets.memory().update_settings(false, false);
    host.inner
        .mcp
        .mcp_servers()
        .as_ref()
        .unwrap()
        .upsert(
            &host.inner.settings,
            "private-server",
            McpServerInput::Stdio {
                enabled: true,
                command: "private-server".into(),
                args: vec![],
                env: BTreeMap::from([(
                    "API_KEY".into(),
                    McpSecretInput::Value {
                        value: "VAULT_REVOCATION_SENTINEL".into(),
                    },
                )]),
            },
        )
        .unwrap();
    let bot = host
        .bots_snapshot()
        .into_iter()
        .find(|bot| bot.bot_id.as_str() == "goat")
        .unwrap();
    (dir, host, fake, bot)
}

async fn send_test_input(host: &Host, thread: &ThreadId, key: &str) {
    let frame = serde_json::from_value(serde_json::json!({"type":"send_input", "reqId":key, "clientRequestId":key, "threadId":thread, "text":"work", "mode":"followup"})).unwrap();
    host.command(frame).await.unwrap();
}

async fn revoke_vault(host: &Host, bot: &goat2_contracts::BotProfile) {
    let mut caps = goat2_contracts::bot::BotSessionCapabilities::PERSONAL_CAPABILITIES;
    caps.personal_vaults = false;
    host.command(goat2_contracts::ClientFrame::UpdateBot {
        default_work_machine_id: None,
        fast_routing: None,
        cache_policy: None,
        runtime_mode: None,
        final_confirm: None,
        machine: None,
        req_id: "revoke-vault".into(),
        client_request_id: "revoke-vault".into(),
        bot_id: bot.bot_id.clone(),
        name: None,
        purpose: None,
        face: None,
        default_model_selection: None,
        instructions: None,
        exclude_shared_memory: None,
        capabilities: Some(caps),
        tools: None,
        connectors: None,
        approved_fallbacks: None,
        expected_pool_owner: None,
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn sota7a_r2_revocation_stops_bot_and_child_sessions() {
    let (_dir, host, fake, bot) = revocation_host().await;
    let parent = bot.session_thread_id.clone();
    let card = host.inner.store.card(&parent).unwrap();
    let child = super::super::commands::create_thread(
        &host,
        None,
        super::super::commands::NewThread {
            project_id: None,
            kind: ThreadKind::Worker,
            side_chat_of: None,
            title: "child".into(),
            bot_id: None,
            parent: Some(goat2_contracts::ParentRef {
                thread_id: parent.clone(),
                by_item_id: ItemId::new("child-item"),
                wake_policy: Default::default(),
            }),
            launched_by: None,
            engine: card.engine,
            bot_work_kind: None,
        },
    )
    .unwrap()
    .id;
    send_test_input(&host, &parent, "parent-input").await;
    send_test_input(&host, &child, "child-input").await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.active_turn(&parent).is_none() || fake.active_turn(&child).is_none() {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        fake.start_external_mcp_servers()
            .iter()
            .filter(|servers| !servers.is_empty())
            .count()
            >= 2
    );
    revoke_vault(&host, &bot).await;
    // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
    tokio::time::timeout(Duration::from_secs(5), async { loop { let calls = fake.calls(); let stopped = |thread: &ThreadId| calls.iter().any(|call| matches!(call, crate::engine::fake::FakeCall::Shutdown { thread_id } if thread_id == thread)); if stopped(&parent) && stopped(&child) { break; } tokio::time::sleep(Duration::from_millis(10)).await; } }).await.expect("revoking vault access must stop both sessions");
    for thread in [&parent, &child] {
        let lines = host.inner.store.read_after(thread, 0).unwrap();
        assert!(lines.iter().any(|line| matches!(&line.event, LogEvent::RunFinished(done) if done.stopped_by == Some(goat2_contracts::StoppedBy::CapabilitiesChanged) && done.reason.as_deref().is_some_and(|reason| reason.contains("capabilities changed")))), "capability stop must retain its distinct reason");
    }
    host.shutdown().await;
}

#[tokio::test]
async fn mcp_server_write_restarts_idle_session_before_next_turn() {
    let (_dir, host, fake, bot) = revocation_host().await;
    let thread = bot.session_thread_id.clone();
    send_test_input(&host, &thread, "mcp-write-input-1").await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.active_turn(&thread).is_none() {
            // discipline-allow: test-fixed-sleep bounded poll for the fake engine's active turn
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        fake.start_external_mcp_servers()
            .first()
            .is_some_and(|servers| servers.iter().any(|s| s.name == "private-server"))
    );
    let active_turn = fake.active_turn(&thread).unwrap();
    host.inner
        .mcp
        .mcp_servers()
        .as_ref()
        .unwrap()
        .remove(&host.inner.settings, "private-server")
        .unwrap();
    // discipline-allow: test-fixed-sleep brief settle window to prove no asynchronous restart interrupts the active turn
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        fake.active_turn(&thread).as_deref(),
        Some(active_turn.as_str()),
        "the mutation must not interrupt the actively executing turn"
    );
    assert!(fake.finish_turn(&thread, "done"));
    tokio::time::timeout(Duration::from_secs(10), async {
        while host
            .runtime_of(&thread)
            .is_some_and(|rt| rt.active_run.is_some())
        {
            // discipline-allow: test-fixed-sleep bounded poll for the fake engine's finished turn
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    send_test_input(&host, &thread, "mcp-write-input-2").await;

    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.start_external_mcp_servers().len() < 2 || fake.active_turn(&thread).is_none() {
            // discipline-allow: test-fixed-sleep bounded poll for the restarted fake engine session
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the next turn must start a fresh engine session");
    assert!(
        fake.calls().iter().any(|call| {
            matches!(
                call,
                crate::engine::fake::FakeCall::Shutdown { thread_id } if thread_id == &thread
            )
        }),
        "the stale session is shut down before its replacement starts"
    );
    assert!(
        fake.start_external_mcp_servers()[1].is_empty(),
        "the removed server must not reach the replacement session"
    );

    assert!(fake.finish_turn(&thread, "done again"));
    tokio::time::timeout(Duration::from_secs(10), async {
        while host
            .runtime_of(&thread)
            .is_some_and(|rt| rt.active_run.is_some())
        {
            // discipline-allow: test-fixed-sleep bounded poll for the fake engine's finished turn
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    host.inner
        .mcp
        .mcp_servers()
        .as_ref()
        .unwrap()
        .upsert(
            &host.inner.settings,
            "private-server",
            McpServerInput::Stdio {
                enabled: true,
                command: "private-server".into(),
                args: vec![],
                env: BTreeMap::from([(
                    "API_KEY".into(),
                    McpSecretInput::Value {
                        value: "VAULT_REVOCATION_SENTINEL".into(),
                    },
                )]),
            },
        )
        .unwrap();
    send_test_input(&host, &thread, "mcp-write-input-3").await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.start_external_mcp_servers().len() < 3 {
            // discipline-allow: test-fixed-sleep bounded poll for the restarted fake engine session
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the next turn after adding a server must start a fresh engine session");
    assert!(
        fake.start_external_mcp_servers()[2]
            .iter()
            .any(|server| server.name == "private-server"),
        "the added server must reach the replacement session"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn mcp_server_write_does_not_cancel_queued_continuation() {
    let (_dir, host, fake, bot) = revocation_host().await;
    let thread = bot.session_thread_id.clone();
    send_test_input(&host, &thread, "mcp-continuation-input-1").await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.active_turn(&thread).is_none() {
            // discipline-allow: test-fixed-sleep bounded poll for the fake engine's active turn
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(fake.finish_turn(&thread, "first done"));
    tokio::time::timeout(Duration::from_secs(10), async {
        while host
            .runtime_of(&thread)
            .is_some_and(|rt| rt.active_run.is_some())
        {
            // discipline-allow: test-fixed-sleep bounded poll for the fake engine's finished turn
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    assert!(fake.emit(
        &thread,
        EngineEvent::ContinuationRequested {
            key: "continue-key".into(),
            text: "continue".into(),
            trigger: None,
        },
    ));
    // The removal lands before the actor can process the continuation offer. The continuation is
    // part of the turn already held by this process, so it must run there rather than be cancelled
    // with the process; the restart is deferred until the next fresh prompt.
    host.inner
        .mcp
        .mcp_servers()
        .as_ref()
        .unwrap()
        .remove(&host.inner.settings, "private-server")
        .unwrap();

    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let continuation_at = fake.calls().iter().position(|call| {
                matches!(
                    call,
                    crate::engine::fake::FakeCall::Continuation { thread_id, key, .. }
                        if thread_id == &thread && key.as_str() == "continue-key"
                )
            });
            if continuation_at.is_some() {
                break;
            }
            // discipline-allow: test-fixed-sleep bounded poll for the queued continuation start
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the continuation must run on the session that offered it");
    let calls = fake.calls();
    let continuation_at = calls
        .iter()
        .position(|call| {
            matches!(
                call,
                crate::engine::fake::FakeCall::Continuation { thread_id, key, .. }
                    if thread_id == &thread && key.as_str() == "continue-key"
            )
        })
        .unwrap();
    assert!(
        !calls[..continuation_at].iter().any(|call| {
            matches!(
                call,
                crate::engine::fake::FakeCall::Shutdown { thread_id } if thread_id == &thread
            )
        }),
        "the MCP write must not stop the session before its continuation"
    );

    assert!(fake.finish_turn(&thread, "continuation done"));
    tokio::time::timeout(Duration::from_secs(10), async {
        while host
            .runtime_of(&thread)
            .is_some_and(|rt| rt.active_run.is_some())
        {
            // discipline-allow: test-fixed-sleep bounded poll for the finished continuation
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    send_test_input(&host, &thread, "mcp-continuation-input-2").await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.start_external_mcp_servers().len() < 2 {
            // discipline-allow: test-fixed-sleep bounded poll for the deferred replacement start
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the next fresh prompt must restart the stale session");
    assert!(
        fake.start_external_mcp_servers()[1].is_empty(),
        "the replacement after the continuation must not receive the removed server"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn fresh_bot_prompt_restarts_even_when_continuation_is_queued() {
    let (_dir, host, fake, bot) = revocation_host().await;
    // Bot threads upgrade human follow-ups to steer when the engine supports active steering;
    // disable steering so the second human prompt queues alongside the continuation.
    fake.without_steering();
    let thread = bot.session_thread_id.clone();
    send_test_input(&host, &thread, "mcp-priority-input-1").await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.active_turn(&thread).is_none() {
            // discipline-allow: test-fixed-sleep bounded poll for the fake engine's active turn
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    send_test_input(&host, &thread, "mcp-priority-input-2").await;
    assert!(fake.emit(
        &thread,
        EngineEvent::ContinuationRequested {
            key: "priority-continue-key".into(),
            text: "continue".into(),
            trigger: None,
        },
    ));
    tokio::time::timeout(Duration::from_secs(10), async {
        while host
            .store()
            .fold(&thread)
            .map(|fold| fold.queued_inputs.len())
            .unwrap_or_default()
            < 2
        {
            // discipline-allow: test-fixed-sleep bounded poll for both queued inputs
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the fresh prompt and continuation must both be queued");

    // Bot queue policy puts the person's fresh prompt ahead of the continuation. The MCP write
    // happens while the first turn is still active, so that turn is not interrupted; the restart
    // must still happen before the fresh prompt rather than being skipped because a continuation
    // is somewhere in the queue.
    host.inner
        .mcp
        .mcp_servers()
        .as_ref()
        .unwrap()
        .remove(&host.inner.settings, "private-server")
        .unwrap();
    assert!(fake.finish_turn(&thread, "first done"));

    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.start_external_mcp_servers().len() < 2 || fake.active_turn(&thread).is_none() {
            // discipline-allow: test-fixed-sleep bounded poll for the restarted fresh prompt
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the fresh prompt must restart the stale session");
    assert!(
        fake.start_external_mcp_servers()[1].is_empty(),
        "the fresh prompt's replacement session must not receive the removed server"
    );
    assert!(
        !fake.calls().iter().any(|call| {
            matches!(
                call,
                crate::engine::fake::FakeCall::Continuation { thread_id, key, .. }
                    if thread_id == &thread && key.as_str() == "priority-continue-key"
            )
        }),
        "the fresh prompt must win queue priority instead of running the continuation first"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn mcp_server_write_does_not_replace_non_resumable_session() {
    let (_dir, host, fake, bot) = revocation_host().await;
    let thread = bot.session_thread_id.clone();
    send_test_input(&host, &thread, "mcp-nonresumable-input-1").await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.active_turn(&thread).is_none() {
            // discipline-allow: test-fixed-sleep bounded poll for the fake engine's active turn
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(fake.finish_turn(&thread, "first done"));
    tokio::time::timeout(Duration::from_secs(10), async {
        while host
            .runtime_of(&thread)
            .is_some_and(|rt| rt.active_run.is_some())
        {
            // discipline-allow: test-fixed-sleep bounded poll for the fake engine's finished turn
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    fake.set_resumable(&thread, false);
    host.inner
        .mcp
        .mcp_servers()
        .as_ref()
        .unwrap()
        .remove(&host.inner.settings, "private-server")
        .unwrap();
    send_test_input(&host, &thread, "mcp-nonresumable-input-2").await;

    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.active_turn(&thread).is_none() {
            // discipline-allow: test-fixed-sleep bounded poll for the non-resumable follow-up
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the non-resumable session must still accept its follow-up");
    assert_eq!(
        fake.start_external_mcp_servers().len(),
        1,
        "a non-resumable session cannot be replaced without losing its conversation"
    );
    assert!(
        !fake.calls().iter().any(|call| {
            matches!(
                call,
                crate::engine::fake::FakeCall::Shutdown { thread_id } if thread_id == &thread
            )
        }),
        "the MCP write must not strand a non-resumable thread by stopping its session"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn mcp_server_write_racing_start_never_admits_stale_session() {
    let (_dir, host, fake, bot) = revocation_host().await;
    let thread = bot.session_thread_id.clone();
    fake.hold_starts(true);
    send_test_input(&host, &thread, "mcp-race-input").await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.starts_in_flight() == 0 {
            // discipline-allow: test-fixed-sleep bounded poll for the held fake engine start
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    host.inner
        .mcp
        .mcp_servers()
        .as_ref()
        .unwrap()
        .remove(&host.inner.settings, "private-server")
        .unwrap();
    fake.hold_starts(false);

    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.active_turn(&thread).is_none() {
            // discipline-allow: test-fixed-sleep bounded poll for the replacement fake engine turn
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the input must reach a replacement session");
    let starts = fake.start_external_mcp_servers();
    assert!(starts.len() >= 2, "the stale start must be replaced");
    assert!(
        starts[0]
            .iter()
            .any(|server| server.name == "private-server"),
        "the first held start was built from the pre-removal snapshot"
    );
    assert!(
        starts[1].is_empty(),
        "the admitted replacement must resolve the post-removal snapshot"
    );
    let calls = fake.calls();
    let start_positions: Vec<usize> = calls
        .iter()
        .enumerate()
        .filter_map(|(index, call)| {
            matches!(
                call,
                crate::engine::fake::FakeCall::Start { thread_id, .. } if thread_id == &thread
            )
            .then_some(index)
        })
        .collect();
    let first_turn = calls.iter().position(|call| {
        matches!(
            call,
            crate::engine::fake::FakeCall::Turn { thread_id, .. } if thread_id == &thread
        )
    });
    assert!(
        start_positions.len() >= 2 && first_turn.is_some_and(|turn| turn > start_positions[1]),
        "no turn may start on the stale pre-removal process"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn sota7a_r2_revocation_during_gated_start_never_delivers_server() {
    let (_dir, host, fake, bot) = revocation_host().await;
    fake.hold_starts(true);
    send_test_input(&host, &bot.session_thread_id, "held-input").await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.starts_in_flight() == 0 {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let updating_host = host.clone();
    let updating_bot = bot.clone();
    let update = tokio::spawn(async move { revoke_vault(&updating_host, &updating_bot).await });
    tokio::time::timeout(Duration::from_secs(10), async {
        while host
            .bot(&bot.bot_id)
            .unwrap()
            .capabilities
            .is_none_or(|caps| caps.personal_vaults)
        {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    fake.hold_starts(false);
    tokio::time::timeout(Duration::from_secs(10), update)
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.starts_in_flight() != 0
            || fake.refused_sends() == 0
            || fake.start_external_mcp_servers().is_empty()
        {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        fake.start_external_mcp_servers()
            .iter()
            .all(|servers| servers.is_empty()),
        "revoked server reached a provider start"
    );
    host.shutdown().await;
}

#[async_trait::async_trait]
impl ReferenceReader for StaticRefReader {
    async fn read(&self, reference: &SecretReference) -> Result<SecretValue, ()> {
        if reference.provider == self.provider && reference.reference == self.reference {
            Ok(SecretValue::new(self.value.clone()))
        } else {
            Err(())
        }
    }
}

#[tokio::test]
async fn actor_injects_external_mcp_servers_and_binds_approval_guards_to_session_lifetime() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let store = Arc::new(store);
    let thread_id = ThreadId::new("mcp-session-thread");
    let card: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
        "../../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    store
        .create(
            &thread_id,
            goat2_contracts::ThreadCreated {
                capability_ceiling: None,
                kind: goat2_contracts::ThreadKind::User,
                title: "external mcp test".into(),
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: card.engine,
                follow_up_mode: FollowUpMode::Followup,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();

    let stored_secret = "sk-actor-stored-canary-44444";
    let ref_secret = "Bearer op-actor-ref-canary-55555";
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let mut options = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    options.secret_reader = Some(Arc::new(StaticRefReader {
        provider: "1password".into(),
        reference: "op://Vault/Mcp/actor-token".into(),
        value: ref_secret.into(),
    }));
    let host = Host::open(
        options,
        store,
        Arc::new(fake.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    // Configure one stored-secret stdio server and two reference-backed HTTP servers.
    let mcp_store = host.inner.mcp.mcp_servers().as_ref().unwrap();
    mcp_store
        .upsert(
            &host.inner.settings,
            "filesystem",
            McpServerInput::Stdio {
                enabled: true,
                command: "npx".into(),
                args: vec!["-y".into(), "fs-server".into()],
                env: BTreeMap::from([(
                    "API_KEY".into(),
                    McpSecretInput::Value {
                        value: stored_secret.into(),
                    },
                )]),
            },
        )
        .unwrap();
    // Without a host gateway URL, the catalog ID must fail closed even without a manifest.
    for name in ["linear", "private-api"] {
        mcp_store
            .upsert(
                &host.inner.settings,
                name,
                McpServerInput::Http {
                    enabled: true,
                    url: "https://mcp.linear.app/sse".into(),
                    headers: BTreeMap::from([(
                        "Authorization".into(),
                        McpSecretInput::Reference {
                            reference: SecretReference {
                                provider: "1password".into(),
                                reference: "op://Vault/Mcp/actor-token".into(),
                            },
                        },
                    )]),
                },
            )
            .unwrap();
    }

    // Before session start, neither secret is registered in ApprovalValues.
    assert_eq!(
        host.inner.secrets.approval_values().redact(stored_secret),
        stored_secret
    );
    assert_eq!(
        host.inner.secrets.approval_values().redact(ref_secret),
        ref_secret
    );

    // Send an input so the actor starts an engine session.
    host.command(goat2_contracts::ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "mcp-send-1".into(),
        client_request_id: "mcp-input-1".into(),
        thread_id: thread_id.clone(),
        text: "hello".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    })
    .await
    .unwrap();

    tokio::time::timeout(Duration::from_secs(5), async {
        while !fake.turn_attempts().iter().any(|(id, _)| id == &thread_id) {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("engine session should start and accept turn");

    // Only the two noncatalog servers may reach the engine directly.
    let starts = fake.start_external_mcp_servers();
    assert_eq!(starts.len(), 1);
    assert_eq!(
        starts[0],
        vec![
            ResolvedExternalMcpServer {
                name: "filesystem".into(),
                provider_name: "filesystem_goat".into(),
                transport: ExternalMcpTransport::Stdio {
                    command: "npx".into(),
                    args: vec!["-y".into(), "fs-server".into()],
                    env: BTreeMap::from([("API_KEY".into(), stored_secret.into())]),
                },
            },
            ResolvedExternalMcpServer {
                name: "private-api".into(),
                provider_name: "private-api_goat".into(),
                transport: ExternalMcpTransport::Http {
                    url: "https://mcp.linear.app/sse".into(),
                    headers: BTreeMap::from([("Authorization".into(), ref_secret.into())]),
                },
            },
        ]
    );

    // While the session is alive, ApprovalValues scrubs both resolved secrets.
    assert_eq!(
        host.inner
            .secrets
            .approval_values()
            .redact(&format!("env={stored_secret} hdr={ref_secret}")),
        "env=[REDACTED] hdr=[REDACTED]"
    );

    // Finish the running turn cleanly, then stop the engine session (simulated engine exit ->
    // drop_session) and verify the guards drop immediately.
    assert!(fake.finish_turn(&thread_id, "done"));
    tokio::time::timeout(Duration::from_secs(5), async {
        while host
            .runtime_of(&thread_id)
            .is_some_and(|rt| rt.active_run.is_some())
        {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("first turn should finish cleanly");
    assert!(fake.crash(&thread_id, "process ended"));
    tokio::time::timeout(Duration::from_secs(5), async {
        while host
            .runtime_of(&thread_id)
            .is_some_and(|rt| rt.session_alive)
        {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("session should drop after engine exit");

    assert_eq!(
        host.inner.secrets.approval_values().redact(stored_secret),
        stored_secret,
        "stored secret guard must drop when session stops"
    );
    assert_eq!(
        host.inner.secrets.approval_values().redact(ref_secret),
        ref_secret,
        "reference secret guard must drop when session stops"
    );

    // A failed engine start must also release guards immediately (never leak registrations).
    fake.set_script(FakeScript {
        auto_finish: false,
        fail_start: Some("boom".into()),
        ..FakeScript::default()
    });
    host.command(goat2_contracts::ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "mcp-send-2".into(),
        client_request_id: "mcp-input-2".into(),
        thread_id: thread_id.clone(),
        text: "trigger failed start".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(card) = host.store().card(&thread_id)
                && card.status == goat2_contracts::ThreadStatus::NeedsYou
            {
                break;
            }
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("failed start should settle with a resend request");

    assert_eq!(
        host.inner.secrets.approval_values().redact(stored_secret),
        stored_secret,
        "failed start must not retain approval secret guards"
    );
    assert_eq!(
        host.inner.secrets.approval_values().redact(ref_secret),
        ref_secret,
        "failed start must not retain reference secret guards"
    );

    host.shutdown().await;
}

#[tokio::test]
async fn perf_r5_stdio_server_reaches_the_engine_through_the_lazy_proxy_by_default() {
    let (dir, host, fake, bot) = revocation_host().await;
    // Default settings: no opt-in list, no eager list (Perf-R5 lazy-by-default).
    crate::core::mcp_lazy::TEST_BRIDGE.lock().unwrap().insert(
        dir.path().to_path_buf(),
        std::path::PathBuf::from("/opt/goat/bin/goat2-acp-mcp-bridge"),
    );
    let thread = bot.session_thread_id.clone();
    send_test_input(&host, &thread, "lazy-input").await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake
            .start_external_mcp_servers()
            .iter()
            .all(|s| s.is_empty())
        {
            // discipline-allow: test-fixed-sleep bounded poll for the fake engine's start record
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let started = fake.start_external_mcp_servers();
    let server = started
        .iter()
        .flatten()
        .find(|s| s.name == "private-server")
        .expect("server given to the session");
    let ExternalMcpTransport::Stdio { command, args, env } = &server.transport else {
        panic!("stdio expected");
    };
    if cfg!(windows) {
        // The lazy proxy needs Unix process groups (core/mcp_lazy.rs): on Windows the server starts with
        // the session as configured, and its secret still goes by env only.
        assert_eq!(command, "private-server");
        assert_eq!(env["API_KEY"], "VAULT_REVOCATION_SENTINEL");
        return;
    }
    assert_eq!(command, "/opt/goat/bin/goat2-acp-mcp-bridge");
    assert_eq!(args[0], "lazy-stdio");
    assert_eq!(args[2], "120");
    assert!(args[4].starts_with(dir.path().join("cache/mcp-lazy").to_str().unwrap()));
    assert_eq!(
        &args[5..8],
        ["--server-name", "private-server", "--events-spool"]
    );
    assert_eq!(
        std::path::Path::new(&args[8]),
        dir.path().join("cache/mcp-lazy/mcp-events.jsonl")
    );
    // This engine loads every tool list at once, so the proxy shortens large ones (lazy.rs defers_mcp_tools).
    assert_eq!(&args[9..], ["--short-lists", "--", "private-server"]);
    assert_eq!(
        env["API_KEY"], "VAULT_REVOCATION_SENTINEL",
        "secret still reaches the server by env only"
    );
    assert!(!dir.path().join("cache/mcp-lazy/key").exists());
    assert!(dir.path().join("keys/mcp-lazy.key").exists());
}
