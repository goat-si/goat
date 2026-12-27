//! The bot command test of goat2-host-core that calls McpHost::thread_send on a whole Host.

use std::sync::Arc;

use crate::HostMcp as _;
use crate::core::{Host, HostOptions};
use crate::stall::StallRecorder;

async fn create_member_bot(host: &Host, key: &str, name: &str) -> goat2_contracts::BotProfile {
    let reply = run_cmd(
        host,
        goat2_contracts::ClientFrame::CreateBot {
            runtime_mode: None,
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
            final_confirm: None,
        },
    )
    .await
    .expect("create member bot");
    let bot_id = reply.bot_id.expect("bot_id");
    host.bot(&bot_id).expect("member bot exists")
}

async fn run_cmd(host: &Host, frame: goat2_contracts::ClientFrame) -> crate::api::CommandReply {
    use crate::api::WsHost;
    Box::pin(host.command(frame)).await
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

#[tokio::test]
async fn mcp_thread_send_is_refused_for_archived_bot_and_succeeds_after_restore() {
    use crate::api::{Caller, ErrorCode, McpHost, SurfaceResult, ThreadSendArgs};

    let dir = tempfile::tempdir().unwrap();
    let host = open_test_host(dir.path()).await;
    let main_thread = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == goat2_contracts::BotRole::Main)
        .expect("main bot")
        .session_thread_id;

    // Mark main bot thread as having an active run so it is an authorized MCP caller.
    let run_id = goat2_contracts::RunId::new("run-caller-1");
    host.runtime_update(&main_thread, |rt| {
        rt.kind = Some(goat2_contracts::ThreadKind::Bot);
        rt.active_run = Some(run_id.clone());
        rt.session_alive = true;
        rt.process_generation = 1;
    });
    let caller = Caller {
        thread_id: main_thread.clone(),
        run_id,
        process_generation: 1,
        kind: goat2_contracts::ThreadKind::Bot,
    };

    // Create a member bot whose session thread is a launched child of the caller thread.
    let member = create_member_bot(&host, "member-mcp", "MCP Target Bot").await;
    let bot_id = member.bot_id.clone();
    let launched_bot_thread = crate::core::commands::create_thread(
        &host,
        None,
        crate::core::commands::NewThread {
            project_id: None,
            kind: goat2_contracts::ThreadKind::Bot,
            title: "MCP Target Bot".into(),
            bot_id: Some(bot_id.clone()),
            parent: Some(goat2_contracts::ParentRef {
                thread_id: main_thread.clone(),
                by_item_id: goat2_contracts::ItemId::new("item-launch-1"),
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
    .expect("create target bot thread")
    .id;
    crate::bot::registry::update_bot(&host, &bot_id, |b| {
        b.session_thread_id = launched_bot_thread.clone();
    })
    .expect("rebind session_thread_id");

    // Archive the member bot: MCP thread.send onto its session thread must be refused.
    super::archive_bot(&host, &bot_id)
        .await
        .expect("archive member bot");
    let denied = McpHost::thread_send(
        host.mcp(),
        &caller,
        ThreadSendArgs {
            thread_id: launched_bot_thread.clone(),
            host: None,
            text: "ping while archived".into(),
            mode: None,
            client_request_id: Some("mcp-send-archived".into()),
            wait_for_reply: None,
            wait_timeout_ms: None,
            reply_to: None,
            attachments: None,
            purpose: None,
            subject: None,
        },
    )
    .await;
    match denied {
        SurfaceResult::Error { error } => {
            assert_eq!(error.code, ErrorCode::PermissionDenied);
            assert_eq!(error.reason, "not_allowed");
        }
        other => panic!("expected PermissionDenied for archived bot, got {other:?}"),
    }

    // Restore the member bot: MCP thread.send onto its session thread now succeeds.
    super::restore_bot(&host, &bot_id)
        .await
        .expect("restore member bot");
    let allowed = McpHost::thread_send(
        host.mcp(),
        &caller,
        ThreadSendArgs {
            thread_id: launched_bot_thread.clone(),
            host: None,
            text: "ping after restore".into(),
            mode: None,
            client_request_id: Some("mcp-send-restored".into()),
            wait_for_reply: None,
            wait_timeout_ms: None,
            reply_to: None,
            attachments: None,
            purpose: None,
            subject: None,
        },
    )
    .await;
    assert!(
        matches!(allowed, SurfaceResult::Ok { .. }),
        "expected Ok after restore, got {allowed:?}"
    );
    host.shutdown().await;
}
