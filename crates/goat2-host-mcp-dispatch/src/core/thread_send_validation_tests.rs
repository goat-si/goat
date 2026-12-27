//! Typed local `thread.send` early validation regression tests (`Win-Stability-1` handoff):
//! invalid `mode` (`InputMode::Unknown(_)`) or invalid `clientRequestId` must be refused with
//! `invalid_params` BEFORE keyed dedup replay (`input_with_key`) and BEFORE idle-child
//! registration (`ChildRegistration` / `ChildStarted`).

use std::sync::Arc;

use goat2_contracts::{
    ClientFrame, InputMode, MachineRef, ModelSelection, ParentRef, RuntimeMode, ThreadId,
    ThreadKind,
};

use crate::api::{Caller, McpHost, ThreadSendArgs, WsHost};
use crate::core::commands::{NewThread, create_thread, engine_config};
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::surface::HostMcp;

#[tokio::test]
async fn typed_local_thread_send_validates_mode_and_key_before_dedup_or_child_registration() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "t".into(),
            dir.path().display().to_string(),
        )
        .with_peer_tools(Arc::new(crate::McpDispatch)),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript {
            auto_finish: false,
            ..Default::default()
        })),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.set_machine(MachineRef {
        node_id: "win-local".into(),
        name: "win-local".into(),
    });
    host.start(&[]).await.unwrap();

    let model = ModelSelection {
        instance_id: "codex".into(),
        model: "gpt-5".into(),
        options: None,
    };
    let parent = create_thread(
        &host,
        Some(ThreadId::new("thr_parent_typed")),
        NewThread {
            kind: ThreadKind::User,
            title: "parent".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: engine_config(
                &model,
                RuntimeMode::FullAccess,
                host.options().default_cwd.clone(),
            ),
            project_id: None,
        },
    )
    .unwrap()
    .id;
    WsHost::command(
        &host,
        ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "req-start".into(),
            client_request_id: "parent-start".into(),
            thread_id: parent.clone(),
            text: "go".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        },
    )
    .await
    .unwrap();
    let mut active_run = None;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if let Some(run_id) = host
            .store()
            .card(&parent)
            .and_then(|c| c.active_run_id)
            .filter(|r| {
                host.runtime_of(&parent)
                    .and_then(|rt| rt.active_run)
                    .as_ref()
                    == Some(r)
            })
        {
            active_run = Some(run_id);
            break;
        }
        // discipline-allow: test-fixed-sleep bounded poll of host state (10 s cap), no child output read
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let caller = Caller {
        thread_id: parent.clone(),
        run_id: active_run.expect("parent active run"),
        process_generation: host
            .runtime_of(&parent)
            .map_or(1, |rt| rt.process_generation),
        kind: ThreadKind::User,
    };
    let child = create_thread(
        &host,
        Some(ThreadId::new("thr_idle_child_typed")),
        NewThread {
            kind: ThreadKind::Worker,
            title: "idle-child".into(),
            bot_id: None,
            parent: Some(ParentRef::new(
                parent.clone(),
                goat2_contracts::ItemId::new("it_child_1"),
            )),
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: engine_config(
                &model,
                RuntimeMode::FullAccess,
                host.options().default_cwd.clone(),
            ),
            project_id: None,
        },
    )
    .unwrap()
    .id;

    // 1. Invalid mode on an idle child must be refused BEFORE registering a child round on parent.
    let bad_mode = host
        .mcp()
        .thread_send(
            &caller,
            ThreadSendArgs {
                thread_id: child.clone(),
                host: None,
                text: "resume with bogus mode".into(),
                mode: Some(InputMode::Unknown("bogus".into())),
                client_request_id: Some("k-bad-mode".into()),
                wait_for_reply: None,
                wait_timeout_ms: None,
                reply_to: None,
                attachments: None,
                purpose: None,
                subject: None,
            },
        )
        .await;
    assert_eq!(
        bad_mode.error().map(|e| e.reason.as_str()),
        Some("invalid_params"),
        "{bad_mode:?}"
    );
    assert!(
        !host
            .store()
            .fold(&parent)
            .unwrap()
            .running_child_ids
            .contains(&child),
        "invalid mode must not register idle child on parent"
    );

    // 2. Invalid clientRequestId must also be refused before dedup/child registration.
    let bad_key = host
        .mcp()
        .thread_send(
            &caller,
            ThreadSendArgs {
                thread_id: child.clone(),
                host: None,
                text: "resume with bad key".into(),
                mode: Some(InputMode::Followup),
                client_request_id: Some("bad\nkey".into()),
                wait_for_reply: None,
                wait_timeout_ms: None,
                reply_to: None,
                attachments: None,
                purpose: None,
                subject: None,
            },
        )
        .await;
    assert_eq!(
        bad_key.error().map(|e| e.reason.as_str()),
        Some("invalid_params"),
        "{bad_key:?}"
    );
    assert!(
        !host
            .store()
            .fold(&parent)
            .unwrap()
            .running_child_ids
            .contains(&child),
        "invalid clientRequestId must not register idle child on parent"
    );

    // 2b. Oversized text (> 64 KB) must also be refused with payload_too_large before registration.
    let too_big = host
        .mcp()
        .thread_send(
            &caller,
            ThreadSendArgs {
                thread_id: child.clone(),
                host: None,
                text: "x".repeat(goat2_contracts::limits::BLOB_THRESHOLD_BYTES + 1),
                mode: Some(InputMode::Followup),
                client_request_id: Some("k-oversized".into()),
                wait_for_reply: None,
                wait_timeout_ms: None,
                reply_to: None,
                attachments: None,
                purpose: None,
                subject: None,
            },
        )
        .await;
    assert_eq!(
        too_big.error().map(|e| e.reason.as_str()),
        Some("payload_too_large"),
        "{too_big:?}"
    );
    assert!(
        !host
            .store()
            .fold(&parent)
            .unwrap()
            .running_child_ids
            .contains(&child),
        "oversized text must not register idle child on parent"
    );

    // 3. Valid send accepts with key "k-valid", then replaying the SAME key with an invalid mode
    //    must be refused with invalid_params instead of returning deduplicated: true.
    let ok = host
        .mcp()
        .thread_send(
            &caller,
            ThreadSendArgs {
                thread_id: child.clone(),
                host: None,
                text: "valid resume".into(),
                mode: Some(InputMode::Followup),
                client_request_id: Some("k-valid".into()),
                wait_for_reply: None,
                wait_timeout_ms: None,
                reply_to: None,
                attachments: None,
                purpose: None,
                subject: None,
            },
        )
        .await;
    assert!(ok.is_ok(), "valid send failed: {ok:?}");
    let replay_bad = host
        .mcp()
        .thread_send(
            &caller,
            ThreadSendArgs {
                thread_id: child.clone(),
                host: None,
                text: "valid resume".into(),
                mode: Some(InputMode::Unknown("bogus".into())),
                client_request_id: Some("k-valid".into()),
                wait_for_reply: None,
                wait_timeout_ms: None,
                reply_to: None,
                attachments: None,
                purpose: None,
                subject: None,
            },
        )
        .await;
    assert_eq!(
        replay_bad.error().map(|e| e.reason.as_str()),
        Some("invalid_params"),
        "replaying key with invalid mode must not deduplicate: {replay_bad:?}"
    );

    host.shutdown().await;
}
