// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use goat2_contracts::{ClientFrame, ModelSelection, ThreadId, ThreadKind};
use goat2_host::api::{
    McpHost, SurfaceResult, ThreadInterruptArgs, ThreadSendArgs, ThreadStartMcpInput, WsHost,
    thread_start_input,
};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use std::sync::Arc;
use std::time::Duration;

#[tokio::test]
async fn interrupt_child_fences_finished_run_and_refuses_unrelated() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let (store, _) = LaneAStore::open(path).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..Default::default()
    });
    let host = Host::open(
        HostOptions::new(
            path.to_path_buf(),
            1,
            "token".into(),
            path.display().to_string(),
        ),
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(path).unwrap(),
    )
    .unwrap();
    let parent = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: "start".into(),
            kind: ThreadKind::User,
            title: Some("parent".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "test".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some(path.display().to_string()),
            text: Some("go".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let caller = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let token = fake.calls().into_iter().find_map(|call| match call {
                FakeCall::Start {
                    thread_id,
                    mcp_token,
                    ..
                } if thread_id == parent => Some(mcp_token),
                _ => None,
            });
            if let Some(grant) = token.as_deref().and_then(|token| host.mcp().grant(token))
                && let Ok(caller) = host.mcp().caller(&grant).await
            {
                break caller;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let result = host
        .mcp()
        .thread_start(
            &caller,
            ThreadStartMcpInput {
                capabilities: None,
                interaction_mode: None,
                task: "child".into(),
                ..thread_start_input("")
            },
        )
        .await;
    let child = match result {
        SurfaceResult::Ok { value, .. } => {
            ThreadId::new(value["started"]["childThreadId"].as_str().unwrap())
        }
        other => panic!("{other:?}"),
    };
    let run = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(run) = host.store().fold(&child).and_then(|f| f.active_run_id) {
                break run;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let args = |thread_id: ThreadId, run_id| ThreadInterruptArgs {
        thread_id,
        host: None,
        run_id: Some(run_id),
        reason: Some("test".into()),
        stop_cascade: false,
        client_request_id: "key".into(),
    };
    // A call from a run that has ended interrupts nothing (lane E P2): the caller's run fence.
    let ended = goat2_host::api::Caller {
        process_generation: 1,
        thread_id: caller.thread_id.clone(),
        run_id: "run:ended".into(),
        kind: caller.kind.clone(),
    };
    match host
        .mcp()
        .thread_interrupt(&ended, args(child.clone(), run.clone()))
        .await
    {
        SurfaceResult::Error { error } => assert_eq!(error.reason, "no_active_run"),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        host.store().fold(&child).and_then(|f| f.active_run_id),
        Some(run.clone()),
        "the child's run must keep going"
    );
    let result = host
        .mcp()
        .thread_interrupt(&caller, args(child.clone(), run.clone()))
        .await;
    match result {
        SurfaceResult::Ok { value, .. } => {
            assert_eq!(value["status"], "interrupted");
            assert_eq!(value["runId"], run.as_str());
            assert_eq!(value["stopCascade"], false);
            assert_eq!(value["childrenStopped"], serde_json::json!([]));
        }
        other => panic!("{other:?}"),
    }
    let result = host
        .mcp()
        .thread_interrupt(&caller, args(child.clone(), run.clone()))
        .await;
    match result {
        SurfaceResult::Ok { value, .. } => assert_eq!(value["status"], "already_finished"),
        other => panic!("{other:?}"),
    }
    // A retry of the same request once a later run is active (as after its keyed receipt
    // expired; the direct host call has no receipt) must leave the later run alone: the
    // required runId binds the request to the run it named (final approval review P1).
    match host
        .mcp()
        .thread_send(
            &caller,
            ThreadSendArgs {
                thread_id: child.clone(),
                host: None,
                text: "again".into(),
                mode: None,
                client_request_id: None,
                wait_for_reply: None,
                wait_timeout_ms: None,
                reply_to: None,
                attachments: None,
                purpose: None,
                subject: None,
            },
        )
        .await
    {
        SurfaceResult::Ok { .. } => {}
        other => panic!("{other:?}"),
    }
    let later = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(next) = host.store().fold(&child).and_then(|f| f.active_run_id)
                && next != run
            {
                break next;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    match host
        .mcp()
        .thread_interrupt(&caller, args(child.clone(), run.clone()))
        .await
    {
        SurfaceResult::Ok { value, .. } => assert_eq!(value["status"], "already_finished"),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        host.store().fold(&child).and_then(|f| f.active_run_id),
        Some(later),
        "a retry must never interrupt a later run"
    );
    let error = host
        .mcp()
        .authorize_thread_interrupt(&caller, &args(parent.clone(), run))
        .await
        .unwrap_err();
    assert_eq!(error.reason, "not_your_child");
    host.shutdown().await;
}
