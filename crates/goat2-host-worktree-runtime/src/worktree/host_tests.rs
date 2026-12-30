use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{
    ClientFrame, CommandValue, EngineConfig, FollowUpMode, ProjectId, ProjectScript, ProjectText,
    ThreadCard, ThreadCreated, ThreadId, ThreadKind, ThreadWorkspace, WorkspaceStrategy,
    WorktreePreparation,
};
use serde_json::{Value, json};

use super::create::{CreateWorktreeInput, create_worktree, release_worktree};
use super::git::Git;
use super::prep_log::PreparationLog;
use super::prepare::{PreparationFailure, PrepareExtras, PrepareRequest, Prepared};
use super::setup_script::ProjectScriptSpec;
use crate::api::WsHost;
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::projects::{ProjectCreate, Projects, ProjectsOptions};
use crate::stall::StallRecorder;
use crate::store::{LaneAStore, ThreadStore};

const CARD_FIXTURE: &str =
    include_str!("../../../goat2-contracts/tests/fixtures/thread_card/example.json");

pub(super) fn sh(cwd: &Path, args: &[&str]) -> String {
    let out = goat2_host_testkit::git()
        .args([
            "-c",
            "user.name=GOAT Test",
            "-c",
            "user.email=test@goat.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn rd(p: &Path) -> Vec<u8> {
    fs::read(p).unwrap()
}

fn rd_str(p: &Path) -> String {
    fs::read_to_string(p).unwrap()
}

fn wr(p: &Path, c: impl AsRef<[u8]>) {
    fs::write(p, c).unwrap();
}

fn mkdir(p: &Path) {
    fs::create_dir_all(p).unwrap();
}

fn jstr<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap()
}

fn real_path(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap()
}

fn repo(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    mkdir(&path);
    sh(&path, &["init", "-q", "-b", "main"]);
    commit_file(&path, "README.md", "hello\n", "init");
    path
}

fn commit_file(root: &Path, rel: &str, content: &str, msg: &str) {
    wr(&root.join(rel), content);
    sh(root, &["add", rel]);
    sh(root, &["commit", "-q", "-m", msg]);
}

fn commit_goat_script(root: &Path, name: &str, command: &str) {
    let body = json!({"scripts":[{"name":name,"command":command,"runOnWorktreeCreate":true,"async":false}]}).to_string();
    commit_file(root, "goat.json", &body, "setup");
}

fn add_worktree(root: &Path, branch: &str, dest: &Path) {
    let dst = dest.to_string_lossy();
    sh(root, &["worktree", "add", "-q", "-b", branch, &dst, "main"]);
}

fn rm_wt(root: &Path, wt: &Path, force: bool) {
    let p = wt.to_string_lossy();
    let args: &[&str] = if force {
        &["worktree", "remove", "--force", &p]
    } else {
        &["worktree", "remove", &p]
    };
    sh(root, args);
}

async fn make_wt(git: &Git, root: &Path, data: &Path, branch: &str) -> PathBuf {
    let (_, sink) = collect();
    let c = create_worktree(git, &input(root, data, branch), &sink)
        .await
        .unwrap();
    release_worktree(git, root, &c).await;
    c.path
}

fn input(cwd: &Path, data: &Path, branch: &str) -> CreateWorktreeInput {
    CreateWorktreeInput {
        cwd: cwd.to_path_buf(),
        ref_name: "main".into(),
        new_branch: Some(branch.into()),
        base_ref_name: Some("main".into()),
        path: None,
        worktrees_directory: String::new(),
        default_dir: data.join("worktrees"),
        home: None,
        submodules: None,
        skip_setup_hook: false,
        gate_post_checkout_hook: false,
        reuse_existing_branch: false,
        adopt_existing_checkout: true,
        link_project_directories: true,
        carry_snapshot: None,
        carry_snapshot_oid: None,
    }
}

fn collect() -> (Arc<Mutex<PreparationLog>>, impl Fn(&str) + Send + Sync) {
    let log = Arc::new(Mutex::new(PreparationLog::new()));
    let sink = {
        let log = log.clone();
        move |l: &str| log.lock().unwrap().append(l)
    };
    (log, sink)
}

fn worktree_strategy(branch: &str) -> WorkspaceStrategy {
    serde_json::from_value(json!({
        "type": "worktree", "baseRef": "main", "branch": branch, "startFromOrigin": false
    }))
    .unwrap()
}

fn carry_extras(r: &str, oid: &str) -> PrepareExtras {
    PrepareExtras {
        skip_setup: false,
        carry_snapshot: Some(r.into()),
        carry_snapshot_oid: Some(oid.into()),
    }
}

fn prepare_req(root: &Path, data: &Path, branch: &str) -> PrepareRequest {
    PrepareRequest {
        project_title: "source".into(),
        project_root: root.to_path_buf(),
        strategy: worktree_strategy(branch),
        default_dir: data.join("worktrees"),
        worktrees_directory: String::new(),
        home: None,
        shell: super::setup_script::default_shell(),
        extras: PrepareExtras::default(),
        resume: None,
        planned_branch: None,
    }
}

fn engine_cfg(cwd: &Path) -> EngineConfig {
    serde_json::from_value(json!({
        "providerInstanceId": "codex",
        "modelSelection": {"instanceId": "codex", "model": "test"},
        "runtimeMode": "full-access",
        "cwd": cwd.display().to_string()
    }))
    .unwrap()
}

fn worktree_ws(root: &Path, wt: &Path, branch: &str, base_ref: Option<&str>) -> ThreadWorkspace {
    serde_json::from_value(json!({
        "mode": "worktree", "root": root.display().to_string(),
        "worktreePath": wt.display().to_string(), "branch": branch,
        "baseRef": base_ref, "managed": true, "preparation": null
    }))
    .unwrap()
}

fn thread_created(
    title: &str,
    cwd: &Path,
    workspace: Option<ThreadWorkspace>,
    project_id: Option<&str>,
) -> ThreadCreated {
    ThreadCreated {
        capability_ceiling: None,
        kind: ThreadKind::User,
        title: title.into(),
        project_id: project_id.map(ProjectId::new),
        bot_id: None,
        parent: None,
        launched_by: None,
        side_chat_of: None,
        forked_from: None,
        engine_ref: None,
        workspace,
        client_request_id: None,
        request_hash: None,
        engine: engine_cfg(cwd),
        follow_up_mode: FollowUpMode::Steer,
        bot_work_kind: None,
        google_workspace_connectors: None,
    }
}

fn register_project(
    data: &Path,
    id: &str,
    title: &str,
    root: &Path,
    scripts: Option<Vec<ProjectScript>>,
) {
    Projects::open(ProjectsOptions::for_data_dir(data))
        .unwrap()
        .create(ProjectCreate {
            project_id: ProjectId::new(id),
            title: ProjectText::parse(title).unwrap(),
            workspace_root: root.display().to_string(),
            create_workspace_root_if_missing: false,
            scripts,
            key: None,
        })
        .unwrap();
}

fn host_opts(data: &Path, root: &Path) -> HostOptions {
    HostOptions::new(
        data.to_path_buf(),
        1,
        "token".into(),
        root.display().to_string(),
    )
    .with_worktree_runtime(Arc::new(crate::WorktreeRuntimeDispatch))
}

async fn open_started_host(
    data: &Path,
    root: &Path,
    store: Arc<LaneAStore>,
    fake: Arc<FakeEngine>,
    tweak: impl FnOnce(&mut HostOptions),
) -> Host {
    let mut opts = host_opts(data, root);
    tweak(&mut opts);
    let host = Host::open(opts, store, fake, StallRecorder::open(data).unwrap()).unwrap();
    host.start(&[]).await.unwrap();
    host
}

fn set_session_alive(host: &Host, tid: &ThreadId, alive: bool) {
    host.runtime_table()
        .lock()
        .unwrap()
        .entry(tid.clone())
        .or_default()
        .session_alive = alive;
}

async fn ws_cmd(host: &Host, frame: Value) -> CommandValue {
    host.command(serde_json::from_value(frame).unwrap())
        .await
        .expect("ws command")
}

async fn wait_notify(n: &tokio::sync::Notify, secs: u64, what: &str) {
    tokio::time::timeout(Duration::from_secs(secs), n.notified())
        .await
        .expect(what);
}

fn has_refs(root: &Path, pattern: &str) -> bool {
    !sh(root, &["for-each-ref", pattern]).is_empty()
}

fn load_launch(data: &Path, id: &ThreadId) -> super::wiring::StoredLaunch {
    super::wiring::load_launch(data, id).unwrap().unwrap()
}

async fn capture_published(git: &Git, root: &Path) -> (String, String) {
    let snap = super::carry::capture::capture_snapshot(git, root)
        .await
        .unwrap();
    let oid = snap.commit_oid.clone();
    (snap.into_published(), oid)
}

fn save_carry_launch(
    data: &Path,
    id: &ThreadId,
    strategy: WorkspaceStrategy,
    extras: PrepareExtras,
    planned_branch: Option<String>,
    fork_admission: Option<super::wiring::ForkAdmission>,
) {
    let launch = super::wiring::StoredLaunch {
        strategy,
        extras,
        planned_branch,
        created: None,
        fork_admission,
    };
    super::wiring::save_launch(data, id, &launch).unwrap();
}

async fn prepare_recorded(
    git: &Git,
    data: &Path,
    id: &ThreadId,
    req: &PrepareRequest,
) -> Result<Prepared, PreparationFailure> {
    super::prepare::prepare_with(git, req, &|p| super::wiring::record_progress(data, id, &p)).await
}

async fn spawn_paused_after_delete(
    root: &Path,
    data: &Path,
    branch: &str,
) -> (
    ThreadId,
    String,
    PrepareRequest,
    tokio::task::JoinHandle<Result<Prepared, PreparationFailure>>,
) {
    let (reference, oid) = capture_published(&Git::default(), root).await;
    let id = ThreadId::new(branch);
    let mut req = prepare_req(root, data, branch);
    req.extras = carry_extras(&reference, &oid);
    save_carry_launch(
        data,
        &id,
        req.strategy.clone(),
        req.extras.clone(),
        None,
        None,
    );
    let pause = Arc::new(super::prepare::test_hooks::Pause {
        ready: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    super::prepare::test_hooks::AFTER_DELETE
        .lock()
        .unwrap()
        .insert(reference.clone(), pause.clone());
    let (r2, id2, d2) = (req.clone(), id.clone(), data.to_owned());
    let task = tokio::spawn(async move { prepare_recorded(&Git::default(), &d2, &id2, &r2).await });
    wait_notify(&pause.ready, 10, "snapshot deletion completed").await;
    (id, reference, req, task)
}

#[tokio::test]
async fn carry_failure_removes_new_checkout_and_refuses_reused_checkout() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path(), "source");
    wr(&root.join("README.md"), b"changed\n");
    let git = Git::default();
    let (_, sink) = collect();
    for branch in ["new", "added"] {
        if branch == "added" {
            sh(&root, &["branch", branch]);
        }
        let path = dir.path().join(branch);
        let (reference, oid) = capture_published(&git, &root).await;
        let mut req = input(&root, dir.path(), branch);
        req.path = Some(path.clone());
        req.reuse_existing_branch = branch == "added";
        req.carry_snapshot = Some(reference.clone());
        req.carry_snapshot_oid = Some(oid.clone());
        let launch_id = ThreadId::new(format!("materialize-{branch}"));
        save_carry_launch(
            dir.path(),
            &launch_id,
            worktree_strategy(branch),
            carry_extras(&reference, &oid),
            Some(branch.into()),
            None,
        );
        super::carry::fail_after_materialize(&path);
        assert!(create_worktree(&git, &req, &sink).await.is_err());
        let saved = load_launch(dir.path(), &launch_id);
        assert_eq!(saved.extras.carry_snapshot, req.carry_snapshot);
        assert_eq!(saved.extras.carry_snapshot_oid, req.carry_snapshot_oid);
        assert!(!path.exists());
        assert!(!sh(&root, &["worktree", "list", "--porcelain"]).contains(path.to_str().unwrap()));
        assert_eq!(
            sh(&root, &["rev-parse", branch]),
            sh(&root, &["rev-parse", "HEAD"])
        );
        assert!(has_refs(&root, "refs/goat/snapshots"));
        req.reuse_existing_branch = true;
        let retried = create_worktree(&git, &req, &sink).await.unwrap();
        assert_eq!(rd(&retried.path.join("README.md")), b"changed\n");
        assert!(has_refs(&root, &reference));
        let oid_ref = retried.carry_snapshot_oid.as_deref().unwrap();
        sh(&root, &["update-ref", "-d", &reference, oid_ref]);
        assert!(!has_refs(&root, "refs/goat/snapshots"));
        release_worktree(&git, &root, &retried).await;
    }
    let existing = dir.path().join("existing");
    wr(&root.join(".git/info/exclude"), b"ignored-local\n");
    add_worktree(&root, "existing", &existing);
    wr(&existing.join("ignored-local"), b"keep");
    let (published, published_oid) = capture_published(&git, &root).await;
    let mut req = input(&root, dir.path(), "existing");
    req.path = Some(existing.clone());
    req.reuse_existing_branch = true;
    req.carry_snapshot = Some(published.clone());
    req.carry_snapshot_oid = Some(published_oid.clone());
    assert!(create_worktree(&git, &req, &sink).await.is_err());
    assert_eq!(rd(&existing.join("ignored-local")), b"keep");
    assert_eq!(rd(&root.join("README.md")), b"changed\n");
    let mut snap =
        super::carry::capture::Snapshot::load_published(&git, &root, &published, &published_oid)
            .await
            .unwrap();
    snap.cleanup().await.unwrap();
}

#[test]
fn retry_skip_preserves_saved_fork_snapshot_options() {
    let strategy = worktree_strategy("fork");
    let saved = super::wiring::StoredLaunch {
        strategy: strategy.clone(),
        extras: carry_extras("refs/goat/snapshots/fork-test", &"a".repeat(40)),
        planned_branch: None,
        created: None,
        fork_admission: None,
    };
    let ws = super::prepare::initial_workspace(Path::new("/project"), &strategy);
    let opts = host_opts(Path::new("/data"), Path::new("/tmp"));
    let req = super::wiring::request(
        &opts,
        &ws,
        Some(strategy),
        PrepareExtras {
            skip_setup: true,
            ..Default::default()
        },
        Some(&saved),
    )
    .unwrap();
    assert!(req.extras.skip_setup);
    assert_eq!(req.extras.carry_snapshot, saved.extras.carry_snapshot);
    assert_eq!(
        req.extras.carry_snapshot_oid,
        saved.extras.carry_snapshot_oid
    );
}

#[tokio::test]
async fn carry_record_and_cleanup_failures_keep_launch_owned_snapshot_for_retry() {
    for kind in ["created-record", "cleanup"] {
        let dir = tempfile::tempdir().unwrap();
        let root = repo(dir.path(), "source");
        wr(&root.join("README.md"), b"carried\n");
        let git = Git::default();
        let (reference, oid) = capture_published(&git, &root).await;
        let id = ThreadId::new(format!("failure-{kind}"));
        let mut req = prepare_req(&root, dir.path(), "failure-retry");
        req.extras = carry_extras(&reference, &oid);
        save_carry_launch(
            dir.path(),
            &id,
            req.strategy.clone(),
            req.extras.clone(),
            None,
            None,
        );
        if kind == "cleanup" {
            super::prepare::test_hooks::FAIL_CLEANUP
                .lock()
                .unwrap()
                .insert(reference.clone());
        }
        let progress = |p: super::prepare::PrepareProgress| {
            if kind == "created-record" && matches!(p, super::prepare::PrepareProgress::Created(_))
            {
                return Err(std::io::Error::other("injected Created record failure"));
            }
            super::wiring::record_progress(dir.path(), &id, &p)
        };
        let failure = super::prepare::prepare_with(&git, &req, &progress)
            .await
            .unwrap_err();
        assert!(failure.can_retry);
        assert_eq!(sh(&root, &["rev-parse", "--verify", &reference]), oid);
        let saved = load_launch(dir.path(), &id);
        assert_eq!(
            saved.extras.carry_snapshot.as_deref(),
            Some(reference.as_str())
        );
        assert_eq!(
            saved.extras.carry_snapshot_oid.as_deref(),
            Some(oid.as_str())
        );
        assert_eq!(saved.created.is_some(), kind == "cleanup");
        req.resume = Some(*failure.created.unwrap());
        req.planned_branch = saved.planned_branch;
        let prepared = prepare_recorded(&git, dir.path(), &id, &req).await.unwrap();
        let wt = Path::new(prepared.workspace.worktree_path.as_ref().unwrap());
        assert_eq!(rd(&wt.join("README.md")), b"carried\n");
        assert!(!has_refs(&root, &reference));
    }
}

#[tokio::test]
async fn carried_checkout_retries_failed_setup_without_reusing_consumed_ref() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path(), "source");
    let marker = dir.path().join("setup-allowed");
    let script = format!("echo attempt >> attempts; test -f '{}'", marker.display());
    commit_goat_script(&root, "Setup", &script);
    super::setup_script::approve_project_setup_script(
        dir.path(),
        &root,
        &root,
        &ProjectScriptSpec {
            id: "Setup".into(),
            name: "Setup".into(),
            command: script,
            run_on_worktree_create: true,
            run_async: Some(false),
        },
    )
    .unwrap();
    wr(&root.join("README.md"), b"carried\n");
    let git = Git::default();
    let (reference, oid) = capture_published(&git, &root).await;
    let id = ThreadId::new("setup-retry-carry");
    let mut created = thread_created("fork", &root, None, None);
    created.client_request_id = Some("setup-retry-carry".into());
    created.request_hash = Some("a".repeat(64));
    let mut req = prepare_req(&root, dir.path(), "setup-retry-carry");
    req.extras = carry_extras(&reference, &oid);
    save_carry_launch(
        dir.path(),
        &id,
        req.strategy.clone(),
        req.extras.clone(),
        None,
        Some(super::wiring::ForkAdmission {
            created,
            source_root: root.clone(),
            snapshot_oid: Some(oid),
        }),
    );
    let failure = prepare_recorded(&git, dir.path(), &id, &req)
        .await
        .unwrap_err();
    assert!(failure.can_retry && !has_refs(&root, &reference));
    let saved = load_launch(dir.path(), &id);
    assert_eq!(saved.extras, PrepareExtras::default());
    assert!(
        saved
            .fork_admission
            .as_ref()
            .unwrap()
            .snapshot_oid
            .is_none()
    );
    let original_path = saved.created.as_ref().unwrap().path.clone();
    let ws = super::wiring::with_created(
        super::prepare::initial_workspace(&root, &req.strategy),
        saved.created.as_ref().unwrap(),
    );
    let opts = host_opts(dir.path(), Path::new("/tmp"));
    req = super::wiring::request(&opts, &ws, Some(req.strategy), req.extras, Some(&saved)).unwrap();
    assert_eq!(req.extras, PrepareExtras::default());
    wr(&marker, "");
    let ready = prepare_recorded(&git, dir.path(), &id, &req).await.unwrap();
    let path = Path::new(ready.workspace.worktree_path.as_ref().unwrap());
    assert_eq!(path, Path::new(&original_path));
    assert_eq!(rd(&path.join("README.md")), b"carried\n");
    assert_eq!(rd(&path.join("attempts")), b"attempt\nattempt\n");
    assert!(!has_refs(&root, &reference));
}

#[tokio::test]
async fn carried_checkout_recovers_stop_after_ref_deletion() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path(), "source");
    wr(&root.join("README.md"), b"carried\n");
    let (id, reference, req, task) =
        spawn_paused_after_delete(&root, dir.path(), "stop-after-delete").await;
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    assert!(!has_refs(&root, &reference));

    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let ws = super::prepare::initial_workspace(&root, &req.strategy);
    store
        .create(
            &id,
            thread_created("interrupted fork", &root, Some(ws), None),
        )
        .unwrap();
    let host = open_started_host(
        dir.path(),
        Path::new("/tmp"),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        |opts| opts.host_generation = 2,
    )
    .await;
    let saved = load_launch(dir.path(), &id);
    assert!(saved.created.is_some());
    assert_eq!(
        saved.extras.carry_snapshot.as_deref(),
        Some(reference.as_str())
    );
    assert!(host.send(&id, crate::core::actor::Msg::Tick));
    let wait_prep = |want: WorktreePreparation, what: &'static str| {
        let (host, id) = (host.clone(), id.clone());
        async move {
            tokio::time::timeout(Duration::from_secs(10), async {
                while host
                    .store()
                    .card(&id)
                    .unwrap()
                    .workspace
                    .unwrap()
                    .preparation
                    != Some(want.clone())
                {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect(what);
        }
    };
    wait_prep(
        WorktreePreparation::Failed,
        "interrupted preparation settles",
    )
    .await;
    ws_cmd(
        &host,
        json!({"type":"send_input","reqId":"r","clientRequestId":"restart-input","threadId":id,"text":"hello","mode":"followup"}),
    )
    .await;
    host.command(ClientFrame::RetryThread {
        machine: None,
        skip_setup: None,
        expected_run_id: None,
        req_id: "r-retry".into(),
        client_request_id: "restart-retry".into(),
        thread_id: id.clone(),
    })
    .await
    .unwrap();
    wait_prep(WorktreePreparation::Ready, "retry prepares the checkout").await;
    let ready = host.store().card(&id).unwrap().workspace.unwrap();
    assert_eq!(
        rd(&Path::new(ready.worktree_path.as_ref().unwrap()).join("README.md")),
        b"carried\n"
    );
    assert!(!has_refs(&root, &reference));
    host.shutdown().await;
}

#[tokio::test]
async fn resumed_checkout_refuses_replaced_snapshot_ref() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path(), "source");
    wr(&root.join("README.md"), b"carried\n");
    let (id, reference, mut req, task) =
        spawn_paused_after_delete(&root, dir.path(), "replacement-after-delete").await;
    let replacement = sh(&root, &["rev-parse", "HEAD"]);
    sh(&root, &["update-ref", &reference, &replacement]);
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    let saved = load_launch(dir.path(), &id);
    req.resume = saved.created;
    req.planned_branch = saved.planned_branch;
    req.extras = saved.extras;
    let failure = prepare_recorded(&Git::default(), dir.path(), &id, &req)
        .await
        .unwrap_err();
    assert!(failure.can_retry);
    assert_eq!(
        sh(&root, &["rev-parse", "--verify", &reference]),
        replacement
    );
    sh(&root, &["update-ref", "-d", &reference, &replacement]);
}

#[tokio::test]
async fn interrupted_unrecorded_carry_keeps_snapshot_and_refuses_adoption() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path(), "source");
    wr(&root.join("README.md"), b"changed\n");
    let git = Git::default();
    let (reference, oid) = capture_published(&git, &root).await;
    let id = ThreadId::new("interrupted-carry");
    save_carry_launch(
        dir.path(),
        &id,
        worktree_strategy("interrupted-carry"),
        carry_extras(&reference, &oid),
        Some("interrupted-carry".into()),
        None,
    );
    let mut inp = input(&root, dir.path(), "interrupted-carry");
    let checkout_path = dir.path().join("interrupted-checkout");
    inp.path = Some(checkout_path.clone());
    inp.carry_snapshot = Some(reference.clone());
    inp.carry_snapshot_oid = Some(oid.clone());
    let pause = Arc::new(super::carry::test_hooks::Pause {
        ready: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    super::carry::test_hooks::AFTER_MATERIALIZE
        .lock()
        .unwrap()
        .insert(checkout_path.clone(), pause.clone());
    let worker = tokio::spawn(async move { create_worktree(&Git::default(), &inp, &|_| {}).await });
    wait_notify(&pause.ready, 10, "materialization completed").await;
    assert_eq!(rd(&checkout_path.join("README.md")), b"changed\n");
    worker.abort();
    assert!(worker.await.unwrap_err().is_cancelled());
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let host = open_started_host(
        dir.path(),
        Path::new("/tmp"),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        |_| {},
    )
    .await;
    super::wiring::cleanup_orphan_forks(&host).await;
    let saved = load_launch(dir.path(), &id);
    let mut req = prepare_req(&root, dir.path(), "interrupted-carry");
    req.strategy = saved.strategy;
    req.extras = saved.extras;
    req.resume = saved.created;
    req.planned_branch = saved.planned_branch;
    let failure = super::prepare::prepare(&git, &req).await.unwrap_err();
    assert!(failure.error.contains("GOAT did not finish preparing"));
    assert_eq!(sh(&root, &["rev-parse", "--verify", &reference]), oid);
    assert!(
        super::wiring::load_launch(dir.path(), &id)
            .unwrap()
            .is_some()
    );
    host.shutdown().await;
}

mod inventory_tests {
    use super::*;
    use crate::worktree::inventory::*;
    use crate::worktree::managed_record;

    fn thread(id: &str, path: &Path, busy: bool, unfinished: bool) -> BoundThread {
        BoundThread {
            thread_id: id.into(),
            title: format!("Thread {id}"),
            status: if busy { "running" } else { "idle" }.into(),
            worktree_path: path.to_path_buf(),
            archived: false,
            busy,
            unfinished,
        }
    }

    fn reason_of(r: &CleanupPreview, p: &Path) -> (bool, String) {
        let real = fs::canonicalize(p).unwrap_or(p.to_path_buf());
        let same = |e: &&CleanupEntry| fs::canonicalize(&e.path).unwrap_or(e.path.clone()) == real;
        if let Some(e) = r.removed.iter().find(same) {
            (true, e.reason.clone())
        } else {
            (
                false,
                r.kept.iter().find(same).expect("listed").reason.clone(),
            )
        }
    }

    async fn assert_projectless_owned(
        root: &Path,
        data: &Path,
        branch: &str,
        extra_refused: &[&Path],
    ) {
        let git = Git::default();
        let managed = make_wt(&git, root, data, branch).await;
        managed_record::insert(data, &managed, root, "thread").unwrap();
        let ctx = InventoryContext {
            managed_records: managed_record::load(data).unwrap(),
            ..Default::default()
        };
        let listed = scan(&git, &ctx, None).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(real_path(&listed[0].entry.path), real_path(&managed));
        assert!(listed[0].entry.managed);
        assert!(scan_one(&git, &ctx, &managed).await.unwrap().is_some());
        for p in extra_refused {
            assert!(scan_one(&git, &ctx, p).await.is_err());
        }
        managed_record::retire(data, &managed).unwrap();
        assert!(managed_record::load(data).unwrap().is_empty());
    }

    #[tokio::test]
    async fn recorded_projectless_worktree_excludes_handmade_sibling() {
        let dir = tempfile::tempdir().unwrap();
        let root = repo(dir.path(), "project");
        let sibling = dir.path().join("handmade");
        add_worktree(&root, "handmade", &sibling);
        assert_projectless_owned(&root, &dir.path().join("data"), "owned", &[&sibling, &root])
            .await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn projectless_worktree_under_symlinked_parent_is_owned() {
        let dir = tempfile::tempdir().unwrap();
        let actual = dir.path().join("actual");
        fs::create_dir(&actual).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&actual, &link).unwrap();
        let root = repo(&link, "project");
        assert_projectless_owned(&root, &link.join("data"), "owned-link", &[]).await;
    }

    #[tokio::test]
    async fn the_cleanup_preview_keeps_what_is_unsafe_and_deletes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let root = repo(dir.path(), "project");
        let git = Git::default();
        let clean = make_wt(&git, &root, &data, "w/clean").await;
        let dirty = make_wt(&git, &root, &data, "w/dirty").await;
        let unpushed = make_wt(&git, &root, &data, "w/unpushed").await;
        let busy = make_wt(&git, &root, &data, "w/busy").await;
        let idle = make_wt(&git, &root, &data, "w/idle").await;
        let finished = make_wt(&git, &root, &data, "w/finished").await;
        let shared = make_wt(&git, &root, &data, "w/shared").await;
        wr(&dirty.join("notes.txt"), "draft");
        wr(&unpushed.join("README.md"), "changed\n");
        sh(&unpushed, &["commit", "-q", "-am", "local only"]);
        let mut done = thread("t-done", &finished, false, false);
        done.archived = true;
        let mut source = thread("t-source", &shared, false, false);
        source.archived = true;
        let ctx = InventoryContext {
            threads: vec![
                thread("t-busy", &busy, true, false),
                thread("t-idle", &idle, false, true),
                done,
                source,
                thread("t-fork", &shared, true, false),
            ],
            project_roots: vec![root.clone()],
            managed_roots: vec![data.join("worktrees")],
            ..Default::default()
        };

        let preview = cleanup_preview(&git, &ctx, None).await.unwrap();
        for (p, ok, why) in [
            (&clean, true, "its commits are on branch main"),
            (&finished, true, "its commits are on branch main"),
            (&dirty, false, "it has 1 file with uncommitted changes"),
            (
                &unpushed,
                false,
                "it has 2 commits on no remote and no branch holds them",
            ),
            (
                &idle,
                false,
                "thread t-idle (Thread t-idle) has not finished a run",
            ),
        ] {
            assert_eq!(reason_of(&preview, p), (ok, why.into()));
        }
        assert!(
            reason_of(&preview, &busy)
                .1
                .contains("is running or has pending work")
        );
        let (removable, why) = reason_of(&preview, &shared);
        assert!(!removable && why.contains("t-fork"), "{why}");
        assert_eq!(preview.removed.len() + preview.kept.len(), 7);
        for p in [&clean, &dirty, &unpushed, &busy, &idle, &finished, &shared] {
            assert!(p.exists());
        }

        let facts = scan(&git, &ctx, None).await.unwrap();
        assert_eq!(facts.len(), 8);
        assert!(!facts.iter().find(|f| f.entry.main).unwrap().entry.managed);
        let by_branch = |b| {
            facts
                .iter()
                .find(|f| f.entry.branch.as_deref() == Some(b))
                .unwrap()
        };
        assert!(
            by_branch("w/shared").entry.managed && by_branch("w/shared").entry.threads.len() == 2
        );
        assert_eq!(by_branch("w/dirty").entry.dirty_count, Some(1));

        let stranger = repo(dir.path(), "stranger");
        let e = scan(&git, &ctx, Some(&stranger)).await.unwrap_err();
        assert!(
            e.to_string()
                .contains("is not a repository of a GOAT project"),
            "{e}"
        );
        assert!(matches!(
            scan(&git, &ctx, Some(Path::new("rel"))).await.unwrap_err(),
            InventoryError::InvalidRequest(_)
        ));
        assert_eq!(scan(&git, &ctx, Some(&clean)).await.unwrap().len(), 8);
    }

    #[test]
    fn holders_match_inside_the_worktree_only() {
        let t = vec![thread("x", Path::new("/tmp/goat-x/wt/sub"), false, false)];
        assert_eq!(threads_within(&t, Path::new("/tmp/goat-x/wt")).len(), 1);
        assert_eq!(threads_within(&t, Path::new("/tmp/goat-x/w")).len(), 0);
    }
}

mod inventory_fix_tests {
    use super::*;
    use crate::worktree::inventory::*;
    use goat2_contracts::ThreadStatus;

    fn card(status: ThreadStatus, preparation: Option<WorktreePreparation>) -> ThreadCard {
        let mut c: ThreadCard = serde_json::from_str(CARD_FIXTURE).unwrap();
        c.status = status;
        c.active_run_id = None;
        c.open_asks = 0;
        c.open_resends = None;
        let mut ws = worktree_ws(Path::new("/r"), Path::new("/r/wt"), "b", Some("main"));
        ws.preparation = preparation;
        c.workspace = Some(ws);
        c
    }

    #[test]
    fn unknown_states_from_a_newer_build_count_as_busy() {
        for (status, prep, busy) in [
            (ThreadStatus::Idle, None, false),
            (ThreadStatus::Unknown("paused".into()), None, true),
            (
                ThreadStatus::Idle,
                Some(WorktreePreparation::Unknown("verifying".into())),
                true,
            ),
        ] {
            assert_eq!(
                BoundThread::from_card(&card(status, prep)).unwrap().busy,
                busy
            );
        }
    }

    #[tokio::test]
    async fn an_unreadable_parent_is_not_a_missing_worktree() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let root = repo(dir.path(), "project");
        let git = Git::default();
        let wt = make_wt(&git, &root, &data, "w/locked").await;
        let parent = wt.parent().unwrap().to_path_buf();
        let ctx = InventoryContext {
            project_roots: vec![root],
            managed_roots: vec![data.join("worktrees")],
            ..Default::default()
        };
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o000)).unwrap();
        let preview = cleanup_preview(&git, &ctx, None).await;
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o755)).unwrap();
        let preview = preview.unwrap();
        assert!(preview.removed.is_empty(), "{preview:?}");
        assert_eq!(preview.kept.len(), 1, "{preview:?}");
        assert_ne!(preview.kept[0].reason, "its folder is already gone");
    }
}

pub(super) mod removal_tests {
    use super::*;
    use crate::terminal::fake_core::{FakeCore, record as fake_term_record};
    use crate::terminal::{HcError, TerminalConfig, TerminalError, TerminalService};
    use crate::worktree::cleanup_run::{self, Decision, plan, run as cleanup_run_exec};
    use crate::worktree::inventory::{STATUS_PROBES, host_context, scan_with};
    use crate::worktree::managed_record;
    use crate::worktree::remove_host::{
        Receipt, RemoveRefusal, RemoveRequest, find_receipt, host_cleanup_sweep,
        host_remove_worktree, host_remove_worktree_peer_keyed, record_receipt,
        test_hooks as remove_hooks,
    };
    use crate::worktree::restore::{
        RestoreErrorKind, restore_missing_for_start, restore_thread_workspace,
    };
    use goat2_contracts::storage_cleanup::{
        StorageCleanupOutcome, StorageCleanupReport, StorageCleanupReportEntry,
        StorageCleanupRunState, StorageCleanupTrigger, WorktreeCleanup, WorktreeCleanupRules,
        WorktreeKeepWhen,
    };
    use goat2_contracts::{StorageCleanupSettings, WorkspaceRestoreMode, WorkspaceRestoredFrom};

    pub(in crate::worktree) struct Fixture {
        _dir: tempfile::TempDir,
        pub(in crate::worktree) root: PathBuf,
        pub(in crate::worktree) data: PathBuf,
        git: Git,
    }

    pub(in crate::worktree) async fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let root = repo(dir.path(), "project");
        Fixture {
            root,
            git: Git::default(),
            data,
            _dir: dir,
        }
    }

    pub(in crate::worktree) async fn worktree(f: &Fixture, branch: &str) -> PathBuf {
        make_wt(&f.git, &f.root, &f.data, branch).await
    }

    fn path_req(path: PathBuf) -> RemoveRequest {
        RemoveRequest {
            path: Some(path),
            ..Default::default()
        }
    }

    fn thread_req(tid: &str) -> RemoveRequest {
        RemoveRequest {
            thread_id: Some(tid.into()),
            ..Default::default()
        }
    }

    fn terminal_cfg(data: &Path, socket: PathBuf) -> TerminalConfig {
        TerminalConfig {
            data_dir: data.to_path_buf(),
            socket,
            hc_program: None,
            history_lines: 5_000,
            history_bytes: 1 << 20,
        }
    }

    async fn open_term(
        terminals: &TerminalService,
        tid: &str,
        cwd: &Path,
    ) -> crate::terminal::TerminalInfo {
        terminals
            .open(tid, &cwd.display().to_string(), vec![], 80, 24)
            .await
            .unwrap()
    }

    async fn restore_ws(
        host: &Host,
        tid: &ThreadId,
        mode: WorkspaceRestoreMode,
    ) -> goat2_contracts::ThreadWorkspaceRestoreResult {
        restore_thread_workspace(host, tid, mode)
            .await
            .expect("restore workspace")
    }

    fn delete_rules() -> WorktreeCleanupRules {
        let mut r = WorktreeCleanupRules::from(&StorageCleanupSettings::default());
        r.worktree_on_delete = true;
        r
    }

    fn two_hours_later() -> i64 {
        chrono::Utc::now().timestamp_millis() + 2 * 60 * 60 * 1000
    }

    async fn plan_decision(
        host: &Host,
        rules: &WorktreeCleanupRules,
        ts: i64,
        wt: &Path,
    ) -> Decision {
        let all = plan(host, rules, ts).await.unwrap();
        decision_for(&all, wt).clone()
    }

    fn seed_adoption_cards(f: &Fixture, cards: &[(&str, &Path, &str)]) {
        let (store, _) = LaneAStore::open(&f.data).unwrap();
        for (id, path, branch) in cards {
            let ws = worktree_ws(&f.root, path, branch, None);
            let created = thread_created(id, &f.root, Some(ws), None);
            store.create(&ThreadId::from(*id), created).unwrap();
        }
    }

    async fn wait_for_adoption(data: &Path) {
        eventually_true("startup finishes managed worktree adoption", || {
            fs::read(data.join("worktrees/managed.json"))
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                .is_some_and(|v| v["adoptionComplete"] == true)
        })
        .await;
    }

    async fn empty_host(f: &Fixture) -> Host {
        let (store, _) = LaneAStore::open(&f.data).unwrap();
        Host::open(
            host_opts(&f.data, &f.root),
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(&f.data).unwrap(),
        )
        .unwrap()
    }

    #[cfg(unix)]
    async fn adopted_peer_fixture(branch: &str, tid: &str) -> (Fixture, PathBuf, Host) {
        let f = fixture().await;
        let wt = worktree(&f, branch).await;
        seed_adoption_cards(&f, &[(tid, &wt, branch)]);
        let host = empty_host(&f).await;
        wait_for_adoption(&f.data).await;
        managed_record::insert(&f.data, &wt, &f.root, tid).unwrap();
        (f, wt, host)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn peer_rejects_branch_deletion_flags() {
        for (delete_branch, delete_unsaved_branch) in [(true, false), (false, true)] {
            let (f, wt, host) =
                adopted_peer_fixture("peer-no-branch-deletion", "peer-no-branch-thread").await;
            let rec_path = f.data.join("worktrees/managed.json");
            let records = rd(&rec_path);
            let head = sh(&wt, &["rev-parse", "HEAD"]);
            let branch = sh(&f.root, &["rev-parse", "peer-no-branch-deletion"]);
            let mut req = thread_req("peer-no-branch-thread");
            req.delete_branch = delete_branch;
            req.delete_unsaved_branch = delete_unsaved_branch;
            assert!(matches!(
                host_remove_worktree_peer_keyed(&host, "branch-refused", "args", &req).await,
                Err(RemoveRefusal::RemoteBranchDeletionUnsupported)
            ));
            assert!(wt.exists());
            assert_eq!(sh(&wt, &["rev-parse", "HEAD"]), head);
            assert_eq!(
                sh(&f.root, &["rev-parse", "peer-no-branch-deletion"]),
                branch
            );
            assert_eq!(rd(&rec_path), records);
            assert!(find_receipt(&f.data, "branch-refused").unwrap().is_none());
            record_receipt(
                &f.data,
                Receipt {
                    key: "existing".into(),
                    args: "different".into(),
                    at_ms: crate::worktree::snapshot::now_ms(),
                    removal: None,
                    unknown: Some("pending".into()),
                },
            )
            .unwrap();
            let receipts_path = f.data.join("worktree-removals.json");
            let receipts = rd(&receipts_path);
            assert!(matches!(
                host_remove_worktree_peer_keyed(&host, "existing", "args", &req).await,
                Err(RemoveRefusal::RemoteBranchDeletionUnsupported)
            ));
            assert_eq!(rd(&receipts_path), receipts);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn removal_refuses_dirty_after_probe() {
        let (_f, wt, host) = adopted_peer_fixture("late-dirty", "late-dirty-thread").await;
        let path = wt.clone();
        remove_hooks::install(
            &wt,
            "after_probe",
            Box::new(move || wr(&path.join("new-file"), b"unsaved")),
        );
        let req = thread_req("late-dirty-thread");
        assert!(
            host_remove_worktree_peer_keyed(&host, "late-dirty-key", "args", &req)
                .await
                .is_err()
        );
        assert_eq!(rd(&wt.join("new-file")), b"unsaved");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn peer_removal_concurrent_same_key_replays_and_conflicts() {
        let (_f, wt, host) = adopted_peer_fixture("peer-replay", "peer-replay-thread").await;
        let req = thread_req("peer-replay-thread");
        let (first, second, different) = tokio::join!(
            host_remove_worktree_peer_keyed(&host, "peer-replay-key", "same", &req),
            host_remove_worktree_peer_keyed(&host, "peer-replay-key", "same", &req),
            host_remove_worktree_peer_keyed(&host, "peer-replay-key", "different", &req),
        );
        assert_eq!(
            serde_json::to_value(first.unwrap()).unwrap(),
            serde_json::to_value(second.unwrap()).unwrap()
        );
        assert!(matches!(different, Err(RemoveRefusal::Conflict(_))));
        assert!(!wt.exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn peer_removal_refuses_missing_corrupt_and_replaced_records_without_receipt() {
        let (f, wt, host) = adopted_peer_fixture("peer-original", "peer-thread").await;
        let req = thread_req("peer-thread");
        let check_refused = |key: &'static str| {
            let (host, req, f, wt) = (&host, &req, &f, &wt);
            async move {
                assert!(
                    host_remove_worktree_peer_keyed(host, key, "args", req)
                        .await
                        .is_err()
                );
                assert!(wt.exists() && find_receipt(&f.data, key).unwrap().is_none());
            }
        };

        managed_record::retire(&f.data, &wt).unwrap();
        check_refused("missing").await;

        managed_record::insert(&f.data, &wt, &f.root, "peer-thread").unwrap();
        let guard = crate::worktree::wiring::WorkspaceChangeGuard::acquire(
            &host,
            &ThreadId::from("peer-thread"),
        )
        .unwrap();
        check_refused("binding").await;
        drop(guard);

        let record_file = f.data.join("worktrees/managed.json");
        let valid = rd(&record_file);
        wr(&record_file, b"invalid");
        check_refused("corrupt").await;

        wr(&record_file, valid);
        rm_wt(&f.root, &wt, false);
        add_worktree(&f.root, "peer-replacement", &wt);
        check_refused("replaced").await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn worktree_adoption_host_accepts_symlinked_data_ancestor() {
        let dir = tempfile::tempdir().unwrap();
        let actual = dir.path().join("actual");
        fs::create_dir(&actual).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&actual, &link).unwrap();
        let root = repo(&actual, "project");
        let f = Fixture {
            _dir: dir,
            root,
            data: link.join("data"),
            git: Git::default(),
        };
        let wt = worktree(&f, "ancestor-link").await;
        let physical = real_path(&wt);
        let rel = physical
            .strip_prefix(real_path(&f.data.join("worktrees")))
            .unwrap();
        let linked_path = f.data.join("worktrees").join(rel);
        seed_adoption_cards(&f, &[("thr_ancestor_link", &linked_path, "ancestor-link")]);
        let _host = empty_host(&f).await;
        wait_for_adoption(&f.data).await;
        let records = managed_record::load(&f.data).unwrap();
        assert_eq!(records.len(), 1);
        assert!(managed_record::owns(&records[0], &linked_path));
        assert!(managed_record::owns(&records[0], &physical));
    }

    #[tokio::test]
    async fn worktree_adoption_host_removes_and_restart_does_not_revive() {
        let f = fixture().await;
        let wt = worktree(&f, "adopted").await;
        let retired = worktree(&f, "retired").await;
        seed_adoption_cards(
            &f,
            &[
                ("thr_adopted", &wt, "adopted"),
                ("thr_retired", &retired, "retired"),
            ],
        );
        let host = empty_host(&f).await;
        wait_for_adoption(&f.data).await;
        let records = managed_record::load(&f.data).unwrap();
        assert!(records.iter().any(|r| managed_record::owns(r, &wt)));
        assert!(records.iter().any(|r| managed_record::owns(r, &retired)));
        host_remove_worktree(&host, &path_req(wt.clone()))
            .await
            .unwrap();
        assert!(!wt.exists());
        managed_record::retire(&f.data, &retired).unwrap();
        drop(host);
        let host2 = empty_host(&f).await;
        wait_notify(host2.forge_state().adoption_done(), 5, "adoption done").await;
        assert!(retired.exists() && managed_record::load(&f.data).unwrap().is_empty());
    }

    #[tokio::test]
    async fn worktree_adoption_host_refuses_unverified_cards() {
        let f = fixture().await;
        let valid = worktree(&f, "valid").await;
        let wrong = worktree(&f, "wrong").await;
        let linked = worktree(&f, "linked").await;
        let broken = worktree(&f, "broken").await;
        let missing_link = worktree(&f, "missing-link").await;
        let gone = worktree(&f, "gone").await;
        let outside = f._dir.path().join("outside");
        add_worktree(&f.root, "outside", &outside);
        let alias = linked.parent().unwrap().join("alias");
        std::os::unix::fs::symlink(&linked, &alias).unwrap();
        let admin = |p: &Path| {
            PathBuf::from(
                rd_str(&p.join(".git"))
                    .trim()
                    .strip_prefix("gitdir: ")
                    .unwrap(),
            )
        };
        wr(
            &admin(&broken).join("gitdir"),
            outside.join(".git").to_string_lossy().as_bytes(),
        );
        fs::remove_file(admin(&missing_link).join("gitdir")).unwrap();
        rm_wt(&f.root, &gone, false);
        seed_adoption_cards(
            &f,
            &[
                ("thr_valid", &valid, "valid"),
                ("thr_wrong", &wrong, "different"),
                ("thr_alias", &alias, "linked"),
                ("thr_broken", &broken, "broken"),
                ("thr_missing_link", &missing_link, "missing-link"),
                ("thr_gone", &gone, "gone"),
                ("thr_outside", &outside, "outside"),
            ],
        );
        let _host = empty_host(&f).await;
        wait_for_adoption(&f.data).await;
        let records = managed_record::load(&f.data).unwrap();
        assert_eq!(records.len(), 1);
        assert!(managed_record::owns(&records[0], &valid));
        for path in [&wrong, &alias, &broken, &missing_link, &gone, &outside] {
            assert!(!records.iter().any(|r| r.worktree_path == *path));
        }
    }

    #[tokio::test]
    async fn worktree_startup_records_adoption_marker() {
        let f = fixture().await;
        let _host = empty_host(&f).await;
        wait_for_adoption(&f.data).await;
    }

    #[tokio::test]
    async fn worktree_replaced_or_symlinked_path_is_refused() {
        let f = fixture().await;
        let wt = worktree(&f, "original").await;
        managed_record::insert(&f.data, &wt, &f.root, "thread").unwrap();
        rm_wt(&f.root, &wt, false);
        add_worktree(&f.root, "replacement", &wt);
        let host = empty_host(&f).await;
        let req = path_req(wt.clone());
        assert!(host_remove_worktree(&host, &req).await.is_err() && wt.exists());
        rm_wt(&f.root, &wt, false);
        let other = worktree(&f, "other").await;
        std::os::unix::fs::symlink(&other, &wt).unwrap();
        assert!(host_remove_worktree(&host, &req).await.is_err() && other.exists());
    }

    #[test]
    fn worktree_legacy_array_record_remains_readable() {
        let dir = tempfile::tempdir().unwrap();
        mkdir(&dir.path().join("worktrees"));
        wr(
            &dir.path().join("worktrees/managed.json"),
            br#"[{"worktreePath":"/old","mainCheckout":"/repo","threadId":"thread","createdAt":1}]"#,
        );
        let records = managed_record::load(dir.path()).unwrap();
        assert_eq!(records.len(), 1);
        assert!(!managed_record::owns(&records[0], Path::new("/old")));
    }

    #[tokio::test]
    async fn worktree_projectless_removal_and_cleanup_inventory() {
        let f = fixture().await;
        let wt = worktree(&f, "owned").await;
        let sibling = f._dir.path().join("sibling");
        add_worktree(&f.root, "sibling", &sibling);
        managed_record::insert(&f.data, &wt, &f.root, "thread").unwrap();
        let host = empty_host(&f).await;
        let ctx = host_context(&host).unwrap();
        let facts = scan_with(&f.git, &ctx, None, false).await.unwrap();
        assert!(facts.iter().any(|fact| {
            fs::canonicalize(&fact.entry.path).ok() == fs::canonicalize(&wt).ok()
                && fact.entry.managed
                && !fact.entry.main
        }));
        let refused = host_remove_worktree(&host, &path_req(sibling.clone()))
            .await
            .unwrap_err();
        assert!(
            refused
                .message()
                .contains("not a repository of a GOAT project")
                && sibling.exists()
        );
        host_remove_worktree(&host, &path_req(wt.clone()))
            .await
            .unwrap();
        assert!(!wt.exists() && managed_record::load(&f.data).unwrap().is_empty());
    }

    #[tokio::test]
    async fn worktree_corrupt_ownership_does_not_block_registered_project() {
        let f = fixture().await;
        let wt = worktree(&f, "registered").await;
        register_project(&f.data, "proj", "proj", &f.root, None);
        wr(&f.data.join("worktrees/managed.json"), b"invalid");
        let host = empty_host(&f).await;
        host_remove_worktree(&host, &path_req(wt.clone()))
            .await
            .unwrap();
        assert!(!wt.exists());
    }

    async fn terminal_thread_host(
        f: &Fixture,
        wt: &Path,
        branch: &str,
        tid: &ThreadId,
        preloaded: Vec<Value>,
    ) -> (Host, FakeCore) {
        register_project(&f.data, "proj", "proj", &f.root, None);
        let (store, _) = LaneAStore::open(&f.data).unwrap();
        let ws = worktree_ws(&f.root, wt, branch, None);
        store
            .create(tid, thread_created("wt term", wt, Some(ws), Some("proj")))
            .unwrap();
        let core = FakeCore::start(preloaded).await;
        let (socket, data) = (core.socket.clone(), f.data.clone());
        let host = open_started_host(
            &f.data,
            &f.root,
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            move |opts| opts.terminal_config = Some(terminal_cfg(&data, socket)),
        )
        .await;
        (host, core)
    }

    #[tokio::test]
    async fn host_remove_worktree_reaps_active_terminals_in_worktree_and_preserves_siblings() {
        use goat2_engine_api::brain_deadline::{BrainDeadline, CALL_BRAIN_DEADLINE, wall_now_ms};

        let f = fixture().await;
        let wt = worktree(&f, "r/term-target").await;
        let wt_sub = wt.join("sub");
        let wt_sibling = f.data.join("worktrees/term-target-sibling");
        mkdir(&wt_sub);
        mkdir(&wt_sibling);

        let mut foreign = fake_term_record("t1", json!({}), "live");
        foreign["cwd"] = json!(wt.display().to_string());
        let tid = ThreadId::from("thr_wt_term");
        let (host, core) =
            terminal_thread_host(&f, &wt, "r/term-target", &tid, vec![foreign]).await;
        let terminals = host.files_state().terminals().clone();
        let t_wt = open_term(&terminals, tid.as_str(), &wt).await;
        let t_sub = open_term(&terminals, tid.as_str(), &wt_sub).await;
        let t_sibling = open_term(&terminals, tid.as_str(), &wt_sibling).await;
        let req = path_req(wt.clone());
        let assert_unkilled = |addrs: &[&str]| {
            let log = core.log();
            for a in addrs {
                assert!(!log.contains(&format!("kill {a}")), "{log:?}");
            }
        };

        let held_lease = crate::worktree::lease::try_share(&wt).expect("shared lease");
        assert!(matches!(
            host_remove_worktree(&host, &req).await.unwrap_err(),
            RemoveRefusal::InUse(_)
        ));
        assert_eq!(terminals.list(tid.as_str()).await.unwrap().len(), 3);
        assert_unkilled(&[&t_wt.address, &t_sub.address]);
        drop(held_lease);

        set_session_alive(&host, &tid, true);
        assert!(matches!(
            host_remove_worktree(&host, &req).await.unwrap_err(),
            RemoveRefusal::InUse(_)
        ));
        assert_eq!(terminals.list(tid.as_str()).await.unwrap().len(), 3);
        assert_unkilled(&[&t_wt.address, &t_sub.address]);
        set_session_alive(&host, &tid, false);

        let passed = BrainDeadline {
            until: std::time::Instant::now() + Duration::from_secs(60),
            until_wall_ms: wall_now_ms() - 1,
        };
        let is_fenced = |r: Result<(), TerminalError>| {
            matches!(
                r,
                Err(TerminalError::BrainDeadline)
                    | Err(TerminalError::Core(HcError::BrainDeadline))
            )
        };
        CALL_BRAIN_DEADLINE
            .scope(passed, async {
                assert!(matches!(
                    host_remove_worktree(&host, &req).await.unwrap_err(),
                    RemoveRefusal::BrainFenced(_)
                ));
                assert!(wt.exists());
                assert!(is_fenced(
                    terminals
                        .write_for_mcp(&t_wt.address, b"x", 80, 24)
                        .await
                        .map(|_| ())
                ));
                assert!(is_fenced(terminals.close(&t_sibling.address).await));
                assert!(is_fenced(terminals.clear(&t_sub.address).await));
            })
            .await;
        assert_unkilled(&[&t_wt.address, &t_sub.address, &t_sibling.address]);
        assert_eq!(terminals.list(tid.as_str()).await.unwrap().len(), 3);

        assert!(host_remove_worktree(&host, &req).await.unwrap().removed && !wt.exists());
        let log = core.log();
        for addr in [&t_wt.address, &t_sub.address] {
            assert!(log.contains(&format!("kill {addr}")) && log.contains(&format!("rm {addr}")));
        }
        for absent in [
            format!("kill {}", t_sibling.address),
            format!("rm {}", t_sibling.address),
            "kill t1".into(),
            "rm t1".into(),
        ] {
            assert!(!log.contains(&absent), "{log:?}");
        }
        let remaining = terminals.list(tid.as_str()).await.unwrap();
        assert_eq!(remaining.len(), 1);
        assert!(remaining[0].address == t_sibling.address && remaining[0].live);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn restore_closes_terminals_in_a_folder_it_sets_aside() {
        let f = fixture().await;
        let wt = worktree(&f, "r/term-restore").await;
        let sibling = f.data.join("worktrees/term-restore-sibling");
        mkdir(&sibling);
        rm_wt(&f.root, &wt, true);
        let leftovers = wt.join("node_modules");
        mkdir(&leftovers);

        let mut not_ours = fake_term_record("t1", json!({}), "live");
        not_ours["cwd"] = json!(leftovers.display().to_string());
        let tid = ThreadId::from("thr_wt_restore_term");
        let (host, core) =
            terminal_thread_host(&f, &wt, "r/term-restore", &tid, vec![not_ours]).await;
        let terminals = host.files_state().terminals().clone();

        let refused = restore_thread_workspace(&host, &tid, WorkspaceRestoreMode::Restore)
            .await
            .unwrap_err();
        assert!(
            refused
                .message
                .contains("A terminal that is not this thread")
        );
        assert!(leftovers.is_dir() && !wt.join(".git").exists());
        core.finish("t1", "exited", Some(0));

        let t_wt = open_term(&terminals, tid.as_str(), &wt).await;
        let t_inside = open_term(&terminals, tid.as_str(), &leftovers).await;
        let t_sibling = open_term(&terminals, tid.as_str(), &sibling).await;

        {
            let _held = crate::worktree::lease::try_lease(&wt).unwrap();
            let err = terminals
                .open(tid.as_str(), &wt.display().to_string(), vec![], 80, 24)
                .await
                .unwrap_err();
            assert!(matches!(err, TerminalError::Cwd(_)), "{err:?}");
        }

        let t_other = open_term(&terminals, "thr_someone_else", &leftovers).await;
        let refused = restore_thread_workspace(&host, &tid, WorkspaceRestoreMode::Restore)
            .await
            .unwrap_err();
        assert!(
            refused
                .message
                .contains("A terminal that is not this thread")
        );
        assert!(leftovers.is_dir() && !wt.join(".git").exists());
        assert!(!core.log().iter().any(|l| l.starts_with("kill ")));
        terminals.close(&t_other.address).await.unwrap();

        restore_ws(&host, &tid, WorkspaceRestoreMode::Restore).await;
        assert!(wt.join(".git").exists());
        let log = core.log();
        for addr in [&t_wt.address, &t_inside.address] {
            assert!(log.contains(&format!("kill {addr}")), "{log:?}");
        }
        assert!(!log.contains(&format!("kill {}", t_sibling.address)));
        let remaining = terminals.list(tid.as_str()).await.unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].address, t_sibling.address);
        host.shutdown().await;
    }

    pub(in crate::worktree) async fn worktree_thread_host(
        f: &Fixture,
        wt: &Path,
        branch: &str,
        tid: &ThreadId,
    ) -> Host {
        worktree_thread_host_with_scripts(f, wt, branch, tid, Value::Null).await
    }

    async fn worktree_thread_host_with_scripts(
        f: &Fixture,
        wt: &Path,
        branch: &str,
        tid: &ThreadId,
        scripts: Value,
    ) -> Host {
        let fake = Arc::new(FakeEngine::new(FakeScript::default()));
        worktree_thread_host_with_engine(f, wt, branch, tid, scripts, fake).await
    }

    async fn worktree_thread_host_with_engine(
        f: &Fixture,
        wt: &Path,
        branch: &str,
        tid: &ThreadId,
        scripts: Value,
        fake: Arc<FakeEngine>,
    ) -> Host {
        let parsed = (!scripts.is_null()).then(|| serde_json::from_value(scripts).unwrap());
        register_project(&f.data, "proj", "proj", &f.root, parsed);
        let (store, _) = LaneAStore::open(&f.data).unwrap();
        let ws = worktree_ws(&f.root, wt, branch, None);
        store
            .create(tid, thread_created("fresh", wt, Some(ws), Some("proj")))
            .unwrap();
        open_started_host(&f.data, &f.root, Arc::new(store), fake, |_| {}).await
    }

    async fn clean_up(f: &Fixture, host: &Host, wt: &Path, branch: &str, tid: &str) {
        use crate::worktree::handles::OpenHandles;
        use crate::worktree::removal::{RemovalInput, RemovalOutcome, remove};
        let inp = RemovalInput {
            thread_id: tid.into(),
            project_id: Some("proj".into()),
            worktree_path: wt.to_path_buf(),
            branch: Some(branch.into()),
            base_ref: None,
            reason: "test cleanup".into(),
            trash_root: f.data.join("trash/worktrees"),
            moved_check: None,
        };
        let complete = OpenHandles {
            complete: true,
            holders: Vec::new(),
        };
        let out = remove(
            &f.git,
            host.forge_state().worktree_snapshots(),
            &inp,
            Some(&complete),
            async || None,
        )
        .await;
        assert!(matches!(out, RemovalOutcome::Removed { .. }) && !wt.exists());
    }

    async fn cleaned_thread(
        branch: &str,
        tid: &str,
        scripts: Value,
        edit: impl FnOnce(&Path),
    ) -> (Fixture, PathBuf, ThreadId, Host) {
        let f = fixture().await;
        let wt = worktree(&f, branch).await;
        edit(&wt);
        let tid = ThreadId::from(tid);
        let host = worktree_thread_host_with_scripts(&f, &wt, branch, &tid, scripts).await;
        clean_up(&f, &host, &wt, branch, tid.as_str()).await;
        (f, wt, tid, host)
    }

    #[tokio::test]
    async fn start_fresh_brings_back_the_cleanup_snapshot_and_skips_it_on_a_moved_branch() {
        let (_f, wt, tid, host) =
            cleaned_thread("r/fresh-snap", "thr_fresh_snapshot", Value::Null, |wt| {
                wr(&wt.join("README.md"), "edited, never committed\n");
                wr(&wt.join("new.txt"), "untracked\n");
                wr(&wt.join("staged.txt"), "staged\n");
                sh(wt, &["add", "staged.txt"]);
            })
            .await;
        let fresh = restore_ws(&host, &tid, WorkspaceRestoreMode::Fresh).await;
        assert_eq!(fresh.restored_from, WorkspaceRestoredFrom::Snapshot);
        let new_path = PathBuf::from(fresh.worktree_path.0);
        assert_ne!(new_path, wt);
        assert_eq!(
            rd_str(&new_path.join("README.md")),
            "edited, never committed\n"
        );
        assert_eq!(rd_str(&new_path.join("new.txt")), "untracked\n");
        assert_eq!(
            sh(&new_path, &["diff", "--cached", "--name-only"]),
            "staged.txt"
        );
        host.shutdown().await;

        let (f, _wt, tid, host) =
            cleaned_thread("r/fresh-moved", "thr_fresh_moved", Value::Null, |wt| {
                wr(&wt.join("README.md"), "edited\n");
            })
            .await;
        commit_file(&f.root, "other.txt", "moved on\n", "moved");
        sh(&f.root, &["branch", "-f", "r/fresh-moved", "HEAD"]);
        let snap_refs = sh(
            &f.root,
            &["for-each-ref", "--format=%(refname)", "refs/goat"],
        );
        assert!(!snap_refs.is_empty());
        let fresh = restore_ws(&host, &tid, WorkspaceRestoreMode::Fresh).await;
        assert_ne!(fresh.restored_from, WorkspaceRestoredFrom::Snapshot);
        let new_path = PathBuf::from(fresh.worktree_path.0);
        assert_eq!(rd_str(&new_path.join("other.txt")), "moved on\n");
        assert_ne!(rd_str(&new_path.join("README.md")), "edited\n");
        assert_eq!(
            sh(
                &f.root,
                &["for-each-ref", "--format=%(refname)", "refs/goat"]
            ),
            snap_refs
        );
        host.shutdown().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_restored_snapshot_workspace_stays_apart_from_its_source() {
        use goat2_host_worktree::prepare::{is_snapshot, snapshot_note};

        for (branch, mode, snapshot) in [
            ("r/snap-in-place", WorkspaceRestoreMode::Restore, true),
            ("r/snap-fresh", WorkspaceRestoreMode::Fresh, true),
            ("r/plain-in-place", WorkspaceRestoreMode::Restore, false),
        ] {
            let f = fixture().await;
            wr(&f.root.join(".gitignore"), "node_modules\n");
            wr(
                &f.root.join("goat.json"),
                r#"{"symlinkDirectories":["node_modules"]}"#,
            );
            sh(&f.root, &["add", "."]);
            sh(&f.root, &["commit", "-q", "-m", "links"]);
            fs::create_dir(f.root.join("node_modules")).unwrap();
            let wt = worktree(&f, branch).await;
            let tid = ThreadId::from(format!("thr_{}", branch.replace(['/', '-'], "_")));
            let host = worktree_thread_host(&f, &wt, branch, &tid).await;
            if snapshot {
                let mut ws = host.store().card(&tid).unwrap().workspace.unwrap();
                ws.note = Some(snapshot_note(&f.root));
                let ev = goat2_host_worktree::stored_launch::workspace_changed(ws);
                host.append(&tid, vec![ev]).unwrap();
            }
            clean_up(&f, &host, &wt, branch, tid.as_str()).await;
            let restored = restore_ws(&host, &tid, mode).await;
            let folder = PathBuf::from(restored.worktree_path.0);
            assert_eq!(
                folder.join("node_modules").is_symlink(),
                !snapshot,
                "{branch}"
            );
            let ws = host.store().card(&tid).unwrap().workspace.unwrap();
            assert_eq!(is_snapshot(&ws), snapshot, "{branch}");
            host.shutdown().await;
        }
    }

    #[tokio::test]
    async fn start_fresh_never_brings_back_a_snapshot_of_an_earlier_worktree() {
        let (_f, _wt, tid, host) =
            cleaned_thread("r/fresh-stale", "thr_fresh_stale", Value::Null, |wt| {
                wr(&wt.join("README.md"), "old worktree edit\n");
            })
            .await;
        let first = restore_ws(&host, &tid, WorkspaceRestoreMode::Fresh).await;
        assert_eq!(first.restored_from, WorkspaceRestoredFrom::Snapshot);
        fs::remove_dir_all(PathBuf::from(first.worktree_path.0)).unwrap();

        let again = restore_ws(&host, &tid, WorkspaceRestoreMode::Fresh).await;
        assert_ne!(again.restored_from, WorkspaceRestoredFrom::Snapshot);
        assert_ne!(
            rd_str(&PathBuf::from(again.worktree_path.0).join("README.md")),
            "old worktree edit\n"
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn start_fresh_fails_when_the_setup_script_rewrites_the_restored_snapshot() {
        let scripts = json!([{
            "id": "setup", "name": "Setup",
            "command": "printf 'setup wrote this\\n' > README.md",
            "icon": "configure", "runOnWorktreeCreate": true, "async": false,
        }]);
        let (_f, _wt, tid, host) =
            cleaned_thread("r/fresh-setup", "thr_fresh_setup", scripts, |wt| {
                wr(&wt.join("README.md"), "restored edit\n");
            })
            .await;
        let failed = restore_thread_workspace(&host, &tid, WorkspaceRestoreMode::Fresh)
            .await
            .unwrap_err();
        assert_eq!(failed.kind, RestoreErrorKind::VerifyFailed, "{failed:?}");
        host.shutdown().await;
    }

    #[tokio::test]
    async fn start_fresh_follows_a_moved_pushed_branch_and_ignores_a_stale_dot_git() {
        let (f, _wt, tid, host) =
            cleaned_thread("r/fresh-remote", "thr_fresh_remote", Value::Null, |wt| {
                wr(&wt.join("README.md"), "edited\n");
            })
            .await;
        commit_file(&f.root, "pushed.txt", "pushed later\n", "pushed later");
        sh(
            &f.root,
            &["update-ref", "refs/remotes/origin/r/fresh-remote", "HEAD"],
        );
        sh(&f.root, &["branch", "-D", "r/fresh-remote"]);
        let fresh = restore_ws(&host, &tid, WorkspaceRestoreMode::Fresh).await;
        assert_ne!(fresh.restored_from, WorkspaceRestoredFrom::Snapshot);
        assert_eq!(
            rd_str(&PathBuf::from(fresh.worktree_path.0).join("pushed.txt")),
            "pushed later\n"
        );
        host.shutdown().await;

        let (_f, wt, tid, host) =
            cleaned_thread("r/fresh-dotgit", "thr_fresh_dotgit", Value::Null, |wt| {
                wr(&wt.join("README.md"), "edited\n");
            })
            .await;
        mkdir(&wt);
        wr(&wt.join(".git"), "gitdir: /nonexistent/goat2-stale\n");
        let fresh = restore_ws(&host, &tid, WorkspaceRestoreMode::Fresh).await;
        assert_eq!(fresh.restored_from, WorkspaceRestoredFrom::Snapshot);
        assert_eq!(
            rd_str(&PathBuf::from(fresh.worktree_path.0).join("README.md")),
            "edited\n"
        );
        host.shutdown().await;
    }

    async fn make_worktrees(f: &Fixture, prefix: &str, n: usize) -> Vec<PathBuf> {
        let mut paths = Vec::with_capacity(n);
        for i in 0..n {
            paths.push(worktree(f, &format!("{prefix}-{i}")).await);
        }
        paths
    }

    #[tokio::test]
    async fn a_removing_sweep_probes_each_worktree_a_bounded_number_of_times() {
        const N: usize = 8;
        let f = fixture().await;
        let paths = make_worktrees(&f, "r/sweep", N).await;
        let host = project_host(&f).await;
        let ctx = host_context(&host).unwrap();
        let key = real_path(&f.root);
        STATUS_PROBES.lock().unwrap().remove(&key);

        let swept = host_cleanup_sweep(&host, &ctx, Some(&f.root))
            .await
            .unwrap();
        assert_eq!(swept.removed.len(), N, "{swept:?}");
        assert!(paths.iter().all(|p| !p.exists()));
        let probes = STATUS_PROBES
            .lock()
            .unwrap()
            .get(&key)
            .copied()
            .unwrap_or(0);
        assert!(
            probes <= 2 * N + 2,
            "{probes} git status probes for {N} worktrees"
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn start_fresh_skips_a_snapshot_already_restored_and_marks_the_one_it_uses() {
        let (_f, wt, tid, host) =
            cleaned_thread("r/fresh-used", "thr_fresh_used", Value::Null, |wt| {
                wr(&wt.join("README.md"), "restored once\n");
            })
            .await;
        assert_eq!(
            restore_ws(&host, &tid, WorkspaceRestoreMode::Restore)
                .await
                .restored_from,
            WorkspaceRestoredFrom::Snapshot
        );
        sh(&wt, &["checkout", "--", "README.md"]);
        fs::remove_dir_all(&wt).unwrap();
        assert_ne!(
            restore_ws(&host, &tid, WorkspaceRestoreMode::Fresh)
                .await
                .restored_from,
            WorkspaceRestoredFrom::Snapshot
        );
        host.shutdown().await;

        let (_f, _wt, tid, host) =
            cleaned_thread("r/fresh-mark", "thr_fresh_mark", Value::Null, |wt| {
                wr(&wt.join("README.md"), "edited\n");
            })
            .await;
        assert_eq!(
            restore_ws(&host, &tid, WorkspaceRestoreMode::Fresh)
                .await
                .restored_from,
            WorkspaceRestoredFrom::Snapshot
        );
        let rows = host.forge_state().worktree_snapshots().rows().unwrap();
        assert!(
            rows.iter()
                .filter(|r| r.thread_id == tid.as_str())
                .all(|r| r.restored_at.is_some())
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn the_scheduled_plan_probes_no_worktree_status_up_front() {
        const N: usize = 8;
        let f = fixture().await;
        let paths = make_worktrees(&f, "r/plan", N).await;
        commit_file(&paths[0], "only-here.txt", "only here\n", "only here");
        let host = project_host(&f).await;
        let key = real_path(&f.root);
        STATUS_PROBES.lock().unwrap().remove(&key);

        let decisions = plan(&host, &delete_rules(), two_hours_later())
            .await
            .unwrap();
        assert_eq!(
            decisions.iter().filter(|d| d.remove.is_some()).count(),
            N - 1
        );
        assert_eq!(
            decision_for(&decisions, &paths[0]).keep,
            "has commits on no remote or other branch"
        );
        assert_eq!(
            STATUS_PROBES
                .lock()
                .unwrap()
                .get(&key)
                .copied()
                .unwrap_or(0),
            0
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn the_plan_reads_each_repository_once() {
        use crate::worktree::git::spawn_log;

        const N: usize = 8;
        let f = fixture().await;
        let paths = make_worktrees(&f, "r/count", N).await;
        commit_file(&paths[0], "only.txt", "only in count-0\n", "only here");
        let host = project_host(&f).await;
        let mut rules = delete_rules();
        rules.worktree_snapshot_changes = true;
        rules.worktree_keep_when = WorktreeKeepWhen::UncommittedChanges;
        let root = f._dir.path().to_path_buf();
        let before = spawn_log::under_by(&root).len();
        let decisions = plan(&host, &rules, two_hours_later()).await.unwrap();
        let spent: Vec<_> = spawn_log::under_by(&root)[before..]
            .iter()
            .filter(|(op, _)| {
                ["worktree.inventory", "worktree.remove", "worktree.cleanup"].contains(op)
            })
            .cloned()
            .collect();
        assert_eq!(
            decisions.iter().filter(|d| d.remove.is_some()).count(),
            N - 1
        );
        assert!(spent.len() <= 4, "{} git calls: {spent:?}", spent.len());
        host.shutdown().await;
    }

    async fn project_host(f: &Fixture) -> Host {
        project_host_with(f, |_| {}).await
    }

    pub(in crate::worktree) async fn project_host_with(
        f: &Fixture,
        tweak: impl FnOnce(&mut HostOptions),
    ) -> Host {
        register_project(&f.data, "proj", "proj", &f.root, None);
        let (store, _) = LaneAStore::open(&f.data).unwrap();
        open_started_host(
            &f.data,
            &f.root,
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            tweak,
        )
        .await
    }

    async fn projects_host(data: &Path, roots: &[PathBuf]) -> Host {
        for (i, root) in roots.iter().enumerate() {
            register_project(data, &format!("proj{i}"), &format!("proj{i}"), root, None);
        }
        let (store, _) = LaneAStore::open(data).unwrap();
        open_started_host(
            data,
            &roots[0],
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            |_| {},
        )
        .await
    }

    #[tokio::test]
    #[ignore = "measurement for lane WC A1/A2 (150 worktrees under ~/.cache/goat2/scratch/wc/a1); run by hand with --ignored --nocapture"]
    async fn cleanup_measure_150_worktrees_in_3_repositories() {
        use crate::worktree::git::spawn_log;

        let base = PathBuf::from(std::env::var("HOME").unwrap()).join(".cache/goat2/scratch/wc/a1");
        let _ = fs::remove_dir_all(&base);
        mkdir(&base);
        let data = base.join("data");
        let git = Git::default();
        let mut roots = Vec::new();
        for r in 0..3 {
            let root = repo(&base, &format!("repo{r}"));
            for i in 0..50 {
                let wt = make_wt(&git, &root, &data, &format!("wc/r{r}-{i}")).await;
                match i % 10 {
                    0 => commit_file(
                        &wt,
                        "local.txt",
                        &format!("only in r{r}-{i}\n"),
                        "only here",
                    ),
                    1 => wr(&wt.join("README.md"), "edited\n"),
                    _ => {}
                }
                if i % 10 != 2 {
                    age_worktree(&wt);
                }
            }
            roots.push(root);
        }
        let host = projects_host(&data, &roots).await;
        cleanup_rules(&host, true);
        let sc = host.forge_state().storage_cleanup();
        let spawns = || spawn_log::under(&base);
        let at_start = spawns().len();
        let first = ws_cmd(
            &host,
            json!({"type": "run_storage_cleanup", "reqId": "m-1", "clientRequestId": "m-1"}),
        )
        .await
        .storage_cleanup_report
        .expect("preview report");
        let preview = first.worktree_preview.clone().expect("preview");
        let after_preview = spawns();
        let asked = std::time::Instant::now();
        let value = ws_cmd(&host, confirm("m-confirm", &preview.id.0, true)).await;
        let answered = asked.elapsed();
        let id = value.storage_cleanup_run.expect("accepted run").run_id.0;
        let ran = std::time::Instant::now();
        while !sc
            .ended_run(&id)
            .is_some_and(|r| r.state == StorageCleanupRunState::Finished)
        {
            assert!(
                ran.elapsed() < Duration::from_secs(600),
                "the run did not end"
            );
            // discipline-allow: test-fixed-sleep polls a by-hand measurement for its run's end; no deadline is under test
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let run_time = ran.elapsed();
        let after_run = spawns();
        let report = sc.latest().unwrap();
        let by_sub = |list: &[String]| {
            let mut m = std::collections::BTreeMap::<String, usize>::new();
            for s in list {
                *m.entry(s.clone()).or_default() += 1;
            }
            m
        };
        let mut removed: Vec<String> = report
            .entries
            .iter()
            .filter(|e| e.outcome == StorageCleanupOutcome::Removed)
            .filter_map(|e| {
                e.path
                    .as_ref()
                    .map(|p| p.0.rsplit('/').next().unwrap_or("").into())
            })
            .collect();
        removed.sort();
        let mut reasons = std::collections::BTreeMap::<String, usize>::new();
        for e in report
            .entries
            .iter()
            .filter(|e| e.outcome != StorageCleanupOutcome::Removed)
        {
            *reasons.entry(e.reason.0.clone()).or_default() += 1;
        }
        println!("A1 answer {answered:?}; confirmed run {run_time:?}");
        println!(
            "A2 preview run: {} git ({:?})",
            after_preview.len() - at_start,
            by_sub(&after_preview[at_start..])
        );
        println!(
            "A2 confirmed run: {} git ({:?})",
            after_run.len() - after_preview.len(),
            by_sub(&after_run[after_preview.len()..])
        );
        println!(
            "counts {:?}; omitted {}",
            report.counts, report.omitted_count
        );
        println!("removed ({}): {}", removed.len(), removed.join(" "));
        println!("kept/failed reasons: {reasons:?}");
        host.shutdown().await;
    }

    fn age_tree(path: &Path) {
        let at = std::time::UNIX_EPOCH + Duration::from_secs(1_735_689_600);
        let meta = fs::symlink_metadata(path).unwrap();
        if meta.file_type().is_symlink() {
            return;
        }
        if meta.is_dir() {
            for entry in fs::read_dir(path).unwrap() {
                age_tree(&entry.unwrap().path());
            }
        }
        fs::File::open(path)
            .and_then(|f| f.set_modified(at))
            .unwrap_or_else(|e| panic!("set mtime of {}: {e}", path.display()));
    }

    fn age_worktree(wt: &Path) {
        let text = rd_str(&wt.join(".git"));
        let admin = wt.join(text.trim().strip_prefix("gitdir:").unwrap().trim());
        age_tree(&admin);
        age_tree(wt);
    }

    fn cleanup_rules(host: &Host, preview: bool) {
        let _ = host.settings_store().update(|s| {
            let mut rules = WorktreeCleanupRules::from(&s.storage_cleanup);
            rules.worktree_on_delete = true;
            s.worktree_cleanup = Some(WorktreeCleanup::Custom { rules });
            s.storage_cleanup.worktree_cleanup_preview = preview;
        });
        let settings = host.settings_store().get();
        assert!(cleanup_run::rules(&settings).is_some_and(|r| r.worktree_on_delete));
        assert_eq!(settings.storage_cleanup.worktree_cleanup_preview, preview);
    }

    fn confirm(key: &str, preview_id: &str, background: bool) -> Value {
        let mut frame = json!({
            "type": "respond_worktree_cleanup_preview", "reqId": key,
            "clientRequestId": key, "previewId": preview_id, "response": "confirm"
        });
        if background {
            frame["background"] = true.into();
        }
        frame
    }

    fn passes(f: &Fixture) -> usize {
        cleanup_run::PASSES
            .lock()
            .unwrap()
            .get(&f.data)
            .copied()
            .unwrap_or(0)
    }

    fn old_worktree(f: &Fixture, name: &str) -> PathBuf {
        let dir = f.data.join("worktrees/project");
        mkdir(&dir);
        let path = dir.join(name);
        sh(
            &f.root,
            &["worktree", "add", "-q", "-b", name, &path.to_string_lossy()],
        );
        age_worktree(&path);
        real_path(&path)
    }

    async fn previewed(name: &str) -> (Fixture, [PathBuf; 2], Host, StorageCleanupReport) {
        let f = fixture().await;
        let a = old_worktree(&f, &format!("{name}-a"));
        let b = old_worktree(&f, &format!("{name}-b"));
        let host = project_host(&f).await;
        cleanup_rules(&host, true);
        let first = ws_cmd(
            &host,
            json!({"type": "run_storage_cleanup", "reqId": "wc-first", "clientRequestId": "wc-first"}),
        )
        .await
        .storage_cleanup_report
        .map(|r| *r)
        .expect("first run report");
        assert_eq!(
            first.worktree_preview.as_ref().unwrap().planned_count,
            2,
            "{first:?}"
        );
        assert!(a.exists() && b.exists());
        (f, [a, b], host, first)
    }

    fn pause_after_plan(
        data: &Path,
        host: &Host,
        trigger: StorageCleanupTrigger,
    ) -> (
        tokio::task::JoinHandle<Result<StorageCleanupReport, String>>,
        Arc<tokio::sync::Notify>,
        Arc<tokio::sync::Notify>,
    ) {
        let reached = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        cleanup_run::AFTER_GATE
            .lock()
            .unwrap()
            .insert(data.to_path_buf(), (reached.clone(), release.clone()));
        let host = host.clone();
        let task = tokio::spawn(async move { cleanup_run_exec(&host, trigger).await });
        (task, reached, release)
    }

    #[tokio::test]
    async fn five_confirms_while_a_pass_runs_join_one_run() {
        let (f, [a, b], host, first) = previewed("wc-join").await;
        let preview = first.worktree_preview.unwrap();
        let held = host
            .forge_state()
            .storage_cleanup()
            .run_lock()
            .lock_owned()
            .await;
        let answers: Vec<_> = (0..5)
            .map(|i| {
                let host = host.clone();
                let frame = confirm(&format!("wc-join-{i}"), &preview.id.0, false);
                tokio::spawn(async move { ws_cmd(&host, frame).await })
            })
            .collect();
        eventually_true("all five confirms reached the run", || {
            cleanup_run::RESPONSES.lock().unwrap().get(&f.data).copied() == Some(5)
        })
        .await;
        drop(held);
        let mut reports = Vec::new();
        for answer in answers {
            reports.push(
                answer
                    .await
                    .unwrap()
                    .storage_cleanup_report
                    .expect("report"),
            );
        }
        for r in &reports {
            assert_eq!(r.counts.removed, 2, "{reports:#?}");
            assert_eq!(r.started_at, reports[0].started_at, "{reports:#?}");
        }
        assert!(!a.exists() && !b.exists());
        host.shutdown().await;
    }

    #[tokio::test]
    async fn background_confirms_answer_at_once_and_progress_ends_with_the_report() {
        let (f, [a, b], host, first) = previewed("wc-bg").await;
        let preview = first.worktree_preview.clone().unwrap();
        let sc = host.forge_state().storage_cleanup();
        let mut feed = sc.watch_run();
        let started_before = sc.runs_started();
        let held = sc.run_lock().lock_owned().await;
        let mut ids = std::collections::HashSet::new();
        for i in 0..5 {
            let asked = std::time::Instant::now();
            let value = tokio::time::timeout(
                Duration::from_secs(10),
                ws_cmd(&host, confirm(&format!("wc-bg-{i}"), &preview.id.0, true)),
            )
            .await
            .expect("answered while pass waits");
            assert!(asked.elapsed() < Duration::from_secs(1));
            let run = value.storage_cleanup_run.expect("accepted run");
            assert_eq!(run.state, StorageCleanupRunState::Running, "{run:?}");
            ids.insert(run.run_id.0.clone());
            assert_eq!(
                value.storage_cleanup_report.map(|r| r.started_at),
                Some(first.started_at.clone())
            );
        }
        assert_eq!(ids.len(), 1, "{ids:?}");
        let id = ids.into_iter().next().unwrap();
        assert_eq!(sc.runs_started(), started_before + 1);
        drop(held);
        let mut states = Vec::new();
        let mut seen = 0;
        'feed: loop {
            for (seq, run) in feed.borrow_and_update().since(seen) {
                seen = seq;
                if run.run_id.0 != id {
                    continue;
                }
                states.push((*run).clone());
                if run.state == StorageCleanupRunState::Finished {
                    break 'feed;
                }
            }
            tokio::time::timeout(Duration::from_secs(60), feed.changed())
                .await
                .expect("the run ends")
                .unwrap();
        }
        let end = states.last().unwrap();
        let report = sc.latest().unwrap();
        assert_eq!(report.counts.removed, 2, "{report:?}");
        assert!(report.worktree_preview.is_none(), "{report:?}");
        assert_eq!(end.counts, report.counts, "{states:#?}");
        assert!(end.error.is_none() && end.finished_at.is_some(), "{end:?}");
        assert_eq!((end.checked, end.total), (2, 2), "{states:#?}");
        assert!(states.iter().all(|s| s.checked <= s.total || s.total == 0));
        assert!(states.windows(2).all(|w| w[0].checked <= w[1].checked));
        assert!(!a.exists() && !b.exists() && passes(&f) == 2 && sc.active_run().is_none());
        host.shutdown().await;
    }

    #[tokio::test]
    async fn a_confirm_after_the_gate_gets_one_more_pass_of_the_same_run() {
        let (f, [a, b], host, first) = previewed("wc-late").await;
        let preview = first.worktree_preview.unwrap();
        let sc = host.forge_state().storage_cleanup();
        let (auto, reached, release) =
            pause_after_plan(&f.data, &host, StorageCleanupTrigger::Automatic);
        wait_notify(&reached, 60, "automatic pass gated").await;
        let active = sc.active_run().expect("active run");
        let value = ws_cmd(&host, confirm("wc-late", &preview.id.0, true)).await;
        assert_eq!(value.storage_cleanup_run.unwrap().run_id.0, active);
        assert!(sc.follow_up_pending());
        release.notify_one();
        let report = auto.await.unwrap().expect("report");
        assert_eq!(report.counts.removed, 2, "{report:?}");
        assert!(
            report.worktree_preview.is_none() && report.trigger == StorageCleanupTrigger::Manual
        );
        assert!(!a.exists() && !b.exists() && passes(&f) == 3);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn matured_worktrees_clean_up_while_newly_added_worktree_waits_in_preview() {
        use cleanup_run::{DAY_MS, HOUR_MS, now_ms, preview_file, read_preview, write_preview};

        let (f, [a, b], host, _first) = previewed("wc-starve").await;
        let mut state = read_preview(&f.data).expect("saved preview");
        let past = now_ms() - DAY_MS - HOUR_MS;
        state.started_at = past;
        state.seen_at = Some(past);
        for entry in state.entries.values_mut() {
            entry.started_at = past;
            entry.seen_at = Some(past);
        }
        write_preview(&f.data, &state).unwrap();

        let c = old_worktree(&f, "wc-starve-c");
        let report = ws_cmd(
            &host,
            json!({"type": "run_storage_cleanup", "reqId": "wc-starve-2", "clientRequestId": "wc-starve-2"}),
        )
        .await
        .storage_cleanup_report
        .expect("second cleanup report");

        assert_eq!(report.counts.removed, 2, "{report:?}");
        assert!(!a.exists() && !b.exists() && c.exists());
        let remaining = report.worktree_preview.as_ref().expect("preview for c");
        assert!(remaining.planned_count == 1 && remaining.seen_at.is_none());
        let c_str = c.to_string_lossy();
        let c_entry = report
            .entries
            .iter()
            .find(|e| e.path.as_ref().map(|p| p.0.as_str()) == Some(&*c_str))
            .expect("entry for c");
        assert_eq!(
            (&c_entry.outcome, c_entry.planned),
            (&StorageCleanupOutcome::Kept, Some(true))
        );

        let after = read_preview(&f.data).expect("preview file");
        assert!(after.entries.len() == 1 && after.entries.contains_key(&*c_str));

        ws_cmd(
            &host,
            json!({"type": "update_settings", "reqId": "wc-starve-off", "clientRequestId": "wc-starve-off", "worktreeCleanup": { "mode": "off" }}),
        )
        .await;
        assert!(!preview_file(&f.data).exists());
        host.shutdown().await;
    }

    #[tokio::test]
    async fn a_run_aborted_before_it_ran_still_ends_and_frees_the_slot() {
        use crate::worktree::storage::WhenActive;

        let f = fixture().await;
        let host = project_host(&f).await;
        let sc = host.forge_state().storage_cleanup();
        cleanup_rules(&host, false);
        let from = host.tracked_tasks();
        let (started, mut done) =
            cleanup_run::accept(&host, StorageCleanupTrigger::Manual, WhenActive::Join(None))
                .expect("a run");
        host.abort_tracked_since(from);
        let outcome = tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if let Some(outcome) = done.borrow_and_update().clone() {
                    return Some(outcome);
                }
                if done.changed().await.is_err() {
                    return done.borrow().clone();
                }
            }
        })
        .await
        .expect("waiter hears the end");
        assert!(!matches!(outcome, Some(Ok(_))) && sc.active_run().is_none());
        let ended = sc.ended_run(&started.run_id.0).expect("ended run");
        assert!(ended.state == StorageCleanupRunState::Finished && ended.error.is_some());
        let next = cleanup_run_exec(&host, StorageCleanupTrigger::Manual)
            .await
            .unwrap();
        assert_eq!(next.trigger, StorageCleanupTrigger::Manual);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn a_thread_that_turns_live_mid_run_keeps_its_worktree() {
        let f = fixture().await;
        let wt = worktree(&f, "r/wc-live").await;
        let tid = ThreadId::from("thr_wc_live");
        let host = worktree_thread_host(&f, &wt, "r/wc-live", &tid).await;
        let _newer = worktree(&f, "r/wc-live-newer").await;
        let _ = host.settings_store().update(|s| {
            let mut rules = WorktreeCleanupRules::from(&s.storage_cleanup);
            rules.worktree_keep_recent = Some(1);
            s.worktree_cleanup = Some(WorktreeCleanup::Custom { rules });
            s.storage_cleanup.worktree_cleanup_preview = false;
        });
        let (run_task, reached, release) = pause_after_plan(
            &host.options().data_dir,
            &host,
            StorageCleanupTrigger::Manual,
        );
        wait_notify(&reached, 60, "pass planned and gated").await;
        set_session_alive(&host, &tid, true);
        release.notify_one();
        let report = run_task.await.unwrap().expect("report");
        let entry = report
            .entries
            .iter()
            .find(|e| e.thread_id.as_ref() == Some(&tid))
            .unwrap();
        assert_eq!(
            (&entry.outcome, entry.reason.0.as_str()),
            (&StorageCleanupOutcome::Kept, "a thread started using it")
        );
        assert!(wt.exists());
        host.shutdown().await;
    }

    #[tokio::test]
    async fn a_tick_during_a_run_is_skipped_and_a_sweep_request_adds_one_pass() {
        let f = fixture().await;
        let _fresh = worktree(&f, "r/wc-tick").await;
        let host = project_host_with(&f, |o| {
            o.storage_cleanup_sweep = Some(Duration::from_millis(40));
        })
        .await;
        let sc = host.forge_state().storage_cleanup();
        let held = sc.run_lock().lock_owned().await;
        cleanup_rules(&host, false);
        eventually_true("scheduled run started", || sc.active_run().is_some()).await;
        let id = sc.active_run().unwrap();
        let started = sc.runs_started();
        // discipline-allow: test-fixed-sleep negative check: ten 40 ms ticks pass and must start nothing; no event marks a skipped tick
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(sc.runs_started() == started && !sc.follow_up_pending());
        sc.request_sweep();
        eventually_true("sweep request reached run", || sc.follow_up_pending()).await;
        drop(held);
        let ended = || {
            cleanup_run::FINISHED
                .lock()
                .unwrap()
                .get(&f.data)
                .and_then(|runs| runs.iter().find(|r| r.run_id.0 == id).cloned())
        };
        eventually_true("the run ended", || ended().is_some()).await;
        let end = ended().unwrap();
        assert_eq!(
            (end.state, end.checked, end.total, end.counts.kept),
            (StorageCleanupRunState::Finished, 2, 2, 1)
        );
        host.shutdown().await;
    }

    pub(in crate::worktree) async fn eventually_true(what: &str, f: impl Fn() -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while !f() {
            assert!(std::time::Instant::now() < deadline, "timed out: {what}");
            // discipline-allow: test-fixed-sleep polls real git worktree side-effect inside bounded deadline
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    pub(in crate::worktree) async fn send_to(host: &Host, tid: &ThreadId, key: &str) {
        host.command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: format!("r-{key}"),
            client_request_id: key.into(),
            thread_id: tid.clone(),
            text: "continue".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
    }

    fn notices(host: &Host, tid: &ThreadId) -> Vec<String> {
        host.store()
            .read_after(tid, 0)
            .unwrap()
            .into_iter()
            .filter_map(|line| match line.event {
                goat2_contracts::LogEvent::UserNotified(n) => Some(n.text),
                _ => None,
            })
            .collect()
    }

    const SPAWN_FAILED: &str = "spawn codex: the working folder cannot be used on this machine: No such file or directory (os error 2)";

    fn open_hold(host: &Host, tid: &ThreadId) -> Option<goat2_contracts::RequestOpened> {
        host.store()
            .fold(tid)
            .unwrap()
            .open_requests
            .into_iter()
            .find(|r| r.kind == goat2_contracts::RequestKind::Resend)
    }

    async fn resend(host: &Host, tid: &ThreadId, key: &str) {
        let hold = open_hold(host, tid).expect("open Retry or drop");
        host.command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: format!("r-{key}"),
            client_request_id: key.into(),
            thread_id: tid.clone(),
            request_id: hold.request_id,
            outcome: goat2_contracts::RequestOutcome::Resend,
            text: None,
            answers: None,
            option_id: None,
        })
        .await
        .unwrap();
    }

    fn runs_started(host: &Host, tid: &ThreadId) -> usize {
        host.store()
            .read_after(tid, 0)
            .unwrap()
            .into_iter()
            .filter(|line| matches!(line.event, goat2_contracts::LogEvent::RunStarted(_)))
            .count()
    }

    fn started_in(fake: &FakeEngine, tid: &ThreadId, wt: &Path) -> bool {
        fake.start_cwds()
            .iter()
            .any(|(t, cwd, _)| t == tid && Path::new(cwd) == wt)
    }

    async fn setup_held_resend(
        f: &Fixture,
        wt: &Path,
        branch: &str,
        tid: &ThreadId,
    ) -> (Host, Arc<FakeEngine>) {
        let fake = Arc::new(FakeEngine::new(FakeScript {
            fail_start: Some(SPAWN_FAILED.into()),
            ..FakeScript::default()
        }));
        let host =
            worktree_thread_host_with_engine(f, wt, branch, tid, Value::Null, fake.clone()).await;
        send_to(&host, tid, "queued").await;
        eventually_true("Retry or drop opens", || open_hold(&host, tid).is_some()).await;
        (host, fake)
    }

    #[tokio::test]
    async fn a_resend_restores_a_removed_worktree_from_its_branch_and_runs_there() {
        let f = fixture().await;
        let branch = "r/start-branch";
        let wt = worktree(&f, branch).await;
        commit_file(&wt, "kept.txt", "committed\n", "work");
        let tid = ThreadId::from("thr_start_branch");
        let (host, fake) = setup_held_resend(&f, &wt, branch, &tid).await;
        assert_eq!(
            open_hold(&host, &tid).unwrap().context,
            Some(format!("engine start failed: {SPAWN_FAILED}"))
        );
        rm_wt(&f.root, &wt, true);
        assert!(!wt.exists());
        fake.set_script(FakeScript::default());

        resend(&host, &tid, "resend-after-sweep").await;
        eventually_true("engine starts in restored worktree", || {
            started_in(&fake, &tid, &wt)
        })
        .await;
        assert_eq!(sh(&wt, &["branch", "--show-current"]), branch);
        assert_eq!(rd_str(&wt.join("kept.txt")), "committed\n");
        #[cfg(unix)]
        assert!(
            managed_record::load(&f.data)
                .unwrap()
                .iter()
                .any(|r| managed_record::owns(r, &wt))
        );
        assert_eq!(
            notices(&host, &tid),
            vec![format!(
                "Recreated the worktree from branch {branch}. Changes that were never committed are not in it."
            )]
        );
        assert!(open_hold(&host, &tid).is_none());
        host.shutdown().await;
    }

    #[tokio::test]
    async fn a_resend_restores_from_the_base_when_the_branch_is_gone_and_says_so() {
        let f = fixture().await;
        let branch = "r/start-base";
        let wt = worktree(&f, branch).await;
        let tid = ThreadId::from("thr_start_base");
        let (host, fake) = setup_held_resend(&f, &wt, branch, &tid).await;
        rm_wt(&f.root, &wt, true);
        sh(&f.root, &["branch", "-D", branch]);
        fake.set_script(FakeScript::default());

        resend(&host, &tid, "resend-branch-gone").await;
        eventually_true("engine starts in base-restored worktree", || {
            started_in(&fake, &tid, &wt)
        })
        .await;
        assert_eq!(sh(&wt, &["branch", "--show-current"]), branch);
        assert_eq!(
            notices(&host, &tid),
            vec![format!(
                "Branch {branch} no longer existed, so GOAT started it again from the project's base. Its earlier commits and changes are not in this worktree."
            )]
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn an_unmanaged_missing_worktree_keeps_retry_or_drop_and_says_why() {
        let f = fixture().await;
        let outside = f.root.parent().unwrap().join("elsewhere/wt");
        add_worktree(&f.root, "r/outside", &outside);
        let tid = ThreadId::from("thr_start_unmanaged");
        let (host, fake) = setup_held_resend(&f, &outside, "r/outside", &tid).await;
        rm_wt(&f.root, &outside, true);
        fake.set_script(FakeScript::default());
        let starts = fake.start_cwds().len();

        resend(&host, &tid, "resend-unmanaged").await;
        eventually_true("second Retry or drop opens", || {
            runs_started(&host, &tid) == 2 && open_hold(&host, &tid).is_some()
        })
        .await;
        let hold = open_hold(&host, &tid).unwrap();
        assert_eq!(hold.summary, "The engine could not start. Retry or drop?");
        let context = hold.context.unwrap_or_default();
        assert!(
            context.starts_with("GOAT could not restore the missing worktree: GOAT only restores worktrees in its worktrees folder")
                && context.contains(&outside.display().to_string()),
            "{context}"
        );
        let reason = host
            .store()
            .read_after(&tid, 0)
            .unwrap()
            .into_iter()
            .filter_map(|line| match line.event {
                goat2_contracts::LogEvent::RunFinished(done) => done.reason,
                _ => None,
            })
            .next_back()
            .unwrap();
        assert!(
            reason.starts_with(
                "the engine was not started; the missing worktree could not be restored: GOAT only restores worktrees"
            ),
            "{reason}"
        );
        assert!(!outside.exists() && fake.start_cwds().len() == starts);
        // discipline-allow: test-fixed-sleep negative assertion window confirming no spurious run starts
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(runs_started(&host, &tid), 2);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn a_failed_restore_never_runs_the_next_turn_in_the_old_session() {
        let f = fixture().await;
        let outside = f.root.parent().unwrap().join("elsewhere/warm");
        add_worktree(&f.root, "r/warm", &outside);
        let tid = ThreadId::from("thr_warm_session");
        let fake = Arc::new(FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        }));
        let host = worktree_thread_host_with_engine(
            &f,
            &outside,
            "r/warm",
            &tid,
            Value::Null,
            fake.clone(),
        )
        .await;
        send_to(&host, &tid, "first").await;
        eventually_true("first turn runs", || {
            host.store().fold(&tid).unwrap().active_run_id.is_some()
        })
        .await;
        send_to(&host, &tid, "second").await;
        rm_wt(&f.root, &outside, true);
        let starts = fake.start_cwds().len();
        assert!(fake.finish_turn(&tid, "done"));

        eventually_true("Retry or drop opens for follow-up", || {
            open_hold(&host, &tid).is_some()
        })
        .await;
        let context = open_hold(&host, &tid).unwrap().context.unwrap_or_default();
        assert!(context.starts_with("GOAT could not restore the missing worktree:"));
        assert_eq!(runs_started(&host, &tid), 2);
        assert!(host.store().fold(&tid).unwrap().active_run_id.is_none());
        assert_eq!(fake.start_cwds().len(), starts);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn the_start_restore_refuses_unmanaged_symlinked_occupied_and_baseless_worktrees() {
        async fn check_refused(f: &Fixture, wt: &Path, branch: &str, tid: &str, needle: &str) {
            let tid = ThreadId::from(tid);
            let host = worktree_thread_host(f, wt, branch, &tid).await;
            let err = restore_missing_for_start(&host, &tid).await.unwrap_err();
            assert!(err.message.contains(needle), "{err:?}");
            host.shutdown().await;
        }

        let f = fixture().await;
        let outside = f.root.parent().unwrap().join("elsewhere/wt");
        check_refused(
            &f,
            &outside,
            "r/x",
            "thr_refuse_unmanaged",
            "only restores worktrees in its worktrees folder",
        )
        .await;
        assert!(!outside.exists());

        #[cfg(unix)]
        {
            let f = fixture().await;
            let parent = f.data.join("worktrees/project");
            mkdir(&parent);
            let target = f.root.parent().unwrap().join("link-target");
            let link = parent.join("linked");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            check_refused(&f, &link, "r/x", "thr_refuse_symlink", "symbolic link").await;
            assert!(!target.exists());
        }

        let f = fixture().await;
        let occupied = f.data.join("worktrees/project/occupied");
        mkdir(&occupied);
        wr(&occupied.join("notes.txt"), "mine\n");
        check_refused(
            &f,
            &occupied,
            "r/x",
            "thr_refuse_occupied",
            "A folder with other files",
        )
        .await;
        assert_eq!(rd_str(&occupied.join("notes.txt")), "mine\n");
        assert!(!occupied.join(".git").exists());

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("empty");
        mkdir(&root);
        sh(&root, &["init", "-q", "-b", "main"]);
        let f = Fixture {
            data: dir.path().join("data"),
            root,
            git: Git::default(),
            _dir: dir,
        };
        let wt = f.data.join("worktrees/empty/gone");
        check_refused(
            &f,
            &wt,
            "r/gone",
            "thr_refuse_baseless",
            "no commit to start it from",
        )
        .await;
        assert!(!wt.join(".git").exists());
    }

    fn only_on_merge() -> WorktreeCleanupRules {
        let mut r = WorktreeCleanupRules::from(&StorageCleanupSettings::default());
        r.worktree_after_days = None;
        r.worktree_settled_after_days = None;
        r.worktree_keep_recent = None;
        r.worktree_on_delete = false;
        r.worktree_on_archive = false;
        r.worktree_unchanged = false;
        r.worktree_on_merge = true;
        r.worktree_snapshot_changes = false;
        r.worktree_keep_when = WorktreeKeepWhen::UncommittedChanges;
        r
    }

    fn linked_pr(
        number: u32,
        repo: &str,
        head: &str,
        merged: bool,
    ) -> goat2_contracts::PullRequestSummary {
        let merged_at = (chrono::Utc::now() + chrono::Duration::minutes(1)).to_rfc3339();
        let mut pr = json!({
            "host": "github.com", "repository": repo, "number": number,
            "url": format!("https://github.com/{repo}/pull/{number}"),
            "state": if merged { "merged" } else { "open" },
            "title": "t", "headBranch": head, "baseBranch": "main", "isDraft": false,
            "updatedAt": null, "syncedAt": "2026-12-09T00:00:00Z"
        });
        if merged {
            pr["mergedAt"] = json!(merged_at);
        }
        serde_json::from_value(pr).unwrap()
    }

    fn decision_for<'a>(decisions: &'a [Decision], wt: &Path) -> &'a Decision {
        decisions
            .iter()
            .find(|d| real_path(&d.facts.entry.path) == real_path(wt))
            .unwrap_or_else(|| panic!("{} not planned: {decisions:?}", wt.display()))
    }

    fn entry_for<'a>(report: &'a StorageCleanupReport, wt: &Path) -> &'a StorageCleanupReportEntry {
        report
            .entries
            .iter()
            .find(|e| {
                e.path
                    .as_ref()
                    .is_some_and(|p| Path::new(&p.0).file_name() == wt.file_name())
            })
            .unwrap_or_else(|| panic!("{} not in the report: {report:?}", wt.display()))
    }

    #[tokio::test]
    async fn worktree_on_merge_reaches_a_clean_idle_worktree_of_the_merged_branch() {
        let f = fixture().await;
        let wt = worktree(&f, "r/merged").await;
        let tid = ThreadId::from("thr_merged");
        let host = worktree_thread_host(&f, &wt, "r/merged", &tid).await;
        let rules = only_on_merge();
        let now = chrono::Utc::now().timestamp_millis();

        assert_eq!(plan_decision(&host, &rules, now, &wt).await.remove, None);

        let forge = host.forge();
        forge.link_thread_pr(
            tid.clone(),
            wt.clone(),
            linked_pr(5, "acme/repo", "r/other", true),
        );
        forge.link_thread_pr(
            tid.clone(),
            f.root.clone(),
            linked_pr(6, "acme/other", "r/merged", true),
        );
        assert_eq!(plan_decision(&host, &rules, now, &wt).await.remove, None);

        forge.link_thread_pr(
            tid.clone(),
            wt.clone(),
            linked_pr(7, "acme/repo", "r/merged", true),
        );
        assert_eq!(
            plan_decision(&host, &rules, now, &wt)
                .await
                .remove
                .as_deref(),
            Some("pull request #7 was merged")
        );

        wr(&wt.join("wip.txt"), "unsaved\n");
        let d = plan_decision(&host, &rules, now, &wt).await;
        assert!(
            d.remove.is_none() && d.keep.starts_with("has uncommitted changes"),
            "{d:?}"
        );
        fs::remove_file(wt.join("wip.txt")).unwrap();

        set_session_alive(&host, &tid, true);
        let d = plan_decision(&host, &rules, now, &wt).await;
        assert_eq!(
            (d.remove.as_deref(), d.keep.as_str()),
            (None, "thread is running or has pending work")
        );
        set_session_alive(&host, &tid, false);

        let late = goat2_host_testkit::git()
            .args([
                "-c",
                "user.name=T",
                "-c",
                "user.email=t@goat.invalid",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "after the merge",
            ])
            .env("GIT_COMMITTER_DATE", "2099-01-01T00:00:00Z")
            .current_dir(&wt)
            .output()
            .unwrap();
        assert!(late.status.success(), "{late:?}");
        let d = plan_decision(&host, &rules, now, &wt).await;
        assert_eq!(
            (d.remove.as_deref(), d.keep.as_str()),
            (None, "has commits after pull request #7 merged")
        );
        sh(&wt, &["reset", "-q", "--hard", "HEAD~1"]);
        assert!(
            plan_decision(&host, &rules, now, &wt)
                .await
                .remove
                .is_some()
        );

        forge.link_thread_pr(
            tid.clone(),
            wt.clone(),
            linked_pr(8, "acme/repo", "r/merged", false),
        );
        assert_eq!(plan_decision(&host, &rules, now, &wt).await.remove, None);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn a_worktree_another_goat_home_records_is_kept() {
        let f = fixture().await;
        let wt = worktree(&f, "r/other-home").await;
        let host = project_host(&f).await;
        let rules = delete_rules();
        let later = two_hours_later();
        assert!(
            plan_decision(&host, &rules, later, &wt)
                .await
                .remove
                .is_some()
        );

        let dev = f.data.parent().unwrap().join(".goat2-dev/worktrees");
        mkdir(&dev);
        wr(
            &dev.join("managed.json"),
            json!({"version": 1, "records": [{"worktreePath": wt, "mainCheckout": f.root, "threadId": "thr_dev", "createdAt": 1}]}).to_string(),
        );
        let d = plan_decision(&host, &rules, later, &wt).await;
        assert_eq!(
            (d.remove.as_deref(), d.keep.as_str()),
            (None, "another GOAT app on this machine uses this worktree")
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn the_folder_of_a_restorable_thread_keeps_its_local_files() {
        let f = fixture().await;
        commit_file(&f.root, ".gitignore", ".env\n", "ignore");
        let env = worktree(&f, "r/env").await;
        wr(&env.join(".env"), "A=1");
        let clean = worktree(&f, "r/clean").await;
        let host = project_host(&f).await;
        let rules = delete_rules();
        let now = chrono::Utc::now();
        let later = now.timestamp_millis() + 2 * 60 * 60 * 1000;
        let receipts = f.data.join("thread-delete-receipts.json");
        let write = |restored_at: Option<&str>, days: i64| {
            let of = |id: &str, folder: &Path| {
                json!({
                    "receiptId": id, "threadId": id, "worktreePath": folder,
                    "deletedAt": now.to_rfc3339(), "snapshotDir": "x", "restoredAt": restored_at,
                    "expiresAt": (now + chrono::Duration::days(days)).to_rfc3339(),
                })
            };
            wr(
                &receipts,
                json!({"version": 1, "receipts": [of("a", &env), of("b", &clean)]}).to_string(),
            );
        };

        write(None, 7);
        let held = plan(&host, &rules, later).await.unwrap();
        let kept = decision_for(&held, &env);
        assert_eq!(
            (kept.remove.as_deref(), kept.keep.as_str()),
            (
                None,
                "its deleted thread can still be restored and it has local files git ignores"
            )
        );
        assert!(decision_for(&held, &clean).remove.is_some());

        for (restored, days) in [(Some("2026-01-01T00:00:00Z"), 7), (None, -1)] {
            write(restored, days);
            assert!(
                plan_decision(&host, &rules, later, &env)
                    .await
                    .remove
                    .is_some()
            );
        }

        wr(&receipts, "not json");
        assert_eq!(plan_decision(&host, &rules, later, &env).await.remove, None);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn a_removed_worktree_reports_its_measured_bytes() {
        let f = fixture().await;
        let wt = old_worktree(&f, "sized");
        let host = project_host(&f).await;
        cleanup_rules(&host, false);
        let report = cleanup_run_exec(&host, StorageCleanupTrigger::Manual)
            .await
            .unwrap();
        let entry = report
            .entries
            .iter()
            .find(|e| e.outcome == StorageCleanupOutcome::Removed)
            .expect("removed entry");
        let bytes = entry.bytes.expect("measured bytes");
        assert!(bytes > 0 && entry.files.is_some_and(|n| n > 0) && report.bytes_freed == bytes);
        assert!(!wt.exists());
        host.shutdown().await;
    }

    #[tokio::test]
    async fn scheduled_cleanup_snapshots_removes_restores_and_expires_managed_bare_repo_worktree() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        mkdir(&data);
        let upstream = dir.path().join("upstream-work");
        mkdir(&upstream);
        sh(&upstream, &["init", "-q", "-b", "release"]);
        commit_file(&upstream, "README.md", "release-base\n", "init release");

        let url =
            goat2_contracts::HttpsRepoUrl::parse("https://github.com/sched-org/sched-repo.git")
                .unwrap();
        let bare = goat2_host_worktree::managed_repo::managed_repo_path(&data, &url).unwrap();
        mkdir(bare.parent().unwrap());
        let (up_s, bare_s) = (upstream.to_string_lossy(), bare.to_string_lossy());
        sh(dir.path(), &["clone", "--bare", &up_s, &bare_s]);
        for args in [
            vec!["config", "goat2.managedCanonicalUrl", url.as_str()],
            vec![
                "config",
                "remote.origin.fetch",
                "+refs/heads/*:refs/remotes/origin/*",
            ],
            vec!["fetch", "-q", "origin"],
            vec!["remote", "set-url", "origin", url.as_str()],
            vec![
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/release",
            ],
        ] {
            sh(&bare, &args);
        }
        assert!(goat2_host_worktree::managed_repo::is_verified_managed_bare_repo(&data, &bare));

        let wt_dir = data.join("worktrees/sched-repo");
        mkdir(&wt_dir);
        let wt = wt_dir.join("feat-sched");
        sh(
            &bare,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "feat-sched",
                &wt.to_string_lossy(),
                "origin/release",
            ],
        );
        let wt = real_path(&wt);
        wr(&wt.join("wip.txt"), "unsaved-managed-work\n");

        let tid = ThreadId::new("thr_managed_sched_cleanup");
        age_worktree(&wt);
        managed_record::insert(&data, &wt, &bare, tid.as_str()).unwrap();
        assert!(
            managed_record::load(&data)
                .unwrap()
                .iter()
                .any(|r| managed_record::owns(r, &wt))
        );

        let (store, _) = LaneAStore::open(&data).unwrap();
        let mut ws = worktree_ws(&bare, &wt, "feat-sched", Some("origin/release"));
        ws.preparation = Some(WorktreePreparation::Ready);
        store
            .create(&tid, thread_created("managed-sched", &wt, Some(ws), None))
            .unwrap();
        let host = open_started_host(
            &data,
            dir.path(),
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            |_| {},
        )
        .await;
        ws_cmd(
            &host,
            json!({"type": "archive_thread", "reqId": "arch-managed-1", "clientRequestId": "arch-managed-1", "threadId": tid.as_str(), "archived": true}),
        )
        .await;
        let _ = host.settings_store().update(|s| {
            let mut rules = WorktreeCleanupRules::from(&s.storage_cleanup);
            rules.worktree_on_archive = true;
            rules.worktree_snapshot_changes = true;
            rules.worktree_keep_when = WorktreeKeepWhen::UncommittedChanges;
            s.worktree_cleanup = Some(WorktreeCleanup::Custom { rules });
            s.storage_cleanup.worktree_cleanup_preview = false;
            s.storage_cleanup.worktree_snapshot_days = Some(30);
        });

        let report = cleanup_run_exec(&host, StorageCleanupTrigger::Manual)
            .await
            .unwrap();
        assert_eq!(
            entry_for(&report, &wt).outcome,
            StorageCleanupOutcome::Removed
        );
        assert!(!wt.exists());
        let snaps = host.forge_state().worktree_snapshots();
        let snap = snaps
            .latest_for_thread(&Git::default(), tid.as_str())
            .await
            .expect("snap");

        restore_ws(&host, &tid, WorkspaceRestoreMode::Restore).await;
        assert!(wt.exists() && rd_str(&wt.join("wip.txt")) == "unsaved-managed-work\n");

        let ledger_path = data.join("worktree-snapshots.json");
        let mut ledger: Value = serde_json::from_str(&rd_str(&ledger_path)).unwrap();
        let old_ts = snap.created_at - 2 * 24 * 3_600_000;
        for row in ledger["snapshots"].as_array_mut().unwrap() {
            row["createdAt"] = json!(old_ts);
        }
        wr(&ledger_path, serde_json::to_vec_pretty(&ledger).unwrap());
        let _ = host.settings_store().update(|s| {
            s.worktree_cleanup = Some(WorktreeCleanup::Off);
            s.storage_cleanup.worktree_snapshot_days = Some(1);
        });
        let _ = cleanup_run_exec(&host, StorageCleanupTrigger::Manual)
            .await
            .unwrap();
        assert!(
            snaps
                .latest_for_thread(&Git::default(), tid.as_str())
                .await
                .is_none()
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn an_open_terminal_keeps_its_worktree_in_the_plan_and_before_the_move() {
        let f = fixture().await;
        let wt = old_worktree(&f, "term-open");
        let core = FakeCore::start(vec![]).await;
        let (data, socket) = (f.data.clone(), core.socket.clone());
        let host = project_host_with(&f, move |opts| {
            opts.terminal_config = Some(terminal_cfg(&data, socket));
        })
        .await;
        cleanup_rules(&host, false);
        let terminals = host.files_state().terminals().clone();
        let now = chrono::Utc::now().timestamp_millis();
        let rules = cleanup_run::rules(&host.settings_store().get()).unwrap();
        assert!(
            plan_decision(&host, &rules, now, &wt)
                .await
                .remove
                .is_some()
        );

        let open = open_term(&terminals, "thr_shell", &wt).await;
        let d = plan_decision(&host, &rules, now, &wt).await;
        assert_eq!(
            (d.remove.as_deref(), d.keep.as_str()),
            (None, "open terminal")
        );
        terminals.close(&open.address).await.unwrap();

        let (task, reached, release) =
            pause_after_plan(&f.data, &host, StorageCleanupTrigger::Manual);
        wait_notify(&reached, 60, "pass planned").await;
        let late = open_term(&terminals, "thr_shell", &wt.join("sub")).await;
        release.notify_one();
        let report = task.await.unwrap().unwrap();
        let e = entry_for(&report, &wt);
        assert_eq!(
            (&e.outcome, e.reason.0.as_str()),
            (&StorageCleanupOutcome::Kept, "open terminal")
        );
        assert!(wt.exists());

        terminals.close(&late.address).await.unwrap();
        age_worktree(&wt);
        let report = cleanup_run_exec(&host, StorageCleanupTrigger::Manual)
            .await
            .unwrap();
        assert_eq!(
            entry_for(&report, &wt).outcome,
            StorageCleanupOutcome::Removed
        );
        assert!(!wt.exists());
        host.shutdown().await;
    }

    #[tokio::test]
    async fn an_open_pull_request_linked_after_the_plan_keeps_a_merged_worktree() {
        let f = fixture().await;
        let wt = worktree(&f, "r/merged-late").await;
        let tid = ThreadId::from("thr_merged_late");
        let host = worktree_thread_host(&f, &wt, "r/merged-late", &tid).await;
        let _ = host.settings_store().update(|s| {
            s.worktree_cleanup = Some(WorktreeCleanup::Custom {
                rules: only_on_merge(),
            });
            s.storage_cleanup.worktree_cleanup_preview = false;
        });
        let forge = host.forge();
        forge.link_thread_pr(
            tid.clone(),
            wt.clone(),
            linked_pr(7, "acme/repo", "r/merged-late", true),
        );

        let (task, reached, release) =
            pause_after_plan(&f.data, &host, StorageCleanupTrigger::Manual);
        wait_notify(&reached, 60, "pass planned").await;
        forge.link_thread_pr(
            tid.clone(),
            wt.clone(),
            linked_pr(8, "acme/repo", "r/merged-late", false),
        );
        release.notify_one();
        let report = task.await.unwrap().unwrap();
        let e = entry_for(&report, &wt);
        assert_eq!(
            (&e.outcome, e.reason.0.as_str()),
            (
                &StorageCleanupOutcome::Kept,
                "pull request changed since check"
            )
        );
        assert!(wt.exists());
        host.shutdown().await;
    }
}

mod worktree_safety_tests {
    use super::*;
    use crate::projects::{ProjectPatch, Projects, ProjectsOptions};
    use crate::worktree::directory::{scratch_dir, scratch_root};
    use crate::worktree::prepare::{prepare, prepare_with_approval};
    use crate::worktree::remove_host::{RemoveRequest, host_remove_worktree};
    use crate::worktree::setup_script::{
        APPROVED_SETUP_SCRIPTS_FILE, ApprovedScriptDigests, SetupScriptApproval,
        approve_project_setup_script, resolve_setup_script, seed_existing_project_approvals_once,
    };
    use goat2_contracts::PreparationFailureReason;

    struct SafetyEnv {
        dir: tempfile::TempDir,
        home: PathBuf,
        data: PathBuf,
    }

    impl SafetyEnv {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let (home, data) = (dir.path().join("home"), dir.path().join("data"));
            mkdir(&home);
            mkdir(&data);
            Self { dir, home, data }
        }

        fn path(&self, rel: &str) -> PathBuf {
            self.dir.path().join(rel)
        }

        fn repo(&self, name: &str) -> PathBuf {
            repo(self.dir.path(), name)
        }

        fn marker_script(&self, root: &Path, name: &str, file: &str, text: &str) -> PathBuf {
            let m = self.path(file);
            commit_goat_script(root, name, &format!("echo {text} > '{}'", m.display()));
            m
        }

        fn req(&self, root: &Path, title: &str, branch: &str) -> PrepareRequest {
            let mut r = prepare_req(root, &self.data, branch);
            r.project_title = title.into();
            r.home = Some(self.home.clone());
            r.shell = PathBuf::from("/bin/sh");
            r
        }

        async fn strict_ok(&self, root: &Path, title: &str, branch: &str) {
            strict_prepare(&self.req(root, title, branch))
                .await
                .unwrap();
        }

        async fn strict_err(&self, root: &Path, title: &str, branch: &str) -> PreparationFailure {
            strict_prepare(&self.req(root, title, branch))
                .await
                .unwrap_err()
        }

        async fn host(&self, root: &Path) -> Host {
            let (store, _) = LaneAStore::open(&self.data).unwrap();
            open_started_host(
                &self.data,
                root,
                Arc::new(store),
                Arc::new(FakeEngine::new(FakeScript::default())),
                |_| {},
            )
            .await
        }
    }

    async fn strict_prepare(req: &PrepareRequest) -> Result<Prepared, PreparationFailure> {
        prepare_with_approval(
            &Git::default(),
            req,
            &SetupScriptApproval::StrictFromDataDir,
            &|_| Ok(()),
        )
        .await
    }

    fn project_script(id: &str, name: &str, command: &str, on_create: bool) -> ProjectScript {
        serde_json::from_value(json!({
            "id": id, "name": name, "command": command,
            "icon": "play", "runOnWorktreeCreate": on_create, "async": false
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn unapproved_setup_script_is_rejected_fail_closed_under_strict_explicit_and_initialized_store()
     {
        let env = SafetyEnv::new();
        let root = env.repo("project");
        let sentinel = env.path("must-not-exist");
        commit_goat_script(&root, "Setup", &format!("touch '{}'", sentinel.display()));
        let mk_req = |branch: &str| env.req(&root, "project", branch);

        assert!(!env.data.join(APPROVED_SETUP_SCRIPTS_FILE).exists());
        let default_refusal = prepare(&Git::default(), &mk_req("gate-default-missing"))
            .await
            .unwrap_err();
        assert_eq!(
            default_refusal.reason,
            PreparationFailureReason::SetupScript
        );
        assert!(default_refusal.setup_script_approval.is_some() && !sentinel.exists());

        let default_err = env
            .strict_err(&root, "project", "gate-default-strict")
            .await;
        assert_eq!(default_err.reason, PreparationFailureReason::SetupScript);
        assert!(default_err.can_retry && !sentinel.exists());
        let d = default_err.setup_script_approval.as_ref().unwrap();
        assert_eq!(
            (d.name.as_str(), d.command.as_str(), d.digest.len()),
            ("Setup", "***", 64)
        );
        assert!(default_err.error.contains("Setup") && default_err.error.contains("sha256:"));

        let mut retry = mk_req("gate-default-strict");
        retry.resume = default_err.created.as_deref().cloned();
        assert!(retry.resume.is_some());
        retry.extras.skip_setup = true;
        strict_prepare(&retry).await.unwrap();
        assert!(!sentinel.exists());

        retry.extras.skip_setup = false;
        assert_eq!(
            strict_prepare(&retry).await.unwrap_err().reason,
            PreparationFailureReason::SetupScript
        );
        assert!(!sentinel.exists());

        sh(
            Path::new(&retry.resume.as_ref().unwrap().path),
            &["checkout", "-qb", "replacement-branch"],
        );
        retry.extras.skip_setup = true;
        assert!(
            strict_prepare(&retry)
                .await
                .unwrap_err()
                .error
                .contains("recorded branch")
        );
        assert!(!sentinel.exists());

        for (branch, approval) in [
            ("gate-strict", SetupScriptApproval::StrictFromDataDir),
            (
                "gate-explicit",
                SetupScriptApproval::Explicit(ApprovedScriptDigests::new()),
            ),
        ] {
            let err =
                prepare_with_approval(&Git::default(), &mk_req(branch), &approval, &|_| Ok(()))
                    .await
                    .unwrap_err();
            assert_eq!(err.reason, PreparationFailureReason::SetupScript);
            assert!(err.can_retry && !sentinel.exists());
            if matches!(approval, SetupScriptApproval::StrictFromDataDir) {
                assert!(err.error.contains("Setup") && err.error.contains("sha256:"));
            }
        }

        ApprovedScriptDigests::new()
            .save_to_data_dir(&env.data)
            .unwrap();
        let init_default = prepare(&Git::default(), &mk_req("gate-initialized"))
            .await
            .unwrap_err();
        assert!(init_default.setup_script_approval.is_some() && !sentinel.exists());
        let init_err = env
            .strict_err(&root, "project", "gate-initialized-strict")
            .await;
        assert!(
            init_err.reason == PreparationFailureReason::SetupScript
                && init_err.can_retry
                && init_err.error.contains("Setup")
                && init_err.error.contains("sha256:")
                && !sentinel.exists()
        );

        let (secret, pg_secret) = ("sk-abcdefghijklmnop", "synthetic-db-value-4821");
        commit_goat_script(
            &root,
            "Setup",
            &format!("echo {secret}\nPGPASSWORD={pg_secret} psql\necho after"),
        );
        let secret_err = env.strict_err(&root, "project", "gate-secret").await;
        let serialized = jstr(&goat2_contracts::TurnItemBody::WorkspacePreparation {
            error: secret_err.error,
            can_retry: secret_err.can_retry,
            log: secret_err.log,
            reason: Some(secret_err.reason),
            setup_script_approval: secret_err.setup_script_approval.map(|d| *d),
        });
        assert!(
            !serialized.contains(secret)
                && !serialized.contains(pg_secret)
                && serialized.contains("***")
        );

        let (store, _) = LaneAStore::open(&env.data).unwrap();
        let tid = ThreadId::new("preview-test");
        store
            .create(&tid, thread_created("preview test", &root, None, None))
            .unwrap();
        let emit_payloads = |failure: PreparationFailure| {
            let events = crate::worktree::wiring::prepared_events(&tid, None, Err(failure));
            let emitted = store.append(&tid, events).unwrap();
            let stored = store.read_after(&tid, 0).unwrap();
            [jstr(&emitted.lines), jstr(&stored)]
        };

        let command = "node scripts/setup-worktree.ts";
        for (idx, (name, expected, canary)) in [
            ("Setup Worktree", "Setup Worktree", None),
            (
                "Setup password=synthetic-name-5829",
                "***",
                Some("synthetic-name-5829"),
            ),
            (
                "REDIS_AUTH=synthetic-redis-name-5829",
                "***",
                Some("synthetic-redis-name-5829"),
            ),
            (
                "Setup glpat-abcdefghijklmnopqrst",
                "***",
                Some("glpat-abcdefghijklmnopqrst"),
            ),
            (
                "CREDENTIALS=synthetic-credential-5829",
                "***",
                Some("synthetic-credential-5829"),
            ),
            (
                "SESSION=synthetic-session-5829",
                "***",
                Some("synthetic-session-5829"),
            ),
        ]
        .iter()
        .enumerate()
        {
            commit_goat_script(&root, name, command);
            let failure = env
                .strict_err(&root, "project", &format!("gate-name-{idx}"))
                .await;
            let d = failure.setup_script_approval.as_ref().unwrap();
            assert_eq!((d.name.as_str(), d.command.as_str()), (*expected, "***"));
            let [payload, _] = emit_payloads(failure);
            if let Some(c) = canary {
                assert!(!payload.contains(c), "name case {idx} leaked");
            } else {
                assert!(payload.contains(name));
            }
            assert!(!payload.contains(command));
        }

        for (idx, (cmd, canary)) in [
            (
                "REDISCLI_AUTH=synthetic-redis-5829 redis-cli ping",
                "synthetic-redis-5829",
            ),
            (
                "MYSQL_PWD=synthetic-mysql-5829 mysql",
                "synthetic-mysql-5829",
            ),
            ("redis-cli -a synthetic-cli-5829 ping", "synthetic-cli-5829"),
            (
                "PGPASS\\\nWORD=synthetic-split-5829 psql",
                "synthetic-split-5829",
            ),
        ]
        .iter()
        .enumerate()
        {
            commit_goat_script(&root, "Setup", cmd);
            let failure = env
                .strict_err(&root, "project", &format!("gate-redaction-{idx}"))
                .await;
            assert_eq!(
                failure.setup_script_approval.as_ref().unwrap().command,
                "***"
            );
            for payload in emit_payloads(failure) {
                assert!(
                    !payload.contains(canary) && !payload.contains(cmd) && payload.contains("***")
                );
            }
        }

        let canary = "synthetic-path-value-5829";
        let path_cmd = format!("sh ../{canary}/setup.sh");
        commit_goat_script(&root, "Setup", &path_cmd);
        let failure = env
            .strict_err(&root, "project", "gate-redaction-path")
            .await;
        let needle = "check the setup script, its referenced files";
        assert!(
            failure.reason == PreparationFailureReason::SetupScript
                && !failure.can_retry
                && failure.setup_script_approval.is_none()
                && failure.error.contains(needle)
                && !failure.error.contains(canary)
        );
        let log = failure.log.as_deref().unwrap();
        assert!(log.contains(needle) && !log.contains(canary));
        for payload in emit_payloads(failure) {
            assert!(
                !payload.contains(canary)
                    && !payload.contains(&path_cmd)
                    && payload.contains(needle)
            );
        }
    }

    #[tokio::test]
    async fn host_remove_worktree_cleans_up_cache_and_legacy_scratch_dirs() {
        let env = SafetyEnv::new();
        let root = env.repo("project");
        let git = Git::default();
        let (_, sink) = collect();
        let mut inp = input(&root, &env.data, "remove/scratch-cleanup");
        inp.home = Some(env.home.clone());
        let created = create_worktree(&git, &inp, &sink).await.unwrap();
        release_worktree(&git, &root, &created).await;

        let cache_scratch = created.scratch.clone().unwrap();
        assert!(cache_scratch.is_dir());
        wr(&cache_scratch.join("cache-artifact.txt"), "cached\n");

        let legacy_scratch = scratch_dir(&scratch_root(&env.data.join("worktrees")), &created.path);
        assert_ne!(cache_scratch, legacy_scratch);
        mkdir(&legacy_scratch);
        wr(&legacy_scratch.join("legacy-artifact.txt"), "legacy\n");

        let (store, _) = LaneAStore::open(&env.data).unwrap();
        let home = env.home.clone();
        let host = open_started_host(
            &env.data,
            &root,
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            move |opts| opts.skills_home_dir = Some(home),
        )
        .await;
        host.forge_state()
            .projects()
            .as_ref()
            .unwrap()
            .create(ProjectCreate {
                project_id: ProjectId::from("p-scratch"),
                title: ProjectText::parse("project").unwrap(),
                workspace_root: root.display().to_string(),
                create_workspace_root_if_missing: false,
                scripts: None,
                key: None,
            })
            .unwrap();

        let removed = host_remove_worktree(
            &host,
            &RemoveRequest {
                path: Some(created.path.clone()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert!(
            removed.removed
                && !created.path.exists()
                && !cache_scratch.exists()
                && !legacy_scratch.exists()
        );
        host.shutdown().await;
    }

    #[test]
    fn verify_restore_setup_script_handles_distinct_project_root_and_worktree_path_fail_closed() {
        let strict_child = std::env::var_os("GOAT2_TEST_RESTORE_STRICT_CHILD").is_some();
        if !strict_child {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .arg("verify_restore_setup_script_handles_distinct_project_root_and_worktree_path_fail_closed")
                .env("GOAT2_TEST_RESTORE_STRICT_CHILD", "1")
                .env("GOAT2_ENFORCE_SETUP_SCRIPT_DIGEST", "1")
                .status()
                .unwrap();
            assert!(status.success());
        }
        let env = SafetyEnv::new();
        let project_root = env.path("project-root");
        let worktree_path = env.path("worktrees/project-root/feat-restore");
        mkdir(&project_root.join("scripts"));
        mkdir(&worktree_path.join("scripts"));
        wr(
            &project_root.join("scripts/setup.sh"),
            "#!/bin/sh\necho root\n",
        );
        wr(
            &worktree_path.join("scripts/setup.sh"),
            "#!/bin/sh\necho worktree\n",
        );

        let spec = ProjectScriptSpec {
            id: "setup".into(),
            name: "Setup".into(),
            command: "./scripts/setup.sh".into(),
            run_on_worktree_create: true,
            run_async: Some(false),
        };
        let verify = || {
            crate::worktree::restore::verify_restore_setup_script(
                &env.data,
                &project_root,
                &worktree_path,
                &spec,
            )
        };
        if strict_child {
            assert!(verify().unwrap_err().contains("not approved"));
        } else {
            verify().unwrap();
        }
        approve_project_setup_script(&env.data, &project_root, &worktree_path, &spec).unwrap();
        verify().expect("approved setup script must verify when project_root != worktree_path");

        wr(
            &worktree_path.join("scripts/setup.sh"),
            "#!/bin/sh\necho tampered\n",
        );
        if strict_child {
            assert!(verify().unwrap_err().contains("SHA-256 mismatch"));
        } else {
            verify().unwrap();
        }
    }

    #[tokio::test]
    async fn goat_json_project_synced_via_project_service_prepares_rejects_tamper_and_reapproves() {
        let env = SafetyEnv::new();
        let root = env.repo("project");
        let marker1 = env.path("goat-json-v1-ran");
        let cmd1 = format!("echo v1 > '{}'", marker1.display());
        commit_file(
            &root,
            "goat.json",
            &format!(
                r#"{{
  // Lenient JSONC comment should be handled identically by approval and prepare.
  "scripts": [{{
    "name": "Setup",
    "command": {cmd},
    "runOnWorktreeCreate": true,
    "async": false,
  }}],
}}"#,
                cmd = jstr(&cmd1)
            ),
            "add goat.json setup script",
        );

        let projects = Projects::open(ProjectsOptions::for_data_dir(&env.data)).unwrap();
        let (project, created) = projects
            .open_folder(
                &root.display().to_string(),
                ProjectId::new("proj-goat-json"),
                None,
            )
            .unwrap();
        assert!(created && project.scripts.is_empty());

        env.strict_ok(&root, "project", "goat-json-open-ok").await;
        assert!(marker1.exists());

        let marker2 = env.marker_script(&root, "Setup", "goat-json-v2-ran", "v2");
        let tampered = env.strict_err(&root, "project", "goat-json-tampered").await;
        assert!(
            tampered.reason == PreparationFailureReason::SetupScript
                && tampered.can_retry
                && tampered.error.contains("SHA-256 mismatch")
                && !marker2.exists()
        );

        let (_, reopened) = projects
            .open_folder(
                &root.display().to_string(),
                ProjectId::new("proj-goat-json-reopen"),
                None,
            )
            .unwrap();
        assert!(!reopened);
        let still = env
            .strict_err(&root, "project", "goat-json-still-tampered")
            .await;
        assert!(still.error.contains("SHA-256 mismatch") && !marker2.exists());

        assert_eq!(
            projects
                .approve_setup_script(&project.id, None, None)
                .unwrap()
                .len(),
            64
        );
        env.strict_ok(&root, "project", "goat-json-reapproved-ok")
            .await;
        assert!(marker2.exists());

        let marker3 = env.path("project-scripts-v3-ran");
        let cmd3 = format!("echo v3 > '{}'", marker3.display());
        let mut patch = ProjectPatch::new(project.id.clone());
        patch.scripts = Some(vec![project_script(
            "proj-setup",
            "ProjectSetup",
            &cmd3,
            true,
        )]);
        let updated = projects.update(patch).unwrap();

        let unapproved = env
            .strict_err(&root, "project", "project-scripts-unapproved")
            .await;
        assert!(unapproved.error.contains("not approved") && !marker3.exists());

        fs::remove_file(&marker2).unwrap();
        assert_eq!(
            projects
                .approve_setup_script(&updated.id, None, None)
                .unwrap()
                .len(),
            64
        );
        env.strict_ok(&root, "project", "project-scripts-override-ok")
            .await;
        assert!(marker3.exists() && !marker2.exists());
        assert_eq!(
            resolve_setup_script(&updated.scripts, &root).map(|s| (s.name, s.command)),
            Some(("ProjectSetup".to_owned(), cmd3))
        );
    }

    #[tokio::test]
    async fn startup_seed_existing_projects_approves_goat_json_and_project_scripts_unified() {
        let env = SafetyEnv::new();
        let root_a = env.repo("repo-goat-json");
        let marker_a = env.marker_script(&root_a, "SetupA", "seed-goat-json-ran", "a");
        let root_b = env.repo("repo-project-scripts");
        let marker_b = env.path("seed-project-scripts-ran");
        let script_b = project_script(
            "setup-b",
            "SetupB",
            &format!("echo b > '{}'", marker_b.display()),
            true,
        );
        register_project(&env.data, "proj-a", "Repo A", &root_a, None);
        register_project(&env.data, "proj-b", "Repo B", &root_b, Some(vec![script_b]));
        let projects = Projects::open(ProjectsOptions::for_data_dir(&env.data)).unwrap();
        assert_eq!(
            seed_existing_project_approvals_once(&env.data, &projects.list(false)).unwrap(),
            2
        );

        env.strict_ok(&root_a, "project", "seed-a-ok").await;
        assert!(marker_a.exists());
        env.strict_ok(&root_b, "project", "seed-b-ok").await;
        assert!(marker_b.exists());
    }

    #[tokio::test]
    async fn person_ws_create_project_seeds_goat_json_once_and_replay_preserves_approval() {
        let env = SafetyEnv::new();
        let root = env.repo("ws-goat-json");
        let marker = env.marker_script(&root, "Setup", "ws-goat-json-ran", "ok");
        let host = env.host(&root).await;

        let ws_create = json!({
            "type": "create_project", "reqId": "r-ws-create-1",
            "clientRequestId": "ws-create-goat-json-1",
            "title": "WS Goat Json", "workspaceRoot": root.display().to_string()
        });
        ws_cmd(&host, ws_create.clone()).await;
        ws_cmd(&host, ws_create.clone()).await;
        env.strict_ok(&root, "WS Goat Json", "ws-create-ok").await;
        assert!(marker.exists());

        let tamper_marker = env.marker_script(&root, "Setup", "ws-tamper-ran", "pwn");
        ws_cmd(&host, ws_create).await;
        let refused = env
            .strict_err(&root, "WS Goat Json", "ws-create-tampered")
            .await;
        assert!(refused.error.contains("SHA-256 mismatch") && !tamper_marker.exists());
        host.shutdown().await;
    }

    #[tokio::test]
    async fn goat_json_saves_never_flip_approval_and_replay_does_not_reseed_after_revoke() {
        let env = SafetyEnv::new();
        let root = env.repo("no-flip-goat-json");
        let marker = env.marker_script(&root, "Setup", "no-flip-ran", "ok");
        let host = env.host(&root).await;

        let ws_create = json!({
            "type": "create_project", "reqId": "r-nf-create",
            "clientRequestId": "nf-create-1",
            "title": "No Flip", "workspaceRoot": root.display().to_string()
        });
        let pid = ws_cmd(&host, ws_create.clone())
            .await
            .project_created
            .unwrap()
            .project
            .id
            .as_str()
            .to_owned();

        for idx in 1..=3 {
            ws_cmd(
                &host,
                json!({"type": "update_project", "reqId": format!("r-nf-empty-{idx}"), "clientRequestId": format!("nf-empty-{idx}"), "projectId": pid, "scripts": []}),
            )
            .await;
            let _ = fs::remove_file(&marker);
            env.strict_ok(&root, "No Flip", &format!("nf-empty-ok-{idx}"))
                .await;
            assert!(marker.exists());
        }

        ws_cmd(
            &host,
            json!({
                "type": "update_project", "reqId": "r-nf-dev", "clientRequestId": "nf-dev-1",
                "projectId": pid,
                "scripts": [{"id": "dev", "name": "Dev", "command": "echo dev", "icon": "play", "runOnWorktreeCreate": false, "async": false}]
            }),
        )
        .await;
        let _ = fs::remove_file(&marker);
        env.strict_ok(&root, "No Flip", "nf-dev-ok").await;
        assert!(!marker.exists());

        for idx in 1..=2 {
            ws_cmd(
                &host,
                json!({"type": "update_project", "reqId": format!("r-nf-clear-{idx}"), "clientRequestId": format!("nf-clear-{idx}"), "projectId": pid, "scripts": []}),
            )
            .await;
            let err = env
                .strict_err(&root, "No Flip", &format!("nf-clear-refused-{idx}"))
                .await;
            assert!(err.error.contains("not approved"), "{}", err.error);
        }

        ws_cmd(&host, ws_create).await;
        let err = env
            .strict_err(&root, "No Flip", "nf-replay-still-revoked")
            .await;
        assert!(err.error.contains("not approved"), "{}", err.error);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn upgrade_from_pre_hotfix_empty_store_backfills_existing_goat_json_projects_once() {
        let env = SafetyEnv::new();
        let root_existing = env.repo("upgrade-goat-json");
        let marker_existing =
            env.marker_script(&root_existing, "Setup", "upgrade-goat-json-ran", "ok");
        wr(
            &env.data.join(APPROVED_SETUP_SCRIPTS_FILE),
            "{\n  \"version\": 1\n}\n",
        );
        register_project(
            &env.data,
            "proj-upgrade",
            "Upgrade Repo",
            &root_existing,
            None,
        );
        let projects = Projects::open(ProjectsOptions::for_data_dir(&env.data)).unwrap();

        let before = env
            .strict_err(&root_existing, "project", "before-upgrade")
            .await;
        assert!(before.error.contains("not approved"), "{}", before.error);

        assert_eq!(
            seed_existing_project_approvals_once(&env.data, &projects.list(false)).unwrap(),
            1
        );
        env.strict_ok(&root_existing, "project", "after-upgrade-ok")
            .await;
        assert!(marker_existing.exists());

        let root_later = env.repo("later-goat-json");
        let marker_later = env.marker_script(&root_later, "Setup", "later-goat-json-ran", "later");
        drop(projects);
        register_project(&env.data, "proj-later", "Later Repo", &root_later, None);
        let projects = Projects::open(ProjectsOptions::for_data_dir(&env.data)).unwrap();

        assert_eq!(
            seed_existing_project_approvals_once(&env.data, &projects.list(false)).unwrap(),
            0
        );
        let refused = env
            .strict_err(&root_later, "project", "later-refused")
            .await;
        assert!(refused.error.contains("not approved") && !marker_later.exists());
    }
}

mod cwd_resolver_tests {
    use super::super::wiring::{WorktreeCwdError, resolve_existing_thread_cwd};
    use super::*;
    use goat2_contracts::ThreadEnvMode;

    fn card_with_workspace(workspace: ThreadWorkspace) -> ThreadCard {
        let mut card: ThreadCard = serde_json::from_str(CARD_FIXTURE).unwrap();
        card.engine.cwd = workspace.root.clone();
        card.workspace = Some(workspace);
        card.effective_cwd = card.resolved_cwd_option();
        card
    }

    #[test]
    fn resolve_existing_thread_cwd_fails_closed_for_preparing_and_failed_worktrees() {
        use ThreadEnvMode::{Local, Worktree};
        use WorktreePreparation::{Failed, Preparing, Ready};
        let dir = tempfile::tempdir().unwrap();
        let (root, wt) = (dir.path().join("root"), dir.path().join("wt"));
        mkdir(&root);
        mkdir(&wt);
        let root_s = root.to_string_lossy().into_owned();
        let wt_s = wt.to_string_lossy().into_owned();
        let check = |mode,
                     wt_p: Option<&str>,
                     br: Option<&str>,
                     base: Option<&str>,
                     managed,
                     prep,
                     want_eff,
                     want_res| {
            let card = card_with_workspace(ThreadWorkspace {
                mode,
                root: root_s.clone(),
                worktree_path: wt_p.map(str::to_owned),
                branch: br.map(str::to_owned),
                base_ref: base.map(str::to_owned),
                managed,
                preparation: prep,
                note: None,
                repository: None,
                same_repository: None,
            });
            assert_eq!(card.effective_cwd.as_deref(), want_eff);
            assert_eq!(resolve_existing_thread_cwd(&card), want_res);
        };
        let prep_err = Err(WorktreeCwdError::WorktreePreparing);
        let miss_err = Err(WorktreeCwdError::WorktreeMissing { path: wt_s.clone() });
        check(
            Worktree,
            None,
            None,
            Some("HEAD"),
            true,
            Some(Preparing),
            None,
            prep_err.clone(),
        );
        check(
            Worktree,
            Some(&wt_s),
            Some("feat"),
            None,
            false,
            Some(Preparing),
            None,
            prep_err,
        );
        check(
            Worktree,
            Some(&wt_s),
            Some("feat"),
            None,
            true,
            Some(Failed),
            None,
            miss_err,
        );
        check(
            Worktree,
            Some(&wt_s),
            Some("feat"),
            Some("HEAD"),
            true,
            Some(Ready),
            Some(&wt_s),
            Ok(wt_s.clone()),
        );
        check(
            Local,
            None,
            Some("main"),
            None,
            false,
            None,
            Some(&root_s),
            Ok(root_s.clone()),
        );
    }
}
