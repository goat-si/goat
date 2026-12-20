//! Outbound webhooks (B-07): a routine firing that reaches its thread publishes `routine.fired`,
//! and the run it starts publishes `run.completed` when it ends. Deliveries go to a loopback
//! receiver under the isolated test policy; waits are bounded polls.

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{ClientFrame, ModelSelection, RuntimeMode, ThreadKind};
use goat2_host_gateway::gateway::outbound_webhooks::test_support::Receiver;
use goat2_host_gateway::gateway::outbound_webhooks::{
    CreateSubscription, DispatcherConfig, EVENT_HEADER, NetGuard, OutboundWebhookDispatcher,
    OutboundWebhookStore, dispatcher::system_clock,
};
use serde_json::Value;

use crate::api::WsHost as _;
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::runner::ServiceRunnerTestExt as _;
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

#[tokio::test]
async fn routine_firing_publishes_routine_fired_then_run_completed() {
    let receiver = Receiver::start().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "tok".into(),
            dir.path().display().to_string(),
        ),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();

    let secrets =
        goat2_host_core::secrets::FileSecretStore::open(dir.path().join("owh-secrets")).unwrap();
    let outbound_store = Arc::new(
        OutboundWebhookStore::open(dir.path().join("owh.sqlite"), Arc::new(secrets)).unwrap(),
    );
    let (dispatcher, rx) = OutboundWebhookDispatcher::new(
        outbound_store,
        NetGuard::isolated_test_loopback(),
        system_clock(),
        DispatcherConfig::default(),
    )
    .unwrap();
    host.outbound_webhooks()
        .install(
            Arc::clone(&dispatcher),
            rx,
            Arc::clone(host.approval_values()),
        )
        .unwrap();
    dispatcher
        .create_subscription(CreateSubscription {
            name: Some("routines".into()),
            url: receiver.url("/routines"),
            events: vec!["routine.fired".into(), "run.completed".into()],
            secret: Some("scheduler-test-secret-0123".into()),
            enabled: true,
            payload: Default::default(),
        })
        .unwrap();

    let thread = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "start-owh".into(),
            client_request_id: "start-owh".into(),
            kind: ThreadKind::User,
            title: Some("Routine target".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6-astra".into(),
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
        .unwrap();

    let req = crate::CreateTaskRequest {
        project_id: "default".to_owned(),
        title: "Nightly triage".to_owned(),
        prompt: "Check deployment health".to_owned(),
        enabled: true,
        bound_thread_id: Some(thread.as_str().to_owned()),
        schedule: crate::StoredSchedule::Interval { every_ms: 60_000 },
        notification_policy: crate::StoredNotificationPolicy::AllRuns,
        ..Default::default()
    };
    let created = host.scheduled_tasks().create_task(req).unwrap();
    let outcome = host
        .scheduled_tasks()
        .run_now(&host, &created.scheduled_task_id, None)
        .await
        .unwrap();
    assert_eq!(outcome.dispatch_status, "accepted");

    let seen = receiver.wait_for(2, Duration::from_secs(10)).await;
    let fired: Vec<Value> = seen
        .iter()
        .filter(|r| r.header(EVENT_HEADER) == Some("routine.fired"))
        .map(|r| serde_json::from_slice(&r.body).unwrap())
        .collect();
    assert_eq!(fired.len(), 1, "{seen:?}");
    let data = &fired[0]["data"];
    assert_eq!(data["routineId"], created.scheduled_task_id.as_str());
    assert_eq!(data["routineName"], "Nightly triage");
    assert_eq!(data["firingId"], outcome.firing_id.as_str());
    assert_eq!(data["threadId"], thread.as_str());
    assert_eq!(data["dispatchStatus"], "accepted");
    assert_eq!(data["trigger"], "manual");
    assert!(
        seen.iter()
            .any(|r| r.header(EVENT_HEADER) == Some("run.completed")),
        "{seen:?}"
    );
    host.shutdown().await;
}
