use goat2_contracts::{ProjectId, ProjectListInput, ProjectReadInput, RunId, ThreadId, ThreadKind};
use goat2_host::api::{Caller, McpHost, ProjectCreateArgs, SurfaceResult};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use serde_json::{Value, json};
use std::sync::Arc;

fn caller(id: &str, kind: ThreadKind) -> Caller {
    Caller {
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
        value(host.project_create(&worker, args(input.clone())).await)["error"]["reason"],
        "bots_only"
    );
    let first = value(host.project_create(&bot, args(input.clone())).await);
    assert_eq!(first["status"], "ok", "{first}");
    assert_eq!(first, value(host.project_create(&bot, args(input)).await));
    let second = value(
        host.project_create(
            &other,
            args(json!({"title":"two", "workspaceRoot":folder2, "clientRequestId":"same"})),
        )
        .await,
    );
    assert_eq!(second["status"], "ok", "{second}");
    assert_ne!(first["value"]["id"], second["value"]["id"]);
    let list = value(
        host.project_list(
            &bot,
            ProjectListInput {
                host: None,
                cursor: None,
                limit: None,
            },
        )
        .await,
    );
    assert_eq!(list["value"]["projects"].as_array().unwrap().len(), 2);
    let read = value(
        host.project_read(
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
        host.project_create(
            &bot,
            args(json!({"title":"missing", "clientRequestId":"title"})),
        )
        .await,
    );
    assert_eq!(title["error"]["reason"], "not_available");
    let model = value(host.project_create(&bot, args(json!({"title":"model", "workspaceRoot":root, "clientRequestId":"model", "defaultModelSelection":{"instanceId":"codex", "model":"x"}}))).await);
    assert_eq!(model["error"]["reason"], "project_invalid");
}
