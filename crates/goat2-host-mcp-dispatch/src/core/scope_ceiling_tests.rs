//! A bot with limited external tools cannot reach them through another thread, a queue or a scheduled task.

use std::sync::Arc;

use goat2_contracts::{
    BotConnectorBindings, BotConnectorGrant, BotId, BotToolAllowlist, BotTools, BotToolsAll,
    ConnectorAccessLevel, ItemId, ParentRef, RuntimeMode, ThreadId, ThreadKind,
};
use serde_json::{Value, json};

use super::bot_work_kind_tests::{active, bot_caller, make_host, person_caller, selection};
use super::scope_ceiling::REASON;
use crate::HostMcp as _;
use crate::api::{Caller, McpHost, SurfaceResult};
use crate::core::Host;
use crate::core::commands::{NewThread, create_thread, engine_config};
use crate::mcp::extra_dispatch::handle_host;
use crate::mcp::remote_dispatch::{OpenedPeerStream, PeerDialer, RemoteDialError};
use crate::scheduled_tasks::{CreateTaskRequest, StoredSchedule};

const PEER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";

struct BoundPeer;

#[async_trait::async_trait]
impl PeerDialer for BoundPeer {
    async fn open_rpc_stream(&self, _host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        Err(RemoteDialError::UnknownPeer("not dialled".into()))
    }
    fn is_bound_peer(&self, node_id: &str) -> bool {
        node_id == PEER
    }
}

fn no_tools() -> BotConnectorBindings {
    BotConnectorBindings {
        default_access: ConnectorAccessLevel::ReadWrite,
        policy_version: 1,
        connectors: [(
            "linear".to_owned(),
            BotConnectorGrant {
                access: ConnectorAccessLevel::ReadWrite,
                allowed_accounts: None,
                allowed_tools: Some(Vec::new()),
                approval_override: None,
            },
        )]
        .into(),
    }
}

fn bot_of(host: &Host, caller: &Caller) -> BotId {
    crate::bot::registry::bot_of_thread(host, &caller.thread_id)
        .unwrap()
        .bot_id
}

fn set_limits(host: &Host, bot: &BotId, limits: Option<BotConnectorBindings>) {
    crate::bot::registry::update_bot(host, bot, |b| b.connectors = limits).unwrap();
}

/// A worker of `parent` that belongs to `bot`.
fn worker(host: &Host, dir: &std::path::Path, parent: &Caller, bot: Option<BotId>) -> ThreadId {
    let engine = engine_config(
        &selection(),
        RuntimeMode::FullAccess,
        dir.display().to_string(),
    );
    create_thread(
        host,
        None,
        NewThread {
            kind: ThreadKind::Worker,
            title: "worker".into(),
            bot_id: bot,
            parent: Some(ParentRef {
                thread_id: parent.thread_id.clone(),
                by_item_id: ItemId::new("item_worker"),
                wake_policy: Default::default(),
            }),
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine,
            project_id: None,
        },
    )
    .unwrap()
    .id
}

fn reason(result: &SurfaceResult) -> String {
    match result.error() {
        Some(error) => error.reason.clone(),
        None => "ok".to_owned(),
    }
}

async fn queue_call(host: &Host, me: &Caller, path: &str, mut args: Value, on: Value) -> String {
    for (key, value) in on.as_object().unwrap() {
        args[key] = value.clone();
    }
    let result = match path {
        "queued_run.start" => {
            let args = serde_json::from_value(args).unwrap();
            match host.mcp().authorize_queued_run_start(me, &args).await {
                Ok(()) => host.mcp().queued_run_start(me, args).await,
                Err(error) => error.into(),
            }
        }
        "queue.promote_to_steer" => crate::mcp::part5_ops::handle_host(host, me, path, args)
            .await
            .unwrap(),
        _ => handle_host(host, me, path, args).await.unwrap(),
    };
    reason(&result)
}

#[tokio::test]
async fn a_limited_bot_cannot_decide_what_a_wider_thread_runs_from_its_queue() {
    let (host, dir) = make_host().await;
    host.set_peer_dialer(Arc::new(BoundPeer));
    let limited = bot_caller(&host, "limited").await;
    let wide = bot_caller(&host, "wide").await;
    let limited_bot = bot_of(&host, &limited);
    let target = worker(&host, dir.path(), &limited, Some(bot_of(&host, &wide)));
    let own = worker(&host, dir.path(), &limited, None);
    let id = json!("input-1");
    let runs = [
        ("queue.edit", json!({"queuedRunId": id, "text": "call it"})),
        ("queue.reorder", json!({"queuedRunIds": [id]})),
        ("queue.resume", json!({})),
        ("queue.hold", json!({"held": false})),
        (
            "queue.promote_to_steer",
            json!({"queuedRunId": id, "clientRequestId": "steer-1"}),
        ),
        (
            "queued_run.start",
            json!({"queuedRunId": id, "clientRequestId": "start-1"}),
        ),
    ];
    let keeps = [
        ("queue.hold", json!({"held": true})),
        ("queue.cancel", json!({"queuedRunId": id})),
    ];
    let elsewhere = json!({"threadId": "thr_there", "host": PEER});
    for limits in [None, Some(no_tools())] {
        set_limits(&host, &limited_bot, limits.clone());
        for (path, args) in &runs {
            let refused = queue_call(
                &host,
                &limited,
                path,
                args.clone(),
                json!({"threadId": target}),
            )
            .await;
            assert_eq!(refused == REASON, limits.is_some(), "{path}: {refused}");
            let there = queue_call(&host, &limited, path, args.clone(), elsewhere.clone()).await;
            assert_eq!(there == REASON, limits.is_some(), "{path} there: {there}");
            // A worker of the same bot has the same limits.
            let same = queue_call(
                &host,
                &limited,
                path,
                args.clone(),
                json!({"threadId": own}),
            )
            .await;
            assert_ne!(same, REASON, "{path}");
        }
        for (path, args) in &keeps {
            for on in [json!({"threadId": target}), elsewhere.clone()] {
                let kept = queue_call(&host, &limited, path, args.clone(), on).await;
                assert_ne!(kept, REASON, "{path}");
            }
        }
    }
    // The server list of the bot's tools counts as well, and a deleted bot may use nothing.
    set_limits(&host, &limited_bot, None);
    crate::bot::registry::update_bot(&host, &limited_bot, |b| {
        b.tools = Some(BotTools {
            mcp_servers: BotToolAllowlist::Only(Vec::new()),
            skills: BotToolAllowlist::All(BotToolsAll::All),
        });
    })
    .unwrap();
    let edit = &runs[0];
    let on = json!({"threadId": target});
    assert_eq!(
        queue_call(&host, &limited, edit.0, edit.1.clone(), on.clone()).await,
        REASON
    );
    host.bot_state()
        .lock_bots()
        .unwrap()
        .retain(|b| b.bot_id != limited_bot);
    assert_eq!(
        queue_call(&host, &limited, edit.0, edit.1.clone(), on).await,
        REASON
    );
    host.shutdown().await;
}

#[tokio::test]
async fn a_limited_bot_cannot_message_another_machine() {
    let (host, _dir) = make_host().await;
    host.set_peer_dialer(Arc::new(BoundPeer));
    let me = bot_caller(&host, "sender").await;
    let send = || {
        let args = json!({"threadId": "thr_there", "text": "call it", "host": PEER});
        serde_json::from_value(args).unwrap()
    };
    assert_ne!(reason(&host.mcp().thread_send(&me, send()).await), REASON);
    set_limits(&host, &bot_of(&host, &me), Some(no_tools()));
    assert_eq!(reason(&host.mcp().thread_send(&me, send()).await), REASON);
    host.shutdown().await;
}

fn stored_task(host: &Host, prompt: &str, bound: Option<&ThreadId>) -> String {
    let schedule: StoredSchedule =
        serde_json::from_value(json!({"type": "interval", "everyMs": 3_600_000})).unwrap();
    host.scheduled_tasks()
        .create_task(CreateTaskRequest {
            project_id: "default".into(),
            title: "task".into(),
            prompt: prompt.into(),
            schedule,
            bound_thread_id: bound.map(|id| id.as_str().to_owned()),
            ..Default::default()
        })
        .unwrap()
        .scheduled_task_id
}

#[tokio::test]
async fn a_limited_bot_cannot_schedule_work_outside_its_limits() {
    let (host, dir) = make_host().await;
    let me = bot_caller(&host, "planner").await;
    let person = person_caller(&host, dir.path(), "person", false);
    let mode = |b: &mut goat2_contracts::BotProfile| b.connectors = Some(no_tools());
    crate::bot::registry::update_bot(&host, &bot_of(&host, &me), mode).unwrap();
    let every = json!({"type": "interval", "everyMs": 3_600_000});
    let create = async |caller: &Caller, prompt: &str, bind: Option<bool>| {
        let mut args = json!({"prompt": prompt, "schedule": every});
        if let Some(bind) = bind {
            args["bindToCurrentThread"] = json!(bind);
        }
        let args = serde_json::from_value(args).unwrap();
        reason(&host.mcp().schedule_create(caller, args).await)
    };
    let routine = "team-routine:nightly";
    let inline = "goat-team-routine/v1\n{\"steps\":[]}";
    assert_eq!(create(&me, "look", Some(false)).await, REASON);
    assert_eq!(create(&me, routine, None).await, REASON);
    assert_eq!(create(&me, inline, None).await, REASON);
    assert_eq!(create(&me, "look", None).await, "ok");
    assert_eq!(create(&person, "look", Some(false)).await, "ok");

    let update = async |id: &str, change: Value| {
        let mut args = json!({"scheduledTaskId": id});
        for (key, value) in change.as_object().unwrap() {
            args[key] = value.clone();
        }
        let args = serde_json::from_value(args).unwrap();
        reason(&host.mcp().schedule_update(&me, args).await)
    };
    let run = async |id: &str| {
        let args = serde_json::from_value(json!({"taskId": id})).unwrap();
        reason(&host.mcp().schedule_run(&me, args).await)
    };
    let mine = stored_task(&host, "look", Some(&me.thread_id));
    assert_eq!(update(&mine, json!({"prompt": "look again"})).await, "ok");
    for change in [
        json!({"bindToCurrentThread": false}),
        json!({"prompt": routine}),
        json!({"prompt": inline}),
    ] {
        assert_eq!(update(&mine, change.clone()).await, REASON, "{change}");
    }
    for wider in [
        stored_task(&host, "look", None),
        stored_task(&host, "look", Some(&person.thread_id)),
        stored_task(&host, routine, Some(&me.thread_id)),
    ] {
        assert_eq!(update(&wider, json!({"prompt": "call it"})).await, REASON);
        assert_eq!(update(&wider, json!({"enabled": false})).await, REASON);
        assert_eq!(run(&wider).await, REASON);
        let args = serde_json::from_value(json!({"scheduledTaskId": wider})).unwrap();
        assert_ne!(reason(&host.mcp().schedule_delete(&me, args).await), REASON);
    }

    // The gate that runs first for a task of another machine.
    let gate = |caller: Caller| {
        let host = host.clone();
        async move {
            let gate = crate::scheduled_tasks::gate::fence_and_authorize_schedule_write(
                &host,
                &caller,
                "schedule.create",
                None,
                true,
                false,
            );
            goat2_host_ports::remote_symmetry::with_schedule_machine(Some("m-b".into()), gate)
                .await
                .map(|_| ())
        }
    };
    let refused = gate(me.clone()).await.unwrap_err();
    assert_eq!(reason(&refused), REASON);
    assert!(gate(person.clone()).await.is_ok());
    let _ = active(&host, &person.thread_id, ThreadKind::User);
    host.shutdown().await;
}
