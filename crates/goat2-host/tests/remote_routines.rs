//! Routines on another computer over Pen 2 (#7636, `ui_remote_settings.routines/1`, `PeerRpcBody::UiSettings`): Mac A's
//! window lists, creates, changes, runs and deletes Mac B's scheduled tasks and only Mac B's. A webhook routine's address
//! stays on its computer, narrow roles are refused, and an older computer is told to update and gets no frame.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;
use std::sync::Arc;

use goat2_contracts::ClientFrame;
use goat2_host::api::WsHost;
use goat2_host::core::Host;
use goat2_host::ws::peer::{MESH_CAPABILITIES, PeerRole};
use goat2_host::ws::router;
use serde_json::{Value, json};

mod remote_settings_support;
use remote_settings_support::*;

const KEPT: &str = "AKIAHUNTER2STAGING77";

fn hourly() -> Value {
    json!({"type": "interval", "everyMs": 3_600_000})
}

fn frame(kind: &str, key: &str, extra: Value) -> Value {
    let mut frame = json!({"type": kind, "reqId": key, "clientRequestId": key});
    for (name, value) in extra.as_object().unwrap() {
        frame[name] = value.clone();
    }
    frame
}

/// The same frame for Mac B.
fn there(mut frame: Value) -> Value {
    frame["machine"] = remote_machine();
    frame
}

async fn asked(ws: &mut UiSocket, frame: Value) -> Value {
    let req_id = frame["reqId"].clone();
    send_json(ws, frame).await;
    read_until(ws, |v| {
        v["type"] == "command_result" && v["reqId"] == req_id
    })
    .await
}

/// A command from the machine's own window.
async fn own(host: &Host, frame: Value) -> Value {
    let frame: ClientFrame = serde_json::from_value(frame).unwrap();
    serde_json::to_value(WsHost::command(host, frame).await.unwrap()).unwrap()
}

fn titles(answer: &Value) -> Vec<String> {
    answer["scheduledTasks"]
        .as_array()
        .unwrap_or_else(|| panic!("{answer}"))
        .iter()
        .map(|task| task["title"].as_str().unwrap().to_owned())
        .collect()
}

async fn mesh_with_scheduler() -> Mesh {
    Mesh::with_b_options(|opts| {
        opts.scheduler_runner = Some(Arc::new(goat2_host_scheduler::SchedulerDispatch));
    })
    .await
}

#[tokio::test]
async fn routines_are_listed_changed_run_and_deleted_on_the_other_computer_only() {
    let mesh = mesh_with_scheduler().await;
    let mut ws = mesh.connect().await;
    send_json(
        &mut ws,
        json!({"type": "subscribe_host_status", "subId": "hs"}),
    )
    .await;
    let status = read_until(&mut ws, |v| v["type"] == "host_status").await;
    assert_eq!(status["remoteRoutines"], true, "{status}");

    let on_a = frame(
        "create_scheduled_task",
        "a-1",
        json!({"title": "On A", "prompt": "Check A", "schedule": hourly()}),
    );
    own(&mesh.a.host, on_a).await;
    let create = there(frame(
        "create_scheduled_task",
        "c-1",
        json!({"title": "On B", "prompt": "Check B", "schedule": hourly()}),
    ));
    let made = asked(&mut ws, create.clone()).await;
    assert_eq!(made["ok"], true, "{made}");
    let id = made["value"]["scheduledTask"]["scheduledTaskId"].clone();
    // The same request again is the same routine.
    let again = asked(&mut ws, create).await;
    assert_eq!(again["value"]["scheduledTask"]["scheduledTaskId"], id);

    let listed = asked(
        &mut ws,
        there(frame("list_scheduled_tasks", "l-1", json!({}))),
    )
    .await;
    assert_eq!(titles(&listed["value"]), ["On B"], "{listed}");
    assert_eq!(
        titles(
            &own(
                &mesh.a.host,
                frame("list_scheduled_tasks", "l-a", json!({}))
            )
            .await
        ),
        ["On A"]
    );

    let paused = asked(
        &mut ws,
        there(frame(
            "update_scheduled_task",
            "u-1",
            json!({"scheduledTaskId": id, "enabled": false}),
        )),
    )
    .await;
    assert_eq!(
        paused["value"]["scheduledTask"]["enabled"], false,
        "{paused}"
    );
    let ran = asked(
        &mut ws,
        there(frame(
            "run_scheduled_task",
            "r-1",
            json!({"scheduledTaskId": id}),
        )),
    )
    .await;
    assert_eq!(ran["ok"], true, "{ran}");
    let run = &ran["value"]["scheduledTaskRun"];
    assert_eq!(run["task"]["runCount"], 1, "{ran}");
    let thread = goat2_contracts::ThreadId::new(run["threadId"].as_str().unwrap());
    assert!(
        mesh.b.host.store().card(&thread).is_some(),
        "it runs on Mac B"
    );
    assert!(
        mesh.a.host.store().card(&thread).is_none(),
        "and only there"
    );

    let deleted = asked(
        &mut ws,
        there(frame(
            "delete_scheduled_task",
            "d-1",
            json!({"scheduledTaskId": id}),
        )),
    )
    .await;
    assert_eq!(deleted["value"]["scheduledTaskDeleted"], true, "{deleted}");
    assert!(
        titles(
            &own(
                &mesh.b.host,
                frame("list_scheduled_tasks", "l-b", json!({}))
            )
            .await
        )
        .is_empty()
    );
    mesh.close().await;
}

#[tokio::test]
async fn a_webhook_address_and_a_hidden_secret_stay_on_their_computer() {
    let mesh = mesh_with_scheduler().await;
    let mut ws = mesh.connect().await;
    let made = own(
        &mesh.b.host,
        frame(
            "create_scheduled_task",
            "b-1",
            json!({"title": "Hook", "prompt": "Handle it", "schedule": {"type": "webhook"}}),
        ),
    )
    .await;
    let path = made["scheduledTask"]["webhookPath"]
        .as_str()
        .expect("the owner's window has the address")
        .to_owned();
    let token = path.rsplit('/').next().unwrap().to_owned();
    let id = made["scheduledTask"]["scheduledTaskId"].clone();

    for asking in [
        frame("list_scheduled_tasks", "l-1", json!({})),
        frame(
            "update_scheduled_task",
            "u-1",
            json!({"scheduledTaskId": id, "enabled": false}),
        ),
    ] {
        let answer = asked(&mut ws, there(asking)).await;
        assert_eq!(answer["ok"], true, "{answer}");
        assert!(!answer.to_string().contains(&token), "{answer}");
        assert!(!answer.to_string().contains("webhookPath"), "{answer}");
    }
    // Its requests can be read there, and a webhook can be neither made nor changed from here.
    let requests = asked(
        &mut ws,
        there(frame(
            "list_webhook_deliveries",
            "w-1",
            json!({"scheduledTaskId": id}),
        )),
    )
    .await;
    assert_eq!(requests["ok"], true, "{requests}");
    let hook = json!({"type": "webhook"});
    for asking in [
        frame(
            "create_scheduled_task",
            "c-w",
            json!({"prompt": "x", "schedule": hook}),
        ),
        frame(
            "update_scheduled_task",
            "u-w",
            json!({"scheduledTaskId": id, "schedule": hook}),
        ),
    ] {
        let refused = asked(&mut ws, there(asking)).await;
        assert_eq!(refused["error"]["reason"], "invalid_request", "{refused}");
    }

    // A pre-check that holds a secret shows here without it, so saving what is shown would lose the secret.
    let gated = own(
        &mesh.b.host,
        frame(
            "create_scheduled_task",
            "b-2",
            json!({"title": "Gated", "prompt": "Deploy", "schedule": hourly(), "gateScript": format!("check --key {KEPT}")}),
        ),
    )
    .await;
    let gated_id = gated["scheduledTask"]["scheduledTaskId"].clone();
    let listed = asked(
        &mut ws,
        there(frame("list_scheduled_tasks", "l-2", json!({}))),
    )
    .await;
    assert!(!listed.to_string().contains(KEPT), "{listed}");
    let edit = |key: &str, extra: Value| {
        let mut asking = there(frame("update_scheduled_task", key, extra));
        asking["scheduledTaskId"] = gated_id.clone();
        asking
    };
    let refused = asked(
        &mut ws,
        edit(
            "u-2",
            json!({"gateScript": "check --key [REDACTED] --fast"}),
        ),
    )
    .await;
    assert_eq!(refused["error"]["reason"], "not_allowed", "{refused}");
    let paused = asked(&mut ws, edit("u-3", json!({"enabled": false}))).await;
    assert_eq!(paused["ok"], true, "{paused}");
    let kept = own(
        &mesh.b.host,
        frame("list_scheduled_tasks", "l-b", json!({})),
    )
    .await;
    assert!(kept.to_string().contains(KEPT), "the value stays on Mac B");
    mesh.close().await;
}

#[tokio::test]
async fn narrow_roles_reach_no_routine() {
    let mesh = mesh_with_scheduler().await;
    let mut ws = mesh.connect().await;
    for role in [PeerRole::Worker, PeerRole::Voter, PeerRole::Phone] {
        mesh.access.set_member_role("node-a", role);
        for asking in [
            frame("list_scheduled_tasks", &format!("l-{role:?}"), json!({})),
            frame(
                "create_scheduled_task",
                &format!("c-{role:?}"),
                json!({"prompt": "x", "schedule": hourly()}),
            ),
        ] {
            let denied = asked(&mut ws, there(asking)).await;
            assert_eq!(denied["ok"], false, "{role:?}: {denied}");
        }
    }
    assert!(
        titles(
            &own(
                &mesh.b.host,
                frame("list_scheduled_tasks", "l-b", json!({}))
            )
            .await
        )
        .is_empty()
    );
    mesh.close().await;
}

/// A GOAT 2 with every other capability is told to update, and never sees the frame.
#[tokio::test]
async fn an_older_computer_is_asked_nothing() {
    let known: Vec<&'static str> = (MESH_CAPABILITIES.iter().copied())
        .filter(|cap| !cap.contains("routines"))
        .collect();
    assert_eq!(known.len() + 1, MESH_CAPABILITIES.len());
    let a = open_test_host("device-a", "Mac A").await;
    a.host.set_peer_dialer(Arc::new(CapsDialer(known)));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?token=ui-token", listener.local_addr().unwrap());
    let app = router(Arc::new(a.host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut ws = tokio_tungstenite::connect_async(&url).await.unwrap().0;
    for asking in [
        frame("list_scheduled_tasks", "l", json!({})),
        frame("run_scheduled_task", "r", json!({"scheduledTaskId": "s1"})),
    ] {
        let answer = asked(&mut ws, there(asking)).await;
        assert_eq!(answer["error"]["reason"], "remote_outdated", "{answer}");
        assert!(
            answer.to_string().contains("manage its routines"),
            "{answer}"
        );
    }
    a.host.shutdown().await;
    server.abort();
}
