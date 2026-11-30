use std::sync::Arc;

use goat2_contracts::{
    ProjectId, ProjectListInput, ProjectReadInput, ProjectText, RunId, ThreadId, ThreadKind,
};
use goat2_host::api::{Caller, McpHost, SurfaceResult};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::projects::{ProjectCreate, Projects, ProjectsOptions};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use serde_json::{Value, json};

fn value(result: SurfaceResult) -> Value {
    match result {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("expected success: {other:?}"),
    }
}

#[tokio::test]
async fn project_reads_and_pages_live_projects_for_bots_and_workers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let projects = Projects::open(ProjectsOptions::for_data_dir(path)).unwrap();
    for name in ["one", "two", "three"] {
        let root = path.join(name);
        std::fs::create_dir(&root).unwrap();
        projects
            .create(ProjectCreate {
                project_id: ProjectId::new(name),
                title: ProjectText::parse(name).unwrap(),
                workspace_root: root.display().to_string(),
                create_workspace_root_if_missing: false,
                scripts: None,
                key: None,
            })
            .unwrap();
    }
    drop(projects);
    let (store, _) = LaneAStore::open(path).unwrap();
    let host = Host::open(
        HostOptions::new(
            path.to_path_buf(),
            1,
            "token".into(),
            path.display().to_string(),
        ),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(path).unwrap(),
    )
    .unwrap();
    for kind in [ThreadKind::Bot, ThreadKind::Worker] {
        let caller = Caller {
            process_generation: 1,
            thread_id: ThreadId::from("caller"),
            run_id: RunId::from("run"),
            kind,
        };
        let list = |cursor, limit| ProjectListInput {
            host: None,
            cursor,
            limit,
        };
        let first = value(host.project_list(&caller, list(None, Some(2))).await);
        assert_eq!(first["projects"].as_array().unwrap().len(), 2);
        assert_eq!(first["nextCursor"], 2);
        let second = value(host.project_list(&caller, list(Some(2), Some(2))).await);
        assert_eq!(second["projects"].as_array().unwrap().len(), 1);
        assert_eq!(second["nextCursor"], Value::Null);
        let all = value(host.project_list(&caller, list(None, None)).await);
        assert_eq!(all["projects"].as_array().unwrap().len(), 3);
        let read = value(
            host.project_read(
                &caller,
                ProjectReadInput {
                    project_id: ProjectId::new("one"),
                    host: None,
                },
            )
            .await,
        );
        assert_eq!(read["id"], "one");
        assert!(all["projects"].as_array().unwrap().contains(&read));
        let missing = host
            .project_read(
                &caller,
                ProjectReadInput {
                    project_id: ProjectId::new("missing"),
                    host: None,
                },
            )
            .await;
        assert_eq!(
            serde_json::to_value(missing).unwrap()["error"]["code"],
            json!("not_found")
        );
        assert_eq!(
            value(host.project_list(&caller, list(Some(999), None)).await)["projects"],
            json!([])
        );
    }
}
