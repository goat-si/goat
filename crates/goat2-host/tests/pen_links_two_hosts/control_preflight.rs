//! control.plan and control.run ask the fleet preflight before a plan reaches a linked machine, over real Pen links.

use super::*;
use goat2_contracts::ClientFrame;
use goat2_host::api::{Caller, McpHost, SurfaceResult};
use goat2_host_mcp_dispatch::HostMcp as _;

/// A live run on the fixture's local host.
async fn working_thread(host: &Host) -> Caller {
    let start = ClientFrame::StartThread {
        additional_workspace_roots: None,
        context_records: None,
        interaction_mode: None,
        attachments: None,
        machine: None,
        req_id: "start".into(),
        client_request_id: "start".into(),
        kind: ThreadKind::User,
        title: Some("asks".into()),
        bot_id: None,
        parent: None,
        side_chat_of: None,
        model_selection: Some(ModelSelection {
            instance_id: "codex".into(),
            model: "test-model".into(),
            options: None,
        }),
        runtime_mode: Some(RuntimeMode::FullAccess),
        cwd: Some("/tmp".into()),
        text: Some("hello".into()),
        mode: None,
        workspace_strategy: None,
        project_id: None,
    };
    let thread_id = host.command(start).await.unwrap().thread_id.unwrap();
    let live = async {
        loop {
            let now = host.runtime_of(&thread_id);
            if let Some((run_id, process_generation)) =
                now.and_then(|rt| Some((rt.active_run?, rt.process_generation)))
            {
                return Caller {
                    thread_id: thread_id.clone(),
                    run_id,
                    process_generation,
                    kind: ThreadKind::User,
                };
            }
            tokio::task::yield_now().await;
        }
    };
    let limit = Duration::from_secs(10);
    tokio::time::timeout(limit, live)
        .await
        .expect("the run starts")
}

fn plan(steps: &[(&str, Option<&str>, &str, Value)]) -> Value {
    let steps: Vec<Value> = (steps.iter())
        .map(|(id, host, key, value)| {
            json!({ "id": id, "host": host, "action": { "type": "update_setting", "key": key, "value": value } })
        })
        .collect();
    json!({ "schema": 1, "steps": steps, "maxParallel": 4 })
}

async fn preview(host: &Host, caller: &Caller, plan: &Value) -> Value {
    let args = json!({ "plan": plan });
    match McpHost::dispatch_extra(host.mcp(), caller, "control.plan", args).await {
        Some(SurfaceResult::Ok { value, .. }) => value,
        other => panic!("{other:?}"),
    }
}

async fn refused(host: &Host, caller: &Caller, plan: &Value) -> (String, Value) {
    let args = json!({ "plan": plan, "clientRequestId": "held" });
    let run = McpHost::precheck_control_extended_write(host.mcp(), caller, "control.run", &args);
    match run.await {
        Err(SurfaceResult::Error { error }) => (error.reason, error.details.unwrap_or_default()),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_plan_reaches_a_linked_machine_only_while_that_machine_is_ready() {
    let fx = setup_two_hosts().await;
    let dialer = PenPeerDialer::new(fx.local.pen_links_slot().clone());
    fx.local.set_peer_dialer(Arc::new(dialer));
    let caller = working_thread(&fx.local).await;
    let routine = plan(&[(
        "there",
        Some(REMOTE_DEVICE_ID),
        "promptSuggestions",
        json!(false),
    )]);
    let sensitive = plan(&[
        ("here", None, "goatBotAlerts", json!("off")),
        (
            "there",
            Some(REMOTE_DEVICE_ID),
            "blockedBrowserHosts",
            json!(["bank.example.com"]),
        ),
    ]);

    // Both machines are ready. The linked one goes first and alone, before the machine that coordinates.
    let ready = preview(&fx.local, &caller, &sensitive).await;
    assert!(ready["preflight"].get("blocked").is_none(), "{ready}");
    assert_eq!(ready["preflight"]["canary"], REMOTE_DEVICE_ID);
    assert_eq!(ready["batches"], json!([["there"], ["here"]]));
    assert_eq!(ready["steps"][1]["available"], json!(true), "{ready}");
    let args = json!({ "plan": routine, "clientRequestId": "runs" });
    McpHost::precheck_control_extended_write(fx.local.mcp(), &caller, "control.run", &args)
        .await
        .unwrap();

    // A plan of this machine alone needs no fleet.
    let alone = plan(&[("here", None, "goatBotAlerts", json!("off"))]);
    assert!(
        preview(&fx.local, &caller, &alone)
            .await
            .get("preflight")
            .is_none()
    );

    // The link drops: the plan says so, and a run asks nobody and changes neither machine.
    fx.remote_online.store(false, Ordering::SeqCst);
    fx.pen_links.sync(&[
        member(LOCAL_PEN_NODE, "Local Mac", true),
        member(REMOTE_PEN_NODE, "Remote Box", false),
    ]);
    let before = fx.local.settings_store().get();
    let held = preview(&fx.local, &caller, &sensitive).await;
    assert_eq!(held["preflight"]["blocked"], "host_not_ready", "{held}");
    assert_eq!(held["steps"][1]["available"], json!(false));
    assert_eq!(held["steps"][1]["unavailableReason"], "offline");
    for plan in [&routine, &sensitive] {
        let (reason, details) = refused(&fx.local, &caller, plan).await;
        assert_eq!(reason, "preflight_blocked");
        assert_eq!(
            details["preflight"]["hosts"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|host| host["readiness"] == "offline")
                .count(),
            1
        );
    }
    assert!(
        fx.local
            .store()
            .fold(&caller.thread_id)
            .unwrap()
            .open_requests
            .is_empty()
    );
    assert_eq!(fx.local.settings_store().get(), before);
    assert!(fx._remote.settings_store().get().prompt_suggestions);
}

/// Another machine cannot prove that a person clicked there.
#[tokio::test]
async fn another_machine_cannot_answer_a_control_plan() {
    let fx = setup_two_hosts().await;
    let peer = Peer {
        node_id: LOCAL_PEN_NODE.to_owned(),
        name: "Local Mac".to_owned(),
    };
    let answer = |id: &str| goat2_host_peer::rpc::PeerRpcRequest {
        brain_fence: None,
        req_id: "answer".into(),
        body: serde_json::from_value(json!({ "op": "ui_thread_control", "frame": {
            "type": "resolve_request", "reqId": "r", "clientRequestId": id,
            "threadId": "remote-thread-1", "requestId": id, "outcome": "accept",
        }}))
        .unwrap(),
    };
    for (id, refused) in [
        ("grant_control_1", Some("human_required")),
        ("grant_1", None),
    ] {
        let access = &fx.remote_access;
        let reply =
            WsHost::handle_peer_rpc_with_access(&fx._remote, &peer, answer(id), access).await;
        let reason = reply.error.map(|error| error.reason);
        assert_eq!(reason.as_deref(), refused, "{id}");
    }
}
