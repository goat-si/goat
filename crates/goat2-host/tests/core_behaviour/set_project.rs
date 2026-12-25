//! `thread.organize` `set_project` (#7315): an agent moves a thread it may organize.
use super::*;
use goat2_contracts::{ProjectId, ProviderInteractionMode, RuntimeMode, ThreadChanged};
use serde_json::json;

struct Lane {
    t: T,
    launcher: ThreadId,
    lane: ThreadId,
    project: ProjectId,
    _root: tempfile::TempDir,
}

/// A running thread, an idle one it launched, and a project to move it to.
async fn lane() -> Lane {
    let t = setup_with(manual(), |o| o.plan_mode_enabled = true).await;
    let launcher = start_user_thread(&t, "sp-main", Some("go")).await;
    eventually("launcher running", || running(&t, &launcher)).await;
    let me = caller(&t, &launcher).await;
    let args = json!({"title": "lane", "cwd": "/tmp", "scratch": true, "clientRequestId": "lane"});
    let launched = t
        .host
        .mcp()
        .thread_launch(&me, serde_json::from_value(args).unwrap())
        .await;
    let SurfaceResult::Ok { value, .. } = launched else {
        panic!("launch failed: {launched:?}");
    };
    let root = tempfile::tempdir().unwrap();
    let projects = t.host.forge_state().projects().as_ref().unwrap();
    let folder = root.path().display().to_string();
    let made = projects.open_folder(&folder, ProjectId::new("p-lane"), None);
    let project = made.unwrap().0.id;
    Lane {
        launcher,
        lane: ThreadId::new(value["threadId"].as_str().unwrap()),
        project,
        _root: root,
        t,
    }
}

impl Lane {
    async fn go(&self, id: &ThreadId, key: &str, to: Option<&ProjectId>) -> Result<(), String> {
        let me = caller(&self.t, &self.launcher).await;
        let args = json!({
            "action": "set_project", "threadId": id, "projectId": to, "clientRequestId": key,
        });
        let args = serde_json::from_value(args).unwrap();
        match self.t.host.mcp().thread_organize(&me, args).await {
            SurfaceResult::Error { error } => Err(error.reason),
            _ => Ok(()),
        }
    }

    fn change(&self, id: &ThreadId, change: ThreadChanged) {
        let line = LogEvent::ThreadChanged(Box::new(change));
        self.t.host.append(id, vec![line]).unwrap();
    }

    fn project_of(&self, id: &ThreadId) -> Option<ProjectId> {
        self.t.host.store().card(id).unwrap().project_id
    }
}

#[tokio::test]
async fn an_agent_files_a_thread_it_launched_and_takes_it_out_again() {
    let l = lane().await;
    l.go(&l.lane, "in", Some(&l.project)).await.unwrap();
    assert_eq!(l.project_of(&l.lane).as_ref(), Some(&l.project));
    l.go(&l.lane, "out", None).await.unwrap();
    assert_eq!(l.project_of(&l.lane), None);
    let gone = ProjectId::new("gone");
    let answer = l.go(&l.lane, "gone", Some(&gone)).await;
    assert_eq!(answer.unwrap_err(), "project_not_found");
    l.t.host.shutdown().await;
}

#[tokio::test]
async fn an_agent_moves_neither_itself_mid_run_nor_a_thread_of_someone_else() {
    let l = lane().await;
    let other = start_user_thread(&l.t, "sp-other", None).await;
    let answer = l.go(&l.launcher, "self", Some(&l.project)).await;
    assert_eq!(answer.unwrap_err(), "thread_running");
    let answer = l.go(&other, "other", Some(&l.project)).await;
    assert_eq!(answer.unwrap_err(), "not_your_child");
    for id in [&l.launcher, &other] {
        assert_eq!(l.project_of(id), None);
    }
    l.t.host.shutdown().await;
}

#[tokio::test]
async fn plan_mode_and_a_higher_runtime_mode_refuse_a_move() {
    let l = lane().await;
    let mode = |mode| ThreadChanged {
        runtime_mode: Some(mode),
        ..Default::default()
    };
    l.change(&l.launcher, mode(RuntimeMode::Auto));
    l.change(&l.lane, mode(RuntimeMode::FullAccess));
    let answer = l.go(&l.lane, "above", Some(&l.project)).await;
    assert_eq!(answer.unwrap_err(), "runtime_mode_escalation_denied");
    l.change(&l.launcher, mode(RuntimeMode::FullAccess));

    let plan = |mode| ThreadChanged {
        interaction_mode: Some(mode),
        ..Default::default()
    };
    l.change(&l.launcher, plan(ProviderInteractionMode::Plan));
    let answer = l.go(&l.lane, "planning", Some(&l.project)).await;
    assert_eq!(answer.unwrap_err(), "plan_mode_read_only");
    assert_eq!(l.project_of(&l.lane), None);
    l.change(&l.launcher, plan(ProviderInteractionMode::Default));
    l.go(&l.lane, "after", Some(&l.project)).await.unwrap();
    assert_eq!(l.project_of(&l.lane).as_ref(), Some(&l.project));
    l.t.host.shutdown().await;
}
