// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use goat2_contracts::{ProjectId, ProjectListInput, ProjectReadInput, RunId, ThreadId, ThreadKind};
use goat2_host::api::{Caller, McpHost, ProjectCreateArgs, SurfaceResult, WsHost};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::{LaneAStore, ThreadStore};
use serde_json::{Value, json};
use std::sync::Arc;

fn caller(id: &str, kind: ThreadKind) -> Caller {
    Caller {
        process_generation: 1,
        thread_id: ThreadId::from(id),
        run_id: RunId::from("run"),
        kind,
    }
}
fn args(value: Value) -> ProjectCreateArgs {
    serde_json::from_value(value).unwrap()
}
fn value(result: SurfaceResult) -> Value {
    serde_json::to_value(result).unwrap()
}

#[tokio::test]
async fn creates_with_caller_scoped_receipts_and_frame_refusals() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (store, _) = LaneAStore::open(root).unwrap();
    let host = Host::open(
        HostOptions::new(
            root.to_path_buf(),
            1,
            "token".into(),
            root.display().to_string(),
        ),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(root).unwrap(),
    )
    .unwrap();
    let bot = caller("bot", ThreadKind::Bot);
    let other = caller("other", ThreadKind::Bot);
    let worker = caller("worker", ThreadKind::Worker);
    let folder = root.join("one");
    let folder2 = root.join("two");
    std::fs::create_dir(&folder).unwrap();
    std::fs::create_dir(&folder2).unwrap();
    let input = json!({"title":"one", "workspaceRoot":folder, "clientRequestId":"same"});
    assert_eq!(
        value(
            host.mcp()
                .project_create(&worker, args(input.clone()))
                .await
        )["error"]["reason"],
        "bots_only"
    );
    let first = value(host.mcp().project_create(&bot, args(input.clone())).await);
    assert_eq!(first["status"], "ok", "{first}");
    assert_eq!(
        first,
        value(host.mcp().project_create(&bot, args(input)).await)
    );
    let second = value(
        host.mcp()
            .project_create(
                &other,
                args(json!({"title":"two", "workspaceRoot":folder2, "clientRequestId":"same"})),
            )
            .await,
    );
    assert_eq!(second["status"], "ok", "{second}");
    assert_ne!(first["value"]["id"], second["value"]["id"]);
    let list = value(
        host.mcp()
            .project_list(
                &bot,
                ProjectListInput {
                    host: None,
                    cursor: None,
                    limit: None,
                }
                .into(),
            )
            .await,
    );
    assert_eq!(list["value"]["projects"].as_array().unwrap().len(), 2);
    let read = value(
        host.mcp()
            .project_read(
                &bot,
                ProjectReadInput {
                    project_id: ProjectId::new(first["value"]["id"].as_str().unwrap()),
                    host: None,
                },
            )
            .await,
    );
    assert_eq!(read["value"]["id"], first["value"]["id"]);
    let title = value(
        host.mcp()
            .project_create(
                &bot,
                args(json!({"title":"missing", "clientRequestId":"title"})),
            )
            .await,
    );
    assert_eq!(title["status"], "ok", "{title}");
    assert_eq!(title["value"]["title"], "missing");
    assert_eq!(
        title,
        value(
            host.mcp()
                .project_create(
                    &bot,
                    args(json!({"title":"missing", "clientRequestId":"title"})),
                )
                .await
        )
    );
    let title_extra = value(
        host.mcp().project_create(
            &bot,
            args(json!({"title":"extra", "createWorkspaceRootIfMissing":true, "clientRequestId":"title-extra"})),
        )
        .await,
    );
    assert_eq!(
        title_extra["error"]["reason"], "project_invalid",
        "{title_extra}"
    );
    let model = value(host.mcp().project_create(&bot, args(json!({"title":"model", "workspaceRoot":root, "clientRequestId":"model", "defaultModelSelection":{"instanceId":"codex", "model":"x"}}))).await);
    assert_eq!(model["error"]["reason"], "project_invalid");
}

async fn live_caller(host: &Host, fake: &FakeEngine, id: &str) -> Caller {
    let thread_id = ThreadId::new(id);
    host.command(serde_json::from_value(json!({"type":"send_input", "reqId":"r", "clientRequestId":format!("live-{id}"), "threadId":thread_id, "text":"go", "mode":"followup"})).unwrap()).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let token = fake.calls().into_iter().find_map(|call| match call {
                FakeCall::Start {
                    thread_id: id,
                    mcp_token,
                    ..
                } if id == thread_id => Some(mcp_token),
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
    .unwrap()
}

#[tokio::test]
async fn updates_use_bot_scoped_receipts_and_project_frames() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (store, _) = LaneAStore::open(root).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..Default::default()
    });
    for id in ["bot", "other"] {
        let card: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
            "../../goat2-contracts/tests/fixtures/thread_card/example.json"
        ))
        .unwrap();
        store
            .create(
                &ThreadId::new(id),
                goat2_contracts::ThreadCreated {
                    capability_ceiling: None,
                    kind: ThreadKind::Bot,
                    title: id.into(),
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
                    follow_up_mode: goat2_contracts::FollowUpMode::Steer,
                    bot_work_kind: None,
                    google_workspace_connectors: None,
                },
            )
            .unwrap();
    }
    let host = Host::open(
        HostOptions::new(
            root.to_path_buf(),
            1,
            "token".into(),
            root.display().to_string(),
        ),
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(root).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let bot = live_caller(&host, &fake, "bot").await;
    let other = live_caller(&host, &fake, "other").await;
    let worker = caller("worker", ThreadKind::Worker);
    let created = value(
        host.mcp()
            .project_create(
                &bot,
                args(json!({"title":"one", "workspaceRoot":root, "clientRequestId":"create"})),
            )
            .await,
    );
    assert_eq!(created["status"], "ok", "{created}");
    let id = created["value"]["id"].as_str().unwrap();
    let update = json!({"projectId":id, "title":"renamed", "pinned":true, "archived":true, "clientRequestId":"same"});
    let decode = |v: Value| serde_json::from_value(v).unwrap();
    let denied = value(
        host.mcp()
            .project_update(&worker, decode(update.clone()))
            .await,
    );
    assert_eq!(denied["error"]["reason"], "not_allowed");
    let ended = Caller {
        run_id: "run:ended".into(),
        ..bot.clone()
    };
    let read_input = || ProjectReadInput {
        project_id: ProjectId::new(id),
        host: None,
    };
    let before = value(host.mcp().project_read(&bot, read_input()).await);
    let refused = value(
        host.mcp()
            .project_update(&ended, decode(update.clone()))
            .await,
    );
    assert_eq!(refused["error"]["reason"], "no_active_run", "{refused}");
    assert_eq!(
        value(host.mcp().project_read(&bot, read_input()).await),
        before
    );
    let first = value(
        host.mcp()
            .project_update(&bot, decode(update.clone()))
            .await,
    );
    assert_eq!(first["status"], "ok", "{first}");
    assert_eq!(
        first,
        value(host.mcp().project_update(&bot, decode(update)).await)
    );
    let second = value(
        host.mcp()
            .project_update(
                &other,
                decode(json!({"projectId":id,"title":"other","clientRequestId":"same"})),
            )
            .await,
    );
    assert_eq!(second["status"], "ok", "{second}");
    assert_eq!(second["value"]["title"], "other");
    let read = value(
        host.mcp()
            .project_read(
                &bot,
                ProjectReadInput {
                    project_id: ProjectId::new(id),
                    host: None,
                },
            )
            .await,
    );
    assert_eq!(read["value"]["title"], "other");
    assert!(read["value"]["pinnedAt"].is_string());
    assert!(read["value"]["archivedAt"].is_string());
    let missing = value(
        host.mcp()
            .project_update(
                &bot,
                decode(json!({"projectId":"missing","title":"x","clientRequestId":"missing"})),
            )
            .await,
    );
    assert_eq!(missing["error"]["reason"], "not_found", "{missing}");

    // P15-PR5: an agent may make the project a task folder, but never set its secrets (a member's
    // included): those pick the vault items a script's environment gets.
    let members = value(
        host.mcp()
            .project_update(
                &bot,
                decode(json!({"projectId":id, "memberRoots":[{"path":root}], "clientRequestId":"members"})),
            )
            .await,
    );
    assert_eq!(members["status"], "ok", "{members}");
    assert_eq!(
        members["value"]["memberRoots"][0]["primary"], true,
        "{members}"
    );
    for (key, change) in [
        (
            "secrets",
            json!({"secrets":{"env":[{"key":"API_KEY","reference":"op://v/i/f"}]}}),
        ),
        ("secrets-null", json!({"secrets":null})),
        (
            "member-secrets",
            json!({"memberRoots":[{"path":root, "secrets":{"env":[]}}]}),
        ),
    ] {
        let mut input = change;
        input["projectId"] = json!(id);
        input["clientRequestId"] = json!(key);
        let refused = value(host.mcp().project_update(&bot, decode(input)).await);
        assert_eq!(refused["error"]["reason"], "person_only", "{refused}");
    }
    let read = value(host.mcp().project_read(&bot, read_input()).await);
    assert!(read["value"].get("secrets").is_none(), "{read}");

    // A person sets secrets (the update_project frame); from then on an agent cannot change the
    // scripts or folders that would get them, while other edits still work.
    host.command(
        serde_json::from_value(json!({
            "type": "update_project", "reqId": "r", "clientRequestId": "person-secrets",
            "projectId": id,
            "secrets": {"env": [{"key": "API_KEY", "reference": "op://v/i/f"}]}
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    let read = value(host.mcp().project_read(&bot, read_input()).await);
    assert_eq!(
        read["value"]["secrets"]["env"][0]["key"], "API_KEY",
        "{read}"
    );
    for (key, change) in [
        ("scripts", json!({"scripts": []})),
        ("members", json!({"memberRoots": [{"path": root}]})),
    ] {
        let mut input = change;
        input["projectId"] = json!(id);
        input["clientRequestId"] = json!(format!("after-secrets-{key}"));
        let refused = value(host.mcp().project_update(&bot, decode(input)).await);
        assert_eq!(refused["error"]["reason"], "person_only", "{refused}");
    }
    let renamed = value(
        host.mcp()
            .project_update(
                &bot,
                decode(json!({"projectId": id, "title": "still editable", "clientRequestId": "rename"})),
            )
            .await,
    );
    assert_eq!(renamed["status"], "ok", "{renamed}");
}
