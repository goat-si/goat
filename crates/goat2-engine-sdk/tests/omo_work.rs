#![cfg(unix)]
//! OmO's background tasks, task graphs and account limits through a session, and stopping one task.
mod omo_rpc_support;

use goat2_contracts::{RuntimeMode, TurnItemStatus};
use goat2_engine_api::{EngineError, EngineEvent, EngineHandle};
use goat2_engine_sdk::pi::PiProfile;
use omo_rpc_support::{Host, finished, settled, turn, until};
use serde_json::{Value, json};

const FULL: RuntimeMode = RuntimeMode::FullAccess;

fn tasks(status: &str) -> Value {
    json!({"type":"extension_event","name":"omo.task.updated","data":{"parent_session_id":"s","tasks":[
        {"task_id":"st_1","status":status,"name":"look","description":"Look around","task_summary":"Look"},
    ]}})
}

fn graph() -> Value {
    json!({"type":"extension_event","name":"omo.dag.updated","data":{"parent_session_id":"s","runs":[
        {"run_id":"g","name":"Ship","status":"running","nodes":[],"waves":[]},
    ]}})
}

fn is_task(event: &EngineEvent, wanted: TurnItemStatus) -> bool {
    matches!(event, EngineEvent::SubagentUpdate { subagent_id, status, .. } if subagent_id == "st_1" && *status == wanted)
}

async fn with_work(host: &Host) -> EngineHandle {
    let mut handle = host.start(FULL, &[]).await;
    turn(&handle, FULL).await;
    let events = until(&mut handle, finished).await;
    assert!(
        events
            .iter()
            .any(|event| is_task(event, TurnItemStatus::Running))
    );
    handle
}

fn busy_host() -> Host {
    Host::new().plays("turn", &[tasks("running"), graph(), settled()])
}

#[tokio::test]
async fn one_task_is_stopped_after_its_turn_and_its_end_is_shown() {
    let host = busy_host().plays("cancelled", &[tasks("cancelled")]);
    std::fs::write(
        host.0.join("cancel"),
        r#"{"kind":"cancelled","task_id":"st_1"}"#,
    )
    .unwrap();
    let mut handle = with_work(&host).await;
    handle.session.stop_subagent("st_1").await.unwrap();
    until(&mut handle, |event| {
        is_task(event, TurnItemStatus::Cancelled)
    })
    .await;
    assert_eq!(
        host.sent("extension_request"),
        [
            json!({"type":"extension_request","name":"omo.task.cancel","data":{"task_id":"st_1","reason":"Stopped by the user"}})
        ]
    );
    for gone in ["st_1", "nobody"] {
        let answer = handle.session.stop_subagent(gone).await;
        assert!(
            matches!(answer, Err(EngineError::Unavailable(_))),
            "{answer:?}"
        );
    }
    let graph = handle.session.stop_subagent("g").await;
    assert!(
        matches!(graph, Err(EngineError::Unsupported(_))),
        "{graph:?}"
    );
    assert_eq!(host.sent("extension_request").len(), 1);
    handle.session.shutdown().await;
}

#[tokio::test]
async fn the_engines_answer_to_a_stop_decides_what_the_person_is_told() {
    for (answer, wanted) in [
        (Some(json!({"kind":"cancel_pending"})), "ok"),
        (Some(json!({"kind":"noop"})), "unavailable"),
        (Some(json!({"kind":"something_new"})), "transport"),
        // An engine without the request refuses it.
        (None, "unsupported"),
    ] {
        let host = busy_host();
        if let Some(answer) = &answer {
            std::fs::write(host.0.join("cancel"), answer.to_string()).unwrap();
        }
        let handle = with_work(&host).await;
        let told = match handle.session.stop_subagent("st_1").await {
            Ok(()) => "ok",
            Err(EngineError::Unavailable(_)) => "unavailable",
            Err(EngineError::Transport(_)) => "transport",
            Err(EngineError::Unsupported(_)) => "unsupported",
            Err(other) => panic!("{other:?}"),
        };
        assert_eq!(told, wanted, "{answer:?}");
        handle.session.shutdown().await;
    }
}

#[tokio::test]
async fn a_task_that_runs_when_the_process_ends_is_settled_before_the_exit() {
    let host = busy_host();
    let mut handle = with_work(&host).await;
    handle.session.shutdown().await;
    let events = until(&mut handle, |event| {
        matches!(event, EngineEvent::Exited { .. })
    })
    .await;
    assert!(
        events
            .iter()
            .any(|event| is_task(event, TurnItemStatus::Interrupted)),
        "{events:?}"
    );
}

#[tokio::test]
async fn account_limits_are_read_at_the_start_and_followed() {
    let account = |provider: &str, used: u32| json!({"provider":provider,"account":"default","reportedAt":"2026-12-27T00:00:00Z","windows":[{"id":"w","label":"7d","windowMinutes":10080,"usedPercent":used}]});
    let mut report = account("p", 55);
    report["type"] = json!("subscription_limits");
    let host = Host::new().plays("turn", &[report, settled()]);
    let known = json!({"accounts":[account("p", 20), account("q", 99)]});
    std::fs::write(host.0.join("limits"), known.to_string()).unwrap();
    let mut handle = host.start(FULL, &[]).await;
    // The start's own answer is behind this one.
    handle.session.background_work_now().await;
    turn(&handle, FULL).await;
    let events = until(&mut handle, finished).await;
    let used: Vec<f64> = (events.iter())
        .filter_map(|event| match event {
            EngineEvent::ProviderUsage { usage } => Some(usage.windows[0].used_percent),
            _ => None,
        })
        .collect();
    assert_eq!(used, [20.0, 55.0]);
    handle.session.shutdown().await;
}

#[tokio::test]
async fn pi_has_no_task_to_stop() {
    let host = Host::new();
    let handle = goat2_engine_api::EngineFactory::start(
        &host.factory_for(PiProfile::Pi),
        host.spec(FULL, &[], &[]),
    )
    .await
    .unwrap();
    let answer = handle.session.stop_subagent("st_1").await;
    assert!(
        matches!(answer, Err(EngineError::Unsupported(_))),
        "{answer:?}"
    );
    handle.session.shutdown().await;
}
