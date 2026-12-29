// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use std::sync::Arc;

use goat2_contracts::{
    ProjectId, ProjectListInput, ProjectReadInput, ProjectText, RunId, ThreadId, ThreadKind,
};
use goat2_host::api::{Caller, ListDetail, McpHost, ProjectListArgs, SurfaceResult};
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
        let list = |cursor, limit| ProjectListArgs {
            input: ProjectListInput {
                host: None,
                cursor,
                limit,
            },
            detail: None,
        };
        let first = value(host.mcp().project_list(&caller, list(None, Some(2))).await);
        assert_eq!(first["projects"].as_array().unwrap().len(), 2);
        assert_eq!(first["detail"], "summary");
        assert_eq!(first["returned"], 2);
        assert_eq!(first["total"], 3);
        assert_eq!(first["hasMore"], true);
        assert_eq!(first["nextCursor"], 2);
        let second = value(
            host.mcp()
                .project_list(&caller, list(Some(2), Some(2)))
                .await,
        );
        assert_eq!(second["projects"].as_array().unwrap().len(), 1);
        assert_eq!(second["hasMore"], false);
        assert_eq!(second["nextCursor"], Value::Null);
        let all = value(host.mcp().project_list(&caller, list(None, None)).await);
        assert_eq!(all["projects"].as_array().unwrap().len(), 3);
        let all_full = value(
            host.mcp()
                .project_list(
                    &caller,
                    ProjectListArgs {
                        input: ProjectListInput {
                            host: None,
                            cursor: None,
                            limit: None,
                        },
                        detail: Some(ListDetail::Full),
                    },
                )
                .await,
        );
        assert_eq!(all_full["detail"], "full");
        let read = value(
            host.mcp()
                .project_read(
                    &caller,
                    ProjectReadInput {
                        project_id: ProjectId::new("one"),
                        host: None,
                    },
                )
                .await,
        );
        assert_eq!(read["id"], "one");
        assert!(all_full["projects"].as_array().unwrap().contains(&read));
        assert!(
            all["projects"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["id"] == "one" && row["workspaceRoot"] == read["workspaceRoot"])
        );
        let missing = host
            .mcp()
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
            value(
                host.mcp()
                    .project_list(&caller, list(Some(999), None))
                    .await
            )["projects"],
            json!([])
        );
    }
}

#[tokio::test]
async fn project_list_budget_packing_stays_under_8kib_and_paginates_all_30_projects() {
    use goat2_contracts::{ProjectScript, ProjectScriptIcon};
    use std::collections::BTreeSet;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let projects = Projects::open(ProjectsOptions::for_data_dir(path)).unwrap();
    let mut expected_ids = BTreeSet::new();
    for i in 0..30 {
        let id = format!("proj-{i:02}-long-workspace-identifier");
        let root = path.join(format!(
            "workspace-repo-{i:02}-with-descriptive-directory-name"
        ));
        std::fs::create_dir(&root).unwrap();
        let scripts = vec![
            ProjectScript {
                id: ProjectText::parse(&format!("script-test-{i}")).unwrap(),
                name: ProjectText::parse(&format!("Run integration suite #{i}")).unwrap(),
                command: ProjectText::parse(&format!(
                    "cargo test --workspace --locked && pnpm -r typecheck # {i}"
                ))
                .unwrap(),
                icon: ProjectScriptIcon::Test,
                run_on_worktree_create: false,
                run_as_check: Some(true),
                check_in_shared_checkout: Some(true),
                run_on_settle: None,
                stop_on_settle: None,
                run_async: None,
                auto_open_preview: None,
                preview_url: None,
            },
            ProjectScript {
                id: ProjectText::parse(&format!("script-build-{i}")).unwrap(),
                name: ProjectText::parse(&format!("Build release artifacts #{i}")).unwrap(),
                command: ProjectText::parse(&format!(
                    "cargo build --release --locked && ./scripts/package.sh --target {i}"
                ))
                .unwrap(),
                icon: ProjectScriptIcon::Build,
                run_on_worktree_create: true,
                run_as_check: None,
                check_in_shared_checkout: None,
                run_on_settle: None,
                stop_on_settle: None,
                run_async: None,
                auto_open_preview: None,
                preview_url: None,
            },
        ];
        projects
            .create(ProjectCreate {
                project_id: ProjectId::new(id.clone()),
                title: ProjectText::parse(&format!(
                    "GOAT Project #{i:02} — Multi-Platform Service Repository"
                ))
                .unwrap(),
                workspace_root: root.display().to_string(),
                create_workspace_root_if_missing: false,
                scripts: Some(scripts),
                key: None,
            })
            .unwrap();
        expected_ids.insert(id);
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
    let caller = Caller {
        process_generation: 1,
        thread_id: ThreadId::from("bot-projects"),
        run_id: RunId::from("run-projects"),
        kind: ThreadKind::Bot,
    };

    // Summary mode (limit 50) + Full mode (limit 50): BOTH stay strictly < 8192 bytes and visit all 30!
    for detail in [None, Some(ListDetail::Full)] {
        let label = detail.unwrap_or_default().as_str();
        let mut visited = Vec::new();
        let mut cursor: Option<u64> = None;
        let mut saw_budget_truncation = false;
        let mut pages = 0usize;

        loop {
            pages += 1;
            assert!(pages <= 35, "too many pages in {label} mode");
            let res = host
                .mcp()
                .project_list(
                    &caller,
                    ProjectListArgs {
                        input: ProjectListInput {
                            host: None,
                            cursor,
                            limit: Some(50),
                        },
                        detail,
                    },
                )
                .await;
            let serialized = serde_json::to_string(&res).unwrap();
            assert!(
                serialized.len() < 8 * 1024,
                "project.list ({label}) page {pages} exceeded 8192 bytes: {}",
                serialized.len()
            );
            let parsed: Value = serde_json::from_str(&serialized).unwrap();
            assert_eq!(parsed["status"], "ok");
            let val = &parsed["value"];
            assert_eq!(val["detail"], label);
            assert_eq!(val["total"], 30);
            let rows = val["projects"].as_array().unwrap();
            assert!(!rows.is_empty());
            assert_eq!(val["returned"].as_u64().unwrap() as usize, rows.len());
            if val["truncatedByBudget"] == true {
                saw_budget_truncation = true;
            }
            for row in rows {
                visited.push(row["id"].as_str().unwrap().to_owned());
            }
            if val["hasMore"] == false {
                assert!(val["nextCursor"].is_null());
                break;
            }
            cursor = Some(val["nextCursor"].as_u64().expect("numeric nextCursor"));
        }

        assert!(
            saw_budget_truncation,
            "project.list ({label}) with limit=50 over 30 verbose projects should pack by budget"
        );
        let unique: BTreeSet<String> = visited.iter().cloned().collect();
        assert_eq!(visited.len(), unique.len(), "duplicate projects in {label}");
        assert_eq!(unique, expected_ids, "missing projects in {label}");
    }

    // Invalid detail values fail decoding cleanly.
    assert!(serde_json::from_value::<ProjectListArgs>(json!({"detail": "verbose"})).is_err());
    assert!(serde_json::from_value::<ProjectListArgs>(json!({"detail": null})).is_err());
}
