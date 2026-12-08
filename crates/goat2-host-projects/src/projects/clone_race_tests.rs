#[cfg(unix)]
use super::clone;
use super::{
    Projects, ProjectsOptions,
    clone_tracker::{ProjectCloneTracker, StartProjectCloneRequest},
};
#[cfg(unix)]
use goat2_contracts::{ProjectCloneFailureReason as Reason, ProjectCloneInput};
use goat2_contracts::{ProjectClonePhase as Phase, ProjectText};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, mpsc},
    time::Duration,
};

struct Hook {
    arrived: mpsc::SyncSender<()>,
    release: mpsc::Receiver<()>,
}
static HOOKS: LazyLock<Mutex<HashMap<(PathBuf, &'static str), Hook>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(super) fn pause_at(path: &Path, stage: &'static str) {
    let hook = HOOKS.lock().unwrap().remove(&(path.to_owned(), stage));
    if let Some(hook) = hook {
        hook.arrived.send(()).unwrap();
        hook.release.recv_timeout(Duration::from_secs(10)).unwrap();
    }
}
pub(super) fn hook(path: &Path, stage: &'static str) -> (mpsc::Receiver<()>, mpsc::SyncSender<()>) {
    let (arrived_tx, arrived_rx) = mpsc::sync_channel(1);
    let (release_tx, release_rx) = mpsc::sync_channel(1);
    HOOKS.lock().unwrap().insert(
        (path.to_owned(), stage),
        Hook {
            arrived: arrived_tx,
            release: release_rx,
        },
    );
    (arrived_rx, release_tx)
}
struct Scratch(PathBuf);
/// The user's home, as the production clone code resolves it (`HOME`, then `USERPROFILE` on
/// Windows, where `HOME` is usually unset): see `clone.rs` `execute_ws_clone_with_cleanup`.
pub(super) fn test_home() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .expect("HOME or USERPROFILE is set")
}
impl Scratch {
    fn new() -> Self {
        let path = test_home()
            .join(".cache/goat2/scratch/cl")
            .join(format!("clone-race-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&path).unwrap();
        // Plain on Windows, as the clone result and stored roots are (R-FP-8a canonicalize-verbatim-path): hooks are
        // keyed by the clone result's cwd.
        let real = std::fs::canonicalize(&path).unwrap_or(path);
        Self(goat2_engine_api::verbatim::plain_path(&real).into_owned())
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
#[cfg(unix)]
fn input(url: &str, dest: &Path) -> ProjectCloneInput {
    serde_json::from_value(
        serde_json::json!({"remoteUrl":url,"destinationPath":dest.to_str().unwrap()}),
    )
    .unwrap()
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claim_remains_held_until_cleanup_returns() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = Scratch::new();
    let dest = tmp.0.join("projects/dest");
    let script = tmp.0.join("git");
    std::fs::write(&script, "#!/bin/sh\nmkdir .git\nexit 1\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let request = input("https://example.invalid/test.git", &dest);
    let permit = clone::admit_clone(&request, None).unwrap();
    let (arrived, release) = hook(&dest, "cleanup");
    let (_cancel, rx) = tokio::sync::watch::channel(false);
    let roots = vec![tmp.0.join("projects")];
    let data = tmp.0.clone();
    let named = roots[0].clone();
    let run = tokio::spawn(clone::execute_ws_clone_with_cleanup(
        permit,
        clone::CloneOptions {
            git: Some(script),
            ..Default::default()
        },
        rx,
        roots,
        data,
        named,
    ));
    arrived.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(!dest.exists());
    assert_eq!(
        clone::admit_clone(&request, None).unwrap_err().reason,
        Reason::CloneInProgress
    );
    release.send(()).unwrap();
    assert!(run.await.unwrap().is_err());
    assert!(clone::admit_clone(&request, None).is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_during_registration_preserves_clone_and_project() {
    let tmp = Scratch::new();
    let src = tmp.0.join("source");
    std::fs::create_dir_all(&src).unwrap();
    for args in [
        &["init", "-q"][..],
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-qm",
            "test",
        ],
    ] {
        assert!(
            goat2_host_testkit::git()
                .args(args)
                .current_dir(&src)
                .status()
                .unwrap()
                .success()
        );
    }
    let dest = tmp.0.join("projects/dest");
    let projects = Arc::new(Projects::open(ProjectsOptions::for_data_dir(&tmp.0)).unwrap());
    let tracker = ProjectCloneTracker::new(
        Ok(projects.clone()),
        tmp.0.clone(),
        Some(vec![tmp.0.join("projects")]),
        None,
    );
    let (arrived, release) = hook(&dest, "post_clone_before_lock");
    let started = tracker
        .start(StartProjectCloneRequest {
            client_request_id: "race".into(),
            // `file:///C:/...` on Windows (a bare `file://C:\...` is no URL), `file:///tmp/...` on Unix.
            remote_url: ProjectText::parse(url::Url::from_file_path(&src).unwrap().as_str())
                .unwrap(),
            destination_path: ProjectText::parse(dest.to_str().unwrap()).unwrap(),
            title: None,
            protocol: None,
        })
        .unwrap();
    arrived.recv_timeout(Duration::from_secs(10)).unwrap();
    // Trigger cancel AFTER git exited 0 and BEFORE the tracker acquires the `completing` lock:
    // this exercises the P2-2 race where `cancel_requested` is set while `completing == false`.
    let cancel_tracker = tracker.clone();
    let cancel_id = started.clone_id.clone();
    let cancel_task = tokio::spawn(async move { cancel_tracker.cancel(&cancel_id).await });
    tokio::time::timeout(Duration::from_secs(5), async {
        while !tracker.is_cancel_requested(&started.clone_id) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert!(dest.join(".git").exists());
    release.send(()).unwrap();
    let action = cancel_task.await.unwrap();
    assert!(!action.applied);
    let mut changes = tracker.subscribe();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if changes.borrow_and_update().iter().any(|snapshot| {
                snapshot.clone_id == started.clone_id
                    && snapshot.phase == Phase::Done
                    && snapshot.project_id.is_some()
            }) {
                break;
            }
            changes.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert!(dest.join(".git").exists());
    assert!(
        projects
            .list(false)
            .iter()
            // Compared as paths: on Windows `dest` keeps the `/` of `join("projects/dest")` under a plain root.
            .any(|p| Path::new(p.workspace_root.as_str()) == dest)
    );
}
