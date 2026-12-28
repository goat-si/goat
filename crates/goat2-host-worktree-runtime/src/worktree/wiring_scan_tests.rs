//! The snapshot ref cleanup scans each repository once and stays quiet about
//! folders that no longer exist.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::{cleanup_unreferenced_refs, register_snapshot_repository, test_hooks::GIT_RUNS};
use crate::store::ThreadStore;

fn git_with(cwd: &Path, env: &[(&str, &str)], args: &[&str]) -> String {
    let out = goat2_host_testkit::git()
        .args([
            "-c",
            "user.name=GOAT Test",
            "-c",
            "user.email=test@goat.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .envs(env.iter().copied())
        .current_dir(cwd)
        .output()
        .expect("git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn git(cwd: &Path, args: &[&str]) -> String {
    git_with(cwd, &[], args)
}

/// A temporary folder by its real path (the cleanup compares real paths), in the plain form git for Windows can
/// open (std::fs::canonicalize gives \\?\ verbatim paths there).
fn base_dir() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let base =
        goat2_host_worktree::verbatim::plain_path(&std::fs::canonicalize(dir.path()).unwrap())
            .into_owned();
    (dir, base)
}

/// A host on its own data folder under `base`; it is not started, so no background cleanup runs.
fn host(base: &Path) -> (crate::core::Host, Arc<crate::store::LaneAStore>, PathBuf) {
    let data = base.join("data");
    std::fs::create_dir_all(&data).unwrap();
    let (store, _) = crate::store::LaneAStore::open(&data).unwrap();
    let store = Arc::new(store);
    let host = crate::core::Host::open(
        crate::core::HostOptions::new(data.clone(), 1, "t".into(), "/tmp".into())
            .with_worktree_runtime(std::sync::Arc::new(crate::WorktreeRuntimeDispatch)),
        store.clone(),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        crate::stall::StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    (host, store, data)
}

/// A thread whose engine runs in `cwd`, with an optional workspace (root, worktree path).
fn thread_created(
    id: &str,
    cwd: &Path,
    workspace: Option<(&Path, Option<&Path>)>,
) -> goat2_contracts::ThreadCreated {
    let mut card: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    card.engine.cwd = cwd.to_string_lossy().into_owned();
    let workspace = workspace.map(|(root, worktree)| {
        serde_json::from_value(serde_json::json!({
            "mode": if worktree.is_some() { "worktree" } else { "local" },
            "root": root,
            "worktreePath": worktree,
            "branch": null,
            "baseRef": null,
            "managed": false,
            "preparation": null,
        }))
        .unwrap()
    });
    goat2_contracts::ThreadCreated {
        capability_ceiling: None,
        kind: goat2_contracts::ThreadKind::User,
        title: id.into(),
        project_id: None,
        bot_id: None,
        parent: None,
        launched_by: None,
        side_chat_of: None,
        forked_from: None,
        engine_ref: None,
        workspace,
        client_request_id: None,
        request_hash: None,
        engine: card.engine,
        follow_up_mode: goat2_contracts::FollowUpMode::Steer,
        bot_work_kind: None,
        google_workspace_connectors: None,
    }
}

/// A card of [thread_created].
fn add_card(
    store: &crate::store::LaneAStore,
    id: &str,
    cwd: &Path,
    workspace: Option<(&Path, Option<&Path>)>,
) {
    store
        .create(
            &goat2_contracts::ThreadId::new(id),
            thread_created(id, cwd, workspace),
        )
        .unwrap();
}

/// Git commands the cleanup started under `base`, by operation.
fn git_runs(base: &Path, operation: &str) -> usize {
    // The cleanup records runs under canonical folders, verbatim on Windows; base is the plain form.
    GIT_RUNS
        .lock()
        .unwrap()
        .iter()
        .filter(|((root, op), _)| {
            goat2_host_worktree::verbatim::plain_path(root).starts_with(base) && *op == operation
        })
        .map(|(_, count)| count)
        .sum()
}

/// Fails unless the cleanup did this read of folder, each time off the calling thread.
#[track_caller]
fn assert_read_off_this_thread(read: &str, folder: &Path) {
    let threads: Vec<_> = super::read_probe::HITS
        .lock()
        .unwrap()
        .iter()
        .filter(|(r, f, _)| *r == read && f == folder)
        .map(|(_, _, thread)| *thread)
        .collect();
    assert!(!threads.is_empty(), "{read} did not run");
    assert!(
        !threads.contains(&std::thread::current().id()),
        "{read} ran on the async worker"
    );
}

#[derive(Clone, Default)]
struct Logs(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Logs {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Logs {
    type Writer = Logs;
    fn make_writer(&'a self) -> Logs {
        self.clone()
    }
}

impl Logs {
    /// Captures this thread's events (the test runtime runs the cleanup on this thread).
    fn capture() -> (Self, tracing::subscriber::DefaultGuard) {
        goat2_host_testkit::keep_tracing_callsites_live();
        let logs = Logs::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(logs.clone())
            .with_ansi(false)
            .with_max_level(tracing::Level::DEBUG)
            .finish();
        (logs, tracing::subscriber::set_default(subscriber))
    }

    fn lines(&self, level: &str, text: &str) -> Vec<String> {
        String::from_utf8_lossy(&self.0.lock().unwrap())
            .lines()
            .filter(|line| line.contains(&format!("{level} ")) && line.contains(text))
            .map(str::to_owned)
            .collect()
    }
}

#[tokio::test]
async fn missing_and_non_repository_folders_are_skipped_quietly() {
    let (_dir, base) = base_dir();
    let (host, store, data) = host(&base);
    let gone: Vec<PathBuf> = (0..4).map(|i| base.join(format!("gone-{i}"))).collect();
    std::fs::create_dir(&gone[3]).unwrap();
    register_snapshot_repository(&data, &gone[3]).unwrap();
    std::fs::remove_dir(&gone[3]).unwrap();
    add_card(
        &store,
        "deleted-worktree",
        &gone[0],
        Some((&gone[1], Some(&gone[2]))),
    );
    let file = base.join("a-file");
    std::fs::write(&file, b"not a folder").unwrap();
    add_card(&store, "file-cwd", &file, None);
    let plain = base.join("plain");
    std::fs::create_dir(&plain).unwrap();
    add_card(&store, "plain-cwd", &plain, None);

    let (logs, guard) = Logs::capture();
    let result = cleanup_unreferenced_refs(&host).await;
    drop(guard);

    assert_eq!(result, (0, 0), "nothing failed, so nothing was skipped");
    assert_eq!(logs.lines("WARN", "fork snapshot"), Vec::<String>::new());
    assert!(
        !logs
            .lines("DEBUG", "the folder no longer exists")
            .is_empty()
    );
    for path in gone.iter().chain([&file]) {
        assert!(
            !GIT_RUNS
                .lock()
                .unwrap()
                .keys()
                .any(|(root, _)| root == path),
            "git ran in {}",
            path.display()
        );
    }
    assert_eq!(git_runs(&base, "fork snapshot scan"), 0);
}

#[tokio::test]
async fn linked_worktrees_of_one_repository_are_scanned_once() {
    let (_dir, base) = base_dir();
    let (host, store, data) = host(&base);
    let repo = base.join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("README.md"), "hello\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "init"]);
    let (one, two) = (base.join("wt-one"), base.join("wt-two"));
    for (branch, path) in [("one", &one), ("two", &two)] {
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                branch,
                path.to_str().unwrap(),
            ],
        );
    }
    let tree = git(&repo, &["rev-parse", "HEAD^{tree}"]);
    let two_days_ago = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        - 2 * 24 * 60 * 60;
    let date = format!("{two_days_ago} +0000");
    let old_oid = git_with(
        &repo,
        &[("GIT_COMMITTER_DATE", &date), ("GIT_AUTHOR_DATE", &date)],
        &["commit-tree", &tree, "-m", "old snapshot"],
    );
    let old_ref = format!("refs/goat/snapshots/fork-{}", uuid::Uuid::new_v4());
    git(&repo, &["update-ref", &old_ref, &old_oid]);
    let recent_oid = git(&repo, &["commit-tree", &tree, "-m", "recent snapshot"]);
    let recent_ref = format!("refs/goat/snapshots/fork-{}", uuid::Uuid::new_v4());
    git(&repo, &["update-ref", &recent_ref, &recent_oid]);
    register_snapshot_repository(&data, &repo.join(".git")).unwrap();
    add_card(&store, "main-checkout", &repo, None);
    add_card(&store, "worktree-one", &one, Some((&repo, Some(&one))));
    add_card(&store, "worktree-two", &two, None);

    let (logs, guard) = Logs::capture();
    let result = cleanup_unreferenced_refs(&host).await;
    drop(guard);

    // The old ref is deleted and the recent one kept (skipped once), as before.
    assert_eq!(result, (1, 1));
    assert_eq!(
        git(
            &repo,
            &[
                "for-each-ref",
                "--format=%(refname)",
                "refs/goat/snapshots/"
            ]
        ),
        recent_ref
    );
    assert_eq!(git_runs(&base, "fork snapshot scan"), 1);
    assert_eq!(logs.lines("WARN", "fork snapshot"), Vec::<String>::new());
}

#[tokio::test]
async fn failures_name_their_folder_and_stop_warning_after_three() {
    let (_dir, base) = base_dir();
    let (host, store, _data) = host(&base);
    let broken: Vec<PathBuf> = (0..5).map(|i| base.join(format!("broken-{i}"))).collect();
    for (i, path) in broken.iter().enumerate() {
        std::fs::create_dir(path).unwrap();
        // Not a "not a git repository" answer: Git fails on an unreadable .git file.
        std::fs::write(path.join(".git"), b"garbage\n").unwrap();
        add_card(&store, &format!("broken-{i}"), path, None);
    }

    let (logs, guard) = Logs::capture();
    let result = cleanup_unreferenced_refs(&host).await;
    drop(guard);

    assert_eq!(result, (0, 5));
    let warned = logs.lines("WARN", "skipping fork snapshot scan");
    assert_eq!(warned.len(), 3, "{warned:#?}");
    for line in &warned {
        assert!(
            broken
                .iter()
                .any(|path| line.contains(&format!("root={}", path.display()))),
            "warning names its folder: {line}"
        );
    }
    assert_eq!(logs.lines("DEBUG", "skipping fork snapshot scan").len(), 2);
    let summary = logs.lines("WARN", "more fork snapshot cleanup failures");
    assert_eq!(summary.len(), 1, "{summary:#?}");
    assert!(summary[0].contains("suppressed=2"), "{}", summary[0]);
}

/// Startup reads every saved launch: the forks of more than a day, the references of the other launches for each of
/// them, and the folders to scan. None of it runs on the async worker (#7116).
#[tokio::test]
async fn an_expired_fork_is_cleaned_without_holding_the_worker() {
    use sha2::{Digest, Sha256};
    let (_dir, base) = base_dir();
    let (host, _store, data) = host(&base);
    let repo = base.join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("README.md"), "hello\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "init"]);
    let oid = git(&repo, &["rev-parse", "HEAD"]);
    let reference = format!("refs/goat/snapshots/fork-{}", uuid::Uuid::new_v4());
    git(&repo, &["update-ref", &reference, &oid]);

    let key = "fork-request";
    let digest: String = Sha256::digest(key.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let id = goat2_contracts::ThreadId::new(format!("thr_fork_{}", &digest[..24]));
    let mut created = thread_created(&id.to_string(), &repo, None);
    created.client_request_id = Some(key.into());
    let launch = crate::worktree::wiring::StoredLaunch {
        strategy: goat2_contracts::WorkspaceStrategy::Root { branch: None },
        extras: crate::worktree::prepare::PrepareExtras {
            carry_snapshot: Some(reference.clone()),
            ..Default::default()
        },
        planned_branch: None,
        created: None,
        fork_admission: Some(crate::worktree::wiring::ForkAdmission {
            created,
            source_root: repo.clone(),
            snapshot_oid: Some(oid),
        }),
    };
    crate::worktree::wiring::save_launch(&data, &id, &launch).unwrap();
    let folder = data.join("worktree-launch");
    let saved = folder.join(format!("{id}.json"));
    std::fs::File::options()
        .write(true)
        .open(&saved)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(48 * 60 * 60))
        .unwrap();

    super::cleanup_orphan_forks(&host).await;

    assert!(!saved.exists(), "the expired launch stayed");
    assert_eq!(git(&repo, &["for-each-ref", &reference]), "");
    assert_read_off_this_thread("expired forks", &folder);
    assert_read_off_this_thread("referenced snapshots", &data);
    assert_read_off_this_thread("snapshot roots", &data);
}

/// 2026-12-29: the start-up scan and the automatic cleanups visit every folder a thread ever used. On an external volume macOS
/// has not allowed, that alone made macOS ask a person.
#[cfg(unix)]
#[tokio::test]
async fn a_volume_that_is_not_allowed_is_left_alone_by_the_start_up_scan_and_the_cleanups() {
    use goat2_engine_api::external_volume::test_hooks::{Access, mount};
    let (_dir, base) = base_dir();
    let (host, store, _data) = host(&base);
    let disk = base.join("disk");
    let repo = disk.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    add_card(&store, "on-the-disk", &repo, Some((&repo, None)));
    for refused in [Access::Unknown, Access::Denied] {
        let _mounted = mount(&disk, refused);
        let (_, skipped) = cleanup_unreferenced_refs(&host).await;
        assert_eq!(skipped, 1, "{refused:?}");
        assert_eq!(git_runs(&disk, "fork snapshot repository"), 0);
        assert!(crate::worktree::cleanup_run::waits_for_volume(&host).await);
    }
    let _mounted = mount(&disk, Access::Allowed);
    assert_eq!(cleanup_unreferenced_refs(&host).await, (0, 0));
    assert_eq!(git_runs(&disk, "fork snapshot repository"), 1);
    assert!(!crate::worktree::cleanup_run::waits_for_volume(&host).await);
    // Allowed, but it does not answer now.
    let _stuck = goat2_engine_api::fs_gate::test_hooks::stick(&repo);
    let probed = repo.clone();
    let stalled = goat2_engine_api::fs_gate::probe(&repo, move || probed.is_dir()).await;
    assert!(stalled.is_err(), "{stalled:?}");
    assert!(crate::worktree::cleanup_run::waits_for_volume(&host).await);
}
