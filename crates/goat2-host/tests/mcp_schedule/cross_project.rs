//! #7236: a schedule made for another project runs in that project's folder, and the thread that made
//! it can run, change and delete it.

use super::*;
use goat2_contracts::{ProjectId, ProjectText, ThreadCard};
use goat2_host::scheduled_tasks::{CreateTaskRequest, StoredSchedule};
use std::path::{Path, PathBuf};

const HOUR_MS: u64 = 3_600_000;

struct Projects {
    env: TestEnv,
    base: PathBuf,
    a: ProjectId,
    b: ProjectId,
    _dir: tempfile::TempDir,
}

impl Projects {
    async fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let clock: ScheduleClock = Arc::new(|| 1_764_616_800_000);
        let env = TestEnv::start(&base, clock, false).await;
        let a = project(&env.host, "a", &base.join("a")).await;
        let b = project(&env.host, "b", &base.join("b")).await;
        Self {
            env,
            base,
            a,
            b,
            _dir: dir,
        }
    }

    /// A full-access thread of a project, working in its folder or one inside it: its MCP token.
    async fn caller(&self, key: &str, project: &ProjectId, folder: &str) -> String {
        let cwd = self.base.join(folder);
        std::fs::create_dir_all(&cwd).unwrap();
        let started = self
            .env
            .host
            .command(ClientFrame::StartThread {
                additional_workspace_roots: None,
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: key.into(),
                client_request_id: format!("start-{key}"),
                kind: ThreadKind::User,
                title: Some(key.into()),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-6-astra".into(),
                    options: None,
                }),
                runtime_mode: Some(RuntimeMode::FullAccess),
                cwd: Some(cwd.display().to_string()),
                text: Some("boot".into()),
                mode: None,
                workspace_strategy: None,
                project_id: Some(project.clone()),
            })
            .await
            .unwrap();
        let id = started.thread_id.expect("threadId");
        live_token(&self.env.host, &self.env.fake, &id).await
    }

    async fn call(&self, token: &str, path: &str, args: Value) -> Value {
        goat_call(&self.env.mcp_url, token, path, args).await
    }

    async fn create(&self, token: &str, extra: Value) -> String {
        let mut args = json!({
            "title": "cwd test",
            "prompt": "Say the current folder.",
            "schedule": { "type": "interval", "everyMs": HOUR_MS },
            "bindToCurrentThread": false,
            "enabled": false
        });
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let created = self.call(token, "schedule.create", args).await;
        assert_eq!(created["status"], "ok", "{created}");
        created["value"]["scheduledTaskId"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// Runs a task as the app does, and returns the card of the thread it started.
    async fn run_in_app(&self, key: &str, task_id: &str) -> ThreadCard {
        let ran = self
            .env
            .host
            .command(ClientFrame::RunScheduledTask {
                req_id: key.into(),
                client_request_id: key.into(),
                scheduled_task_id: task_id.into(),
                machine: None,
            })
            .await
            .unwrap()
            .scheduled_task_run
            .expect("run result");
        self.card(&ran.thread_id)
    }

    fn card(&self, thread_id: &str) -> ThreadCard {
        self.env
            .host
            .store()
            .card(&ThreadId::new(thread_id))
            .expect("run thread")
    }

    fn assert_runs_in(&self, card: &ThreadCard, project: &ProjectId, folder: &str) {
        assert_eq!(card.project_id.as_ref(), Some(project));
        let cwd = Path::new(card.resolved_cwd()).canonicalize().unwrap();
        assert_eq!(cwd, self.base.join(folder));
    }
}

async fn project(host: &Host, key: &str, root: &Path) -> ProjectId {
    std::fs::create_dir_all(root).unwrap();
    host.command(ClientFrame::CreateProject {
        req_id: format!("r-{key}"),
        client_request_id: format!("p-{key}"),
        title: ProjectText::parse(key).unwrap(),
        workspace_root: Some(ProjectText::parse(&root.display().to_string()).unwrap()),
        create_workspace_root_if_missing: Some(false),
        default_model_selection: None,
        scripts: None,
        machine: None,
    })
    .await
    .unwrap()
    .project_created
    .unwrap()
    .project
    .id
}

fn listed(result: &Value) -> Vec<&str> {
    result["value"]["tasks"]
        .as_array()
        .unwrap_or_else(|| panic!("not a list: {result}"))
        .iter()
        .map(|t| t["scheduledTaskId"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn a_schedule_for_another_project_runs_in_that_projects_folder_like_the_apps() {
    let p = Projects::start().await;
    let token = p.caller("in-a", &p.a, "a").await;

    let from_agent = p.create(&token, json!({ "projectId": p.b.as_str() })).await;
    let card = p.run_in_app("run-agent", &from_agent).await;
    p.assert_runs_in(&card, &p.b, "b");

    let from_app = p
        .env
        .host
        .command(ClientFrame::CreateScheduledTask {
            req_id: "app".into(),
            client_request_id: "app".into(),
            project_id: Some(p.b.as_str().into()),
            title: None,
            prompt: "Say the current folder.".into(),
            schedule: goat2_contracts::ScheduledTaskSchedule::Interval {
                every_ms: HOUR_MS as _,
            },
            notification_policy: None,
            enabled: Some(false),
            bound_thread_id: None,
            fresh_session: None,
            gate_script: None,
            gate_timeout_ms: None,
            machine: None,
            expires_at: None,
        })
        .await
        .unwrap()
        .scheduled_task
        .unwrap();
    let card = p.run_in_app("run-app", &from_app.scheduled_task_id).await;
    p.assert_runs_in(&card, &p.b, "b");
    p.env.shutdown().await;
}

#[tokio::test]
async fn the_project_a_schedule_was_made_from_can_list_change_run_and_delete_it() {
    let p = Projects::start().await;
    let token = p.caller("in-a", &p.a, "a").await;
    let id = p.create(&token, json!({ "projectId": p.b.as_str() })).await;

    let updated = p
        .call(
            &token,
            "schedule.update",
            json!({ "scheduledTaskId": id, "title": "Renamed" }),
        )
        .await;
    assert_eq!(updated["value"]["title"], "Renamed", "{updated}");

    let ran = p
        .call(&token, "schedule.run", json!({ "taskId": id }))
        .await;
    assert_eq!(ran["status"], "ok", "{ran}");
    let card = p.card(ran["value"]["threadId"].as_str().unwrap());
    p.assert_runs_in(&card, &p.b, "b");

    let mine = p.call(&token, "schedule.list", json!({})).await;
    assert_eq!(listed(&mine), [id.as_str()], "{mine}");

    // As at creation, a task of another project never posts into this thread.
    let bound = p
        .call(
            &token,
            "schedule.update",
            json!({ "scheduledTaskId": id, "bindToCurrentThread": true }),
        )
        .await;
    assert_eq!(bound["error"]["reason"], "invalid_params", "{bound}");

    let deleted = p
        .call(&token, "schedule.delete", json!({ "scheduledTaskId": id }))
        .await;
    assert_eq!(deleted["value"]["deleted"], true, "{deleted}");
    p.env.shutdown().await;
}

#[tokio::test]
async fn a_schedule_stays_closed_to_projects_that_neither_hold_nor_made_it() {
    let p = Projects::start().await;
    let c = project(&p.env.host, "c", &p.base.join("c")).await;
    let in_a = p.caller("in-a", &p.a, "a").await;
    let in_b = p.caller("in-b", &p.b, "b").await;
    let in_c = p.caller("in-c", &c, "c").await;
    let from_a = p.create(&in_a, json!({ "projectId": p.b.as_str() })).await;
    let from_b = p.create(&in_b, json!({})).await;

    for (token, id) in [(&in_c, &from_a), (&in_c, &from_b), (&in_a, &from_b)] {
        for (path, args) in [
            ("schedule.run", json!({ "taskId": id })),
            (
                "schedule.update",
                json!({ "scheduledTaskId": id, "title": "x" }),
            ),
            ("schedule.delete", json!({ "scheduledTaskId": id })),
            ("schedule.delivery_list", json!({ "scheduledTaskId": id })),
        ] {
            let refused = p.call(token, path, args).await;
            assert_eq!(
                refused["error"]["reason"], "not_allowed",
                "{path}: {refused}"
            );
        }
    }
    // The project that holds it manages it too.
    let deleted = p
        .call(
            &in_b,
            "schedule.delete",
            json!({ "scheduledTaskId": from_a }),
        )
        .await;
    assert_eq!(deleted["value"]["deleted"], true, "{deleted}");
    p.env.shutdown().await;
}

#[tokio::test]
async fn only_a_schedule_without_a_project_id_keeps_the_callers_folder() {
    let p = Projects::start().await;
    let token = p.caller("in-a", &p.a, "a/crates").await;

    let named = p.create(&token, json!({ "projectId": p.a.as_str() })).await;
    let card = p.run_in_app("run-named", &named).await;
    p.assert_runs_in(&card, &p.a, "a");

    let unnamed = p.create(&token, json!({})).await;
    let card = p.run_in_app("run-unnamed", &unnamed).await;
    p.assert_runs_in(&card, &p.a, "a/crates");

    let unknown = p
        .call(
            &token,
            "schedule.create",
            json!({
                "projectId": "nope",
                "prompt": "x",
                "schedule": { "type": "interval", "everyMs": HOUR_MS }
            }),
        )
        .await;
    assert_eq!(unknown["error"]["reason"], "project_not_found", "{unknown}");
    p.env.shutdown().await;
}

/// A schedule stored before the fix carries the folder of the thread that made it.
#[tokio::test]
async fn a_stored_folder_of_another_project_gives_way_to_the_projects_own() {
    let p = Projects::start().await;
    let task = p
        .env
        .host
        .scheduled_tasks()
        .create_task(CreateTaskRequest {
            project_id: p.b.as_str().into(),
            title: "stored".into(),
            prompt: "Say the current folder.".into(),
            enabled: false,
            schedule: StoredSchedule::Interval { every_ms: HOUR_MS },
            creator_model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6-astra".into(),
                options: None,
            }),
            creator_runtime_mode: Some(RuntimeMode::FullAccess),
            creator_cwd: Some(p.base.join("a").display().to_string()),
            gate_script: Some("echo here> gate-ran.txt".into()),
            ..Default::default()
        })
        .unwrap();
    let card = p.run_in_app("run-stored", &task.scheduled_task_id).await;
    p.assert_runs_in(&card, &p.b, "b");
    assert!(p.base.join("b/gate-ran.txt").exists());
    assert!(!p.base.join("a/gate-ran.txt").exists());
    p.env.shutdown().await;
}

/// The folder a thread itself worked in is kept even inside another registered project, as a linked
/// worktree under a registered home folder is.
#[tokio::test]
async fn a_schedule_without_a_project_id_keeps_a_folder_inside_another_project() {
    let p = Projects::start().await;
    project(&p.env.host, "home", &p.base).await;
    let token = p.caller("in-a", &p.a, "worktrees/a-1").await;
    let id = p.create(&token, json!({})).await;
    let card = p.run_in_app("run-worktree", &id).await;
    p.assert_runs_in(&card, &p.a, "worktrees/a-1");
    p.env.shutdown().await;
}

#[tokio::test]
async fn the_maker_keeps_a_fresh_session_schedule_until_the_project_binds_it_to_a_thread() {
    let p = Projects::start().await;
    let in_a = p.caller("in-a", &p.a, "a").await;
    let in_b = p.caller("in-b", &p.b, "b").await;
    let id = p
        .create(
            &in_a,
            json!({ "projectId": p.b.as_str(), "freshSession": true }),
        )
        .await;
    // Its first run binds it to the thread it makes; that is no change of hands.
    let ran = p.call(&in_a, "schedule.run", json!({ "taskId": id })).await;
    assert_eq!(ran["status"], "ok", "{ran}");
    let prompt = |text: &str| json!({ "scheduledTaskId": id, "prompt": text });
    let mine = p.call(&in_a, "schedule.update", prompt("one")).await;
    assert_eq!(mine["value"]["prompt"], "one", "{mine}");
    assert!(mine["value"]["boundThreadId"].is_string(), "{mine}");

    let bound = p
        .call(
            &in_b,
            "schedule.update",
            json!({ "scheduledTaskId": id, "bindToCurrentThread": true }),
        )
        .await;
    assert_eq!(bound["status"], "ok", "{bound}");
    let refused = p.call(&in_a, "schedule.update", prompt("two")).await;
    assert_eq!(refused["error"]["reason"], "not_allowed", "{refused}");
    p.env.shutdown().await;
}

/// Neither the gate nor the agent of a deleted project's schedule runs in the host's default folder.
#[tokio::test]
async fn a_schedule_of_a_deleted_project_fails_instead_of_running_elsewhere() {
    let p = Projects::start().await;
    let token = p.caller("in-a", &p.a, "a").await;
    let id = p
        .create(
            &token,
            json!({ "projectId": p.b.as_str(), "gateScript": "echo here> gate-ran.txt" }),
        )
        .await;
    p.env
        .host
        .command(ClientFrame::DeleteProject {
            req_id: "del-b".into(),
            client_request_id: "del-b".into(),
            project_id: p.b.clone(),
            force: Some(true),
        })
        .await
        .unwrap();
    let failed = p
        .call(&token, "schedule.run", json!({ "taskId": id }))
        .await;
    assert_eq!(failed["error"]["reason"], "invalid_params", "{failed}");
    assert!(!p.base.join("gate-ran.txt").exists());
    let task = p.env.host.scheduled_tasks().get_task(&id).unwrap().unwrap();
    assert!(
        task.last_run_error
            .as_deref()
            .is_some_and(|e| e.contains("deleted")),
        "{task:?}"
    );
    p.env.shutdown().await;
}
