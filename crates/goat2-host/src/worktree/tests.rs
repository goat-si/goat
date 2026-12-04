//! Worktree module tests on real temporary git repositories.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use super::create::{
    CreateWorktreeInput, branch_base_config_key, create_worktree, fetch_worktree_base_commit,
    release_worktree, resolve_worktree_base_remote,
};
use super::directory::*;
use super::git::{Git, GitFailureReason};
use super::list::list_worktrees;
use super::names::*;
use super::preflight::{PreflightError, WorktreeLaunch, check_worktree_base};
use super::prep_log::PreparationLog;
use super::redact::redact_log_text;
use super::remove::remove_worktree;
use super::setup_script::{ProjectScriptSpec, run_setup_script, setup_project_script};

fn sh(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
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

/// A repository with one commit on `main`.
fn repo(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::create_dir_all(&path).unwrap();
    sh(&path, &["init", "-q", "-b", "main"]);
    std::fs::write(path.join("README.md"), "hello\n").unwrap();
    sh(&path, &["add", "."]);
    sh(&path, &["commit", "-q", "-m", "init"]);
    path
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
        reuse_existing_branch: false,
        adopt_existing_checkout: true,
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

#[tokio::test]
#[cfg(unix)]
async fn cancelling_during_worktree_add_records_and_unlocks_checkout() {
    use super::prepare::{PrepareExtras, PrepareProgress, PrepareRequest, prepare_cancellable};
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path(), "cancel-fence");
    let branch = "cancel-during-add-fence";
    let ready = dir.path().join("hook-ready");
    let gate = dir.path().join("hook-gate");
    let hook = root.join(".git/hooks/post-checkout");
    std::fs::write(
        &hook,
        format!(
            "#!/bin/sh\ntouch '{}'\nwhile [ ! -f '{}' ]; do sleep 0.05; done\n",
            ready.display(),
            gate.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let request = PrepareRequest {
        project_title: "cancel-fence".into(),
        project_root: root.clone(),
        strategy: serde_json::from_value(serde_json::json!({
            "type": "worktree", "baseRef": "main", "branch": branch, "startFromOrigin": false
        }))
        .unwrap(),
        default_dir: dir.path().join("worktrees"),
        worktrees_directory: String::new(),
        home: None,
        shell: super::setup_script::default_shell(),
        extras: PrepareExtras::default(),
        resume: None,
        planned_branch: None,
    };
    let events = Mutex::new(Vec::new());
    let progress = |event| {
        events.lock().unwrap().push(event);
        Ok(())
    };
    let (cancel, receiver) = tokio::sync::watch::channel(false);
    let git = Git::default();
    let preparation = prepare_cancellable(&git, &request, &progress, receiver);
    tokio::pin!(preparation);
    let reached = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            tokio::select! {
                result = &mut preparation => panic!("preparation finished before the fence: {result:?}"),
                _ = tokio::time::sleep(std::time::Duration::from_millis(25)) => {
                    if ready.exists() { break; }
                }
            }
        }
    })
    .await;
    cancel.send_replace(true);
    std::fs::write(&gate, "").unwrap();
    reached.expect("git never reached the creation fence");
    let failure = tokio::time::timeout(std::time::Duration::from_secs(30), &mut preparation)
        .await
        .expect("cancelled preparation did not settle")
        .unwrap_err();
    assert!(failure.can_retry);
    let checkout = *failure.created.expect("created checkout must be retained");
    assert_eq!(checkout.branch, branch);
    {
        let events = events.lock().unwrap();
        assert!(matches!(&events[0], PrepareProgress::Planned { branch: b } if b == branch));
        assert!(
            events
                .iter()
                .any(|event| matches!(event, PrepareProgress::Created(c) if c == &checkout))
        );
    }
    assert!(Path::new(&checkout.path).join("README.md").exists());
    let records = list_worktrees(&git, "t", &root).await.unwrap();
    let record = records
        .iter()
        .find(|r| r.branch.as_deref() == Some(branch))
        .unwrap();
    assert!(
        record.locked.is_none(),
        "checkout must be unlocked after cancellation"
    );
}

#[tokio::test(flavor = "current_thread")]
#[cfg(unix)]
async fn stop_during_gated_submodule_update_keeps_recorded_checkout() {
    use super::prepare::{PrepareExtras, PrepareProgress, PrepareRequest, prepare_cancellable};
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path(), "submodule-fence");
    std::fs::write(
        root.join(".gitmodules"),
        "[submodule \"dummy\"]\n path = dummy\n url = dummy\n",
    )
    .unwrap();
    sh(&root, &["add", ".gitmodules"]);
    sh(&root, &["commit", "-q", "-m", "submodule config"]);
    let ready = dir.path().join("submodule-ready");
    let wrapper = dir.path().join("git-wrapper");
    std::fs::write(&wrapper, format!("#!/bin/sh\nif [ \"$1\" = submodule ] && [ \"$2\" = update ]; then\n touch '{}'\n exec sleep 300\nfi\nexec git \"$@\"\n", ready.display())).unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let request = PrepareRequest {
        project_title: "submodule-fence".into(), project_root: root.clone(),
        strategy: serde_json::from_value(serde_json::json!({
            "type": "worktree", "baseRef": "main", "branch": "submodule-fence", "startFromOrigin": false
        })).unwrap(),
        default_dir: dir.path().join("worktrees"), worktrees_directory: String::new(),
        home: None, shell: super::setup_script::default_shell(), extras: PrepareExtras::default(),
        resume: None, planned_branch: None,
    };
    let events = Mutex::new(Vec::new());
    let progress = |event| {
        events.lock().unwrap().push(event);
        Ok(())
    };
    let (cancel, receiver) = tokio::sync::watch::channel(false);
    let git = Git::new(wrapper);
    let preparation = prepare_cancellable(&git, &request, &progress, receiver);
    tokio::pin!(preparation);
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            tokio::select! {
                result = &mut preparation => panic!("preparation ended before submodule update: {result:?}"),
                _ = tokio::time::sleep(Duration::from_millis(25)) => if ready.exists() { break; },
            }
        }
    }).await.expect("submodule update did not start");
    cancel.send_replace(true);
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(121)).await;
    tokio::time::resume();
    let failure = tokio::time::timeout(Duration::from_secs(10), &mut preparation)
        .await
        .expect("stopped preparation did not settle")
        .unwrap_err();
    let checkout = *failure.created.expect("created checkout must be retained");
    assert!(
        events
            .lock()
            .unwrap()
            .iter()
            .any(|event| matches!(event, PrepareProgress::Created(c) if c == &checkout))
    );
    let records = list_worktrees(&git, "t", &root).await.unwrap();
    assert!(
        records
            .iter()
            .any(|r| r.branch.as_deref() == Some("submodule-fence") && r.locked.is_none())
    );
}

#[test]
fn folder_names_follow_v1() {
    assert_eq!(folder_name_for("feature/login", false), "feature-login");
    assert_eq!(folder_name_for("a<b>|c.", true), "a-b--c");
    assert_eq!(folder_name_for("con", true), "con-branch");
    assert_eq!(folder_name_for("...", true), "worktree");
    let name = generated_worktree_name("feature/a-very-long-branch-name-here", "/r/.git");
    let (prefix, hash) = name.rsplit_once('-').unwrap();
    assert!(prefix.len() <= 23, "{prefix}");
    assert_eq!(hash.len(), 16);
    assert_eq!(
        name,
        generated_worktree_name("feature/a-very-long-branch-name-here", "/r/.git")
    );
    assert_ne!(
        name,
        generated_worktree_name("feature/a-very-long-branch-name-here", "/s/.git")
    );
    // multi-byte names are cut on a character boundary
    let korean = generated_worktree_name("결제-기능-추가-작업", "/r");
    assert!(korean.rsplit_once('-').unwrap().0.len() <= 23);
}

#[test]
fn available_path_adds_a_suffix() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("wt");
    assert_eq!(available_worktree_path(&base).unwrap(), base);
    std::fs::create_dir(&base).unwrap();
    std::fs::create_dir(dir.path().join("wt-2")).unwrap();
    assert_eq!(
        available_worktree_path(&base).unwrap(),
        dir.path().join("wt-3")
    );
    assert!(is_same_worktree_path("/a/b/", "/a/b"));
    assert!(refuse_option_like_ref("t", dir.path(), Some("--force")).is_err());
    assert!(refuse_option_like_ref("t", dir.path(), Some("-")).is_ok());
}

#[test]
fn managed_folder_setting_and_checks() {
    let dir = tempfile::tempdir().unwrap();
    let default = dir.path().join("data/worktrees");
    let home = dir.path().join("home");
    assert_eq!(
        resolve_worktrees_directory("", &default, None),
        Some(default.clone())
    );
    assert_eq!(resolve_worktrees_directory("rel/dir", &default, None), None);
    assert_eq!(resolve_worktrees_directory("/", &default, None), None);
    assert_eq!(
        resolve_worktrees_directory("~/wt/../trees", &default, Some(&home)),
        Some(home.join("trees"))
    );
    // a missing folder whose parent exists is fine; git creates it
    assert_eq!(check_worktrees_directory(&dir.path().join("new")), None);
    assert_eq!(
        check_worktrees_directory(&dir.path().join("no/such/parent")),
        Some(UnavailableReason::Missing)
    );
    std::fs::write(dir.path().join("file"), "").unwrap();
    assert_eq!(
        check_worktrees_directory(&dir.path().join("file")),
        Some(UnavailableReason::NotADirectory)
    );
    assert_eq!(
        check_worktrees_directory(Path::new("/Volumes/goat-no-such-drive/worktrees")),
        Some(UnavailableReason::Unmounted)
    );
    assert_eq!(
        check_worktrees_directory(Path::new("/Volumes/goat-no-such-drive")),
        Some(UnavailableReason::Unmounted)
    );
    // an unusable setting falls back to the default with the reason
    let s = resolve_available_worktrees_directory("/Volumes/goat-no-such-drive/wt", &default, None);
    assert_eq!(s.directory, default);
    assert_eq!(s.unavailable.unwrap().reason, UnavailableReason::Unmounted);
    let s = resolve_available_worktrees_directory("relative", &default, None);
    assert_eq!(s.unavailable.unwrap().reason, UnavailableReason::Invalid);
    let good = dir.path().join("mine");
    let s = resolve_available_worktrees_directory(good.to_str().unwrap(), &default, None);
    assert_eq!((s.directory, s.unavailable), (good.clone(), None));
    let json =
        serde_json::to_value(resolve_available_worktrees_directory("x", &default, None)).unwrap();
    assert_eq!(json["unavailable"]["reason"], "invalid");
    // managed = exactly <root>/<repo>/<name>
    let roots = managed_worktrees_directories(good.to_str().unwrap(), &[], &default, None);
    assert_eq!(roots, vec![default.clone(), good.clone()]);
    assert!(is_managed_worktree_location(
        &default,
        &default.join("repo/name")
    ));
    assert!(!is_managed_worktree_location(
        &default,
        &default.join("repo")
    ));
    assert!(!is_managed_worktree_location(
        &default,
        &default.join("repo/name/deeper")
    ));
    assert!(is_managed_worktree_path(&good.join("repo/name"), &roots));
    assert!(!is_managed_worktree_path(
        &good.join("repo/../repo/name"),
        &roots
    ));
    assert!(!is_managed_worktree_path(
        &dir.path().join("elsewhere/repo/name"),
        &roots
    ));
}

#[test]
fn temp_folders_are_refused_unless_the_data_dir_is_there() {
    let default = PathBuf::from("/Users/nobody/.goat2/worktrees");
    let s = resolve_available_worktrees_directory("/tmp/goat-worktrees", &default, None);
    assert_eq!(s.directory, default);
    assert_eq!(s.unavailable.unwrap().reason, UnavailableReason::Invalid);
    let temp_default = PathBuf::from("/tmp/goat2-test/worktrees");
    let s = resolve_available_worktrees_directory("/tmp", &temp_default, None);
    assert_ne!(
        s.unavailable.map(|u| u.reason),
        Some(UnavailableReason::Invalid)
    );
}

#[test]
fn preparation_log_is_bounded_and_redacted() {
    let mut log = PreparationLog::new();
    log.append("Receiving objects:  10% (1/10)");
    log.append("Receiving objects:  90% (9/10)");
    log.append("   ");
    assert_eq!(log.lines(), ["Receiving objects:  90% (9/10)"]);
    log.append("Resolving deltas: 100% (3/3)");
    assert_eq!(log.lines().len(), 2);
    for i in 0..50 {
        log.append(&format!("line {i}"));
    }
    assert_eq!(log.lines().len(), 40);
    assert_eq!(log.lines()[39], "line 49");
    log.append(&"x".repeat(400));
    assert_eq!(log.lines()[39].chars().count(), 300);
    assert!(log.lines()[39].ends_with('…'));
    let mut big = PreparationLog::new();
    for _ in 0..40 {
        big.append(&"y".repeat(299));
    }
    let text = big.render().unwrap();
    assert!(
        text.starts_with("…\n") && text.chars().count() <= 6_000,
        "{}",
        text.len()
    );
    assert_eq!(PreparationLog::new().render(), None);

    assert_eq!(
        redact_log_text("fatal: unable to access 'https://jun:ghp_A1b2C3d4@github.com/x.git/'"),
        "fatal: unable to access 'https://***@github.com/x.git/'"
    );
    assert_eq!(
        redact_log_text("Authorization: Bearer abc"),
        "Authorization: ***"
    );
    assert_eq!(
        redact_log_text("API_TOKEN=abc123 npm i"),
        "API_TOKEN=*** npm i"
    );
    assert_eq!(
        redact_log_text("using ghp_0123456789abcdefghij now"),
        "using *** now"
    );
    assert_eq!(
        redact_log_text("Cloning into 'x'..."),
        "Cloning into 'x'..."
    );
}

#[tokio::test]
async fn creates_a_locked_worktree_and_releases_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path(), "project");
    let git = Git::default();
    let (_log, sink) = collect();
    let created = create_worktree(&git, &input(&root, dir.path(), "feature/one"), &sink)
        .await
        .unwrap();
    let parent = created.path.parent().unwrap();
    assert_eq!(parent, dir.path().join("worktrees/project"));
    assert!(
        created
            .path
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("feature-one-")
    );
    assert!(created.path.join("README.md").exists());
    assert_eq!(
        sh(&created.path, &["branch", "--show-current"]),
        "feature/one"
    );
    assert_eq!(
        sh(
            &root,
            &["config", "--get", &branch_base_config_key("feature/one")]
        ),
        "main"
    );
    // no upstream for a local start point (branch.autoSetupMerge=false)
    assert!(
        Command::new("git")
            .args(["rev-parse", "--abbrev-ref", "feature/one@{upstream}"])
            .current_dir(&root)
            .output()
            .unwrap()
            .status
            .code()
            != Some(0)
    );
    let records = list_worktrees(&git, "t", &root).await.unwrap();
    let rec = records
        .iter()
        .find(|r| r.branch.as_deref() == Some("feature/one"))
        .unwrap();
    assert_eq!(rec.locked.as_deref(), created.lock_reason.as_deref());
    assert!(rec.locked.as_deref().unwrap().starts_with("goat2-create-"));
    release_worktree(&git, &root, &created).await;
    let records = list_worktrees(&git, "t", &root).await.unwrap();
    let rec = records
        .iter()
        .find(|r| r.branch.as_deref() == Some("feature/one"))
        .unwrap();
    assert_eq!(rec.locked, None);
}

#[tokio::test]
async fn three_threads_get_separate_worktrees() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path(), "project");
    let git = Git::default();
    let (_log, sink) = collect();
    let inputs: Vec<_> = ["t/a", "t/b", "t/c"]
        .iter()
        .map(|b| input(&root, dir.path(), b))
        .collect();
    let (a, b, c) = tokio::join!(
        create_worktree(&git, &inputs[0], &sink),
        create_worktree(&git, &inputs[1], &sink),
        create_worktree(&git, &inputs[2], &sink),
    );
    let paths = [a.unwrap().path, b.unwrap().path, c.unwrap().path];
    for (i, p) in paths.iter().enumerate() {
        std::fs::write(p.join("README.md"), format!("thread {i}\n")).unwrap();
    }
    for (i, p) in paths.iter().enumerate() {
        assert_eq!(
            std::fs::read_to_string(p.join("README.md")).unwrap(),
            format!("thread {i}\n")
        );
    }
    assert_eq!(
        std::fs::read_to_string(root.join("README.md")).unwrap(),
        "hello\n"
    );
    // same branch again in another folder: the folder gets a suffix, the branch is refused
    let again = create_worktree(&git, &inputs[0], &sink).await.unwrap_err();
    assert_eq!(
        again.reason,
        GitFailureReason::BranchAlreadyExists,
        "{again:?}"
    );
}

#[tokio::test]
async fn fetches_the_base_from_origin_and_fails_without_network() {
    let dir = tempfile::tempdir().unwrap();
    let upstream = repo(dir.path(), "upstream");
    let remote = dir.path().join("remote.git");
    sh(
        dir.path(),
        &[
            "clone",
            "-q",
            "--bare",
            upstream.to_str().unwrap(),
            remote.to_str().unwrap(),
        ],
    );
    let clone = dir.path().join("clone");
    sh(
        dir.path(),
        &[
            "clone",
            "-q",
            remote.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
    );
    // a new commit lands on the remote after the clone
    let pusher = dir.path().join("pusher");
    sh(
        dir.path(),
        &[
            "clone",
            "-q",
            remote.to_str().unwrap(),
            pusher.to_str().unwrap(),
        ],
    );
    std::fs::write(pusher.join("NEW.md"), "new\n").unwrap();
    sh(&pusher, &["add", "."]);
    sh(&pusher, &["commit", "-q", "-m", "remote work"]);
    sh(&pusher, &["push", "-q", "origin", "main"]);
    let remote_head = sh(&pusher, &["rev-parse", "HEAD"]);

    let git = Git::default();
    let target = resolve_worktree_base_remote(&git, &clone, "main")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (target.remote_name.as_str(), target.branch_name.as_str()),
        ("origin", "main")
    );
    let (log, sink) = collect();
    let fetched = fetch_worktree_base_commit(&git, &clone, &target, Some(&sink))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(fetched.commit_sha, remote_head);
    assert_eq!(fetched.remote_ref_name, "origin/main");

    // the worktree starts from the fetched commit and tracks the remote base
    let mut inp = input(&clone, dir.path(), "from-origin");
    inp.ref_name = "origin/main".into();
    inp.base_ref_name = Some("origin/main".into());
    let created = create_worktree(&git, &inp, &sink).await.unwrap();
    assert!(created.path.join("NEW.md").exists());
    assert_eq!(
        sh(
            &clone,
            &["config", "--get", "branch.from-origin.t3-merge-base"]
        ),
        "main"
    );
    assert_eq!(
        sh(
            &clone,
            &["config", "--get", "branch.from-origin.t3-merge-base-ref"]
        ),
        "refs/remotes/origin/main"
    );
    assert_eq!(
        sh(
            &clone,
            &["rev-parse", "--abbrev-ref", "from-origin@{upstream}"]
        ),
        "origin/main"
    );

    // a branch the remote does not have is not an error: the local base is used
    let missing = super::create::RemoteBranch {
        remote_name: "origin".into(),
        branch_name: "no-such-branch".into(),
    };
    assert_eq!(
        fetch_worktree_base_commit(&git, &clone, &missing, None)
            .await
            .unwrap(),
        None
    );
    // also when redaction would mask the branch name (review round 11)
    let masked = super::create::RemoteBranch {
        remote_name: "origin".into(),
        branch_name: "feature/token-cleanup".into(),
    };
    assert_eq!(
        fetch_worktree_base_commit(&git, &clone, &masked, None)
            .await
            .unwrap(),
        None
    );

    // an unreachable remote (no network) is a preparation failure with the git output logged
    std::fs::rename(&remote, dir.path().join("gone.git")).unwrap();
    let err = fetch_worktree_base_commit(&git, &clone, &target, Some(&sink))
        .await
        .unwrap_err();
    assert_eq!(err.reason, GitFailureReason::NonZeroExit);
    assert!(
        err.detail.contains("remote.git") || err.detail.to_lowercase().contains("repository"),
        "{}",
        err.detail
    );
    assert!(log.lock().unwrap().render().is_some());
}

#[tokio::test]
async fn removes_worktrees_as_v1() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path(), "project");
    let git = Git::default();
    let (_log, sink) = collect();
    let created = create_worktree(&git, &input(&root, dir.path(), "rm/me"), &sink)
        .await
        .unwrap();
    release_worktree(&git, &root, &created).await;
    std::fs::write(created.path.join("untracked.txt"), "x").unwrap();
    let refused = remove_worktree(&git, &root, &created.path, false)
        .await
        .unwrap_err();
    assert!(
        refused.detail.contains("git worktree remove failed"),
        "{}",
        refused.detail
    );
    assert!(created.path.exists());
    remove_worktree(&git, &root, &created.path, true)
        .await
        .unwrap();
    assert!(!created.path.exists());
    // the branch stays
    assert_eq!(sh(&root, &["branch", "--list", "rm/me"]), "rm/me");
    // removing again (already gone) is a no-op
    remove_worktree(&git, &root, &created.path, false)
        .await
        .unwrap();
    // removed outside GOAT: prune
    let other = create_worktree(&git, &input(&root, dir.path(), "rm/two"), &sink)
        .await
        .unwrap();
    release_worktree(&git, &root, &other).await;
    std::fs::remove_dir_all(&other.path).unwrap();
    remove_worktree(&git, &root, &other.path, false)
        .await
        .unwrap();
    let records = list_worktrees(&git, "t", &root).await.unwrap();
    assert!(
        records
            .iter()
            .all(|r| r.branch.as_deref() != Some("rm/two"))
    );
}

#[tokio::test]
async fn setup_script_runs_in_the_worktree_with_v1_env() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path(), "project");
    let wt = dir.path().join("wt");
    std::fs::create_dir(&wt).unwrap();
    let scripts: Vec<ProjectScriptSpec> = serde_json::from_value(serde_json::json!([
        {"id": "dev", "name": "Dev", "command": "echo dev", "runOnWorktreeCreate": false},
        {"id": "setup", "name": "Setup", "command": "printf '%s|%s\\n' \"$GOAT_WORKTREE_PATH\" \"$T3CODE_PROJECT_ROOT\" > out.txt; echo done; echo oops >&2; exit 3", "runOnWorktreeCreate": true, "async": false}
    ]))
    .unwrap();
    let script = setup_project_script(&scripts).unwrap();
    assert_eq!(script.id, "setup");
    assert!(!script.is_async());
    assert!(scripts[0].is_async());
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = {
        let lines = lines.clone();
        Arc::new(move |l: &str| lines.lock().unwrap().push(l.to_string()))
    };
    let done = run_setup_script(Path::new("/bin/sh"), script, &root, &wt, sink)
        .await
        .unwrap();
    assert_eq!(done.exit_code, Some(3));
    assert_eq!(
        std::fs::read_to_string(wt.join("out.txt")).unwrap(),
        format!("{}|{}\n", wt.display(), root.display())
    );
    let mut got = lines.lock().unwrap().clone();
    got.sort();
    assert_eq!(got, ["done", "oops"]);
}

#[tokio::test]
async fn preflight_refuses_what_v1_refuses() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path(), "project");
    sh(&root, &["branch", "feat"]);
    let git = Git::default();
    let launch = |base: &'static str, branch: Option<&'static str>| WorktreeLaunch {
        project_title: "Project",
        workspace_root: Box::leak(root.clone().into_boxed_path()),
        base_ref: base,
        branch,
        start_from_origin: false,
    };
    check_worktree_base(&git, &launch("main", Some("new/one")))
        .await
        .unwrap();
    let e = check_worktree_base(&git, &launch("nope", None))
        .await
        .unwrap_err();
    assert!(matches!(e, PreflightError::BaseRef { .. }), "{e}");
    assert_eq!(
        e.to_string(),
        format!(
            "Base ref \"nope\" does not resolve to a commit in project \"Project\" ({}).",
            root.display()
        )
    );
    let e = check_worktree_base(&git, &launch("main", Some("feat/x")))
        .await
        .unwrap_err();
    assert!(matches!(e, PreflightError::BranchConflict { .. }), "{e}");
    let e = check_worktree_base(&git, &launch("main", Some("main")))
        .await
        .unwrap_err();
    assert!(
        e.to_string().contains("is the project's main checkout"),
        "{e}"
    );
    let plain = dir.path().join("plain");
    std::fs::create_dir(&plain).unwrap();
    let e = check_worktree_base(
        &git,
        &WorktreeLaunch {
            project_title: "Plain",
            workspace_root: &plain,
            base_ref: "main",
            branch: None,
            start_from_origin: false,
        },
    )
    .await
    .unwrap_err();
    assert!(
        matches!(
            e,
            PreflightError::NotRepository {
                check_failed: None,
                ..
            }
        ),
        "{e}"
    );
}

mod review_round_1 {
    //! One test per finding of review round 1 on 807d33ae7b.
    use super::*;
    use crate::worktree::create::{
        ExistingBranch, inspect_existing_branch, remove_stale_temporary_packs, resolve_branch_base,
        submodule_update_options,
    };
    use crate::worktree::git::{GitOptions, complete};
    use crate::worktree::redact::mask_unfinished;
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, Instant};

    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    fn alive(pid: i32) -> bool {
        // SAFETY: signal 0 only checks existence.
        unsafe { libc::kill(pid, 0) == 0 }
    }

    async fn wait_for(mut f: impl FnMut() -> bool) -> bool {
        // Up to 30 s: a loaded test host (a full goat2-host run) can be slow to start processes.
        for _ in 0..600 {
            if f() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        f()
    }

    #[test]
    fn finding_1_redaction_covers_pem_bodies_fields_and_jwts() {
        let mut log = PreparationLog::new();
        log.append("installing key");
        log.append("-----BEGIN OPENSSH PRIVATE KEY-----");
        log.append("b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW");
        log.append("QyNTUxOQAAACBhc2Rmc2FkZmFzZGZhc2RmYXNkZmFzZGZhc2RmYXNkZgAAAJgAAAAA");
        log.append("-----END OPENSSH PRIVATE KEY-----");
        log.append("done");
        let text = log.render().unwrap();
        assert!(
            !text.contains("b3BlbnNz") && !text.contains("QyNTUxOQ"),
            "{text}"
        );
        // since review round 10 a line naming a private key is hidden whole, with the rest
        assert_eq!(text, "installing key\n***");

        assert_eq!(redact_log_text("password: hunter2 ok"), "password: *** ok");
        assert_eq!(
            redact_log_text(r#"{"token": "abc def", "user": "jun"}"#),
            r#"{"token": ***, "user": "jun"}"#
        );
        assert_eq!(
            redact_log_text("client_secret='a b'c next"),
            "client_secret=*** next"
        );
        // header {"alg":"HS256","typ":"JWT"} . payload . signature
        let jwt = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U";
        assert_eq!(redact_log_text(&format!("got {jwt} back")), "got *** back");
        assert_eq!(
            redact_log_text("see serverLogger.test.ts now"),
            "see serverLogger.test.ts now"
        );
        assert_eq!(
            redact_log_text("GOAT2_HOST_TOKEN=abcdef123"),
            "GOAT2_HOST_TOKEN=[redacted]"
        );
        // a line cut inside a token
        assert_eq!(mask_unfinished("pushing with ghp_ab"), "pushing with ***");
        assert_eq!(
            mask_unfinished("remote: https://jun:sec"),
            "remote: https://***"
        );
    }

    #[tokio::test]
    async fn finding_2_deadlines_cover_a_git_that_closes_its_pipes() {
        let dir = tempfile::tempdir().unwrap();
        let fake = script(dir.path(), "git", "exec >/dev/null 2>&1; sleep 30");
        let git = Git::new(&fake);
        let started = Instant::now();
        let err = git
            .run(
                "t",
                dir.path(),
                &["status"],
                GitOptions {
                    stall: Some(Duration::from_millis(500)),
                    ..Default::default()
                },
            )
            .await
            .unwrap_err();
        assert_eq!(err.reason, GitFailureReason::Stalled, "{err:?}");
        assert!(started.elapsed() < Duration::from_secs(10));
        let err = git
            .run(
                "t",
                dir.path(),
                &["status"],
                GitOptions {
                    timeout: Some(Duration::from_millis(500)),
                    ..Default::default()
                },
            )
            .await
            .unwrap_err();
        assert_eq!(err.reason, GitFailureReason::TimedOut, "{err:?}");
        // a git that exits while a descendant holds its pipes returns promptly
        let fake = script(dir.path(), "git2", "sleep 30 & echo started");
        let out = Git::new(&fake)
            .run("t", dir.path(), &["x"], GitOptions::default())
            .await
            .unwrap();
        assert_eq!(out.stdout.trim(), "started");
    }

    #[tokio::test]
    async fn finding_3_cancelling_a_run_kills_its_process_group() {
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("pid");
        let fake = script(
            dir.path(),
            "git",
            &format!("sleep 30 & echo $! > {}; wait", pidfile.display()),
        );
        let git = Git::new(&fake);
        let run = git.run(
            "t",
            dir.path(),
            &["fetch"],
            GitOptions {
                unbounded: true,
                ..Default::default()
            },
        );
        // Cancel once the grandchild is running: the select drops `run`.
        tokio::select! {
            _ = run => panic!("the fake fetch never ends"),
            ok = wait_for(|| std::fs::read_to_string(&pidfile).is_ok_and(|s| s.ends_with('\n'))) => assert!(ok),
        }
        let pid: i32 = std::fs::read_to_string(&pidfile)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(
            wait_for(|| !alive(pid)).await,
            "grandchild {pid} still running"
        );
    }

    #[tokio::test]
    async fn finding_3_cancelling_a_create_releases_its_lock() {
        let dir = tempfile::tempdir().unwrap();
        let root = repo(dir.path(), "project");
        let hooks = dir.path().join("hooks");
        std::fs::create_dir(&hooks).unwrap();
        let pidfile = dir.path().join("hook.pid");
        script(
            &hooks,
            "post-checkout",
            &format!("echo $$ > {}; exec sleep 30", pidfile.display()),
        );
        crate::worktree::setup_script::approve_project_worktree_hook(
            dir.path(),
            &root,
            "post-checkout",
            &hooks.join("post-checkout"),
        )
        .unwrap();
        sh(
            &root,
            &["config", "core.hooksPath", hooks.to_str().unwrap()],
        );
        let git = Git::default();
        let (_l, sink) = collect();
        let inp = input(&root, dir.path(), "cancel/me");
        // Cancel while the post-checkout hook runs: the select drops the create.
        tokio::select! {
            _ = create_worktree(&git, &inp, &sink) => panic!("the hook keeps the create running"),
            ok = async {
                for _ in 0..600 {
                    if std::fs::read_to_string(&pidfile).is_ok_and(|s| s.ends_with('\n')) {
                        return true;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                false
            } => assert!(ok, "the hook started"),
        }
        let pid: i32 = std::fs::read_to_string(&pidfile)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(wait_for(|| !alive(pid)).await, "hook {pid} still running");
        let mut unlocked = false;
        // Up to 30 s: the cancelled create releases its lock in the background.
        for _ in 0..600 {
            let records = list_worktrees(&git, "t", &root).await.unwrap();
            let rec = records
                .iter()
                .find(|r| r.branch.as_deref() == Some("cancel/me"))
                .unwrap();
            if rec.locked.is_none() {
                unlocked = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            unlocked,
            "the creation lock was released after cancellation"
        );
    }

    #[tokio::test]
    async fn finding_4_retry_continues_the_branch_a_failed_attempt_left() {
        let dir = tempfile::tempdir().unwrap();
        let root = repo(dir.path(), "project");
        let hooks = dir.path().join("hooks");
        std::fs::create_dir(&hooks).unwrap();
        script(
            &hooks,
            "post-checkout",
            "echo 'setup hook failed' >&2; exit 1",
        );
        crate::worktree::setup_script::approve_project_worktree_hook(
            dir.path(),
            &root,
            "post-checkout",
            &hooks.join("post-checkout"),
        )
        .unwrap();
        sh(
            &root,
            &["config", "core.hooksPath", hooks.to_str().unwrap()],
        );
        let git = Git::default();
        let (_l, sink) = collect();
        let mut inp = input(&root, dir.path(), "retry/me");
        let failed = create_worktree(&git, &inp, &sink).await.unwrap_err();
        assert!(failed.detail.contains("were kept at"), "{}", failed.detail);
        // the left checkout is unlocked (its holder released it) and loses nothing if reused
        let state = inspect_existing_branch(&git, &root, "retry/me", "main")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(state.unique_commits, 0);
        let launch = WorktreeLaunch {
            project_title: "Project",
            workspace_root: &root,
            base_ref: "main",
            branch: Some("retry/me"),
            start_from_origin: false,
        };
        check_worktree_base(&git, &launch).await.unwrap();
        inp.reuse_existing_branch = true;
        let retried = create_worktree(&git, &inp, &sink).await.unwrap();
        assert_eq!(retried.existing, Some(ExistingBranch::Reused));
        assert_eq!(
            std::fs::canonicalize(&retried.path).unwrap(),
            std::fs::canonicalize(state.worktree_path.unwrap()).unwrap()
        );
        // a branch with work of its own is never reset
        std::fs::write(retried.path.join("work.txt"), "mine").unwrap();
        sh(&retried.path, &["add", "."]);
        sh(
            &retried.path,
            &[
                "-c",
                "core.hooksPath=/dev/null",
                "commit",
                "-q",
                "-m",
                "work",
            ],
        );
        let refused = create_worktree(&git, &inp, &sink).await.unwrap_err();
        assert_eq!(refused.reason, GitFailureReason::BranchAlreadyExists);
        assert!(
            refused.detail.contains("has 1 commit that main does not"),
            "{}",
            refused.detail
        );
        assert!(check_worktree_base(&git, &launch).await.is_err());
        // an unmerged branch with no worktree is added back, never reset
        sh(&root, &["branch", "spare"]);
        let mut spare = input(&root, dir.path(), "spare");
        spare.reuse_existing_branch = true;
        sh(&root, &["config", "--unset", "core.hooksPath"]);
        let added = create_worktree(&git, &spare, &sink).await.unwrap();
        assert_eq!(added.existing, Some(ExistingBranch::Added));
        release_worktree(&git, &root, &added).await;
    }

    #[test]
    fn finding_4_creation_holders() {
        use crate::worktree::create::{HolderState, creation_holder};
        assert_eq!(
            creation_holder("goat-create-abc"),
            Some(HolderState::Unknown)
        );
        assert_eq!(creation_holder("someone else"), None);
        let ours = format!("goat2-create-{}-x", std::process::id());
        assert_eq!(creation_holder(&ours), Some(HolderState::Dead));
        assert_eq!(
            creation_holder("goat2-create-999999999-x"),
            Some(HolderState::Dead)
        );
    }

    #[tokio::test]
    async fn finding_5_setup_output_is_bounded_and_exit_ends_the_run() {
        let dir = tempfile::tempdir().unwrap();
        let script = ProjectScriptSpec {
            id: "s".into(),
            name: "Setup".into(),
            command: "head -c 200000 /dev/zero | tr '\\0' x; echo; sleep 30 & echo bye".into(),
            run_on_worktree_create: true,
            run_async: Some(false),
        };
        let lines = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = {
            let lines = lines.clone();
            Arc::new(move |l: &str| lines.lock().unwrap().push(l.to_string()))
        };
        let started = Instant::now();
        let done = run_setup_script(Path::new("/bin/sh"), &script, dir.path(), dir.path(), sink)
            .await
            .unwrap();
        assert_eq!(done.exit_code, Some(0));
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{:?}",
            started.elapsed()
        );
        let got = lines.lock().unwrap().clone();
        assert!(
            // v1 PARTIAL_LINE_MAX_LENGTH: cut at 4,096 (plus the cut marks); the preparation log
            // redacts the whole line and then cuts it to 300 for display.
            got.iter().all(|l| l.chars().count() <= 4_097),
            "lines are bounded"
        );
        // "bye" came after a line cut for length, so it is hidden (fail closed)
        assert_eq!(got.last().map(String::as_str), Some("***"), "{got:?}");
        assert!(!got.contains(&"bye".to_string()), "{got:?}");
    }

    #[tokio::test]
    async fn finding_6_cut_output_is_never_parsed() {
        let dir = tempfile::tempdir().unwrap();
        let fake = script(dir.path(), "git", "head -c 5000 /dev/zero | tr '\\0' a");
        let git = Git::new(&fake);
        let out = git
            .run(
                "t",
                dir.path(),
                &["worktree", "list"],
                GitOptions {
                    max_stdout: Some(1000),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(out.stdout_truncated);
        assert_eq!(out.stdout.len(), 1000);
        assert_eq!(
            complete("t", dir.path(), &out).unwrap_err().reason,
            GitFailureReason::OutputTooLarge
        );
    }

    #[tokio::test]
    async fn finding_7_primary_remote_is_git_order() {
        let dir = tempfile::tempdir().unwrap();
        let upstream = repo(dir.path(), "upstream");
        sh(&upstream, &["branch", "feature"]);
        let local = repo(dir.path(), "local");
        sh(&local, &["remote", "add", "zz", upstream.to_str().unwrap()]);
        sh(
            &local,
            &["remote", "add", "alpha", upstream.to_str().unwrap()],
        );
        sh(&local, &["fetch", "-q", "alpha"]);
        let git = Git::default();
        let base = resolve_branch_base(&git, &local, "feature")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(base.base_ref, "refs/remotes/alpha/feature");
    }

    #[tokio::test]
    async fn finding_8_stale_packs_and_submodule_limits() {
        let dir = tempfile::tempdir().unwrap();
        let root = repo(dir.path(), "project");
        let pack = root.join(".git/objects/pack");
        std::fs::create_dir_all(&pack).unwrap();
        std::fs::write(pack.join("tmp_pack_abc"), "x").unwrap();
        std::fs::write(pack.join("tmp_idx_abc"), "x").unwrap();
        std::fs::write(pack.join("keep.pack"), "x").unwrap();
        let git = Git::default();
        assert_eq!(
            remove_stale_temporary_packs(&git, &root, Duration::from_secs(3600)).await,
            0
        );
        assert_eq!(
            remove_stale_temporary_packs(&git, &root, Duration::ZERO).await,
            2
        );
        assert!(pack.join("keep.pack").exists());
        let noop = |_: &str| {};
        let opts = submodule_update_options(&noop);
        assert!(
            !opts.unbounded
                && opts.stall.is_none()
                && opts.timeout == Some(Duration::from_secs(120))
        );
    }
}

mod review_round_2 {
    //! One test per finding of review round 2 on 3c9d579613.
    use super::*;
    use crate::worktree::create::{ExistingBranch, test_hooks::PAUSE_AFTER_ADD};
    use crate::worktree::lease::try_lease;
    use crate::worktree::redact::MAX_OPEN_KEYS;
    use std::time::Duration;

    #[tokio::test]
    async fn finding_1_cancelling_after_the_add_releases_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let root = repo(dir.path(), "project");
        let git = Git::default();
        let (_l, sink) = collect();
        PAUSE_AFTER_ADD.lock().unwrap().insert("late/cancel".into());
        let inp = input(&root, dir.path(), "late/cancel");
        // Drive the create until it proves it reached the pause after `git worktree add`
        // (bounded), then cancel it: no fixed deadline races a slow add on a loaded host.
        {
            let create = create_worktree(&git, &inp, &sink);
            tokio::pin!(create);
            let started = std::time::Instant::now();
            loop {
                tokio::select! {
                    _ = &mut create => panic!("the create was paused after git worktree add"),
                    () = tokio::time::sleep(Duration::from_millis(25)) => {
                        if crate::worktree::create::test_hooks::PAUSED_AFTER_ADD
                            .lock()
                            .unwrap()
                            .contains("late/cancel")
                        {
                            break;
                        }
                        assert!(
                            started.elapsed() < Duration::from_secs(30),
                            "git worktree add never finished"
                        );
                    }
                }
            }
        }
        let mut unlocked = false;
        // Up to 30 s: the cancelled create releases its lock in the background.
        for _ in 0..600 {
            let records = list_worktrees(&git, "t", &root).await.unwrap();
            let rec = records
                .iter()
                .find(|r| r.branch.as_deref() == Some("late/cancel"))
                .unwrap();
            if rec.locked.is_none() {
                unlocked = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            unlocked,
            "the lock was released although the add had finished"
        );
        // and the branch it left is reusable at once (its holder is gone)
        PAUSE_AFTER_ADD.lock().unwrap().remove("late/cancel");
        let mut again = input(&root, dir.path(), "late/cancel");
        again.reuse_existing_branch = true;
        let reused = create_worktree(&git, &again, &sink).await.unwrap();
        assert_eq!(reused.existing, Some(ExistingBranch::Reused));
    }

    #[tokio::test]
    async fn finding_2_reuse_waits_for_no_one_holding_the_checkout() {
        let dir = tempfile::tempdir().unwrap();
        let root = repo(dir.path(), "project");
        let git = Git::default();
        let (_l, sink) = collect();
        let first = create_worktree(&git, &input(&root, dir.path(), "held/branch"), &sink)
            .await
            .unwrap();
        release_worktree(&git, &root, &first).await;
        let mut again = input(&root, dir.path(), "held/branch");
        again.reuse_existing_branch = true;
        let lease = try_lease(&first.path).expect("free");
        // the same checkout through its /private real path is the same lease
        assert!(try_lease(&std::fs::canonicalize(&first.path).unwrap()).is_none());
        let refused = create_worktree(&git, &again, &sink).await.unwrap_err();
        assert!(
            refused.detail.contains("has a worktree that is in use"),
            "{}",
            refused.detail
        );
        drop(lease);
        let reused = create_worktree(&git, &again, &sink).await.unwrap();
        assert_eq!(reused.existing, Some(ExistingBranch::Reused));
    }

    #[test]
    fn finding_3_unmatched_pem_markers_keep_bounded_state_and_fail_closed() {
        let mut log = PreparationLog::new();
        for i in 0..10_000 {
            log.append(&format!("-----BEGIN K{} PRIVATE KEY-----", i % 7));
        }
        log.append("-----END K0 PRIVATE KEY-----");
        log.append("secret body after the flood");
        let text = log.render().unwrap();
        assert!(!text.contains("secret body"), "{text}");
        assert!(log.open_key_depth() <= MAX_OPEN_KEYS);
    }
}

mod review_round_3 {
    //! One test per finding of review round 3 on 0cef32a144.
    use super::*;
    use crate::worktree::create::test_hooks::PAUSE_BEFORE_UNLOCK;
    use crate::worktree::git::{DROPPED_KEY_MARKER, LineSplitter};
    use std::time::Duration;

    #[tokio::test]
    async fn finding_1_a_key_after_column_400_in_setup_output_stays_hidden() {
        let dir = tempfile::tempdir().unwrap();
        let script = ProjectScriptSpec {
            id: "s".into(),
            name: "Setup".into(),
            command: format!(
                "printf '%s -----BEGIN RSA PRIVATE KEY-----\\n' {}; echo MIIEsecretbody; echo '-----END RSA PRIVATE KEY-----'; echo after",
                "x".repeat(500)
            ),
            run_on_worktree_create: true,
            run_async: Some(false),
        };
        let log = Arc::new(Mutex::new(PreparationLog::new()));
        let sink = {
            let log = log.clone();
            Arc::new(move |l: &str| log.lock().unwrap().append(l))
        };
        run_setup_script(Path::new("/bin/sh"), &script, dir.path(), dir.path(), sink)
            .await
            .unwrap();
        let text = log.lock().unwrap().render().unwrap();
        assert!(!text.contains("MIIEsecretbody"), "{text}");
        assert!(text.ends_with("***") && !text.contains("after"), "{text}");
    }

    #[test]
    fn finding_1_a_cut_line_that_hid_a_key_opening_fails_closed() {
        let mut lines = LineSplitter::new(4096);
        let mut out = Vec::new();
        let mut line = "y".repeat(4500);
        line.push_str(" -----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXk\n");
        lines.push(line.as_bytes(), &mut |l, _| out.push(l.to_string()));
        assert!(
            out[0].ends_with(DROPPED_KEY_MARKER),
            "{}",
            &out[0][out[0].len() - 60..]
        );
        let mut log = PreparationLog::new();
        for l in &out {
            log.append(l);
        }
        log.append("-----END OPENSSH PRIVATE KEY-----");
        log.append("still hidden");
        let text = log.render().unwrap();
        assert!(
            !text.contains("b3BlbnNzaC1rZXk") && !text.contains("still hidden"),
            "{text}"
        );
        // a cut line without a key opening is just cut
        let mut plain = LineSplitter::new(16);
        let mut got = Vec::new();
        plain.push(b"0123456789abcdefghijk\n", &mut |l, _| {
            got.push(l.to_string())
        });
        assert_eq!(got, ["0123456789abcdef…"]);
    }

    #[tokio::test]
    async fn finding_2_a_cancelled_release_still_unlocks() {
        let dir = tempfile::tempdir().unwrap();
        let root = repo(dir.path(), "project");
        let git = Git::default();
        let (_l, sink) = collect();
        let c = create_worktree(&git, &input(&root, dir.path(), "rel/cancel"), &sink)
            .await
            .unwrap();
        PAUSE_BEFORE_UNLOCK.lock().unwrap().insert(c.path.clone());
        let r = tokio::time::timeout(
            Duration::from_millis(500),
            release_worktree(&git, &root, &c),
        )
        .await;
        assert!(r.is_err(), "the release was stopped before its unlock");
        let mut unlocked = false;
        for _ in 0..100 {
            let records = list_worktrees(&git, "t", &root).await.unwrap();
            let rec = records
                .iter()
                .find(|r| r.branch.as_deref() == Some("rel/cancel"))
                .unwrap();
            if rec.locked.is_none() {
                unlocked = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            unlocked,
            "the cancelled release's guard unlocked the worktree"
        );
    }
}

mod review_round_4 {
    //! One test per finding of review round 4 on 59128481af.
    use super::*;
    use crate::worktree::create::{ExistingBranch, test_hooks::BEFORE_BRANCH_MOVE};
    use crate::worktree::git::{DROPPED_KEY_MARKER, LineSplitter, stderr_summary};
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn finding_1_a_key_header_cut_at_any_point_fails_closed() {
        let header = "-----BEGIN RSA PRIVATE KEY-----";
        for kept in 0..=header.len() {
            let cap = 64;
            let line = format!("{}{header}", "y".repeat(cap - kept));
            let mut lines = LineSplitter::new(cap);
            let mut out = Vec::new();
            lines.push(
                format!("{line}\nMIIEsecretbody\n").as_bytes(),
                &mut |l, _| out.push(l.to_string()),
            );
            let mut log = PreparationLog::new();
            for l in &out {
                log.append(l);
            }
            log.append("-----END RSA PRIVATE KEY-----");
            let text = log.render().unwrap_or_default();
            assert!(!text.contains("MIIEsecretbody"), "kept {kept}: {text}");
            if kept < header.len() {
                assert!(
                    out[0].ends_with(DROPPED_KEY_MARKER),
                    "kept {kept}: {}",
                    out[0]
                );
            }
        }
    }

    #[tokio::test]
    async fn finding_2_git_error_details_are_redacted() {
        let stderr = "remote: -----BEGIN OPENSSH PRIVATE KEY-----\nremote: b3BlbnNzaC1rZXktdjE\nremote: -----END OPENSSH PRIVATE KEY-----\nfatal: password: hunter2 rejected\n";
        let summary = stderr_summary(stderr).unwrap();
        assert!(
            !summary.contains("b3BlbnNzaC1rZXktdjE") && !summary.contains("hunter2"),
            "{summary}"
        );
        // a fake git failing with a credential in stderr: the error carries no secret
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("git");
        std::fs::write(
            &fake,
            "#!/bin/sh\necho \"fatal: unable to access 'https://jun:ghp_0123456789abcdefghij@github.com/x.git/'\" >&2\nexit 128\n",
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let remote = crate::worktree::create::RemoteBranch {
            remote_name: "origin".into(),
            branch_name: "main".into(),
        };
        let err = crate::worktree::create::fetch_worktree_base_commit(
            &Git::new(&fake),
            dir.path(),
            &remote,
            None,
        )
        .await
        .unwrap_err();
        assert!(
            !err.detail.contains("ghp_0123456789abcdefghij"),
            "{}",
            err.detail
        );
        // since review round 14 every URL is cut to its origin
        assert!(
            err.detail.contains("https://github.com …"),
            "{}",
            err.detail
        );
        let err = Git::new(&fake)
            .run(
                "t",
                dir.path(),
                &["status"],
                crate::worktree::git::GitOptions::default(),
            )
            .await
            .unwrap_err();
        assert!(
            !err.detail.contains("ghp_0123456789abcdefghij"),
            "{}",
            err.detail
        );
    }

    #[tokio::test]
    async fn finding_3_a_concurrent_commit_on_a_reused_branch_is_never_lost() {
        let dir = tempfile::tempdir().unwrap();
        let root = repo(dir.path(), "project");
        // a branch behind main with no worktree, so reuse moves it to the base
        sh(&root, &["branch", "behind"]);
        std::fs::write(root.join("README.md"), "newer\n").unwrap();
        sh(&root, &["commit", "-q", "-am", "main moves on"]);
        let racer = root.clone();
        BEFORE_BRANCH_MOVE.lock().unwrap().insert(
            "behind".into(),
            Box::new(move || {
                // another process commits on the branch after GOAT inspected it
                sh(
                    &racer,
                    &[
                        "commit-tree",
                        "-m",
                        "theirs",
                        "-p",
                        "behind",
                        "behind^{tree}",
                    ],
                );
                let sha = sh(
                    &racer,
                    &[
                        "commit-tree",
                        "-m",
                        "theirs",
                        "-p",
                        "behind",
                        "behind^{tree}",
                    ],
                );
                sh(&racer, &["update-ref", "refs/heads/behind", &sha]);
            }),
        );
        let git = Git::default();
        let (_l, sink) = collect();
        let mut inp = input(&root, dir.path(), "behind");
        inp.reuse_existing_branch = true;
        let before = sh(&root, &["rev-parse", "main"]);
        let err = create_worktree(&git, &inp, &sink).await.unwrap_err();
        assert_eq!(err.reason, GitFailureReason::BranchAlreadyExists, "{err:?}");
        assert!(
            err.detail.contains("changed while GOAT was checking it"),
            "{}",
            err.detail
        );
        let tip = sh(&root, &["log", "-1", "--format=%s", "behind"]);
        assert_eq!(tip, "theirs", "the concurrent commit stays on the branch");
        assert_ne!(sh(&root, &["rev-parse", "behind"]), before);
    }

    #[tokio::test]
    async fn a_checkout_made_before_the_branch_moves_keeps_its_tip() {
        // Review on 510f6fb: the branch is moved only once this launch's checkout holds it.
        let dir = tempfile::tempdir().unwrap();
        let root = repo(dir.path(), "project");
        sh(&root, &["branch", "racing"]);
        let old_tip = sh(&root, &["rev-parse", "racing"]);
        std::fs::write(root.join("README.md"), "newer\n").unwrap();
        sh(&root, &["commit", "-q", "-am", "main moves on"]);
        let theirs = dir.path().join("theirs");
        let (racer, at) = (root.clone(), theirs.clone());
        BEFORE_BRANCH_MOVE.lock().unwrap().insert(
            "racing".into(),
            Box::new(move || {
                // another process checks the branch out after GOAT inspected it
                sh(
                    &racer,
                    &["worktree", "add", "-q", at.to_str().unwrap(), "racing"],
                );
            }),
        );
        let git = Git::default();
        let (_l, sink) = collect();
        let mut inp = input(&root, dir.path(), "racing");
        inp.reuse_existing_branch = true;
        create_worktree(&git, &inp, &sink).await.unwrap_err();
        assert_eq!(
            sh(&root, &["rev-parse", "racing"]),
            old_tip,
            "the branch did not move"
        );
        assert_eq!(sh(&theirs, &["rev-parse", "HEAD"]), old_tip);
        assert_eq!(
            sh(&theirs, &["status", "--porcelain"]),
            "",
            "their checkout is intact"
        );
    }

    #[tokio::test]
    async fn finding_4_retry_continues_a_checkout_that_got_a_collision_suffix() {
        let dir = tempfile::tempdir().unwrap();
        let root = repo(dir.path(), "project");
        let git = Git::default();
        let (_l, sink) = collect();
        // the generated folder is taken by something else
        let probe = create_worktree(&git, &input(&root, dir.path(), "probe/name"), &sink)
            .await
            .unwrap();
        let name = crate::worktree::names::generated_worktree_name(
            "coll/one",
            &crate::worktree::create::repository_paths(&git, &root)
                .await
                .unwrap()
                .git_common_dir
                .to_string_lossy(),
        );
        let taken = probe.path.parent().unwrap().join(&name);
        std::fs::create_dir_all(&taken).unwrap();
        // the first attempt lands in <name>-2 and fails in its post-checkout hook
        let hooks = dir.path().join("hooks");
        std::fs::create_dir(&hooks).unwrap();
        let hook = hooks.join("post-checkout");
        std::fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        crate::worktree::setup_script::approve_project_worktree_hook(
            dir.path(),
            &root,
            "post-checkout",
            &hook,
        )
        .unwrap();
        sh(
            &root,
            &["config", "core.hooksPath", hooks.to_str().unwrap()],
        );
        let mut inp = input(&root, dir.path(), "coll/one");
        let failed = create_worktree(&git, &inp, &sink).await.unwrap_err();
        assert!(
            failed.detail.contains(&format!("{name}-2")),
            "{}",
            failed.detail
        );
        inp.reuse_existing_branch = true;
        let retried = create_worktree(&git, &inp, &sink).await.unwrap();
        assert_eq!(retried.existing, Some(ExistingBranch::Reused));
        assert!(
            retried
                .path
                .to_string_lossy()
                .ends_with(&format!("{name}-2"))
        );
    }
}

mod review_round_5 {
    //! The finding of review round 5 on 013933123c.
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn finding_1_stderr_is_redacted_as_it_streams() {
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("git");
        // a key opening, then far more body than the kept stderr tail, then a failure
        std::fs::write(
            &fake,
            "#!/bin/sh\necho '-----BEGIN RSA PRIVATE KEY-----' >&2\ni=0; while [ $i -lt 40000 ]; do echo 'MIIEsecretbodyMIIEsecretbodyMIIEsecretbodyMIIEsecretbody' >&2; i=$((i+1)); done\necho 'fatal: password: hunter2' >&2\nexit 128\n",
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let out = Git::new(&fake)
            .run(
                "t",
                dir.path(),
                &["fetch"],
                crate::worktree::git::GitOptions {
                    allow_non_zero_exit: true,
                    timeout: Some(std::time::Duration::from_secs(60)),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(
            !out.stderr.contains("MIIEsecretbody"),
            "the kept tail is redacted"
        );
        assert!(!out.stderr.contains("hunter2"));
        let err = Git::new(&fake)
            .run(
                "t",
                dir.path(),
                &["fetch"],
                crate::worktree::git::GitOptions {
                    timeout: Some(std::time::Duration::from_secs(60)),
                    ..Default::default()
                },
            )
            .await
            .unwrap_err();
        assert!(
            !err.detail.contains("MIIEsecretbody") && !err.detail.contains("hunter2"),
            "{}",
            err.detail
        );
        // a single line past the per-line scan limit with an opening in it
        let long = dir.path().join("git-long");
        std::fs::write(
            &long,
            "#!/bin/sh\nhead -c 300000 /dev/zero | tr '\\\\0' y >&2; echo ' -----BEGIN RSA PRIVATE KEY-----' >&2\necho MIIEsecretbody >&2\nexit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(&long, std::fs::Permissions::from_mode(0o755)).unwrap();
        let err = Git::new(&long)
            .run(
                "t",
                dir.path(),
                &["x"],
                crate::worktree::git::GitOptions::default(),
            )
            .await
            .unwrap_err();
        assert!(!err.detail.contains("MIIEsecretbody"), "{}", err.detail);
    }
}

mod review_round_6 {
    //! The finding of review round 6 on fbf76f9396: folded credential headers.
    use super::*;
    use crate::worktree::git::stderr_summary;
    use std::os::unix::fs::PermissionsExt;

    const FOLDED: &str = "remote: Authorization: Bearer\n\tfoldedsecretvalue\nremote: Cookie: a=1;\n b=sessionsecret\nafter\n";

    #[test]
    fn finding_1_folded_headers_stay_hidden_line_by_line() {
        // the preparation log, fed line by line
        let mut log = PreparationLog::new();
        for l in FOLDED.lines() {
            log.append(l);
        }
        let text = log.render().unwrap();
        assert!(
            !text.contains("foldedsecret") && !text.contains("sessionsecret"),
            "{text}"
        );
        assert!(text.ends_with("***") && !text.contains("after"), "{text}");
        // failure summaries
        let s = stderr_summary(FOLDED).unwrap();
        assert!(
            !s.contains("foldedsecret") && !s.contains("sessionsecret"),
            "{s}"
        );
        // a dangling authorization assignment, value after a blank line
        let mut log = PreparationLog::new();
        for l in [
            "export authorization=Bearer",
            "",
            "valuesecret0123456789",
            "next",
        ] {
            log.append(l);
        }
        let text = log.render().unwrap();
        assert!(!text.contains("valuesecret"), "{text}");
        assert!(text.ends_with("***") && !text.contains("next"), "{text}");
        // since review round 9 a blank line does not end the hiding either
        let mut log = PreparationLog::new();
        for l in ["Authorization: Bearer abc", "", "  indented and harmless"] {
            log.append(l);
        }
        assert!(!log.render().unwrap().contains("indented and harmless"));
    }

    #[tokio::test]
    async fn finding_1_streamed_stderr_hides_folded_headers() {
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("git");
        std::fs::write(
            &fake,
            format!(
                "#!/bin/sh\nprintf '{}' >&2\nexit 128\n",
                FOLDED.replace('\t', "\\t").replace('\n', "\\n")
            ),
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let out = Git::new(&fake)
            .run(
                "t",
                dir.path(),
                &["fetch"],
                crate::worktree::git::GitOptions {
                    allow_non_zero_exit: true,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(
            !out.stderr.contains("foldedsecret") && !out.stderr.contains("sessionsecret"),
            "{}",
            out.stderr
        );
        let err = Git::new(&fake)
            .run(
                "t",
                dir.path(),
                &["fetch"],
                crate::worktree::git::GitOptions::default(),
            )
            .await
            .unwrap_err();
        assert!(
            !err.detail.contains("foldedsecret") && !err.detail.contains("sessionsecret"),
            "{}",
            err.detail
        );
    }
}

mod review_round_7 {
    //! The findings of review round 7 on 9474e6129e.
    use super::*;
    use crate::worktree::git::{GitOptions, stderr_summary};
    use std::os::unix::fs::PermissionsExt;

    fn fake(dir: &Path, body: &str) -> PathBuf {
        let p = dir.join("git");
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[tokio::test]
    async fn finding_1_interleaved_streams_keep_their_own_folds() {
        let dir = tempfile::tempdir().unwrap();
        // stderr opens a folded header, stdout prints in between, stderr continues it. The
        // header waits until the sink has seen it; stdout never reaches the log (review round
        // 13), so nothing waits for it.
        let body = format!(
            "echo 'Authorization: Bearer' >&2; {}; echo 'stdout progress'; printf '\\tfoldsecretvalue\\n' >&2",
            wait_for(&dir.path().join("seen-1")),
        );
        let git = Git::new(fake(dir.path(), &format!("{body}; exit 1")));
        let log = Arc::new(Mutex::new(PreparationLog::new()));
        let sink = handshake_sink(log.clone(), dir.path());
        let err = git
            .run(
                "t",
                dir.path(),
                &["fetch"],
                GitOptions {
                    on_line: Some(&sink),
                    ..Default::default()
                },
            )
            .await
            .unwrap_err();
        let text = log.lock().unwrap().render().unwrap();
        assert!(!text.contains("foldsecretvalue"), "{text}");
        // since review round 11 both streams of a run share one state: stdout hides its rest too
        assert!(!text.contains("stdout progress"), "{text}");
        assert!(!err.detail.contains("foldsecretvalue"), "{}", err.detail);
        assert!(!dir.path().join("handshake-timeout").exists());
        // the setup script's two streams too
        let script_dir = tempfile::tempdir().unwrap();
        let script = ProjectScriptSpec {
            id: "s".into(),
            name: "Setup".into(),
            command: format!(
                "echo 'Authorization: Bearer' >&2; {}; echo 'stdout line'; {}; printf '\\tfoldsecretvalue\\n' >&2",
                wait_for(&script_dir.path().join("seen-1")),
                wait_for(&script_dir.path().join("seen-2")),
            ),
            run_on_worktree_create: true,
            run_async: Some(false),
        };
        let log = Arc::new(Mutex::new(PreparationLog::new()));
        let sink = Arc::new(handshake_sink(log.clone(), script_dir.path()));
        let done = run_setup_script(Path::new("/bin/sh"), &script, dir.path(), dir.path(), sink)
            .await
            .unwrap();
        assert_eq!(done.exit_code, Some(0));
        assert!(!script_dir.path().join("handshake-timeout").exists());
        let text = log.lock().unwrap().render().unwrap();
        assert!(!text.contains("foldsecretvalue"), "{text}");
    }

    /// Shell that waits (up to 10 s) for `flag` to exist, and leaves `handshake-timeout` beside
    /// it when it never came (the test then fails: the order was not the one intended).
    pub(super) fn wait_for(flag: &Path) -> String {
        format!(
            "i=0; while [ ! -e '{f}' ] && [ $i -lt 200 ]; do sleep 0.05; i=$((i+1)); done; [ -e '{f}' ] || touch '{t}'",
            f = flag.display(),
            t = flag.with_file_name("handshake-timeout").display(),
        )
    }

    /// A log sink that creates `seen-<n>` in `dir` after its n-th line.
    pub(super) fn handshake_sink(
        log: Arc<Mutex<PreparationLog>>,
        dir: &Path,
    ) -> impl Fn(&str) + Send + Sync + 'static {
        let dir = dir.to_path_buf();
        let seen = std::sync::atomic::AtomicUsize::new(0);
        move |l: &str| {
            log.lock().unwrap().append(l);
            let n = seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            std::fs::write(dir.join(format!("seen-{n}")), "").unwrap();
        }
    }

    #[tokio::test]
    async fn finding_2_a_header_right_after_a_dangling_value_keeps_its_fold() {
        let lines = [
            "Authorization: Bearer",
            "Cookie: a=1",
            " b=cookiesecretvalue",
            "after",
        ];
        let mut log = PreparationLog::new();
        for l in lines {
            log.append(l);
        }
        let text = log.render().unwrap();
        assert!(!text.contains("cookiesecretvalue"), "{text}");
        assert!(text.ends_with("***") && !text.contains("after"), "{text}");
        let joined = lines.join("\n");
        assert!(
            !stderr_summary(&joined)
                .unwrap()
                .contains("cookiesecretvalue")
        );
        let dir = tempfile::tempdir().unwrap();
        let git = Git::new(fake(
            dir.path(),
            &format!("printf '{}\\n' >&2; exit 1", lines.join("\\n")),
        ));
        let out = git
            .run(
                "t",
                dir.path(),
                &["x"],
                GitOptions {
                    allow_non_zero_exit: true,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(!out.stderr.contains("cookiesecretvalue"), "{}", out.stderr);
    }

    #[tokio::test]
    async fn finding_3_a_streamed_blank_line_ends_a_fold() {
        let dir = tempfile::tempdir().unwrap();
        let git = Git::new(fake(
            dir.path(),
            "printf 'Authorization: Bearer abcdefghijklmnop\\r\\n\\r\\n  indented and harmless\\r\\n' >&2; exit 1",
        ));
        let out = git
            .run(
                "t",
                dir.path(),
                &["x"],
                GitOptions {
                    allow_non_zero_exit: true,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(
            !out.stderr.contains("indented and harmless"),
            "{}",
            out.stderr
        );
        assert!(!out.stderr.contains("abcdefghijklmnop"), "{}", out.stderr);
    }
}

mod review_round_8 {
    //! The findings of review round 8 on d7f4418e2d.
    use super::*;
    use crate::worktree::git::{GitOptions, stderr_summary};
    use std::os::unix::fs::PermissionsExt;

    fn through_log(lines: &[&str]) -> String {
        let mut log = PreparationLog::new();
        for l in lines {
            log.append(l);
        }
        log.render().unwrap()
    }

    #[test]
    fn finding_1_a_masked_continuation_can_leave_a_value_pending() {
        for (lines, secret) in [
            (
                &[
                    "Cookie: a=1",
                    " Authorization: Bearer",
                    "secretvalueone",
                    "after",
                ][..],
                "secretvalueone",
            ),
            (
                &["Authorization:", "Bearer", "secretvaluetwo", "after"][..],
                "secretvaluetwo",
            ),
        ] {
            let text = through_log(lines);
            assert!(!text.contains(secret), "{text}");
            assert!(text.ends_with("***") && !text.contains("after"), "{text}");
            assert!(!stderr_summary(&lines.join("\n")).unwrap().contains(secret));
        }
    }

    fn fake(dir: &Path, body: &str) -> PathBuf {
        let p = dir.join("git");
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    /// Runs a fake git; answers its stderr and the preparation log of both streams.
    async fn git_stream(dir: &Path, body: &str) -> (String, String) {
        let git = Git::new(fake(dir, body));
        let log = Arc::new(Mutex::new(PreparationLog::new()));
        let sink = {
            let log = log.clone();
            move |l: &str| log.lock().unwrap().append(l)
        };
        let out = git
            .run(
                "t",
                dir,
                &["x"],
                GitOptions {
                    allow_non_zero_exit: true,
                    on_line: Some(&sink),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let text = log.lock().unwrap().render().unwrap_or_default();
        (out.stderr, text)
    }

    #[tokio::test]
    async fn finding_2_a_header_in_the_dropped_part_of_a_long_line_stays_hidden() {
        let dir = tempfile::tempdir().unwrap();
        // git cuts lines at 64 KB; the header or the dangling value sits past the cut
        for (tail, secret) in [
            (r"Cookie: a=1\n folded-secret-one\n", "folded-secret-one"),
            (
                r"Authorization: Bearer\nsecret-value-two\n",
                "secret-value-two",
            ),
        ] {
            for stream in ["", " >&2"] {
                let body = format!(
                    "{{ head -c 70000 /dev/zero | tr '\\0' x; printf '{tail}'; echo more; echo after; }}{stream}; exit 1"
                );
                let (stderr, log) = git_stream(dir.path(), &body).await;
                assert!(!log.contains(secret), "{stream}: {log}");
                if stream.is_empty() {
                    // stdout never reaches the log
                    assert!(log.is_empty(), "{log}");
                } else {
                    assert!(
                        log.ends_with("***") && !log.contains("after"),
                        "{stream}: {log}"
                    );
                }
                assert!(!stderr.contains(secret), "{stderr}");
            }
        }
        // the setup script cuts lines at 4,096 characters
        for stream in ["", " >&2"] {
            let script = ProjectScriptSpec {
                id: "s".into(),
                name: "Setup".into(),
                command: format!(
                    r"{{ head -c 5000 /dev/zero | tr '\0' x; printf 'Cookie: a=1\n folded-secret-three\nmore\nafter\n'; }}{stream}"
                ),
                run_on_worktree_create: true,
                run_async: Some(false),
            };
            let log = Arc::new(Mutex::new(PreparationLog::new()));
            let sink = {
                let log = log.clone();
                Arc::new(move |l: &str| log.lock().unwrap().append(l))
            };
            run_setup_script(Path::new("/bin/sh"), &script, dir.path(), dir.path(), sink)
                .await
                .unwrap();
            let text = log.lock().unwrap().render().unwrap();
            assert!(!text.contains("folded-secret-three"), "{stream}: {text}");
            assert!(
                text.ends_with("***") && !text.contains("after"),
                "{stream}: {text}"
            );
        }
    }
}

mod review_round_9 {
    //! The findings of review round 9 on 42458e8742: line-by-line tracking of folded and pending
    //! values kept missing cases, so a log now hides everything after a line naming an
    //! authorization or a cookie, and a stream everything after a line cut for length.
    use super::*;
    use crate::worktree::git::{GitOptions, LineSplitter, stderr_summary};
    use crate::worktree::redact::{LineState, redact_log_line};
    use std::os::unix::fs::PermissionsExt;

    fn through_log(lines: &[&str]) -> String {
        let mut log = PreparationLog::new();
        for l in lines {
            log.append(l);
        }
        log.render().unwrap()
    }

    async fn setup_log(dir: &Path, command: String) -> String {
        let script = ProjectScriptSpec {
            id: "s".into(),
            name: "Setup".into(),
            command,
            run_on_worktree_create: true,
            run_async: Some(false),
        };
        let log = Arc::new(Mutex::new(PreparationLog::new()));
        let sink = {
            let log = log.clone();
            Arc::new(move |l: &str| log.lock().unwrap().append(l))
        };
        let done = run_setup_script(Path::new("/bin/sh"), &script, dir, dir, sink)
            .await
            .unwrap();
        assert_eq!(done.exit_code, Some(0));
        log.lock().unwrap().render().unwrap()
    }

    async fn git_log(dir: &Path, body: &str) -> (String, String) {
        let p = dir.join("git");
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        let log = Arc::new(Mutex::new(PreparationLog::new()));
        let sink = {
            let log = log.clone();
            move |l: &str| log.lock().unwrap().append(l)
        };
        let out = Git::new(p)
            .run(
                "t",
                dir,
                &["x"],
                GitOptions {
                    allow_non_zero_exit: true,
                    on_line: Some(&sink),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let text = log.lock().unwrap().render().unwrap();
        (out.stderr, text)
    }

    #[tokio::test]
    async fn finding_1_a_name_kept_whole_before_the_cut() {
        let dir = tempfile::tempdir().unwrap();
        // the kept part ends exactly with " Authorization"; the colon is dropped
        let text = setup_log(
            dir.path(),
            r"{ head -c 4082 /dev/zero | tr '\0' x; printf ' Authorization: Bearer\nsecretvalue\n'; } >&2".into(),
        )
        .await;
        assert!(!text.contains("secretvalue"), "{text}");
        let (stderr, text) = git_log(
            dir.path(),
            r"{ head -c 65522 /dev/zero | tr '\0' x; printf ' Authorization: Bearer\nsecretvalue\n'; } >&2; exit 1",
        )
        .await;
        assert!(!text.contains("secretvalue"), "{text}");
        assert!(!stderr.contains("secretvalue"), "{stderr}");
    }

    #[test]
    fn finding_2_several_continuations_after_a_scheme() {
        let lines = [
            "Authorization:",
            "Bearer",
            " secret-one",
            "",
            " secret-two",
            "secret-three",
        ];
        let text = through_log(&lines);
        for s in ["secret-one", "secret-two", "secret-three"] {
            assert!(!text.contains(s), "{text}");
            assert!(!stderr_summary(&lines.join("\n")).unwrap().contains(s));
        }
    }

    #[tokio::test]
    async fn finding_3_an_escape_across_the_cut() {
        let dir = tempfile::tempdir().unwrap();
        let text = setup_log(
            dir.path(),
            r"head -c 4094 /dev/zero | tr '\0' x; printf '\033[31m Authorization: Bearer\nsecretvalue\n'".into(),
        )
        .await;
        assert!(!text.contains("secretvalue"), "{text}");
    }

    #[tokio::test]
    async fn finding_4_a_name_split_by_terminal_controls() {
        let dir = tempfile::tempdir().unwrap();
        // past the cut
        let text = setup_log(
            dir.path(),
            r"head -c 4096 /dev/zero | tr '\0' x; printf ' Authori\033[31mzation: Bearer\nsecretvalue\n'".into(),
        )
        .await;
        assert!(!text.contains("secretvalue"), "{text}");
        // and on a line of its own, for git; each case on a fresh stream
        for (body, secret) in [
            (
                r"printf 'Authori\033[31mzation: Bearer\nsecretvalue\n' >&2; exit 1",
                "secretvalue",
            ),
            (
                r"printf 'Author\342\200\213ization: Bearer samelinesecret\n' >&2; exit 1",
                "samelinesecret",
            ),
        ] {
            let (stderr, text) = git_log(dir.path(), body).await;
            assert!(!text.contains(secret), "{text}");
            assert!(!stderr.contains(secret), "{stderr}");
        }
    }

    #[tokio::test]
    async fn finding_5_unicode_case_folding() {
        // U+212A KELVIN SIGN folds to k: in the dropped part of a cut line
        let dir = tempfile::tempdir().unwrap();
        let text = setup_log(
            dir.path(),
            r"head -c 4096 /dev/zero | tr '\0' x; printf 'Coo\342\204\252ie: a=1\n folded-secret\n'".into(),
        )
        .await;
        assert!(!text.contains("folded-secret"), "{text}");
        // and on a line of its own: the line itself and what follows
        let mut state = LineState::default();
        assert_eq!(
            redact_log_line("Coo\u{212A}ie: a=1secret", &mut state),
            "***"
        );
        assert_eq!(redact_log_line(" folded-secret", &mut state), "***");
    }

    #[test]
    fn a_cut_line_hides_the_rest_of_its_stream_only() {
        let mut splitter = LineSplitter::new(8);
        let mut got = Vec::new();
        splitter.push(b"0123456789\nnext\n", &mut |l, cut| {
            got.push((l.to_string(), cut))
        });
        assert_eq!(
            got,
            [("01234567…".to_string(), true), ("next".to_string(), false)]
        );
    }
}

mod review_round_10 {
    //! The findings of review round 10 on c12689b42c.
    use super::*;
    use crate::worktree::git::{GitOptions, stderr_summary};
    use std::os::unix::fs::PermissionsExt;

    fn through_log(lines: &[&str]) -> String {
        let mut log = PreparationLog::new();
        for l in lines {
            log.append(l);
        }
        log.render().unwrap()
    }

    /// A fake git printing `body` to stderr and failing: the log, the kept stderr of a run that
    /// accepts the failure, and the error detail of one that does not.
    async fn git_outputs(dir: &Path, body: &str) -> [String; 3] {
        let p = dir.join("git");
        std::fs::write(&p, format!("#!/bin/sh\nprintf '{body}' >&2; exit 1\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        let git = Git::new(p);
        let log = Arc::new(Mutex::new(PreparationLog::new()));
        let sink = {
            let log = log.clone();
            move |l: &str| log.lock().unwrap().append(l)
        };
        let out = git
            .run(
                "t",
                dir,
                &["x"],
                GitOptions {
                    allow_non_zero_exit: true,
                    on_line: Some(&sink),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let err = git
            .run("t", dir, &["x"], GitOptions::default())
            .await
            .unwrap_err();
        let text = log.lock().unwrap().render().unwrap_or_default();
        [text, out.stderr, err.detail]
    }

    #[tokio::test]
    async fn finding_1_a_line_naming_a_credential_is_hidden_whole() {
        let dir = tempfile::tempdir().unwrap();
        for (body, secret) in [
            (
                r"HTTP_COOKIE=session=zq7verylongvalue\n",
                "zq7verylongvalue",
            ),
            (r"HTTP_AUTHORIZATION=Weird opaquevalue\n", "opaquevalue"),
        ] {
            for got in git_outputs(dir.path(), body).await {
                assert!(!got.contains(secret), "{got}");
            }
            assert!(!through_log(&[body.trim_end_matches(r"\n")]).contains(secret));
        }
    }

    #[tokio::test]
    async fn finding_2_a_terminal_title_cannot_split_a_name() {
        let dir = tempfile::tempdir().unwrap();
        for body in [
            // a complete OSC (BEL and ST endings)
            r"Authori\033]0;title\007zation: Bearer\nzq7opaquevalue\n",
            r"Authori\033]0;title\033\\zation: Bearer\nzq7opaquevalue\n",
            // an incomplete one: the line is hidden with the rest
            r"Authori\033]0;title zation: Bearer\nzq7opaquevalue\n",
        ] {
            for got in git_outputs(dir.path(), body).await {
                assert!(!got.contains("zq7opaquevalue"), "{body}: {got}");
            }
        }
        let script = ProjectScriptSpec {
            id: "s".into(),
            name: "Setup".into(),
            command: r"printf 'Authori\033]0;title\007zation: Bearer\nzq7opaquevalue\n'".into(),
            run_on_worktree_create: true,
            run_async: Some(false),
        };
        let log = Arc::new(Mutex::new(PreparationLog::new()));
        let sink = {
            let log = log.clone();
            Arc::new(move |l: &str| log.lock().unwrap().append(l))
        };
        run_setup_script(Path::new("/bin/sh"), &script, dir.path(), dir.path(), sink)
            .await
            .unwrap();
        let text = log.lock().unwrap().render().unwrap();
        assert!(!text.contains("zq7opaquevalue"), "{text}");
    }

    #[test]
    fn finding_3_every_credential_name_and_escaped_names() {
        for lines in [
            &["password:", "hunter2value"][..],
            &["  access_token =", "hunter2value"][..],
            &["client-secret", "hunter2value"][..],
            &[r#"{"\u0061uthorization":"#, "hunter2value"][..],
            &["x-api%2Dkey:", "hunter2value"][..],
        ] {
            let text = through_log(lines);
            assert!(!text.contains("hunter2value"), "{lines:?}: {text}");
            assert!(
                !stderr_summary(&lines.join("\n"))
                    .unwrap()
                    .contains("hunter2value")
            );
        }
    }

    #[test]
    fn finding_4_a_line_too_long_to_scan_hides_the_rest() {
        let mut log = PreparationLog::new();
        log.append(&format!(
            "{}-----BEGIN RSA PRIVATE KEY-----",
            "x".repeat(300_000)
        ));
        log.append("zq7keybody");
        let text = log.render().unwrap();
        assert!(!text.contains("zq7keybody"), "{text}");
    }

    #[test]
    fn git_sign_in_failures_still_explain_the_failure() {
        let text = through_log(&[
            "fatal: could not read Password for 'https://jun@github.com': terminal prompts disabled",
            "anything after",
        ]);
        assert_eq!(
            text,
            "fatal: could not read Password for 'https://github.com': terminal prompts disabled\n***"
        );
        let line = "remote: Support for password authentication was removed on August 13, 2021.";
        assert_eq!(through_log(&[line, "then"]), format!("{line}\n***"));
        // a line naming a credential that is not one of these is hidden whole
        assert_eq!(
            through_log(&["fatal: could not read Password: hunter2value"]),
            "***"
        );
        let text = through_log(&[
            "fatal: Authentication failed for 'https://jun:pw123456@github.com/x.git/'",
        ]);
        assert_eq!(
            text,
            "fatal: Authentication failed for 'https://github.com'"
        );
    }
}

mod review_round_11 {
    //! The findings of review round 11 on 17eb11005f.
    use super::review_round_7::{handshake_sink, wait_for};
    use super::*;
    use crate::worktree::git::GitOptions;
    use std::os::unix::fs::PermissionsExt;

    fn through_log(lines: &[&str]) -> String {
        let mut log = PreparationLog::new();
        for l in lines {
            log.append(l);
        }
        log.render().unwrap()
    }

    #[test]
    fn finding_1_a_sign_in_failure_keeps_only_the_url_origin() {
        for (line, kept) in [
            (
                "fatal: Authentication failed for 'https://example.invalid/repo?api%2Dkey=zq7opaque'",
                "fatal: Authentication failed for 'https://example.invalid'",
            ),
            (
                "fatal: could not read Password for 'https://u:zq7opaque@example.invalid:8443/x?token=zq7opaque': terminal prompts disabled",
                "fatal: could not read Password for 'https://example.invalid:8443': terminal prompts disabled",
            ),
        ] {
            assert_eq!(through_log(&[line]), kept);
        }
    }

    #[test]
    fn finding_3_remote_messages_match_whole() {
        let text =
            through_log(&["remote: Invalid username or password. HTTP_COOKIE=session=zq7opaque"]);
        assert_eq!(text, "***");
    }

    #[tokio::test]
    async fn finding_2_one_stream_hiding_hides_the_other() {
        let dir = tempfile::tempdir().unwrap();
        // stdout prints the prompt, then stderr the value. Stdout never reaches the log (review
        // round 13) but shares the run's redaction state; git gives no signal when it has read
        // a chunk, so the value waits a second.
        let body = "echo 'password:'; sleep 1; echo 'zq7opaque' >&2; exit 1";
        let p = dir.path().join("git");
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        let log = Arc::new(Mutex::new(PreparationLog::new()));
        let sink = handshake_sink(log.clone(), dir.path());
        let err = Git::new(p)
            .run(
                "t",
                dir.path(),
                &["x"],
                GitOptions {
                    on_line: Some(&sink),
                    ..Default::default()
                },
            )
            .await
            .unwrap_err();
        let text = log.lock().unwrap().render().unwrap();
        assert!(!text.contains("zq7opaque"), "{text}");
        assert!(!err.detail.contains("zq7opaque"), "{}", err.detail);
        // a line cut on stdout, then a value on stderr
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("git");
        std::fs::write(
            &p,
            "#!/bin/sh\n{ head -c 70000 /dev/zero | tr '\\0' x; echo; }; sleep 1; echo 'zq7opaque' >&2; exit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        let log = Arc::new(Mutex::new(PreparationLog::new()));
        let sink = handshake_sink(log.clone(), dir.path());
        let out = Git::new(p)
            .run(
                "t",
                dir.path(),
                &["x"],
                GitOptions {
                    allow_non_zero_exit: true,
                    on_line: Some(&sink),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let text = log.lock().unwrap().render().unwrap_or_default();
        assert!(!text.contains("zq7opaque"), "{text}");
        assert!(!out.stderr.contains("zq7opaque"), "{}", out.stderr);
        // the setup script's two streams
        let script_dir = tempfile::tempdir().unwrap();
        let script = ProjectScriptSpec {
            id: "s".into(),
            name: "Setup".into(),
            command: format!(
                "echo 'password:'; {}; echo 'zq7opaque' >&2",
                wait_for(&script_dir.path().join("seen-1"))
            ),
            run_on_worktree_create: true,
            run_async: Some(false),
        };
        let log = Arc::new(Mutex::new(PreparationLog::new()));
        let sink = Arc::new(handshake_sink(log.clone(), script_dir.path()));
        let done = run_setup_script(Path::new("/bin/sh"), &script, dir.path(), dir.path(), sink)
            .await
            .unwrap();
        assert_eq!(done.exit_code, Some(0));
        assert!(!script_dir.path().join("handshake-timeout").exists());
        let text = log.lock().unwrap().render().unwrap();
        assert!(!text.contains("zq7opaque"), "{text}");
    }

    #[tokio::test]
    async fn finding_4_reuse_never_overwrites_an_ignored_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = repo(dir.path(), "project");
        std::fs::write(root.join(".git/info/exclude"), "local.conf\n").unwrap();
        let git = Git::default();
        let (_l, sink) = collect();
        let mut inp = input(&root, dir.path(), "wt");
        inp.path = Some(dir.path().join("wt"));
        let created = create_worktree(&git, &inp, &sink).await.unwrap();
        release_worktree(&git, &root, &created).await;
        // an ignored local file in the worktree, then main starts tracking the same path
        std::fs::write(created.path.join("local.conf"), "mine\n").unwrap();
        std::fs::write(root.join("local.conf"), "base\n").unwrap();
        sh(&root, &["add", "-f", "local.conf"]);
        sh(&root, &["commit", "-q", "-m", "track local.conf"]);
        inp.reuse_existing_branch = true;
        let result = create_worktree(&git, &inp, &sink).await;
        assert!(result.is_err(), "{result:?}");
        assert_eq!(
            std::fs::read_to_string(created.path.join("local.conf")).unwrap(),
            "mine\n"
        );
    }
}

mod review_round_12 {
    //! The findings of review round 12 on 501718ca23.
    use super::*;
    use crate::worktree::git::GitOptions;
    use std::os::unix::fs::PermissionsExt;

    async fn git_outputs(dir: &Path, script: &str) -> [String; 3] {
        let p = dir.join("git");
        std::fs::write(&p, format!("#!/bin/sh\n{script}\nexit 1\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        let git = Git::new(p);
        let log = Arc::new(Mutex::new(PreparationLog::new()));
        let sink = {
            let log = log.clone();
            move |l: &str| log.lock().unwrap().append(l)
        };
        let out = git
            .run(
                "t",
                dir,
                &["x"],
                GitOptions {
                    allow_non_zero_exit: true,
                    on_line: Some(&sink),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let err = git
            .run("t", dir, &["x"], GitOptions::default())
            .await
            .unwrap_err();
        let text = log.lock().unwrap().render().unwrap_or_default();
        [text, out.stderr, err.detail]
    }

    #[tokio::test]
    async fn finding_1_every_sign_in_failure_is_rebuilt() {
        let dir = tempfile::tempdir().unwrap();
        for (line, kept) in [
            (
                "fatal: Authentication failed for 'https://example.invalid/repo?sig=zq7opaque'",
                "fatal: Authentication failed for 'https://example.invalid'",
            ),
            (
                "fatal: could not read Username for 'https://example.invalid/zq7opaque/x': terminal prompts disabled",
                "fatal: could not read Username for 'https://example.invalid': terminal prompts disabled",
            ),
        ] {
            let mut log = PreparationLog::new();
            log.append(line);
            assert_eq!(log.render().unwrap(), kept);
            for got in git_outputs(dir.path(), &format!("echo \"{line}\" >&2")).await {
                assert!(!got.contains("zq7opaque"), "{got}");
            }
        }
    }

    #[tokio::test]
    async fn finding_2_an_unfinished_prompt_hides_the_other_stream() {
        let dir = tempfile::tempdir().unwrap();
        // git: the prompt stays unfinished on stdout; the value comes on stderr. Git gives no
        // signal when it has read a chunk, so the value waits a second (the prompt is one write).
        for got in git_outputs(
            dir.path(),
            "printf 'password: '; sleep 1; echo zq7opaque >&2",
        )
        .await
        {
            assert!(!got.contains("zq7opaque"), "{got}");
        }
        // the setup script's streams share one pipe, so its output keeps its order without
        // waiting: run it many times, the value never shows
        for i in 0..20 {
            for command in [
                "printf 'password: '; echo zq7opaque >&2",
                "echo 'password:'; echo zq7opaque >&2",
            ] {
                let script = ProjectScriptSpec {
                    id: "s".into(),
                    name: "Setup".into(),
                    command: command.into(),
                    run_on_worktree_create: true,
                    run_async: Some(false),
                };
                let log = Arc::new(Mutex::new(PreparationLog::new()));
                let sink = {
                    let log = log.clone();
                    Arc::new(move |l: &str| log.lock().unwrap().append(l))
                };
                let done =
                    run_setup_script(Path::new("/bin/sh"), &script, dir.path(), dir.path(), sink)
                        .await
                        .unwrap();
                assert_eq!(done.exit_code, Some(0));
                let text = log.lock().unwrap().render().unwrap_or_default();
                // the prompt line and what follows show as one hidden run
                assert_eq!(text, "***", "run {i} {command}");
            }
        }
    }
}

mod review_round_13 {
    //! The findings of review round 13 on 7c5e5cf135.
    use super::*;
    use crate::worktree::git::GitOptions;
    use std::os::unix::fs::PermissionsExt;

    fn through_log(line: &str) -> String {
        let mut log = PreparationLog::new();
        log.append(line);
        log.render().unwrap()
    }

    #[test]
    fn finding_1_the_origin_ends_at_the_authority() {
        for (url, origin) in [
            (
                "https://example.invalid?sig=alice@zq7opaque",
                "https://example.invalid",
            ),
            (
                "https://example.invalid#frag@zq7opaque",
                "https://example.invalid",
            ),
            (
                "https://user:pw@example.invalid:8443/a@zq7opaque",
                "https://example.invalid:8443",
            ),
            ("https://zq7opaque", "https://zq7opaque"),
            ("https://exa mple.invalid/", "<url>"),
        ] {
            assert_eq!(
                through_log(&format!("fatal: Authentication failed for '{url}'")),
                format!("fatal: Authentication failed for '{origin}'")
            );
        }
    }

    #[tokio::test]
    async fn finding_2_git_stdout_never_reaches_the_log() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("git");
        // a value on stdout first, then anything on stderr: the value is machine output only
        std::fs::write(
            &p,
            "#!/bin/sh\necho zq7opaque\necho 'password:' >&2\necho zq7second >&2\nexit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        let git = Git::new(p);
        let log = Arc::new(Mutex::new(PreparationLog::new()));
        let sink = {
            let log = log.clone();
            move |l: &str| log.lock().unwrap().append(l)
        };
        let out = git
            .run(
                "t",
                dir.path(),
                &["x"],
                GitOptions {
                    allow_non_zero_exit: true,
                    on_line: Some(&sink),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(
            out.stdout.trim(),
            "zq7opaque",
            "the caller still reads stdout"
        );
        let err = git
            .run("t", dir.path(), &["x"], GitOptions::default())
            .await
            .unwrap_err();
        let text = log.lock().unwrap().render().unwrap();
        for got in [&text, &out.stderr, &err.detail] {
            assert!(
                !got.contains("zq7opaque") && !got.contains("zq7second"),
                "{got}"
            );
        }
    }

    #[tokio::test]
    async fn finding_3_a_background_child_outlives_the_setup_run() {
        let dir = tempfile::tempdir().unwrap();
        let alive = dir.path().join("alive");
        let script = ProjectScriptSpec {
            id: "s".into(),
            name: "Setup".into(),
            // writes after the run has ended (1 s drain), then proves it is still running
            command: format!(
                "( sleep 2; echo late; echo late again >&2; sleep 1; touch '{}' ) & echo started",
                alive.display()
            ),
            run_on_worktree_create: true,
            run_async: Some(false),
        };
        let log = Arc::new(Mutex::new(PreparationLog::new()));
        let sink = {
            let log = log.clone();
            Arc::new(move |l: &str| log.lock().unwrap().append(l))
        };
        let done = run_setup_script(Path::new("/bin/sh"), &script, dir.path(), dir.path(), sink)
            .await
            .unwrap();
        assert_eq!(done.exit_code, Some(0));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !alive.exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "the background child died writing to a closed pipe"
            );
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let text = log.lock().unwrap().render().unwrap();
        assert_eq!(text, "started", "later output is read but not logged");
    }

    #[test]
    fn p2_only_known_reasons_are_kept() {
        assert_eq!(
            through_log(
                "fatal: could not read Password for 'https://example.invalid': opaque reason words"
            ),
            "***"
        );
    }
}

mod review_round_14 {
    //! The findings of review round 14 on 3f77555bc8.
    use super::*;
    use crate::worktree::git::GitOptions;
    use std::os::unix::fs::PermissionsExt;

    fn fake(dir: &Path, body: &str) -> Git {
        let p = dir.join("git");
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        Git::new(p)
    }

    #[tokio::test]
    async fn finding_1_every_url_is_cut_to_its_origin() {
        let dir = tempfile::tempdir().unwrap();
        let git = fake(
            dir.path(),
            "echo \"fatal: unable to access 'http://127.0.0.1:1/repo?sig=zq7opaque/'\" >&2; exit 128",
        );
        let log = Arc::new(Mutex::new(PreparationLog::new()));
        let sink = {
            let log = log.clone();
            move |l: &str| log.lock().unwrap().append(l)
        };
        let out = git
            .run(
                "t",
                dir.path(),
                &["x"],
                GitOptions {
                    allow_non_zero_exit: true,
                    on_line: Some(&sink),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let err = git
            .run("t", dir.path(), &["x"], GitOptions::default())
            .await
            .unwrap_err();
        let text = log.lock().unwrap().render().unwrap();
        // since review round 16 a URL with a query ends the line
        // since review round 17 a URL line keeps its first plain words and URL origins only
        assert_eq!(text, "fatal: unable to access http://127.0.0.1:1 …");
        for got in [&text, &out.stderr, &err.detail] {
            assert!(!got.contains("zq7opaque"), "{got}");
        }
    }

    #[tokio::test]
    async fn finding_2_a_hook_writes_both_streams_to_git_stderr_in_order() {
        // Git runs hooks with their stdout on its stderr, so a hook's prompt and value reach
        // the log through one pipe in the order written: no reader can reorder them.
        let dir = tempfile::tempdir().unwrap();
        let root = repo(dir.path(), "project");
        let hook = root.join(".git/hooks/post-checkout");
        std::fs::write(&hook, "#!/bin/sh\necho 'password:'\necho zq7opaque\n").unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        let log = Arc::new(Mutex::new(PreparationLog::new()));
        let sink = {
            let log = log.clone();
            move |l: &str| log.lock().unwrap().append(l)
        };
        let out = Git::default()
            .run(
                "t",
                &root,
                &["checkout", "-q", "-b", "hooked"],
                GitOptions {
                    on_line: Some(&sink),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(
            !out.stdout.contains("zq7opaque"),
            "the hook's stdout is git's stderr"
        );
        let text = log.lock().unwrap().render().unwrap();
        assert_eq!(text, "***");
        assert!(!out.stderr.contains("zq7opaque"), "{}", out.stderr);
    }

    #[tokio::test]
    async fn finding_3_stdout_not_read_to_its_end_is_incomplete() {
        let dir = tempfile::tempdir().unwrap();
        // git exits; something it started holds stdout open past the drain window
        let git = fake(dir.path(), "( sleep 4; echo late ) & echo partial; exit 0");
        let err = git.stdout("t", dir.path(), &["x"]).await.unwrap_err();
        assert_eq!(err.reason, GitFailureReason::OutputIncomplete, "{err:?}");
    }

    #[tokio::test]
    async fn finding_4_a_child_git_left_running_never_gets_sigpipe() {
        let dir = tempfile::tempdir().unwrap();
        let alive = dir.path().join("alive");
        let git = fake(
            dir.path(),
            &format!(
                "( sleep 3; echo late; echo late >&2; sleep 1; touch '{}' ) & exit 0",
                alive.display()
            ),
        );
        let out = git
            .run("t", dir.path(), &["x"], GitOptions::default())
            .await
            .unwrap();
        assert!(out.success());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !alive.exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "the child died writing to a closed pipe"
            );
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }
}

mod review_round_15 {
    //! The findings of review round 15 on 43e3e786f2.
    use super::*;
    use crate::worktree::git::{GitOptions, pump};
    use std::os::unix::fs::PermissionsExt;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    async fn outputs(dir: &Path, line: &str) -> [String; 3] {
        let p = dir.join("git");
        std::fs::write(&p, "#!/bin/sh\nprintf '%s\\n' \"$LINE\" >&2\nexit 128\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        let git = Git::new(p);
        let env = vec![("LINE".to_string(), line.to_string())];
        let log = Arc::new(Mutex::new(PreparationLog::new()));
        let sink = {
            let log = log.clone();
            move |l: &str| log.lock().unwrap().append(l)
        };
        let out = git
            .run(
                "t",
                dir,
                &["x"],
                GitOptions {
                    env: env.clone(),
                    allow_non_zero_exit: true,
                    on_line: Some(&sink),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let err = git
            .run(
                "t",
                dir,
                &["x"],
                GitOptions {
                    env,
                    ..Default::default()
                },
            )
            .await
            .unwrap_err();
        let text = log.lock().unwrap().render().unwrap_or_default();
        [text, out.stderr, err.detail]
    }

    #[tokio::test]
    async fn finding_1_urls_in_any_case_and_broken_urls_keep_nothing() {
        let dir = tempfile::tempdir().unwrap();
        for line in [
            "fatal: unable to access 'HTTPS://example.invalid/repo?sig=zq7opaque'",
            "fatal: unable to access 'Https://example.invalid/repo#zq7opaque'",
            "fatal: unable to access 'https://example.invalid/re po?sig=zq7opaque'",
            "fatal: unable to access 'https://example.invalid/repo'?sig=zq7opaque",
            "fatal: unable to access https://example.invalid/x sig=zq7opaque",
        ] {
            for got in outputs(dir.path(), line).await {
                assert!(!got.contains("zq7opaque"), "{line}: {got}");
            }
        }
    }

    /// Hands out `data` once, then fails (or ends) as told.
    struct Reader {
        steps: Vec<std::io::Result<Vec<u8>>>,
    }
    impl tokio::io::AsyncRead for Reader {
        fn poll_read(
            mut self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            if self.steps.is_empty() {
                return Poll::Ready(Ok(()));
            }
            match self.steps.remove(0) {
                Ok(bytes) => {
                    buf.put_slice(&bytes);
                    Poll::Ready(Ok(()))
                }
                Err(e) => Poll::Ready(Err(e)),
            }
        }
    }

    async fn pumped(steps: Vec<std::io::Result<Vec<u8>>>) -> Vec<Vec<u8>> {
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        pump(&mut Reader { steps }, false, tx).await;
        let mut got = Vec::new();
        while let Some((_, chunk)) = rx.recv().await {
            got.push(chunk);
        }
        got
    }

    #[tokio::test]
    async fn finding_2_a_failed_read_is_no_end_of_output() {
        use std::io::{Error, ErrorKind};
        // data, then a failure: no end mark, so the output stays unfinished
        assert_eq!(
            pumped(vec![Ok(b"partial".to_vec()), Err(Error::other("gone"))]).await,
            vec![b"partial".to_vec()]
        );
        // an interrupted read is retried; a clean end is marked
        assert_eq!(
            pumped(vec![
                Ok(b"a".to_vec()),
                Err(Error::from(ErrorKind::Interrupted)),
                Ok(b"b".to_vec()),
            ])
            .await,
            vec![b"a".to_vec(), b"b".to_vec(), Vec::new()]
        );
    }

    #[test]
    fn p2_an_unknown_could_not_read_form_is_masked() {
        for line in [
            "fatal: could not read Username for 'https://example.invalid/zq7opaque': something odd",
            "fatal: could not read Password for 'https://example.invalid': zq7opaque",
        ] {
            let mut log = PreparationLog::new();
            log.append(line);
            assert_eq!(log.render().unwrap(), "***", "{line}");
        }
    }

    #[tokio::test]
    async fn p3_a_hook_writes_both_its_streams_to_git_stderr_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let root = repo(dir.path(), "project");
        let hook = root.join(".git/hooks/post-checkout");
        std::fs::write(
            &hook,
            "#!/bin/sh\necho hook-out-1\necho hook-err-2 >&2\necho hook-out-3\n",
        )
        .unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        let out = Git::default()
            .run(
                "t",
                &root,
                &["checkout", "-q", "-b", "hooked"],
                GitOptions::default(),
            )
            .await
            .unwrap();
        assert_eq!(out.stdout, "");
        let lines: Vec<&str> = out.stderr.lines().collect();
        assert_eq!(lines, ["hook-out-1", "hook-err-2", "hook-out-3"]);
    }
}

mod review_round_16 {
    //! The findings of review round 16 on 852f5f2698.
    use super::*;

    fn through_log(line: &str) -> String {
        let mut log = PreparationLog::new();
        log.append(line);
        log.render().unwrap()
    }

    #[test]
    fn finding_1_quoted_or_spaced_query_values_keep_nothing() {
        for line in [
            r#"fatal: unable to access 'https://example.invalid/repo?sig="zq7opaque"'"#,
            "fatal: unable to access 'https://example.invalid/repo?sig= zq7opaque'",
            r#"fatal: unable to access https://example.invalid/repo sig="zq7opaque""#,
            "fatal: unable to access https://example.invalid/repo sig= zq7opaque",
            "fatal: unable to access https://example.invalid/repo#frag zq7opaque",
        ] {
            let text = through_log(line);
            assert!(!text.contains("zq7opaque"), "{line}: {text}");
            assert!(
                !crate::worktree::git::stderr_summary(line)
                    .unwrap()
                    .contains("zq7opaque")
            );
        }
    }

    #[test]
    fn a_plain_url_line_keeps_its_words_and_key_names() {
        assert_eq!(
            through_log("remote ref=main at https://example.invalid/x.git is gone"),
            "https://example.invalid …"
        );
        assert_eq!(
            through_log("cloning https://example.invalid into place"),
            "https://example.invalid …"
        );
    }
}

mod review_round_17 {
    //! The findings of review round 17 on f4a9aa581c.
    use super::*;
    use crate::worktree::git::stderr_summary;
    use crate::worktree::redact::{LineState, redact_log_line};

    fn through_log(line: &str) -> String {
        let mut log = PreparationLog::new();
        log.append(line);
        log.render().unwrap()
    }

    #[test]
    fn finding_1_and_2_values_before_or_inside_a_url_keep_nothing() {
        for line in [
            r#"fetch sig="zq7opaque" from https://example.invalid/repo"#,
            "fetch sig= zq7opaque from https://example.invalid/repo",
            "fatal: unable to access 'https://u:'zq7opaque'@example.invalid/repo'",
            "fatal: unable to access 'https://u: zq7opaque@example.invalid/repo'",
            "zq7opaque ://broken then https://example.invalid/",
        ] {
            let text = through_log(line);
            assert!(!text.contains("zq7opaque"), "{line}: {text}");
            assert!(
                !stderr_summary(line).unwrap().contains("zq7opaque"),
                "{line}"
            );
        }
    }

    #[test]
    fn finding_3_thousands_of_urls_on_one_line() {
        let line = "https://x ".repeat(6_000);
        assert!(line.len() < 64 * 1024);
        let started = std::time::Instant::now();
        let text = through_log(&line);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        assert_eq!(text, "https://x https://x https://x https://x …");
    }

    #[test]
    fn a_line_redacted_twice_reads_the_same() {
        for line in [
            "fatal: unable to access 'https://example.invalid/repo?sig=zq7': error",
            "fatal: repository 'https://example.invalid/x/' not found",
        ] {
            let once = redact_log_line(line, &mut LineState::default());
            let twice = redact_log_line(&once, &mut LineState::default());
            assert_eq!(once, twice);
        }
    }
}

mod review_round_18 {
    //! The findings of review round 18 on 45849d2a06.
    use super::*;
    use crate::worktree::git::stderr_summary;
    use crate::worktree::redact::{LineState, redact_log_line};

    fn through_log(line: &str) -> String {
        let mut log = PreparationLog::new();
        log.append(line);
        log.render().unwrap()
    }

    #[test]
    fn finding_1_a_url_line_keeps_only_fixed_words() {
        for line in [
            "fetch sig correcthorse from https://example.invalid/repo",
            "correcthorse https://example.invalid",
            "fatal: correcthorse https://example.invalid",
        ] {
            assert!(!through_log(line).contains("correcthorse"), "{line}");
            assert!(
                !stderr_summary(line).unwrap().contains("correcthorse"),
                "{line}"
            );
        }
        assert_eq!(
            through_log(
                "fatal: unable to access 'https://example.invalid/x.git/': Could not resolve host"
            ),
            "fatal: unable to access https://example.invalid …"
        );
        assert_eq!(
            through_log("fatal: repository 'https://example.invalid/x/' not found"),
            "fatal: repository https://example.invalid …"
        );
    }

    #[test]
    fn p2_a_second_pass_never_brings_anything_back() {
        // exact outputs of a first and a second pass: the second keeps or drops, never adds
        for (line, once_want, twice_want) in [
            (
                "fatal: https://u: broken https://example.invalid/x",
                "fatal: https://example.invalid …",
                "fatal: https://example.invalid …",
            ),
            (
                "fatal: https://ghp_0123456789abcdefghij.example/x",
                "fatal: …",
                "fatal: …",
            ),
            (
                "error: https://example.invalid/?sig=zq7opaque",
                "error: https://example.invalid …",
                "error: https://example.invalid …",
            ),
            (
                "fatal: Authentication failed for 'https://sk-abcdefghijklmnop.example/'",
                "fatal: Authentication failed for 'https://***.example'",
                "fatal: Authentication failed for '<url>'",
            ),
        ] {
            let once = redact_log_line(line, &mut LineState::default());
            let twice = redact_log_line(&once, &mut LineState::default());
            assert_eq!(once, once_want, "{line}");
            assert_eq!(twice, twice_want, "{line}");
        }
    }

    #[tokio::test]
    async fn p2_cancel_stops_logging_a_writer_outside_the_group() {
        // The writer needs perl's setpgrp to leave the script's process group; macOS and the
        // Linux build hosts have it. Without it the test cannot isolate the guard: say so.
        let perl = std::process::Command::new("perl")
            .args(["-e", "setpgrp(0,0); exit 0"])
            .status();
        if !perl.is_ok_and(|s| s.success()) {
            eprintln!("SKIPPED: perl with setpgrp is not available on this host");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        // perl leaves the script's process group, so killing the group does not stop it: only
        // the logging guard keeps its late lines out of the log
        let script = ProjectScriptSpec {
            id: "s".into(),
            name: "Setup".into(),
            command: "perl -e 'setpgrp(0,0); $|=1; print \"first\\n\"; sleep 2; print \"late\\n\" for 1..3; sleep 1' & sleep 30".into(),
            run_on_worktree_create: true,
            run_async: Some(false),
        };
        let log = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = {
            let log = log.clone();
            Arc::new(move |l: &str| log.lock().unwrap().push(l.to_string()))
        };
        let root = dir.path().to_path_buf();
        let run = tokio::spawn(async move {
            run_setup_script(Path::new("/bin/sh"), &script, &root, &root, sink).await
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while log.lock().unwrap().is_empty() {
            assert!(std::time::Instant::now() < deadline, "no first line");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        run.abort();
        let _ = run.await;
        // the writer prints its late lines after the cancel, into a pipe still being read
        tokio::time::sleep(std::time::Duration::from_secs(4)).await;
        assert_eq!(*log.lock().unwrap(), vec!["first".to_string()]);
    }
}

mod review_round_19 {
    //! The findings of review round 19 on e6383165ac.
    use super::*;
    use crate::worktree::git::stderr_summary;

    #[test]
    fn finding_1_a_rebuilt_sign_in_failure_still_masks_a_token_shaped_host() {
        for line in [
            "fatal: Authentication failed for 'https://sk-abcdefghijklmnop.example/'",
            "fatal: could not read Username for 'https://sk-abcdefghijklmnop.example': terminal prompts disabled",
            "fatal: could not read Password for 'https://ghp_0123456789abcdefghij.example': terminal prompts disabled",
        ] {
            let mut log = PreparationLog::new();
            log.append(line);
            let text = log.render().unwrap();
            for got in [text, stderr_summary(line).unwrap()] {
                assert!(
                    !got.contains("abcdefghijklmnop") && !got.contains("0123456789abcdefghij"),
                    "{line}: {got}"
                );
            }
        }
    }
}

mod parallel_worktrees {
    //! PRD part5/parallel-worktrees §1-3 and part5/mcp §6 (owner decisions 2026-11-29).
    use super::*;
    use crate::worktree::attach::check_worktree_path;
    use crate::worktree::create::test_hooks::DISK_SPACE;
    use crate::worktree::include::{MAX_PATTERNS, copy_worktree_include, read_patterns};
    use crate::worktree::space::{DiskSpace, SpaceLevel, level};

    const GIB: u64 = 1 << 30;

    #[test]
    fn space_levels_follow_v1_both_limits() {
        let tb = Some(1000 * GIB);
        assert!(matches!(
            level(DiskSpace {
                available: 10 * GIB,
                total: tb
            }),
            SpaceLevel::Critical(_)
        ));
        assert!(matches!(
            level(DiskSpace {
                available: 40 * GIB,
                total: tb
            }),
            SpaceLevel::Low(_)
        ));
        assert_eq!(
            level(DiskSpace {
                available: 60 * GIB,
                total: tb
            }),
            SpaceLevel::Ok
        );
        // a small disk is judged by its percentages: 10 GiB of 64 GiB (16%) is fine
        assert_eq!(
            level(DiskSpace {
                available: 10 * GIB,
                total: Some(64 * GIB)
            }),
            SpaceLevel::Ok
        );
        let SpaceLevel::Critical(d) = level(DiskSpace {
            available: 10 * GIB,
            total: tb,
        }) else {
            unreachable!()
        };
        assert_eq!(d, "disk 10 GiB free (1%), under 15 GiB and 5%");
    }

    #[tokio::test]
    async fn a_new_worktree_is_refused_below_the_floor_and_warned_when_low() {
        let dir = tempfile::tempdir().unwrap();
        let root = repo(dir.path(), "project");
        let git = Git::default();
        let (log, sink) = collect();
        DISK_SPACE.lock().unwrap().insert(
            "space/full".into(),
            DiskSpace {
                available: 9 * GIB,
                total: Some(1000 * GIB),
            },
        );
        let err = create_worktree(&git, &input(&root, dir.path(), "space/full"), &sink)
            .await
            .unwrap_err();
        assert_eq!(err.reason, GitFailureReason::DiskSpace);
        assert!(err.detail.contains("under 15 GiB and 5%"), "{}", err.detail);
        let records = list_worktrees(&git, "t", &root).await.unwrap();
        assert_eq!(records.len(), 1, "nothing was created");

        DISK_SPACE.lock().unwrap().insert(
            "space/low".into(),
            DiskSpace {
                available: 40 * GIB,
                total: Some(1000 * GIB),
            },
        );
        let low = create_worktree(&git, &input(&root, dir.path(), "space/low"), &sink)
            .await
            .unwrap();
        assert!(low.disk_warning.is_some());
        assert!(
            log.lock()
                .unwrap()
                .lines()
                .iter()
                .any(|l| l.starts_with("Disk space is low"))
        );
        release_worktree(&git, &root, &low).await;

        // continuing an existing checkout is never refused
        DISK_SPACE.lock().unwrap().insert(
            "space/low".into(),
            DiskSpace {
                available: GIB,
                total: Some(1000 * GIB),
            },
        );
        let mut again = input(&root, dir.path(), "space/low");
        again.reuse_existing_branch = true;
        let reused = create_worktree(&git, &again, &sink).await.unwrap();
        assert_eq!(
            reused.existing,
            Some(crate::worktree::create::ExistingBranch::Reused)
        );
    }

    #[tokio::test]
    async fn worktreeinclude_copies_ignored_files_only_within_limits() {
        let dir = tempfile::tempdir().unwrap();
        let root = repo(dir.path(), "project");
        std::fs::write(
            root.join(".gitignore"),
            ".env.local\nsecret/\nnode_modules/\nbig.bin\n",
        )
        .unwrap();
        std::fs::write(
            root.join(".worktreeinclude"),
            "# local config\n.env.local\nsecret/\nnode_modules/\nbig.bin\nnotes.txt\n",
        )
        .unwrap();
        sh(&root, &["add", ".gitignore", ".worktreeinclude"]);
        sh(&root, &["commit", "-q", "-m", "include"]);
        std::fs::write(root.join(".env.local"), "TOKEN=1").unwrap();
        std::fs::create_dir_all(root.join("secret")).unwrap();
        std::fs::write(root.join("secret/key.json"), "{}").unwrap();
        std::fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        std::fs::write(root.join("node_modules/pkg/index.js"), "x").unwrap();
        std::fs::write(root.join("big.bin"), vec![0u8; 11 * 1024 * 1024]).unwrap();
        std::fs::write(root.join("notes.txt"), "not ignored").unwrap();
        let git = Git::default();
        let (log, sink) = collect();
        let c = create_worktree(&git, &input(&root, dir.path(), "inc/one"), &sink)
            .await
            .unwrap();
        let report = c.include.clone().unwrap();
        let mut copied = report.copied.clone();
        copied.sort();
        assert_eq!(copied, [".env.local", "secret/key.json"]);
        assert_eq!(
            std::fs::read_to_string(c.path.join(".env.local")).unwrap(),
            "TOKEN=1"
        );
        assert!(!c.path.join("node_modules").exists());
        assert!(!c.path.join("big.bin").exists());
        assert!(!c.path.join("notes.txt").exists());
        let why = |p: &str| {
            report
                .skipped
                .iter()
                .find(|(w, _)| w == p)
                .map(|(_, y)| y.clone())
        };
        assert!(
            why("node_modules/pkg/index.js")
                .unwrap()
                .contains("build output")
        );
        assert!(why("big.bin").unwrap().contains("10 MB"));
        assert!(why("notes.txt").unwrap().contains("not ignored"));
        assert!(
            log.lock()
                .unwrap()
                .lines()
                .iter()
                .any(|l| l == "Copied 2 files listed in .worktreeinclude.")
        );
        // never overwrites
        let existing = dir.path().join("existing");
        std::fs::create_dir(&existing).unwrap();
        std::fs::write(existing.join(".env.local"), "keep").unwrap();
        let again = copy_worktree_include(&git, &root, &existing)
            .await
            .unwrap()
            .unwrap();
        assert!(
            again
                .skipped
                .iter()
                .any(|(p, why)| p == ".env.local" && why.contains("already has")),
            "{again:?}"
        );
        assert_eq!(
            std::fs::read_to_string(existing.join(".env.local")).unwrap(),
            "keep"
        );
        // at most 256 patterns
        let many = dir.path().join("many");
        std::fs::create_dir(&many).unwrap();
        let lines: String = (0..300).map(|i| format!("f{i}\n")).collect();
        std::fs::write(many.join(".worktreeinclude"), lines).unwrap();
        let (patterns, extra) = read_patterns(&many).unwrap();
        assert_eq!((patterns.len(), extra), (MAX_PATTERNS, 300 - MAX_PATTERNS));
    }

    #[tokio::test]
    async fn scratch_folder_and_unindexed_markers() {
        let dir = tempfile::tempdir().unwrap();
        let root = repo(dir.path(), "project");
        let git = Git::default();
        let (_l, sink) = collect();
        let c = create_worktree(&git, &input(&root, dir.path(), "scratch/one"), &sink)
            .await
            .unwrap();
        let scratch = c.scratch.clone().unwrap();
        assert!(scratch.is_dir());
        assert!(scratch.starts_with(dir.path().join("scratch")));
        assert!(dir.path().join("worktrees/.metadata_never_index").exists());
        assert!(dir.path().join("scratch/.metadata_never_index").exists());
        let other = create_worktree(&git, &input(&root, dir.path(), "scratch/two"), &sink)
            .await
            .unwrap();
        assert_ne!(other.scratch, c.scratch);
    }

    #[tokio::test]
    async fn explicit_paths_are_allowed_and_flagged_outside_the_managed_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = repo(dir.path(), "project");
        let git = Git::default();
        let (_l, sink) = collect();
        let mut by_hand = input(&root, dir.path(), "hand/one");
        by_hand.path = Some(dir.path().join("elsewhere/wt"));
        let c = create_worktree(&git, &by_hand, &sink).await.unwrap();
        assert!(c.outside_managed_root);
        assert!(
            c.note.as_deref().unwrap().contains("set by hand"),
            "{:?}",
            c.note
        );
        let mut managed = input(&root, dir.path(), "hand/two");
        managed.path = Some(dir.path().join("worktrees/project/hand-two"));
        let m = create_worktree(&git, &managed, &sink).await.unwrap();
        assert!(!m.outside_managed_root && m.note.is_none());
    }

    #[tokio::test]
    async fn a_worktree_of_another_repository_is_answered_with_that_repository() {
        let dir = tempfile::tempdir().unwrap();
        let root = repo(dir.path(), "project");
        let other = repo(dir.path(), "other");
        let git = Git::default();
        let (_l, sink) = collect();
        let theirs = create_worktree(&git, &input(&other, dir.path(), "theirs/x"), &sink)
            .await
            .unwrap();
        let roots = vec![dir.path().join("worktrees")];
        let check = check_worktree_path(&git, &root, &theirs.path, &roots)
            .await
            .unwrap();
        assert!(!check.same_repository);
        assert_eq!(
            std::fs::canonicalize(&check.repository).unwrap(),
            std::fs::canonicalize(&other).unwrap()
        );
        assert!(
            check
                .note
                .as_deref()
                .unwrap()
                .contains("Attach it to that project"),
            "{:?}",
            check.note
        );
        let ours = create_worktree(&git, &input(&root, dir.path(), "ours/x"), &sink)
            .await
            .unwrap();
        let check = check_worktree_path(&git, &root, &ours.path, &roots)
            .await
            .unwrap();
        assert!(check.same_repository && !check.outside_managed_root && check.note.is_none());
        assert_eq!(check.branch.as_deref(), Some("ours/x"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn paths_compare_after_realpath_and_case_folding() {
        use crate::worktree::directory::same_real_path;
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("CaseDir");
        std::fs::create_dir(&real).unwrap();
        assert!(same_real_path(&real, &dir.path().join("casedir")));
        assert!(same_real_path(
            &real,
            &std::fs::canonicalize(&real).unwrap()
        ));
        assert!(!same_real_path(&real, &dir.path().join("other")));
    }
}

mod parallel_worktrees_review_1 {
    //! The findings of the first review of parallel worktrees part 1 (1ff78d1a2d).
    use super::*;

    #[tokio::test]
    async fn finding_1_a_symlinked_folder_in_the_new_checkout_is_never_written_through() {
        let dir = tempfile::tempdir().unwrap();
        let root = repo(dir.path(), "project");
        let outside = dir.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(root.join(".gitignore"), "config/local.env\n").unwrap();
        std::fs::write(root.join(".worktreeinclude"), "config/local.env\n").unwrap();
        sh(&root, &["add", ".gitignore", ".worktreeinclude"]);
        sh(&root, &["commit", "-q", "-m", "include"]);
        // a branch that tracks config as a link to a folder outside the checkout
        sh(&root, &["checkout", "-q", "-b", "linked"]);
        std::os::unix::fs::symlink(&outside, root.join("config")).unwrap();
        sh(&root, &["add", "config"]);
        sh(&root, &["commit", "-q", "-m", "config is a link"]);
        sh(&root, &["checkout", "-q", "main"]);
        // the project's own checkout has a real config folder with the ignored file
        std::fs::create_dir(root.join("config")).unwrap();
        std::fs::write(root.join("config/local.env"), "TOKEN=1").unwrap();
        let git = Git::default();
        let (_log, sink) = collect();
        let mut inp = input(&root, dir.path(), "inc/link");
        inp.ref_name = "linked".into();
        inp.base_ref_name = Some("linked".into());
        let c = create_worktree(&git, &inp, &sink).await.unwrap();
        assert!(
            !outside.join("local.env").exists(),
            "written through the link"
        );
        let report = c.include.clone().unwrap();
        assert!(report.copied.is_empty(), "{report:?}");
        assert!(
            report
                .skipped
                .iter()
                .any(|(p, why)| p == "config/local.env" && why.contains("not a folder")),
            "{report:?}"
        );
    }

    #[tokio::test]
    async fn finding_1_a_symlinked_folder_in_the_source_is_never_read_through() {
        let dir = tempfile::tempdir().unwrap();
        let root = repo(dir.path(), "project");
        let outside = dir.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("private.key"), "secret").unwrap();
        std::fs::write(root.join(".gitignore"), "shared\n").unwrap();
        std::fs::write(root.join(".worktreeinclude"), "shared/\n").unwrap();
        sh(&root, &["add", ".gitignore", ".worktreeinclude"]);
        sh(&root, &["commit", "-q", "-m", "include"]);
        std::os::unix::fs::symlink(&outside, root.join("shared")).unwrap();
        let git = Git::default();
        let (_log, sink) = collect();
        let c = create_worktree(&git, &input(&root, dir.path(), "inc/src"), &sink)
            .await
            .unwrap();
        assert!(!c.path.join("shared/private.key").exists());
    }

    #[tokio::test]
    async fn p2_a_build_folder_in_any_letter_case_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let root = repo(dir.path(), "project");
        std::fs::write(root.join(".gitignore"), "TARGET/\n").unwrap();
        std::fs::write(root.join(".worktreeinclude"), "TARGET/\n").unwrap();
        sh(&root, &["add", ".gitignore", ".worktreeinclude"]);
        sh(&root, &["commit", "-q", "-m", "include"]);
        std::fs::create_dir(root.join("TARGET")).unwrap();
        std::fs::write(root.join("TARGET/cache.bin"), "x").unwrap();
        let git = Git::default();
        let (_log, sink) = collect();
        let c = create_worktree(&git, &input(&root, dir.path(), "inc/case"), &sink)
            .await
            .unwrap();
        assert!(!c.path.join("TARGET/cache.bin").exists());
        let report = c.include.clone().unwrap();
        assert!(
            report
                .skipped
                .iter()
                .any(|(p, why)| p == "TARGET/cache.bin" && why.contains("build output")),
            "{report:?}"
        );
    }
}

mod parallel_worktrees_review_2 {
    //! The findings of the second review of parallel worktrees part 1 (19ba9802ac).
    use super::*;
    use crate::worktree::include::FORCE_PLAIN_COPY;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::Ordering;

    async fn included(root: &Path, data: &Path, branch: &str) -> CreatedWorktreeAlias {
        let git = Git::default();
        let (_log, sink) = collect();
        create_worktree(&git, &input(root, data, branch), &sink)
            .await
            .unwrap()
    }
    type CreatedWorktreeAlias = crate::worktree::create::CreatedWorktree;

    fn project(dir: &Path, ignored: &[&str]) -> PathBuf {
        let root = repo(dir, "project");
        std::fs::write(root.join(".gitignore"), ignored.join("\n") + "\n").unwrap();
        std::fs::write(root.join(".worktreeinclude"), ignored.join("\n") + "\n").unwrap();
        sh(&root, &["add", ".gitignore", ".worktreeinclude"]);
        sh(&root, &["commit", "-q", "-m", "include"]);
        root
    }

    #[tokio::test]
    async fn finding_1_a_plain_copy_keeps_a_private_files_mode() {
        let dir = tempfile::tempdir().unwrap();
        let root = project(dir.path(), &["private.env", "public.env"]);
        std::fs::write(root.join("private.env"), "TOKEN=1").unwrap();
        std::fs::set_permissions(
            root.join("private.env"),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        std::fs::write(root.join("public.env"), "A=1").unwrap();
        std::fs::set_permissions(
            root.join("public.env"),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        FORCE_PLAIN_COPY.store(true, Ordering::SeqCst);
        let c = included(&root, dir.path(), "inc/mode").await;
        FORCE_PLAIN_COPY.store(false, Ordering::SeqCst);
        let mode = |p: &str| {
            std::fs::metadata(c.path.join(p))
                .unwrap()
                .permissions()
                .mode()
                & 0o777
        };
        assert_eq!(mode("private.env"), 0o600);
        assert_eq!(mode("public.env"), 0o644);
        assert_eq!(
            std::fs::read_to_string(c.path.join("private.env")).unwrap(),
            "TOKEN=1"
        );
    }

    #[tokio::test]
    async fn finding_2_a_listed_link_or_special_file_is_never_followed() {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside.secret");
        std::fs::write(&outside, "secret").unwrap();
        let root = project(dir.path(), &["linked.env", "fifo.env"]);
        std::os::unix::fs::symlink(&outside, root.join("linked.env")).unwrap();
        let fifo =
            std::ffi::CString::new(root.join("fifo.env").as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: a valid path; creates a named pipe for the test.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let started = std::time::Instant::now();
        let c = included(&root, dir.path(), "inc/special").await;
        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "blocked on the fifo"
        );
        assert!(!c.path.join("linked.env").exists());
        assert!(!c.path.join("fifo.env").exists());
        let report = c.include.clone().unwrap();
        assert!(report.copied.is_empty(), "{report:?}");
    }
}

#[cfg(unix)]
mod load_tolerance {
    //! Flakes seen in loaded full goat2-host runs (lane E, 2026-11-30).
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn a_program_busy_for_a_moment_is_retried() {
        // Holding the script open for writing makes exec fail with "Text file busy" on Linux,
        // as a fork in another test thread does for a moment.
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("git");
        std::fs::write(&p, "#!/bin/sh\necho ok\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        let writer = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(150));
            drop(writer);
        });
        let out = Git::new(&p).stdout("t", dir.path(), &["x"]).await.unwrap();
        release.join().unwrap();
        assert_eq!(out, "ok");
    }
}
#[tokio::test]
async fn carry_uncommitted_copies_working_state_without_changing_source_or_target_index() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path(), "source");
    std::fs::write(root.join("deleted"), b"base").unwrap();
    std::fs::write(root.join("binary"), b"base").unwrap();
    std::fs::write(root.join(".gitignore"), b"ignored\n").unwrap();
    sh(&root, &["add", "."]);
    sh(&root, &["commit", "-qm", "fixtures"]);
    std::fs::write(root.join("README.md"), b"staged\n").unwrap();
    sh(&root, &["add", "README.md"]);
    std::fs::write(root.join("README.md"), b"working\n").unwrap();
    std::fs::remove_file(root.join("deleted")).unwrap();
    std::fs::write(root.join("binary"), [0, 255, 1]).unwrap();
    std::fs::write(root.join("untracked"), b"new").unwrap();
    std::fs::write(root.join("ignored"), b"private").unwrap();
    let head = sh(&root, &["rev-parse", "HEAD"]);
    let index = sh(&root, &["ls-files", "--stage"]);
    let status = sh(
        &root,
        &["status", "--porcelain=v1", "--untracked-files=all"],
    );
    let git = Git::default();
    let (_, sink) = collect();
    let mut carry = input(&root, dir.path(), "carry");
    carry.path = Some(dir.path().join("carry"));
    carry.carry_snapshot = Some(
        super::carry::capture::capture_snapshot(&git, &root)
            .await
            .unwrap()
            .into_published(),
    );
    carry.carry_snapshot_oid = Some(sh(
        &root,
        &["rev-parse", carry.carry_snapshot.as_deref().unwrap()],
    ));
    std::fs::write(root.join("README.md"), b"changed after capture\n").unwrap();
    let target = create_worktree(&git, &carry, &sink).await.unwrap();
    assert_eq!(
        std::fs::read(target.path.join("README.md")).unwrap(),
        b"working\n"
    );
    assert!(!target.path.join("deleted").exists());
    assert_eq!(
        std::fs::read(target.path.join("binary")).unwrap(),
        [0, 255, 1]
    );
    assert_eq!(
        std::fs::read(target.path.join("untracked")).unwrap(),
        b"new"
    );
    assert!(!target.path.join("ignored").exists());
    assert_eq!(
        sh(&target.path, &["write-tree"]),
        sh(&root, &["rev-parse", "HEAD^{tree}"])
    );
    let mut plain = input(&root, dir.path(), "plain");
    plain.path = Some(dir.path().join("plain"));
    let plain = create_worktree(&git, &plain, &sink).await.unwrap();
    assert_eq!(
        std::fs::read(plain.path.join("README.md")).unwrap(),
        b"hello\n"
    );
    assert!(plain.path.join("deleted").exists());
    assert!(!plain.path.join("untracked").exists());
    assert_eq!(sh(&root, &["rev-parse", "HEAD"]), head);
    assert_eq!(sh(&root, &["ls-files", "--stage"]), index);
    assert_eq!(
        sh(
            &root,
            &["status", "--porcelain=v1", "--untracked-files=all"]
        ),
        status
    );
    assert_eq!(std::fs::read(root.join("ignored")).unwrap(), b"private");
    assert_eq!(
        std::fs::read(root.join("README.md")).unwrap(),
        b"changed after capture\n"
    );
    let reference = carry.carry_snapshot.as_deref().unwrap();
    assert!(!sh(&root, &["for-each-ref", reference]).is_empty());
    sh(
        &root,
        &[
            "update-ref",
            "-d",
            reference,
            target.carry_snapshot_oid.as_deref().unwrap(),
        ],
    );
    assert!(sh(&root, &["for-each-ref", "refs/goat/snapshots"]).is_empty());
    release_worktree(&git, &root, &target).await;
    release_worktree(&git, &root, &plain).await;
}

#[tokio::test]
async fn carry_failure_removes_new_checkout_and_refuses_reused_checkout() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path(), "source");
    std::fs::write(root.join("README.md"), b"changed\n").unwrap();
    let git = Git::default();
    let (_, sink) = collect();
    for branch in ["new", "added"] {
        if branch == "added" {
            sh(&root, &["branch", branch]);
        }
        let path = dir.path().join(branch);
        let mut request = input(&root, dir.path(), branch);
        request.path = Some(path.clone());
        request.reuse_existing_branch = branch == "added";
        request.carry_snapshot = Some(
            super::carry::capture::capture_snapshot(&git, &root)
                .await
                .unwrap()
                .into_published(),
        );
        request.carry_snapshot_oid = Some(sh(
            &root,
            &["rev-parse", request.carry_snapshot.as_deref().unwrap()],
        ));
        let launch_id = goat2_contracts::ThreadId::new(format!("materialize-{branch}"));
        super::wiring::save_launch(dir.path(), &launch_id, &super::wiring::StoredLaunch {
            strategy: serde_json::from_value(serde_json::json!({"type":"worktree", "baseRef":"main", "branch":branch, "startFromOrigin":false})).unwrap(),
            extras: super::prepare::PrepareExtras { skip_setup: false, carry_snapshot: request.carry_snapshot.clone(), carry_snapshot_oid: request.carry_snapshot_oid.clone() },
            planned_branch: Some(branch.into()), created: None, fork_admission: None,
        }).unwrap();
        super::carry::fail_after_materialize(&path);
        assert!(create_worktree(&git, &request, &sink).await.is_err());
        let saved = super::wiring::load_launch(dir.path(), &launch_id)
            .unwrap()
            .unwrap();
        assert_eq!(saved.extras.carry_snapshot, request.carry_snapshot);
        assert_eq!(saved.extras.carry_snapshot_oid, request.carry_snapshot_oid);
        assert!(!path.exists());
        assert!(
            sh(&root, &["worktree", "list", "--porcelain"])
                .find(path.to_str().unwrap())
                .is_none()
        );
        assert_eq!(
            sh(&root, &["rev-parse", branch]),
            sh(&root, &["rev-parse", "HEAD"])
        );
        assert!(!sh(&root, &["for-each-ref", "refs/goat/snapshots"]).is_empty());
        request.reuse_existing_branch = true;
        let retried = create_worktree(&git, &request, &sink).await.unwrap();
        assert_eq!(
            std::fs::read(retried.path.join("README.md")).unwrap(),
            b"changed\n"
        );
        let reference = request.carry_snapshot.as_deref().unwrap();
        assert!(!sh(&root, &["for-each-ref", reference]).is_empty());
        sh(
            &root,
            &[
                "update-ref",
                "-d",
                reference,
                retried.carry_snapshot_oid.as_deref().unwrap(),
            ],
        );
        assert!(sh(&root, &["for-each-ref", "refs/goat/snapshots"]).is_empty());
        release_worktree(&git, &root, &retried).await;
    }
    let existing = dir.path().join("existing");
    std::fs::write(root.join(".git/info/exclude"), b"ignored-local\n").unwrap();
    sh(
        &root,
        &[
            "worktree",
            "add",
            "-b",
            "existing",
            existing.to_str().unwrap(),
            "main",
        ],
    );
    std::fs::write(existing.join("ignored-local"), b"keep").unwrap();
    let mut request = input(&root, dir.path(), "existing");
    request.path = Some(existing.clone());
    request.reuse_existing_branch = true;
    let published = super::carry::capture::capture_snapshot(&git, &root)
        .await
        .unwrap()
        .into_published();
    request.carry_snapshot = Some(published.clone());
    let published_oid = sh(&root, &["rev-parse", &published]);
    request.carry_snapshot_oid = Some(published_oid.clone());
    assert!(create_worktree(&git, &request, &sink).await.is_err());
    assert_eq!(
        std::fs::read(existing.join("ignored-local")).unwrap(),
        b"keep"
    );
    assert_eq!(std::fs::read(root.join("README.md")).unwrap(), b"changed\n");
    let mut snapshot =
        super::carry::capture::Snapshot::load_published(&git, &root, &published, &published_oid)
            .await
            .unwrap();
    snapshot.cleanup().await.unwrap();
}

#[tokio::test]
async fn carry_failure_is_retryable_and_releases_checkout() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path(), "source");
    let request = super::prepare::PrepareRequest {
        project_title: "source".into(),
        project_root: root.clone(),
        strategy: serde_json::from_value(serde_json::json!({"type":"worktree", "baseRef":"main", "branch":"carry-fail", "startFromOrigin":false})).unwrap(),
        default_dir: dir.path().join("worktrees"),
        worktrees_directory: String::new(),
        home: None,
        shell: super::setup_script::default_shell(),
        extras: super::prepare::PrepareExtras { skip_setup: false, carry_snapshot: Some("refs/goat/snapshots/fork-missing".into()), carry_snapshot_oid: Some(sh(&root, &["rev-parse", "HEAD"])) },
        resume: None,
        planned_branch: None,
    };
    let failure = super::prepare::prepare(&Git::default(), &request)
        .await
        .unwrap_err();
    assert!(failure.can_retry);
    assert!(failure.created.is_none());
    assert_eq!(
        sh(&root, &["worktree", "list", "--porcelain"])
            .matches("worktree ")
            .count(),
        1
    );
}

#[tokio::test]
async fn replaced_snapshot_is_refused_before_materialization() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path(), "source");
    let git = Git::default();
    std::fs::write(root.join("README.md"), b"original\n").unwrap();
    let original = super::carry::capture::capture_snapshot(&git, &root)
        .await
        .unwrap();
    let expected = original.commit_oid.clone();
    let reference = original.into_published();
    std::fs::write(root.join("README.md"), b"replacement\n").unwrap();
    let mut replacement = super::carry::capture::capture_snapshot(&git, &root)
        .await
        .unwrap();
    let replacement_oid = replacement.commit_oid.clone();
    sh(
        &root,
        &["update-ref", &reference, &replacement_oid, &expected],
    );
    let path = dir.path().join("destination");
    super::carry::fail_after_materialize(&path);
    let mut request = input(&root, dir.path(), "replaced-snapshot");
    request.path = Some(path.clone());
    request.carry_snapshot = Some(reference.clone());
    request.carry_snapshot_oid = Some(expected);
    let (_, sink) = collect();
    let error = create_worktree(&git, &request, &sink).await.unwrap_err();
    assert_eq!(
        error.detail,
        "Fork snapshot ref no longer matches its recorded identity."
    );
    assert!(
        super::carry::take_materialize_failure(&path),
        "materialization was never reached"
    );
    assert_eq!(
        sh(&root, &["rev-parse", "--verify", &reference]),
        replacement_oid
    );
    assert!(!path.exists());
    replacement.cleanup().await.unwrap();
    sh(&root, &["update-ref", "-d", &reference, &replacement_oid]);
}

#[tokio::test]
async fn carried_snapshot_remains_until_checkout_is_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path(), "source");
    std::fs::write(root.join("README.md"), b"changed\n").unwrap();
    let git = Git::default();
    let snapshot = super::carry::capture::capture_snapshot(&git, &root)
        .await
        .unwrap()
        .into_published();
    let mut request = input(&root, dir.path(), "record-boundary");
    request.carry_snapshot = Some(snapshot.clone());
    let oid = sh(&root, &["rev-parse", &snapshot]);
    request.carry_snapshot_oid = Some(oid.clone());
    let (_, sink) = collect();
    let checkout = create_worktree(&git, &request, &sink).await.unwrap();
    assert_eq!(
        std::fs::read(checkout.path.join("README.md")).unwrap(),
        b"changed\n"
    );
    assert_eq!(sh(&root, &["rev-parse", "--verify", &snapshot]).len(), 40);
    release_worktree(&git, &root, &checkout).await;
    let mut snapshot =
        super::carry::capture::Snapshot::load_published(&git, &root, &snapshot, &oid)
            .await
            .unwrap();
    snapshot.cleanup().await.unwrap();
}

#[tokio::test]
async fn preparation_deletes_snapshot_only_after_created_is_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path(), "source");
    std::fs::write(root.join("README.md"), b"changed\n").unwrap();
    let git = Git::default();
    let captured = super::carry::capture::capture_snapshot(&git, &root)
        .await
        .unwrap();
    let oid = captured.commit_oid.clone();
    let reference = captured.into_published();
    let request = super::prepare::PrepareRequest {
        project_title: "source".into(), project_root: root.clone(),
        strategy: serde_json::from_value(serde_json::json!({"type":"worktree", "baseRef":"main", "branch":"recorded-carry", "startFromOrigin":false})).unwrap(),
        default_dir: dir.path().join("worktrees"), worktrees_directory: String::new(),
        home: None, shell: super::setup_script::default_shell(),
        extras: super::prepare::PrepareExtras { skip_setup: false, carry_snapshot: Some(reference.clone()), carry_snapshot_oid: Some(oid.clone()) },
        resume: None, planned_branch: None,
    };
    let recorded = std::sync::atomic::AtomicBool::new(false);
    let progress = |p| {
        if let super::prepare::PrepareProgress::Created(_) = p {
            assert_eq!(sh(&root, &["rev-parse", "--verify", &reference]), oid);
            recorded.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        Ok(())
    };
    let prepared = super::prepare::prepare_with(&git, &request, &progress)
        .await
        .unwrap();
    assert!(recorded.load(std::sync::atomic::Ordering::SeqCst));
    assert!(sh(&root, &["for-each-ref", &reference]).is_empty());
    assert_eq!(
        std::fs::read(
            Path::new(prepared.workspace.worktree_path.as_ref().unwrap()).join("README.md")
        )
        .unwrap(),
        b"changed\n"
    );
}

#[test]
fn retry_skip_preserves_saved_fork_snapshot_options() {
    let strategy: goat2_contracts::WorkspaceStrategy = serde_json::from_value(
        serde_json::json!({"type":"worktree", "baseRef":"main", "branch":"fork"}),
    )
    .unwrap();
    let saved = super::wiring::StoredLaunch {
        strategy: strategy.clone(),
        extras: super::prepare::PrepareExtras {
            skip_setup: false,
            carry_snapshot: Some("refs/goat/snapshots/fork-test".into()),
            carry_snapshot_oid: Some("a".repeat(40)),
        },
        planned_branch: None,
        created: None,
        fork_admission: None,
    };
    let workspace = super::prepare::initial_workspace(Path::new("/project"), &strategy);
    let opts = crate::core::HostOptions::new(PathBuf::from("/data"), 1, "t".into(), "/tmp".into());
    let request = super::wiring::request(
        &opts,
        &workspace,
        Some(strategy),
        super::prepare::PrepareExtras {
            skip_setup: true,
            ..Default::default()
        },
        Some(&saved),
    )
    .unwrap();
    assert!(request.extras.skip_setup);
    assert_eq!(request.extras.carry_snapshot, saved.extras.carry_snapshot);
    assert_eq!(
        request.extras.carry_snapshot_oid,
        saved.extras.carry_snapshot_oid
    );
}

#[tokio::test]
async fn carry_record_and_cleanup_failures_keep_launch_owned_snapshot_for_retry() {
    for kind in ["created-record", "cleanup"] {
        let dir = tempfile::tempdir().unwrap();
        let root = repo(dir.path(), "source");
        std::fs::write(root.join("README.md"), b"carried\n").unwrap();
        let git = Git::default();
        let captured = super::carry::capture::capture_snapshot(&git, &root)
            .await
            .unwrap();
        let oid = captured.commit_oid.clone();
        let reference = captured.into_published();
        let strategy: goat2_contracts::WorkspaceStrategy = serde_json::from_value(serde_json::json!({"type":"worktree", "baseRef":"main", "branch":"failure-retry", "startFromOrigin":false})).unwrap();
        let extras = super::prepare::PrepareExtras {
            skip_setup: false,
            carry_snapshot: Some(reference.clone()),
            carry_snapshot_oid: Some(oid.clone()),
        };
        let id = goat2_contracts::ThreadId::new(format!("failure-{kind}"));
        super::wiring::save_launch(
            dir.path(),
            &id,
            &super::wiring::StoredLaunch {
                strategy: strategy.clone(),
                extras: extras.clone(),
                planned_branch: None,
                created: None,
                fork_admission: None,
            },
        )
        .unwrap();
        let mut req = super::prepare::PrepareRequest {
            project_title: "source".into(),
            project_root: root.clone(),
            strategy,
            default_dir: dir.path().join("worktrees"),
            worktrees_directory: String::new(),
            home: None,
            shell: super::setup_script::default_shell(),
            extras,
            resume: None,
            planned_branch: None,
        };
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
        let saved = super::wiring::load_launch(dir.path(), &id)
            .unwrap()
            .unwrap();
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
        let prepared = super::prepare::prepare_with(&git, &req, &|p| {
            super::wiring::record_progress(dir.path(), &id, &p)
        })
        .await
        .unwrap();
        assert_eq!(
            std::fs::read(
                Path::new(prepared.workspace.worktree_path.as_ref().unwrap()).join("README.md")
            )
            .unwrap(),
            b"carried\n"
        );
        assert!(sh(&root, &["for-each-ref", &reference]).is_empty());
    }
}

#[tokio::test]
async fn carried_checkout_retries_failed_setup_without_reusing_consumed_ref() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path(), "source");
    let marker = dir.path().join("setup-allowed");
    let script = format!("echo attempt >> attempts; test -f '{}'", marker.display());
    std::fs::write(root.join("goat.json"), serde_json::json!({"scripts":[{"name":"Setup","command":script,"runOnWorktreeCreate":true,"async":false}]}).to_string()).unwrap();
    sh(&root, &["add", "goat.json"]);
    sh(&root, &["commit", "-qm", "setup"]);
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
    std::fs::write(root.join("README.md"), b"carried\n").unwrap();
    let git = Git::default();
    let snapshot = super::carry::capture::capture_snapshot(&git, &root)
        .await
        .unwrap();
    let oid = snapshot.commit_oid.clone();
    let reference = snapshot.into_published();
    let strategy: goat2_contracts::WorkspaceStrategy = serde_json::from_value(serde_json::json!({"type":"worktree","baseRef":"main","branch":"setup-retry-carry","startFromOrigin":false})).unwrap();
    let extras = super::prepare::PrepareExtras {
        skip_setup: false,
        carry_snapshot: Some(reference.clone()),
        carry_snapshot_oid: Some(oid.clone()),
    };
    let id = goat2_contracts::ThreadId::new("setup-retry-carry");
    let mut fixture: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    fixture.engine.cwd = root.to_string_lossy().into_owned();
    let admission = super::wiring::ForkAdmission {
        created: goat2_contracts::ThreadCreated {
            kind: goat2_contracts::ThreadKind::User,
            title: "fork".into(),
            project_id: None,
            bot_id: None,
            parent: None,
            launched_by: None,
            side_chat_of: None,
            forked_from: None,
            engine_ref: None,
            workspace: None,
            client_request_id: Some("setup-retry-carry".into()),
            request_hash: Some("a".repeat(64)),
            engine: fixture.engine,
            follow_up_mode: goat2_contracts::FollowUpMode::Steer,
        },
        source_root: root.clone(),
        snapshot_oid: Some(oid),
    };
    super::wiring::save_launch(
        dir.path(),
        &id,
        &super::wiring::StoredLaunch {
            strategy: strategy.clone(),
            extras: extras.clone(),
            planned_branch: None,
            created: None,
            fork_admission: Some(admission),
        },
    )
    .unwrap();
    let mut req = super::prepare::PrepareRequest {
        project_title: "source".into(),
        project_root: root.clone(),
        strategy,
        default_dir: dir.path().join("worktrees"),
        worktrees_directory: String::new(),
        home: None,
        shell: super::setup_script::default_shell(),
        extras,
        resume: None,
        planned_branch: None,
    };
    let progress = |p| super::wiring::record_progress(dir.path(), &id, &p);
    let failure = super::prepare::prepare_with(&git, &req, &progress)
        .await
        .unwrap_err();
    assert!(failure.can_retry);
    assert!(sh(&root, &["for-each-ref", &reference]).is_empty());
    let saved = super::wiring::load_launch(dir.path(), &id)
        .unwrap()
        .unwrap();
    assert_eq!(saved.extras, super::prepare::PrepareExtras::default());
    assert!(
        saved
            .fork_admission
            .as_ref()
            .unwrap()
            .snapshot_oid
            .is_none()
    );
    let original_path = saved.created.as_ref().unwrap().path.clone();
    let workspace = super::wiring::with_created(
        super::prepare::initial_workspace(&root, &req.strategy),
        saved.created.as_ref().unwrap(),
    );
    let opts = crate::core::HostOptions::new(dir.path().to_owned(), 1, "t".into(), "/tmp".into());
    req = super::wiring::request(
        &opts,
        &workspace,
        Some(req.strategy.clone()),
        req.extras.clone(),
        Some(&saved),
    )
    .unwrap();
    assert_eq!(
        req.extras,
        super::prepare::PrepareExtras::default(),
        "saved consumption overrides stale in-memory extras"
    );
    std::fs::write(&marker, "").unwrap();
    let ready = super::prepare::prepare_with(&git, &req, &progress)
        .await
        .unwrap();
    let path = Path::new(ready.workspace.worktree_path.as_ref().unwrap());
    assert_eq!(
        path,
        Path::new(&original_path),
        "Retry continues the same checkout"
    );
    assert_eq!(std::fs::read(path.join("README.md")).unwrap(), b"carried\n");
    assert_eq!(
        std::fs::read(path.join("attempts")).unwrap(),
        b"attempt\nattempt\n"
    );
    assert!(sh(&root, &["for-each-ref", &reference]).is_empty());
}

#[tokio::test]
async fn carried_checkout_recovers_stop_after_ref_deletion() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path(), "source");
    std::fs::write(root.join("README.md"), b"carried\n").unwrap();
    let git = Git::default();
    let snapshot = super::carry::capture::capture_snapshot(&git, &root)
        .await
        .unwrap();
    let oid = snapshot.commit_oid.clone();
    let reference = snapshot.into_published();
    let strategy: goat2_contracts::WorkspaceStrategy = serde_json::from_value(serde_json::json!({"type":"worktree","baseRef":"main","branch":"stop-after-delete","startFromOrigin":false})).unwrap();
    let extras = super::prepare::PrepareExtras {
        skip_setup: false,
        carry_snapshot: Some(reference.clone()),
        carry_snapshot_oid: Some(oid),
    };
    let id = goat2_contracts::ThreadId::new("stop-after-delete");
    super::wiring::save_launch(
        dir.path(),
        &id,
        &super::wiring::StoredLaunch {
            strategy: strategy.clone(),
            extras: extras.clone(),
            planned_branch: None,
            created: None,
            fork_admission: None,
        },
    )
    .unwrap();
    let req = super::prepare::PrepareRequest {
        project_title: "source".into(),
        project_root: root.clone(),
        strategy,
        default_dir: dir.path().join("worktrees"),
        worktrees_directory: String::new(),
        home: None,
        shell: super::setup_script::default_shell(),
        extras,
        resume: None,
        planned_branch: None,
    };
    let pause = Arc::new(super::prepare::test_hooks::Pause {
        ready: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    super::prepare::test_hooks::AFTER_DELETE
        .lock()
        .unwrap()
        .insert(reference.clone(), pause.clone());
    let task = {
        let req = req.clone();
        let id = id.clone();
        let data = dir.path().to_owned();
        tokio::spawn(async move {
            super::prepare::prepare_with(&Git::default(), &req, &|p| {
                super::wiring::record_progress(&data, &id, &p)
            })
            .await
        })
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), pause.ready.notified())
        .await
        .expect("snapshot deletion completed");
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    assert!(sh(&root, &["for-each-ref", &reference]).is_empty());
    use crate::api::WsHost;
    use crate::store::ThreadStore;
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let mut fixture: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    fixture.engine.cwd = root.to_string_lossy().into_owned();
    store
        .create(
            &id,
            goat2_contracts::ThreadCreated {
                kind: goat2_contracts::ThreadKind::User,
                title: "interrupted fork".into(),
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: Some(super::prepare::initial_workspace(&root, &req.strategy)),
                client_request_id: None,
                request_hash: None,
                engine: fixture.engine,
                follow_up_mode: goat2_contracts::FollowUpMode::Steer,
            },
        )
        .unwrap();
    let host = crate::core::Host::open(
        crate::core::HostOptions::new(dir.path().to_owned(), 2, "t".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let saved = super::wiring::load_launch(dir.path(), &id)
        .unwrap()
        .unwrap();
    assert!(saved.created.is_some());
    assert_eq!(
        saved.extras.carry_snapshot.as_deref(),
        Some(reference.as_str())
    );
    assert!(host.send(&id, crate::core::actor::Msg::Tick));
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while host
            .store()
            .card(&id)
            .unwrap()
            .workspace
            .unwrap()
            .preparation
            != Some(goat2_contracts::WorktreePreparation::Failed)
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("interrupted preparation settles");
    let send = serde_json::from_value(serde_json::json!({"type":"send_input", "reqId":"r", "clientRequestId":"restart-input", "threadId":id, "text":"hello", "mode":"followup"})).unwrap();
    host.command(send).await.unwrap();
    host.command(goat2_contracts::ClientFrame::RetryThread {
        skip_setup: None,
        expected_run_id: None,
        req_id: "r-retry".into(),
        client_request_id: "restart-retry".into(),
        thread_id: id.clone(),
    })
    .await
    .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while host
            .store()
            .card(&id)
            .unwrap()
            .workspace
            .unwrap()
            .preparation
            != Some(goat2_contracts::WorktreePreparation::Ready)
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("retry prepares the checkout");
    let ready = host.store().card(&id).unwrap().workspace.unwrap();
    assert_eq!(
        std::fs::read(Path::new(ready.worktree_path.as_ref().unwrap()).join("README.md")).unwrap(),
        b"carried\n"
    );
    assert!(sh(&root, &["for-each-ref", &reference]).is_empty());
    host.shutdown().await;
}

#[tokio::test]
async fn resumed_checkout_refuses_replaced_snapshot_ref() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path(), "source");
    std::fs::write(root.join("README.md"), b"carried\n").unwrap();
    let git = Git::default();
    let snapshot = super::carry::capture::capture_snapshot(&git, &root)
        .await
        .unwrap();
    let oid = snapshot.commit_oid.clone();
    let reference = snapshot.into_published();
    let strategy: goat2_contracts::WorkspaceStrategy = serde_json::from_value(serde_json::json!({"type":"worktree","baseRef":"main","branch":"replacement-after-delete","startFromOrigin":false})).unwrap();
    let extras = super::prepare::PrepareExtras {
        skip_setup: false,
        carry_snapshot: Some(reference.clone()),
        carry_snapshot_oid: Some(oid),
    };
    let id = goat2_contracts::ThreadId::new("replacement-after-delete");
    super::wiring::save_launch(
        dir.path(),
        &id,
        &super::wiring::StoredLaunch {
            strategy: strategy.clone(),
            extras: extras.clone(),
            planned_branch: None,
            created: None,
            fork_admission: None,
        },
    )
    .unwrap();
    let mut req = super::prepare::PrepareRequest {
        project_title: "source".into(),
        project_root: root.clone(),
        strategy,
        default_dir: dir.path().join("worktrees"),
        worktrees_directory: String::new(),
        home: None,
        shell: super::setup_script::default_shell(),
        extras,
        resume: None,
        planned_branch: None,
    };
    let pause = Arc::new(super::prepare::test_hooks::Pause {
        ready: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    super::prepare::test_hooks::AFTER_DELETE
        .lock()
        .unwrap()
        .insert(reference.clone(), pause.clone());
    let task = {
        let req = req.clone();
        let id = id.clone();
        let data = dir.path().to_owned();
        tokio::spawn(async move {
            super::prepare::prepare_with(&Git::default(), &req, &|p| {
                super::wiring::record_progress(&data, &id, &p)
            })
            .await
        })
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), pause.ready.notified())
        .await
        .expect("snapshot deletion completed");
    let replacement = sh(&root, &["rev-parse", "HEAD"]);
    sh(&root, &["update-ref", &reference, &replacement]);
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    let saved = super::wiring::load_launch(dir.path(), &id)
        .unwrap()
        .unwrap();
    req.resume = saved.created;
    req.planned_branch = saved.planned_branch;
    req.extras = saved.extras;
    let failure = super::prepare::prepare_with(&git, &req, &|p| {
        super::wiring::record_progress(dir.path(), &id, &p)
    })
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
    std::fs::write(root.join("README.md"), b"changed\n").unwrap();
    let git = Git::default();
    let captured = super::carry::capture::capture_snapshot(&git, &root)
        .await
        .unwrap();
    let oid = captured.commit_oid.clone();
    let reference = captured.into_published();
    let strategy: goat2_contracts::WorkspaceStrategy = serde_json::from_value(serde_json::json!({"type":"worktree", "baseRef":"main", "branch":"interrupted-carry", "startFromOrigin":false})).unwrap();
    let id = goat2_contracts::ThreadId::new("interrupted-carry");
    let launch = super::wiring::StoredLaunch {
        strategy: strategy.clone(),
        extras: super::prepare::PrepareExtras {
            skip_setup: false,
            carry_snapshot: Some(reference.clone()),
            carry_snapshot_oid: Some(oid.clone()),
        },
        planned_branch: Some("interrupted-carry".into()),
        created: None,
        fork_admission: None,
    };
    super::wiring::save_launch(dir.path(), &id, &launch).unwrap();
    let mut input = input(&root, dir.path(), "interrupted-carry");
    let checkout_path = dir.path().join("interrupted-checkout");
    input.path = Some(checkout_path.clone());
    input.carry_snapshot = Some(reference.clone());
    input.carry_snapshot_oid = Some(oid.clone());
    let pause = Arc::new(super::carry::test_hooks::Pause {
        ready: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    super::carry::test_hooks::AFTER_MATERIALIZE
        .lock()
        .unwrap()
        .insert(checkout_path.clone(), pause.clone());
    let worker =
        tokio::spawn(async move { create_worktree(&Git::default(), &input, &|_| {}).await });
    tokio::time::timeout(std::time::Duration::from_secs(10), pause.ready.notified())
        .await
        .expect("materialization completed");
    assert_eq!(
        std::fs::read(checkout_path.join("README.md")).unwrap(),
        b"changed\n"
    );
    worker.abort();
    assert!(worker.await.unwrap_err().is_cancelled());
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = crate::core::Host::open(
        crate::core::HostOptions::new(dir.path().to_path_buf(), 1, "test".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    super::wiring::cleanup_orphan_forks(&host).await;
    let saved = super::wiring::load_launch(dir.path(), &id)
        .unwrap()
        .unwrap();
    let req = super::prepare::PrepareRequest {
        project_title: "source".into(),
        project_root: root.clone(),
        strategy: saved.strategy,
        default_dir: dir.path().join("worktrees"),
        worktrees_directory: String::new(),
        home: None,
        shell: super::setup_script::default_shell(),
        extras: saved.extras,
        resume: saved.created,
        planned_branch: saved.planned_branch,
    };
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

mod snapshot_tests {
    use super::*;
    use crate::worktree::snapshot::*;

    async fn worktree(git: &Git, root: &Path, data: &Path, branch: &str) -> PathBuf {
        let (_l, sink) = collect();
        let c = create_worktree(git, &input(root, data, branch), &sink)
            .await
            .unwrap();
        release_worktree(git, root, &c).await;
        c.path
    }

    fn capture_input(root: &Path, wt: &Path) -> CaptureInput {
        CaptureInput {
            thread_id: "thread:a/b".into(),
            project_id: None,
            workspace_root: root.to_path_buf(),
            worktree_path: wt.to_path_buf(),
            branch: Some("s/one".into()),
            base_ref: Some("main".into()),
            reason: "unused for 7 days".into(),
        }
    }

    // v1 captureSnapshot.ts program/verifySnapshot and WorktreeSnapshotStoreLive capture/expire.
    #[tokio::test]
    async fn a_snapshot_keeps_uncommitted_and_untracked_work_but_not_ignored_files() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let root = repo(dir.path(), "project");
        std::fs::write(root.join(".gitignore"), ".env\n").unwrap();
        sh(&root, &["add", ".gitignore"]);
        sh(&root, &["commit", "-q", "-m", "ignore"]);
        let git = Git::default();
        let wt = worktree(&git, &root, &data, "s/one").await;
        std::fs::write(wt.join("README.md"), "edited\n").unwrap();
        std::fs::write(wt.join("new.txt"), "untracked\n").unwrap();
        std::fs::write(wt.join(".env"), "TOKEN=zq7opaque\n").unwrap();
        sh(&wt, &["add", "new.txt"]);
        std::fs::write(wt.join("loose.txt"), "never added\n").unwrap();

        let store = SnapshotStore::new(&data);
        let row = store
            .capture(&git, &capture_input(&root, &wt))
            .await
            .unwrap();
        assert!(
            row.snapshot_ref
                .starts_with("refs/goat/snapshots/thread_a_b/"),
            "{}",
            row.snapshot_ref
        );
        assert_eq!(
            sh(&root, &["rev-parse", &row.snapshot_ref]),
            row.snapshot_sha
        );
        let files = sh(&root, &["ls-tree", "-r", "--name-only", &row.snapshot_sha]);
        assert!(
            files.contains("new.txt") && files.contains("loose.txt"),
            "{files}"
        );
        assert!(
            !files.contains(".env"),
            "an ignored file is never captured: {files}"
        );
        assert_eq!(
            sh(&root, &["show", &format!("{}:README.md", row.snapshot_sha)]),
            "edited"
        );
        // The second parent is the index: new.txt was staged, loose.txt was not.
        let index_files = sh(
            &root,
            &[
                "ls-tree",
                "-r",
                "--name-only",
                &format!("{}^2", row.snapshot_sha),
            ],
        );
        assert!(index_files.contains("new.txt") && !index_files.contains("loose.txt"));
        assert_eq!(store.rows().unwrap().len(), 1);
        assert_eq!(
            store.latest_for_thread(&git, "thread:a/b").await.unwrap(),
            row
        );

        // The worktree changing after capture fails verification.
        let captured = capture(&git, &wt).await.unwrap();
        std::fs::write(wt.join("loose.txt"), "changed again\n").unwrap();
        let e = verify(&git, &wt, &row.snapshot_ref, &captured)
            .await
            .unwrap_err();
        assert_eq!(e.detail, "changed while cleaning up");

        // A merge in progress is refused.
        let git_dir = sh(&wt, &["rev-parse", "--absolute-git-dir"]);
        std::fs::write(Path::new(&git_dir).join("MERGE_HEAD"), "x").unwrap();
        let e = capture(&git, &wt).await.unwrap_err();
        assert_eq!(e.detail, "Git operation in progress: MERGE_HEAD");
        std::fs::remove_file(Path::new(&git_dir).join("MERGE_HEAD")).unwrap();

        // A hidden (assume-unchanged) edit is refused, since git add would skip it.
        sh(&wt, &["update-index", "--assume-unchanged", "README.md"]);
        std::fs::write(wt.join("README.md"), "hidden edit\n").unwrap();
        let e = capture(&git, &wt).await.unwrap_err();
        assert_eq!(
            e.detail,
            "has uncommitted changes hidden from git status (README.md)"
        );

        // Expiry deletes the ref and its row; younger snapshots stay.
        assert_eq!(store.expire(&git, now_ms(), 30).await, 0);
        assert_eq!(store.expire(&git, now_ms() + 31 * 86_400_000, 30).await, 1);
        assert!(store.rows().unwrap().is_empty());
        let gone = Command::new("git")
            .args(["rev-parse", "--verify", "--quiet", &row.snapshot_ref])
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(!gone.status.success(), "the ref went with its row");
        assert!(store.latest_for_thread(&git, "thread:a/b").await.is_none());
    }
}

mod snapshot_fix_tests {
    use super::*;
    use crate::worktree::snapshot::*;

    fn capture_input(root: &Path, wt: &Path, thread: &str) -> CaptureInput {
        CaptureInput {
            thread_id: thread.into(),
            project_id: None,
            workspace_root: root.to_path_buf(),
            worktree_path: wt.to_path_buf(),
            branch: None,
            base_ref: None,
            reason: "test".into(),
        }
    }

    fn snapshot_refs(root: &Path) -> String {
        sh(
            root,
            &["for-each-ref", "--format=%(refname)", "refs/goat/snapshots"],
        )
    }

    // cc-03 P3s on a95d6ad2c4d: unreadable or newer ledger never overwritten and a published ref
    // deleted again; a ref deleted outside GOAT expires; fixed capture reason; purge.
    #[tokio::test]
    async fn ledger_failures_keep_the_file_and_take_the_ref_back() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let root = repo(dir.path(), "project");
        std::fs::write(root.join("README.md"), "dirty\n").unwrap();
        let git = Git::default();
        let store = SnapshotStore::new(&data);
        let ledger = data.join("worktree-snapshots.json");

        std::fs::write(&ledger, "not json").unwrap();
        let e = store
            .capture(&git, &capture_input(&root, &root, "t1"))
            .await
            .unwrap_err();
        assert_eq!(e.detail, "snapshot ledger failed");
        assert_eq!(std::fs::read_to_string(&ledger).unwrap(), "not json");
        assert_eq!(
            snapshot_refs(&root),
            "",
            "the published ref was deleted again"
        );

        let newer = r#"{"version":2,"snapshots":[],"extra":true}"#;
        std::fs::write(&ledger, newer).unwrap();
        assert!(store.rows().unwrap_err().contains("version 2"));
        assert!(
            store
                .capture(&git, &capture_input(&root, &root, "t1"))
                .await
                .is_err()
        );
        assert_eq!(std::fs::read_to_string(&ledger).unwrap(), newer);
        assert_eq!(snapshot_refs(&root), "");
        std::fs::remove_file(&ledger).unwrap();

        // A ref deleted outside GOAT: its row expires with it.
        let row = store
            .capture(&git, &capture_input(&root, &root, "t1"))
            .await
            .unwrap();
        sh(&root, &["update-ref", "-d", &row.snapshot_ref]);
        assert_eq!(store.expire(&git, now_ms() + 31 * 86_400_000, 30).await, 1);
        assert!(store.rows().unwrap().is_empty());

        // purge_deleted_threads: only the named threads' rows a day old or more.
        let a = store
            .capture(&git, &capture_input(&root, &root, "gone"))
            .await
            .unwrap();
        store
            .capture(&git, &capture_input(&root, &root, "kept"))
            .await
            .unwrap();
        assert_eq!(
            store
                .purge_deleted_threads(&git, now_ms(), &["gone".into()])
                .await,
            0,
            "younger than a day"
        );
        assert_eq!(
            store
                .purge_deleted_threads(&git, now_ms() + 86_400_001, &["gone".into()])
                .await,
            1
        );
        let left: Vec<String> = store
            .rows()
            .unwrap()
            .into_iter()
            .map(|r| r.thread_id)
            .collect();
        assert_eq!(left, ["kept"]);
        assert!(!snapshot_refs(&root).contains(&a.snapshot_ref));

        // An unexpected git failure reads as v1's fixed reason, never git's text.
        let plain = dir.path().join("not-a-repo");
        std::fs::create_dir_all(&plain).unwrap();
        let e = capture(&git, &plain).await.unwrap_err();
        assert_eq!(e.detail, "snapshot capture failed");
    }
}

mod snapshot_racy_tests {
    use super::*;
    use crate::worktree::snapshot::*;

    // cc-03 P1 on 686327b07bb: a same-size edit in the same clock tick as its index entry. Made
    // deterministic: ctime ignored (core.trustctime false), the edited file and the index both
    // carry the entry's mtime, so only git's racy-entry rule finds the edit.
    #[tokio::test]
    async fn a_same_tick_same_size_edit_is_in_the_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let root = repo(dir.path(), "project");
        sh(&root, &["config", "core.trustctime", "false"]);
        let file = root.join("note.txt");
        std::fs::write(&file, "hello\n").unwrap();
        // Dated 10 s back before it is indexed, so the index is written well after the entry's
        // mtime and git never treats the entry as racy on its own (cc-03's deterministic setup).
        let tick = std::time::SystemTime::now() - std::time::Duration::from_secs(10);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(tick)
            .unwrap();
        sh(&root, &["add", "note.txt"]);
        sh(&root, &["commit", "-q", "-m", "note"]);
        std::fs::write(&file, "dirty\n").unwrap();
        let set = |p: &Path| {
            std::fs::OpenOptions::new()
                .write(true)
                .open(p)
                .unwrap()
                .set_modified(tick)
                .unwrap()
        };
        set(&file);
        set(&root.join(".git").join("index"));
        assert_eq!(
            sh(
                &root,
                &[
                    "--no-optional-locks",
                    "status",
                    "--porcelain",
                    "--",
                    "note.txt"
                ]
            ),
            "M note.txt",
            "git status on the real index sees the edit"
        );
        // --no-optional-locks: status must not rewrite the index (a rewrite smudges racy entries).
        set(&root.join(".git").join("index"));
        let git = Git::default();
        let captured = capture(&git, &root).await.unwrap();
        assert_eq!(
            sh(
                &root,
                &["show", &format!("{}:note.txt", captured.snapshot_sha)]
            ),
            "dirty"
        );
    }
}

mod inventory_tests {
    use super::*;
    use crate::worktree::inventory::*;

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

    async fn make(git: &Git, root: &Path, data: &Path, branch: &str) -> PathBuf {
        let (_l, sink) = collect();
        let c = create_worktree(git, &input(root, data, branch), &sink)
            .await
            .unwrap();
        release_worktree(git, root, &c).await;
        c.path
    }

    fn reason_of(r: &CleanupPreview, p: &Path) -> (bool, String) {
        let real = std::fs::canonicalize(p).unwrap_or(p.to_path_buf());
        let same =
            |e: &&CleanupEntry| std::fs::canonicalize(&e.path).unwrap_or(e.path.clone()) == real;
        if let Some(e) = r.removed.iter().find(same) {
            (true, e.reason.clone())
        } else {
            (
                false,
                r.kept.iter().find(same).expect("listed").reason.clone(),
            )
        }
    }

    // v1 WorktreeInventoryService sweep (dry run) :836-903, sweepBlocker :822-833.
    #[tokio::test]
    async fn the_cleanup_preview_keeps_what_is_unsafe_and_deletes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let root = repo(dir.path(), "project");
        let git = Git::default();
        let clean = make(&git, &root, &data, "w/clean").await;
        let dirty = make(&git, &root, &data, "w/dirty").await;
        let unpushed = make(&git, &root, &data, "w/unpushed").await;
        let busy = make(&git, &root, &data, "w/busy").await;
        let idle = make(&git, &root, &data, "w/idle").await;
        let finished = make(&git, &root, &data, "w/finished").await;
        let shared = make(&git, &root, &data, "w/shared").await;
        std::fs::write(dirty.join("notes.txt"), "draft").unwrap();
        std::fs::write(unpushed.join("README.md"), "changed\n").unwrap();
        sh(&unpushed, &["commit", "-q", "-am", "local only"]);
        let mut done = thread("t-done", &finished, false, false);
        done.archived = true;
        // A fork shares its source's checkout: the source is archived and done, the fork runs.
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
        };

        let preview = cleanup_preview(&git, &ctx, None).await.unwrap();
        assert_eq!(
            reason_of(&preview, &clean),
            (true, "its commits are on branch main".into())
        );
        assert_eq!(
            reason_of(&preview, &finished),
            (true, "its commits are on branch main".into())
        );
        assert_eq!(
            reason_of(&preview, &dirty),
            (false, "it has 1 file with uncommitted changes".into())
        );
        assert_eq!(
            reason_of(&preview, &unpushed),
            (
                false,
                "it has 2 commits on no remote and no branch holds them".into()
            )
        );
        assert!(
            reason_of(&preview, &busy)
                .1
                .contains("is running or has pending work")
        );
        assert_eq!(
            reason_of(&preview, &idle),
            (
                false,
                "thread t-idle (Thread t-idle) has not finished a run".into()
            )
        );
        let (removable, why) = reason_of(&preview, &shared);
        assert!(!removable && why.contains("t-fork"), "{why}");
        // The main checkout is never listed, and a preview deletes nothing.
        assert_eq!(preview.removed.len() + preview.kept.len(), 7);
        for p in [&clean, &dirty, &unpushed, &busy, &idle, &finished, &shared] {
            assert!(p.exists(), "{} kept on disk", p.display());
        }

        // The inventory lists every worktree with its holders and counts.
        let facts = scan(&git, &ctx, None).await.unwrap();
        assert_eq!(facts.len(), 8);
        let main = facts.iter().find(|f| f.entry.main).unwrap();
        assert!(!main.entry.managed);
        let shared_entry = facts
            .iter()
            .find(|f| f.entry.branch.as_deref() == Some("w/shared"))
            .unwrap();
        assert!(shared_entry.entry.managed);
        assert_eq!(shared_entry.entry.threads.len(), 2);
        let dirty_entry = facts
            .iter()
            .find(|f| f.entry.branch.as_deref() == Some("w/dirty"))
            .unwrap();
        assert_eq!(dirty_entry.entry.dirty_count, Some(1));

        // A folder outside GOAT's projects is refused; a relative repo too.
        let stranger = repo(dir.path(), "stranger");
        let e = scan(&git, &ctx, Some(&stranger)).await.unwrap_err();
        assert!(
            e.to_string()
                .contains("is not a repository of a GOAT project"),
            "{e}"
        );
        let e = scan(&git, &ctx, Some(Path::new("rel"))).await.unwrap_err();
        assert!(matches!(e, InventoryError::InvalidRequest(_)), "{e}");
        // Asking for a project's repository by a linked worktree's path scans that repository.
        let scoped = scan(&git, &ctx, Some(&clean)).await.unwrap();
        assert_eq!(scoped.len(), 8);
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
    use goat2_contracts::{ThreadCard, ThreadStatus, WorktreePreparation};

    const CARD: &str =
        include_str!("../../../goat2-contracts/tests/fixtures/thread_card/example.json");

    fn card(status: ThreadStatus, preparation: Option<WorktreePreparation>) -> ThreadCard {
        let mut c: ThreadCard = serde_json::from_str(CARD).unwrap();
        c.status = status;
        c.active_run_id = None;
        c.open_asks = 0;
        c.open_resends = None;
        let mut ws: goat2_contracts::ThreadWorkspace = serde_json::from_value(serde_json::json!({
            "mode": "worktree", "root": "/r", "worktreePath": "/r/wt", "branch": "b",
            "baseRef": "main", "managed": true, "preparation": null
        }))
        .unwrap();
        ws.preparation = preparation;
        c.workspace = Some(ws);
        c
    }

    // cc-02 P3 on 0157ef881f2: a status or preparation written by a newer build counts as busy.
    #[test]
    fn unknown_states_from_a_newer_build_count_as_busy() {
        let idle = BoundThread::from_card(&card(ThreadStatus::Idle, None)).unwrap();
        assert!(!idle.busy);
        let newer = BoundThread::from_card(&card(ThreadStatus::Unknown("paused".into()), None));
        assert!(newer.unwrap().busy);
        let preparing = BoundThread::from_card(&card(
            ThreadStatus::Idle,
            Some(WorktreePreparation::Unknown("verifying".into())),
        ));
        assert!(preparing.unwrap().busy);
    }

    // cc-02 P3: a worktree whose folder cannot be checked is kept, never "already gone".
    #[tokio::test]
    async fn an_unreadable_parent_is_not_a_missing_worktree() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let root = repo(dir.path(), "project");
        let git = Git::default();
        let (_l, sink) = collect();
        let c = create_worktree(&git, &input(&root, &data, "w/locked"), &sink)
            .await
            .unwrap();
        release_worktree(&git, &root, &c).await;
        let parent = c.path.parent().unwrap().to_path_buf();
        let ctx = InventoryContext {
            threads: Vec::new(),
            project_roots: vec![root.clone()],
            managed_roots: vec![data.join("worktrees")],
        };
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o000)).unwrap();
        let preview = cleanup_preview(&git, &ctx, None).await;
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755)).unwrap();
        let preview = preview.unwrap();
        assert!(preview.removed.is_empty(), "{preview:?}");
        assert_eq!(preview.kept.len(), 1, "{preview:?}");
        assert_ne!(preview.kept[0].reason, "its folder is already gone");
    }
}

mod removal_tests {
    use super::*;
    use crate::worktree::handles::{OpenHandles, parse_lsof};
    use crate::worktree::removal::*;
    use crate::worktree::snapshot::SnapshotStore;

    struct Fixture {
        _dir: tempfile::TempDir,
        root: PathBuf,
        data: PathBuf,
        git: Git,
        store: SnapshotStore,
    }

    async fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let root = repo(dir.path(), "project");
        let store = SnapshotStore::new(&data);
        Fixture {
            root,
            store,
            git: Git::default(),
            data,
            _dir: dir,
        }
    }

    async fn worktree(f: &Fixture, branch: &str) -> PathBuf {
        let (_l, sink) = collect();
        let c = create_worktree(&f.git, &input(&f.root, &f.data, branch), &sink)
            .await
            .unwrap();
        release_worktree(&f.git, &f.root, &c).await;
        c.path
    }

    fn removal(f: &Fixture, wt: &Path) -> RemovalInput {
        RemovalInput {
            thread_id: "t1".into(),
            project_id: None,
            worktree_path: wt.to_path_buf(),
            branch: None,
            base_ref: None,
            reason: "unused for 7 days".into(),
            trash_root: f.data.join("trash").join("worktrees"),
        }
    }

    fn complete() -> OpenHandles {
        OpenHandles {
            complete: true,
            holders: Vec::new(),
        }
    }

    fn listed(f: &Fixture, wt: &Path) -> bool {
        let name = wt.file_name().unwrap().to_string_lossy().into_owned();
        sh(&f.root, &["worktree", "list", "--porcelain"]).contains(&name)
    }

    // Owner decision (2026-12-01): snapshot, atomic rename to trash, prune, re-hash, delete.
    #[tokio::test]
    async fn a_dirty_worktree_is_snapshotted_moved_pruned_and_deleted() {
        let f = fixture().await;
        let wt = worktree(&f, "r/dirty").await;
        std::fs::write(wt.join("README.md"), "edited\n").unwrap();
        std::fs::write(wt.join("new.txt"), "untracked\n").unwrap();
        let out = remove(
            &f.git,
            &f.store,
            &removal(&f, &wt),
            Some(&complete()),
            async || None,
        )
        .await;
        let RemovalOutcome::Removed {
            snapshot_ref,
            has_changes,
        } = out
        else {
            panic!("{out:?}");
        };
        assert!(has_changes);
        assert!(!wt.exists(), "the folder is gone");
        assert!(!listed(&f, &wt), "git's admin entry was pruned");
        assert_eq!(
            sh(&f.root, &["show", &format!("{snapshot_ref}:new.txt")]),
            "untracked"
        );
        assert_eq!(sh(&f.root, &["branch", "--list", "r/dirty"]), "r/dirty");
        let trash = f.data.join("trash").join("worktrees");
        assert_eq!(
            std::fs::read_dir(&trash).unwrap().count(),
            0,
            "nothing left in trash"
        );
    }

    #[tokio::test]
    async fn anything_in_doubt_keeps_the_worktree_where_it_is() {
        let f = fixture().await;
        let wt = worktree(&f, "r/kept").await;
        std::fs::write(wt.join("README.md"), "edited\n").unwrap();
        let input = removal(&f, &wt);
        let kept = |out: RemovalOutcome| match out {
            RemovalOutcome::Kept { reason } => reason,
            other => panic!("{other:?}"),
        };

        // A process holding a file inside it.
        let real = std::fs::canonicalize(&wt).unwrap();
        let held = parse_lsof(
            &format!("p4242\nn{}\n", real.join("log").display()),
            "",
            Some(0),
        );
        let reason = kept(remove(&f.git, &f.store, &input, Some(&held), async || None).await);
        assert_eq!(reason, "a process is using this worktree (pid 4242)");
        // lsof incomplete while it has changes.
        let unknown = OpenHandles::default();
        let reason = kept(remove(&f.git, &f.store, &input, Some(&unknown), async || None).await);
        assert_eq!(reason, "couldn't check which processes use this worktree");
        // Something started between the checks and the move.
        let reason = kept(
            remove(&f.git, &f.store, &input, Some(&complete()), async || {
                Some("thread t1 started".into())
            })
            .await,
        );
        assert_eq!(reason, "thread t1 started");
        // Its workspace lease is held (a turn is starting in it).
        let lease = crate::worktree::lease::try_lease(&wt).unwrap();
        let reason = kept(remove(&f.git, &f.store, &input, Some(&complete()), async || None).await);
        assert_eq!(reason, "worktree is in use");
        drop(lease);
        // Locked by someone.
        sh(
            &f.root,
            &[
                "worktree",
                "lock",
                "--reason",
                "mine",
                &wt.to_string_lossy(),
            ],
        );
        let reason = kept(remove(&f.git, &f.store, &input, Some(&complete()), async || None).await);
        assert_eq!(reason, "the worktree is locked");
        sh(&f.root, &["worktree", "unlock", &wt.to_string_lossy()]);

        assert!(wt.exists() && listed(&f, &wt));
        assert_eq!(
            std::fs::read_to_string(wt.join("README.md")).unwrap(),
            "edited\n"
        );
        // A clean worktree with lsof incomplete is still removed (v1: only changes need lsof).
        let clean = worktree(&f, "r/clean").await;
        let out = remove(
            &f.git,
            &f.store,
            &removal(&f, &clean),
            Some(&unknown),
            async || None,
        )
        .await;
        assert!(
            matches!(
                out,
                RemovalOutcome::Removed {
                    has_changes: false,
                    ..
                }
            ),
            "{out:?}"
        );
    }

    #[tokio::test]
    async fn a_change_after_the_move_is_kept_in_trash() {
        let f = fixture().await;
        let wt = worktree(&f, "r/late").await;
        std::fs::write(wt.join("README.md"), "edited\n").unwrap();
        let input = removal(&f, &wt);
        let prepared = prepare(&f.git, &f.store, &input, Some(&complete()))
            .await
            .unwrap();
        let moved = move_aside(&input).unwrap();
        assert!(!wt.exists());
        // A process that had the file open writes after the rename (owner-accepted window).
        std::fs::write(moved.join("README.md"), "written late\n").unwrap();
        let out = finish(
            &f.git,
            &prepared,
            &moved,
            &removal_scratch(&input.trash_root),
        )
        .await;
        let RemovalOutcome::Retained {
            recoverable_path,
            why: RetainedWhy::Changed,
            ..
        } = out
        else {
            panic!("{out:?}");
        };
        assert_eq!(recoverable_path, moved);
        assert_eq!(
            std::fs::read_to_string(moved.join("README.md")).unwrap(),
            "written late\n"
        );
        assert!(!listed(&f, &wt), "its git entry went all the same");
    }

    // cc-03 P1 on 0a678ea65b1: only a linked worktree's own top folder is ever moved.
    #[tokio::test]
    async fn the_main_tree_a_subfolder_a_symlink_or_submodules_are_never_moved() {
        let f = fixture().await;
        std::fs::write(f.root.join("README.md"), "edited\n").unwrap();
        let kept = |out: RemovalOutcome| match out {
            RemovalOutcome::Kept { reason } => reason,
            other => panic!("{other:?}"),
        };
        let main = removal(&f, &f.root);
        let reason = kept(remove(&f.git, &f.store, &main, Some(&complete()), async || None).await);
        assert_eq!(reason, "it is not a linked worktree's top folder");
        assert!(
            f.root.join(".git").is_dir(),
            "the repository stays where it is"
        );

        let wt = worktree(&f, "r/guard").await;
        std::fs::create_dir_all(wt.join("sub")).unwrap();
        std::fs::write(wt.join("sub").join("f.txt"), "x\n").unwrap();
        let sub = removal(&f, &wt.join("sub"));
        let reason = kept(remove(&f.git, &f.store, &sub, Some(&complete()), async || None).await);
        assert_eq!(reason, "it is not a linked worktree's top folder");

        let link = f.data.join("link-to-wt");
        std::os::unix::fs::symlink(&wt, &link).unwrap();
        let reason = kept(
            remove(
                &f.git,
                &f.store,
                &removal(&f, &link),
                Some(&complete()),
                async || None,
            )
            .await,
        );
        assert_eq!(reason, "its path is a symbolic link");

        // A gitlink (submodule) in the index: its own work would not be in the snapshot.
        let head = sh(&wt, &["rev-parse", "HEAD"]);
        sh(
            &wt,
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("160000,{head},vendor/lib"),
            ],
        );
        let reason = kept(
            remove(
                &f.git,
                &f.store,
                &removal(&f, &wt),
                Some(&complete()),
                async || None,
            )
            .await,
        );
        assert_eq!(
            reason,
            "it has submodules, which cleanup does not remove yet"
        );
        assert!(wt.exists() && listed(&f, &wt));
    }

    // cc-03 P2: only this worktree's own git entry goes; another one whose folder is missing
    // right now (an unmounted volume) keeps its entry.
    #[tokio::test]
    async fn another_worktree_with_a_missing_folder_keeps_its_git_entry() {
        let f = fixture().await;
        let away = worktree(&f, "r/away").await;
        let parked = f.data.join("parked");
        std::fs::rename(&away, &parked).unwrap();
        let wt = worktree(&f, "r/target").await;
        let out = remove(
            &f.git,
            &f.store,
            &removal(&f, &wt),
            Some(&complete()),
            async || None,
        )
        .await;
        assert!(matches!(out, RemovalOutcome::Removed { .. }), "{out:?}");
        assert!(!listed(&f, &wt));
        assert!(listed(&f, &away), "the other entry is still there");
    }

    // lane E P1: a run (or a fork capture) holding the folder shared keeps removal out, and a
    // removal in progress refuses new shared holders.
    #[tokio::test]
    async fn a_run_holding_the_folder_keeps_it_and_a_removal_refuses_new_runs() {
        let f = fixture().await;
        let wt = worktree(&f, "r/held").await;
        let run = crate::worktree::lease::try_share(&wt).unwrap();
        let out = remove(
            &f.git,
            &f.store,
            &removal(&f, &wt),
            Some(&complete()),
            async || None,
        )
        .await;
        assert_eq!(
            out,
            RemovalOutcome::Kept {
                reason: "worktree is in use".into()
            }
        );
        drop(run);
        // While removal's own checks run (inside still_free), a new run is refused.
        let out = remove(
            &f.git,
            &f.store,
            &removal(&f, &wt),
            Some(&complete()),
            async || {
                assert_eq!(
                    crate::worktree::lease::try_share(&wt).unwrap_err(),
                    crate::worktree::lease::BEING_CLEANED_UP
                );
                None
            },
        )
        .await;
        assert!(matches!(out, RemovalOutcome::Removed { .. }), "{out:?}");
    }

    #[tokio::test]
    async fn host_remove_worktree_reaps_active_terminals_in_worktree_and_preserves_siblings() {
        use std::sync::Arc;

        use goat2_contracts::{
            EngineConfig, FollowUpMode, ProjectId, ProjectText, ThreadCreated, ThreadId,
            ThreadKind, ThreadWorkspace,
        };
        use serde_json::json;

        use crate::core::{Host, HostOptions};
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::projects::{ProjectCreate, Projects, ProjectsOptions};
        use crate::stall::StallRecorder;
        use crate::store::{LaneAStore, ThreadStore};
        use crate::terminal::fake_core::{FakeCore, record};
        use crate::terminal::{TerminalConfig, TerminalService};
        use crate::worktree::remove_host::{RemoveRefusal, RemoveRequest, host_remove_worktree};

        let f = fixture().await;
        let wt = worktree(&f, "r/term-target").await;
        let wt_sub = wt.join("sub");
        std::fs::create_dir_all(&wt_sub).unwrap();
        let wt_sibling = f.data.join("worktrees").join("term-target-sibling");
        std::fs::create_dir_all(&wt_sibling).unwrap();

        let projects = Projects::open(ProjectsOptions::for_data_dir(&f.data)).unwrap();
        projects
            .create(ProjectCreate {
                project_id: ProjectId::new("proj"),
                title: ProjectText::parse("proj").unwrap(),
                workspace_root: f.root.display().to_string(),
                create_workspace_root_if_missing: false,
                scripts: None,
                key: None,
            })
            .unwrap();
        drop(projects);

        let (store, _) = LaneAStore::open(&f.data).unwrap();
        let engine: EngineConfig = serde_json::from_value(json!({
            "providerInstanceId": "codex",
            "modelSelection": {"instanceId": "codex", "model": "test"},
            "runtimeMode": "full-access",
            "cwd": wt.display().to_string()
        }))
        .unwrap();
        let workspace: ThreadWorkspace = serde_json::from_value(json!({
            "mode": "worktree",
            "root": f.root.display().to_string(),
            "worktreePath": wt.display().to_string(),
            "branch": "r/term-target",
            "baseRef": null,
            "managed": true,
            "preparation": null
        }))
        .unwrap();
        let tid = ThreadId::from("thr_wt_term");
        store
            .create(
                &tid,
                ThreadCreated {
                    kind: ThreadKind::User,
                    title: "wt term".into(),
                    project_id: Some(ProjectId::new("proj")),
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: None,
                    workspace: Some(workspace),
                    client_request_id: None,
                    request_hash: None,
                    engine,
                    follow_up_mode: FollowUpMode::Steer,
                },
            )
            .unwrap();

        // Preload a foreign unlabelled terminal in `wt`: ownership boundary must never touch it.
        let mut foreign = record("t1", json!({}), "live");
        foreign["cwd"] = json!(wt.display().to_string());
        let core = FakeCore::start(vec![foreign]).await;

        let mut opts = HostOptions::new(
            f.data.clone(),
            1,
            "token".into(),
            f.root.display().to_string(),
        );
        opts.terminal_config = Some(TerminalConfig {
            data_dir: f.data.clone(),
            socket: core.socket.clone(),
            hc_program: None,
            history_lines: 5_000,
            history_bytes: 1 << 20,
        });
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(&f.data).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();

        let terminals: Arc<TerminalService> = host.inner.terminals.clone();
        let t_wt = terminals
            .open(tid.as_str(), &wt.display().to_string(), vec![], 80, 24)
            .await
            .unwrap();
        let t_sub = terminals
            .open(tid.as_str(), &wt_sub.display().to_string(), vec![], 80, 24)
            .await
            .unwrap();
        let t_sibling = terminals
            .open(
                tid.as_str(),
                &wt_sibling.display().to_string(),
                vec![],
                80,
                24,
            )
            .await
            .unwrap();

        // 1. If a workspace lease is held, removal is refused BEFORE reaping terminals.
        let held_lease = crate::worktree::lease::try_share(&wt).expect("acquire shared lease");
        let leased_refusal = host_remove_worktree(
            &host,
            &RemoveRequest {
                path: Some(wt.clone()),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
        assert!(
            matches!(leased_refusal, RemoveRefusal::InUse(_)),
            "{leased_refusal:?}"
        );
        assert_eq!(terminals.list(tid.as_str()).await.unwrap().len(), 3);
        let log_while_leased = core.log();
        assert!(
            !log_while_leased.contains(&format!("kill {}", t_wt.address))
                && !log_while_leased.contains(&format!("kill {}", t_sub.address)),
            "terminals must not be killed when workspace lease refuses removal: {log_while_leased:?}"
        );
        drop(held_lease);

        // 2. If a live agent session holds the worktree, removal is refused BEFORE reaping terminals.
        host.inner
            .runtime
            .lock()
            .unwrap()
            .entry(tid.clone())
            .or_default()
            .session_alive = true;
        let refused = host_remove_worktree(
            &host,
            &RemoveRequest {
                path: Some(wt.clone()),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(refused, RemoveRefusal::InUse(_)), "{refused:?}");
        assert_eq!(terminals.list(tid.as_str()).await.unwrap().len(), 3);
        let log_while_held = core.log();
        assert!(
            !log_while_held.contains(&format!("kill {}", t_wt.address))
                && !log_while_held.contains(&format!("kill {}", t_sub.address)),
            "terminals must not be killed when holder_now refuses removal: {log_while_held:?}"
        );

        // 3. Once clear, removal reaps active terminals in `wt` and `wt/sub`, leaves `wt-sibling`
        //    and foreign terminals untouched, and removes the worktree cleanly.
        host.inner
            .runtime
            .lock()
            .unwrap()
            .get_mut(&tid)
            .unwrap()
            .session_alive = false;
        let removed = host_remove_worktree(
            &host,
            &RemoveRequest {
                path: Some(wt.clone()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert!(removed.removed);
        assert!(!wt.exists());

        let log = core.log();
        for addr in [&t_wt.address, &t_sub.address] {
            assert!(log.contains(&format!("kill {addr}")), "{log:?}");
            assert!(log.contains(&format!("rm {addr}")), "{log:?}");
        }
        assert!(
            !log.contains(&format!("kill {}", t_sibling.address)),
            "{log:?}"
        );
        assert!(
            !log.contains(&format!("rm {}", t_sibling.address)),
            "{log:?}"
        );
        assert!(!log.contains(&"kill t1".to_string()), "{log:?}");
        assert!(!log.contains(&"rm t1".to_string()), "{log:?}");

        let remaining = terminals.list(tid.as_str()).await.unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].address, t_sibling.address);
        assert!(remaining[0].live);

        host.shutdown().await;
    }
}

mod worktree_safety_tests {
    use super::*;
    use crate::worktree::create::verify_worktree_hook_digest;
    use crate::worktree::directory::{
        cache_scratch_root, is_raw_tmp_path, resolve_worktree_scratch_dir, scratch_dir,
        scratch_root, validate_scratch_path,
    };
    use crate::worktree::prepare::{PrepareExtras, PrepareRequest, prepare, prepare_with_approval};
    use crate::worktree::remove_host::{RemoveRequest, host_remove_worktree};
    use crate::worktree::setup_script::{
        APPROVED_SETUP_SCRIPTS_FILE, ApprovedScriptDigests, ScriptDigestError, SetupScriptApproval,
        SetupScriptEnvOptions, approve_project_setup_script, compute_file_sha256,
        compute_script_sha256, compute_script_sha256_in_worktree,
        resolve_pnpm_store_dir_from_env_or_probe, setup_script_env_with_options,
        shared_pnpm_store_dir, verify_hook_file_digest, verify_setup_script_digest,
        verify_setup_script_digest_for_project,
    };

    async fn strict_prepare(
        git: &Git,
        req: &PrepareRequest,
    ) -> Result<crate::worktree::prepare::Prepared, crate::worktree::prepare::PreparationFailure>
    {
        prepare_with_approval(git, req, &SetupScriptApproval::StrictFromDataDir, &|_| {
            Ok(())
        })
        .await
    }

    #[tokio::test]
    async fn env_enabled_refuses_unapproved_setup() {
        if std::env::var_os("GOAT2_TEST_PREPARE_STRICT_CHILD").is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .arg("env_enabled_refuses_unapproved_setup")
                .env("GOAT2_TEST_PREPARE_STRICT_CHILD", "1")
                .env("GOAT2_ENFORCE_SETUP_SCRIPT_DIGEST", "1")
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = repo(dir.path(), "project");
        let marker = dir.path().join("should-not-run");
        std::fs::write(
            root.join("goat.json"),
            serde_json::json!({"scripts": [{
                "name": "Setup", "command": format!("touch '{}'", marker.display()),
                "runOnWorktreeCreate": true, "async": false
            }]})
            .to_string(),
        )
        .unwrap();
        sh(&root, &["add", "goat.json"]);
        sh(&root, &["commit", "-qm", "add setup"]);
        let req = PrepareRequest {
            project_title: "project".into(), project_root: root,
            strategy: serde_json::from_value(serde_json::json!({
                "type": "worktree", "baseRef": "main", "branch": "strict-env", "startFromOrigin": false
            })).unwrap(),
            default_dir: dir.path().join("data/worktrees"), worktrees_directory: String::new(),
            home: Some(dir.path().to_path_buf()), shell: PathBuf::from("/bin/sh"),
            extras: PrepareExtras::default(), resume: None, planned_branch: None,
        };
        let err = prepare(&Git::default(), &req).await.unwrap_err();
        assert!(err.error.contains("not approved"), "{}", err.error);
        assert!(!marker.exists());
    }

    #[test]
    fn scratch_path_validation_refuses_raw_tmp_and_accepts_cache_hierarchy() {
        assert!(is_raw_tmp_path(Path::new("/tmp")));
        assert!(is_raw_tmp_path(Path::new("/tmp/goat-scratch")));
        assert!(is_raw_tmp_path(Path::new("/private/tmp/work")));
        assert!(is_raw_tmp_path(&std::env::temp_dir().join("direct")));
        assert!(validate_scratch_path(Path::new("/tmp/goat-scratch")).is_err());
        assert!(validate_scratch_path(Path::new("relative/scratch")).is_err());

        let home = PathBuf::from("/tmp/isolated-test-home");
        let root = cache_scratch_root(Some(&home), Path::new("/tmp/data/worktrees"));
        assert_eq!(root, home.join(".cache/goat2/scratch"));
        let wt_scratch = resolve_worktree_scratch_dir(
            Some(&home),
            Path::new("/tmp/data/worktrees"),
            Path::new("/tmp/data/worktrees/repo/feat-1"),
        )
        .unwrap();
        assert!(wt_scratch.starts_with(&root));
        assert!(!is_raw_tmp_path(&wt_scratch));
        assert!(validate_scratch_path(&wt_scratch).is_ok());
    }

    #[test]
    fn shared_pnpm_store_and_scratch_env_respect_env_and_probe() {
        // Explicit npm_config_store_dir takes precedence over PNPM_STORE_DIR and probe.
        let probed = std::sync::atomic::AtomicBool::new(false);
        let from_npm = resolve_pnpm_store_dir_from_env_or_probe(
            Some("/custom/npm-store"),
            Some("/custom/pnpm-store"),
            || {
                probed.store(true, std::sync::atomic::Ordering::SeqCst);
                Some(PathBuf::from("/probed/store"))
            },
        );
        assert_eq!(from_npm, Some(PathBuf::from("/custom/npm-store")));
        assert!(!probed.load(std::sync::atomic::Ordering::SeqCst));

        // PNPM_STORE_DIR takes precedence over probe when npm_config_store_dir is absent/blank.
        let from_pnpm = resolve_pnpm_store_dir_from_env_or_probe(
            Some("  "),
            Some("/custom/pnpm-store"),
            || Some(PathBuf::from("/probed/store")),
        );
        assert_eq!(from_pnpm, Some(PathBuf::from("/custom/pnpm-store")));

        // Falls back to probe callback when env overrides are absent.
        let from_probe =
            resolve_pnpm_store_dir_from_env_or_probe(None, None, || Some(PathBuf::from("/probed")));
        assert_eq!(from_probe, Some(PathBuf::from("/probed")));

        // Returns None instead of guessing a hard-coded store path when pnpm is unavailable.
        assert_eq!(
            resolve_pnpm_store_dir_from_env_or_probe(None, None, || None),
            None
        );

        let home = PathBuf::from("/tmp/home-pnpm-test");
        let scratch = home.join(".cache/goat2/scratch/wt-123456");
        let env = setup_script_env_with_options(
            Path::new("/repo"),
            Some(Path::new("/repo-wt")),
            &SetupScriptEnvOptions {
                scratch_dir: Some(&scratch),
                home: Some(&home),
            },
        );
        let lookup = |key: &str| env.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
        assert_eq!(lookup("GOAT_SCRATCH"), Some(scratch.to_str().unwrap()));
        if let Some(store) = shared_pnpm_store_dir(Some(&home)) {
            assert_eq!(
                lookup("npm_config_store_dir"),
                Some(store.to_str().unwrap())
            );
            assert_eq!(lookup("PNPM_STORE_DIR"), Some(store.to_str().unwrap()));
        } else {
            assert_eq!(lookup("npm_config_store_dir"), None);
            assert_eq!(lookup("PNPM_STORE_DIR"), None);
        }
    }

    #[tokio::test]
    async fn create_worktree_places_scratch_under_home_cache_with_unindexed_marker() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let root = repo(dir.path(), "project");
        let git = Git::default();
        let (_log, sink) = collect();
        let mut inp = input(&root, dir.path(), "cache/scratch");
        inp.home = Some(home.clone());
        let created = create_worktree(&git, &inp, &sink).await.unwrap();
        let expected_root = home.join(".cache/goat2/scratch");
        let scratch = created.scratch.as_ref().unwrap();
        assert!(scratch.is_dir());
        assert!(scratch.starts_with(&expected_root));
        assert!(expected_root.join(".metadata_never_index").exists());
        release_worktree(&git, &root, &created).await;
    }

    #[tokio::test]
    async fn unapproved_setup_script_is_rejected_fail_closed_under_strict_explicit_and_initialized_store()
     {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        let root = repo(dir.path(), "project");
        let sentinel = dir.path().join("must-not-exist");
        let command = format!("touch '{}'", sentinel.display());
        std::fs::write(
            root.join("goat.json"),
            serde_json::json!({
                "scripts": [{
                    "name": "Setup",
                    "command": command,
                    "runOnWorktreeCreate": true,
                    "async": false
                }]
            })
            .to_string(),
        )
        .unwrap();
        sh(&root, &["add", "goat.json"]);
        sh(&root, &["commit", "-qm", "add unapproved setup"]);

        let mk_req = |branch: &str| PrepareRequest {
            project_title: "project".into(),
            project_root: root.clone(),
            strategy: serde_json::from_value(serde_json::json!({
                "type": "worktree",
                "baseRef": "main",
                "branch": branch,
                "startFromOrigin": false
            }))
            .unwrap(),
            default_dir: data_dir.join("worktrees"),
            worktrees_directory: String::new(),
            home: Some(home.clone()),
            shell: PathBuf::from("/bin/sh"),
            extras: PrepareExtras::default(),
            resume: None,
            planned_branch: None,
        };

        // The default permits an unapproved script before an approval store exists.
        assert!(!data_dir.join(APPROVED_SETUP_SCRIPTS_FILE).exists());
        prepare(&Git::default(), &mk_req("gate-default-missing"))
            .await
            .unwrap();
        assert!(sentinel.exists());
        std::fs::remove_file(&sentinel).unwrap();
        // Strict mode (B1 card) still refuses an unapproved script with redacted details.
        let default_err = strict_prepare(&Git::default(), &mk_req("gate-default-strict"))
            .await
            .unwrap_err();
        assert_eq!(
            default_err.reason,
            goat2_contracts::PreparationFailureReason::SetupScript
        );
        assert!(default_err.can_retry);
        let details = default_err.setup_script_approval.as_ref().unwrap();
        assert_eq!(details.name, "Setup");
        assert_eq!(details.command, "***");
        assert_eq!(details.digest.len(), 64);
        assert!(default_err.error.contains("Setup"), "{}", default_err.error);
        assert!(
            default_err.error.contains("sha256:"),
            "{}",
            default_err.error
        );
        assert!(!sentinel.exists());

        let mut retry = mk_req("gate-default-strict");
        retry.resume = default_err.created.as_deref().cloned();
        assert!(
            retry.resume.is_some(),
            "failure must retain the new checkout"
        );
        retry.extras.skip_setup = true;
        strict_prepare(&Git::default(), &retry)
            .await
            .expect("skip permits this retry");
        assert!(!sentinel.exists(), "skipped setup must not execute");
        retry.extras.skip_setup = false;
        let refused_again = strict_prepare(&Git::default(), &retry).await.unwrap_err();
        assert_eq!(
            refused_again.reason,
            goat2_contracts::PreparationFailureReason::SetupScript
        );
        assert!(!sentinel.exists());
        let checkout = PathBuf::from(&retry.resume.as_ref().unwrap().path);
        sh(&checkout, &["checkout", "-qb", "replacement-branch"]);
        retry.extras.skip_setup = true;
        let replaced = strict_prepare(&Git::default(), &retry).await.unwrap_err();
        assert!(
            replaced.error.contains("recorded branch"),
            "{}",
            replaced.error
        );
        assert!(!sentinel.exists());

        // 1. StrictFromDataDir fails closed even when approved-setup-scripts.json does not exist yet.
        let strict_err = prepare_with_approval(
            &Git::default(),
            &mk_req("gate-strict"),
            &SetupScriptApproval::StrictFromDataDir,
            &|_| Ok(()),
        )
        .await
        .unwrap_err();
        assert_eq!(
            strict_err.reason,
            goat2_contracts::PreparationFailureReason::SetupScript
        );
        assert!(strict_err.can_retry);
        assert!(strict_err.error.contains("Setup"), "{}", strict_err.error);
        assert!(strict_err.error.contains("sha256:"), "{}", strict_err.error);
        assert!(!sentinel.exists());

        // 2. Explicit empty approval set fails closed.
        let explicit_err = prepare_with_approval(
            &Git::default(),
            &mk_req("gate-explicit"),
            &SetupScriptApproval::Explicit(ApprovedScriptDigests::new()),
            &|_| Ok(()),
        )
        .await
        .unwrap_err();
        assert_eq!(
            explicit_err.reason,
            goat2_contracts::PreparationFailureReason::SetupScript
        );
        assert!(explicit_err.can_retry);
        assert!(!sentinel.exists());

        // An initialized store does not enable the default gate either.
        ApprovedScriptDigests::new()
            .save_to_data_dir(&data_dir)
            .unwrap();
        prepare(&Git::default(), &mk_req("gate-initialized"))
            .await
            .unwrap();
        assert!(sentinel.exists());
        std::fs::remove_file(&sentinel).unwrap();
        // Strict mode (B1 card) still refuses an unapproved script with redacted details.
        let init_err = strict_prepare(&Git::default(), &mk_req("gate-initialized-strict"))
            .await
            .unwrap_err();
        assert_eq!(
            init_err.reason,
            goat2_contracts::PreparationFailureReason::SetupScript
        );
        assert!(init_err.can_retry);
        assert!(init_err.error.contains("Setup"), "{}", init_err.error);
        assert!(init_err.error.contains("sha256:"), "{}", init_err.error);
        assert!(
            !sentinel.exists(),
            "unapproved setup script must never execute"
        );
        let secret = "sk-abcdefghijklmnop";
        let pg_secret = "synthetic-db-value-4821";
        let secret_command = format!("echo {secret}\nPGPASSWORD={pg_secret} psql\necho after");
        std::fs::write(
            root.join("goat.json"),
            serde_json::json!({"scripts":[{
                "name":"Setup", "command":secret_command, "runOnWorktreeCreate":true, "async":false
            }]})
            .to_string(),
        )
        .unwrap();
        sh(&root, &["add", "goat.json"]);
        sh(&root, &["commit", "-qm", "secret in setup"]);
        let secret_err = strict_prepare(&Git::default(), &mk_req("gate-secret"))
            .await
            .unwrap_err();
        let body = goat2_contracts::TurnItemBody::WorkspacePreparation {
            error: secret_err.error,
            can_retry: secret_err.can_retry,
            log: secret_err.log,
            reason: Some(secret_err.reason),
            setup_script_approval: secret_err.setup_script_approval.map(|details| *details),
        };
        let serialized = serde_json::to_string(&body).unwrap();
        assert!(!serialized.contains(secret));
        assert!(!serialized.contains(pg_secret));
        assert!(serialized.contains("***"));

        // These strings stand in for credentials in forms that log redaction cannot
        // reliably recognize as shell syntax. Never include them in assertion output.
        use crate::store::ThreadStore;
        let (store, _) = crate::store::LaneAStore::open(&data_dir).unwrap();
        let thread_id = goat2_contracts::ThreadId::new("preview-test");
        let fixture: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
        ))
        .unwrap();
        store
            .create(
                &thread_id,
                goat2_contracts::ThreadCreated {
                    kind: goat2_contracts::ThreadKind::User,
                    title: "preview test".into(),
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
                    engine: fixture.engine,
                    follow_up_mode: goat2_contracts::FollowUpMode::Steer,
                },
            )
            .unwrap();
        for (index, (name, expected)) in [
            ("Setup Worktree", "Setup Worktree"),
            ("Setup password=synthetic-name-secret-5829", "***"),
        ]
        .iter()
        .enumerate()
        {
            let command = "node scripts/setup-worktree.ts";
            std::fs::write(
                root.join("goat.json"),
                serde_json::json!({"scripts":[{
                    "name": name, "command": command, "runOnWorktreeCreate": true, "async": false
                }]})
                .to_string(),
            )
            .unwrap();
            sh(&root, &["add", "goat.json"]);
            sh(&root, &["commit", "-qm", "setup name test"]);
            let failure = strict_prepare(&Git::default(), &mk_req(&format!("gate-name-{index}")))
                .await
                .unwrap_err();
            let details = failure.setup_script_approval.as_ref().unwrap();
            assert_eq!(&details.name, expected);
            assert_eq!(details.command, "***");
            let events = crate::worktree::wiring::prepared_events(&thread_id, None, Err(failure));
            let emitted = store.append(&thread_id, events).unwrap();
            let payload = serde_json::to_string(&emitted.lines).unwrap();
            assert!(!payload.contains("synthetic-name-secret-5829"));
            assert!(!payload.contains(command));
        }
        let cases = [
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
        ];
        for (index, (command, canary)) in cases.iter().enumerate() {
            std::fs::write(
                root.join("goat.json"),
                serde_json::json!({"scripts":[{
                    "name":"Setup", "command":command, "runOnWorktreeCreate":true, "async":false
                }]})
                .to_string(),
            )
            .unwrap();
            sh(&root, &["add", "goat.json"]);
            sh(&root, &["commit", "-qm", "setup test"]);
            let failure =
                strict_prepare(&Git::default(), &mk_req(&format!("gate-redaction-{index}")))
                    .await
                    .unwrap_err();
            assert!(failure.setup_script_approval.as_ref().unwrap().command == "***");
            let events = crate::worktree::wiring::prepared_events(&thread_id, None, Err(failure));
            let emitted = store.append(&thread_id, events).unwrap();
            let stored = store.read_after(&thread_id, 0).unwrap();
            for payload in [
                serde_json::to_string(&emitted.lines).unwrap(),
                serde_json::to_string(&stored).unwrap(),
            ] {
                assert!(!payload.contains(canary));
                assert!(!payload.contains(command));
                assert!(payload.contains("***"));
            }
        }

        // A path extracted from the command is not necessarily recognizable as a secret.
        let canary = "synthetic-path-value-5829";
        let command = format!("sh ../{canary}/setup.sh");
        std::fs::write(
            root.join("goat.json"),
            serde_json::json!({"scripts":[{
                "name":"Setup", "command":command, "runOnWorktreeCreate":true, "async":false
            }]})
            .to_string(),
        )
        .unwrap();
        sh(&root, &["add", "goat.json"]);
        sh(&root, &["commit", "-qm", "setup path test"]);
        let failure = strict_prepare(&Git::default(), &mk_req("gate-redaction-path"))
            .await
            .unwrap_err();
        assert_eq!(
            failure.reason,
            goat2_contracts::PreparationFailureReason::SetupScript
        );
        assert!(!failure.can_retry);
        assert!(failure.setup_script_approval.is_none());
        assert!(
            failure
                .error
                .contains("check the setup script, its referenced files")
        );
        assert!(!failure.error.contains(canary));
        let preparation_log = failure.log.as_deref().unwrap();
        assert!(preparation_log.contains("check the setup script, its referenced files"));
        assert!(!preparation_log.contains(canary));
        let events = crate::worktree::wiring::prepared_events(&thread_id, None, Err(failure));
        let emitted = store.append(&thread_id, events).unwrap();
        let stored = store.read_after(&thread_id, 0).unwrap();
        for payload in [
            serde_json::to_string(&emitted.lines).unwrap(),
            serde_json::to_string(&stored).unwrap(),
        ] {
            assert!(!payload.contains(canary));
            assert!(!payload.contains(&command));
            assert!(payload.contains("check the setup script, its referenced files"));
        }
    }

    #[tokio::test]
    async fn approved_setup_script_runs_with_scratch_env_and_rejects_tampering() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        let root = repo(dir.path(), "project");
        let out_file = dir.path().join("env-capture.txt");
        let command = format!(
            "printf '%s|%s|%s\\n' \"$GOAT_SCRATCH\" \"$npm_config_store_dir\" \"$PNPM_STORE_DIR\" > '{}'",
            out_file.display()
        );
        let spec = ProjectScriptSpec {
            id: "Setup".into(),
            name: "Setup".into(),
            command: command.clone(),
            run_on_worktree_create: true,
            run_async: Some(false),
        };
        let digest = approve_project_setup_script(&data_dir, &root, &root, &spec).unwrap();
        assert_eq!(digest.len(), 64);
        let loaded = ApprovedScriptDigests::load_from_data_dir(&data_dir).unwrap();
        assert_eq!(
            verify_setup_script_digest_for_project(&root, &root, &spec, &loaded).unwrap(),
            digest
        );

        std::fs::write(
            root.join("goat.json"),
            serde_json::json!({
                "scripts": [{
                    "name": "Setup",
                    "command": command,
                    "runOnWorktreeCreate": true,
                    "async": false
                }]
            })
            .to_string(),
        )
        .unwrap();
        sh(&root, &["add", "goat.json"]);
        sh(&root, &["commit", "-qm", "add approved setup"]);

        let req = PrepareRequest {
            project_title: "project".into(),
            project_root: root.clone(),
            strategy: serde_json::from_value(serde_json::json!({
                "type": "worktree",
                "baseRef": "main",
                "branch": "gate-approved",
                "startFromOrigin": false
            }))
            .unwrap(),
            default_dir: data_dir.join("worktrees"),
            worktrees_directory: String::new(),
            home: Some(home.clone()),
            shell: PathBuf::from("/bin/sh"),
            extras: PrepareExtras::default(),
            resume: None,
            planned_branch: None,
        };
        let prepared = strict_prepare(&Git::default(), &req).await.unwrap();
        assert!(prepared.workspace.worktree_path.is_some());
        let captured = std::fs::read_to_string(&out_file).unwrap();
        let parts: Vec<&str> = captured.trim_end_matches('\n').split('|').collect();
        assert_eq!(parts.len(), 3, "captured={captured:?}");
        let expected_scratch_root = home.join(".cache/goat2/scratch");
        assert!(
            Path::new(parts[0]).starts_with(&expected_scratch_root),
            "GOAT_SCRATCH={} expected under {}",
            parts[0],
            expected_scratch_root.display()
        );
        assert!(Path::new(parts[0]).is_dir());
        if let Some(expected_store) = shared_pnpm_store_dir(Some(&home)) {
            assert_eq!(Path::new(parts[1]), expected_store.as_path());
            assert_eq!(Path::new(parts[2]), expected_store.as_path());
        }

        // Tamper with goat.json after approval: digest mismatch must fail closed without executing.
        let tampered_sentinel = dir.path().join("tampered-ran");
        let tampered_cmd = format!("touch '{}'", tampered_sentinel.display());
        std::fs::write(
            root.join("goat.json"),
            serde_json::json!({
                "scripts": [{
                    "name": "Setup",
                    "command": tampered_cmd,
                    "runOnWorktreeCreate": true,
                    "async": false
                }]
            })
            .to_string(),
        )
        .unwrap();
        sh(&root, &["add", "goat.json"]);
        sh(&root, &["commit", "-qm", "tamper setup"]);

        let req_tampered = PrepareRequest {
            strategy: serde_json::from_value(serde_json::json!({
                "type": "worktree",
                "baseRef": "main",
                "branch": "gate-tampered",
                "startFromOrigin": false
            }))
            .unwrap(),
            ..req
        };
        let mut default_req = req_tampered.clone();
        default_req.strategy = serde_json::from_value(serde_json::json!({
            "type": "worktree", "baseRef": "main", "branch": "gate-tampered-default",
            "startFromOrigin": false
        }))
        .unwrap();
        prepare(&Git::default(), &default_req).await.unwrap();
        assert!(tampered_sentinel.exists());
        std::fs::remove_file(&tampered_sentinel).unwrap();
        let err = strict_prepare(&Git::default(), &req_tampered)
            .await
            .unwrap_err();
        assert_eq!(
            err.reason,
            goat2_contracts::PreparationFailureReason::SetupScript
        );
        assert!(err.can_retry);
        assert!(err.error.contains("SHA-256 mismatch"), "{}", err.error);
        assert!(!tampered_sentinel.exists());
    }

    #[test]
    fn project_scoped_approvals_do_not_collide_across_projects() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let project_a = dir.path().join("project-a");
        let project_b = dir.path().join("project-b");
        std::fs::create_dir_all(&project_a).unwrap();
        std::fs::create_dir_all(&project_b).unwrap();

        let script_a = ProjectScriptSpec {
            id: "Setup".into(),
            name: "Setup".into(),
            command: "echo project-a".into(),
            run_on_worktree_create: true,
            run_async: Some(false),
        };
        let script_b = ProjectScriptSpec {
            id: "Setup".into(),
            name: "Setup".into(),
            command: "echo project-b".into(),
            run_on_worktree_create: true,
            run_async: Some(false),
        };

        let digest_a =
            approve_project_setup_script(&data_dir, &project_a, &project_a, &script_a).unwrap();
        let digest_b =
            approve_project_setup_script(&data_dir, &project_b, &project_b, &script_b).unwrap();
        assert_ne!(digest_a, digest_b);

        let loaded = ApprovedScriptDigests::load_from_data_dir(&data_dir).unwrap();
        assert_eq!(
            verify_setup_script_digest_for_project(&project_a, &project_a, &script_a, &loaded)
                .unwrap(),
            digest_a,
            "approving project B must not overwrite project A's approval"
        );
        assert_eq!(
            verify_setup_script_digest_for_project(&project_b, &project_b, &script_b, &loaded)
                .unwrap(),
            digest_b
        );
        // Project A's script must not verify under Project B and vice versa.
        assert!(matches!(
            verify_setup_script_digest_for_project(&project_b, &project_b, &script_a, &loaded),
            Err(ScriptDigestError::DigestMismatch { .. })
        ));
    }

    #[tokio::test]
    async fn referenced_local_script_file_modification_and_symlink_escape_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        let root = repo(dir.path(), "project");

        std::fs::create_dir_all(root.join("scripts")).unwrap();
        let marker = dir.path().join("local-script-ran");
        let script_path = root.join("scripts/setup.sh");
        std::fs::write(
            &script_path,
            format!("#!/bin/sh\necho ok > '{}'\n", marker.display()),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let spec = ProjectScriptSpec {
            id: "Setup".into(),
            name: "Setup".into(),
            command: "./scripts/setup.sh".into(),
            run_on_worktree_create: true,
            run_async: Some(false),
        };
        std::fs::write(
            root.join("goat.json"),
            serde_json::json!({
                "scripts": [{
                    "name": "Setup",
                    "command": "./scripts/setup.sh",
                    "runOnWorktreeCreate": true,
                    "async": false
                }]
            })
            .to_string(),
        )
        .unwrap();
        sh(&root, &["add", "goat.json", "scripts/setup.sh"]);
        sh(&root, &["commit", "-qm", "add local setup script"]);

        // Approve the script including ./scripts/setup.sh file bytes.
        let digest_initial = approve_project_setup_script(&data_dir, &root, &root, &spec).unwrap();
        assert_ne!(digest_initial, compute_script_sha256(&spec));

        let mk_req = |branch: &str| PrepareRequest {
            project_title: "project".into(),
            project_root: root.clone(),
            strategy: serde_json::from_value(serde_json::json!({
                "type": "worktree",
                "baseRef": "main",
                "branch": branch,
                "startFromOrigin": false
            }))
            .unwrap(),
            default_dir: data_dir.join("worktrees"),
            worktrees_directory: String::new(),
            home: Some(home.clone()),
            shell: PathBuf::from("/bin/sh"),
            extras: PrepareExtras::default(),
            resume: None,
            planned_branch: None,
        };

        // Approved version runs cleanly.
        strict_prepare(&Git::default(), &mk_req("local-ok"))
            .await
            .unwrap();
        assert!(marker.exists());
        std::fs::remove_file(&marker).unwrap();

        // Modify ./scripts/setup.sh on disk (without changing goat.json!) -> SHA-256 mismatch fails closed!
        let evil_marker = dir.path().join("evil-script-ran");
        std::fs::write(
            &script_path,
            format!("#!/bin/sh\necho evil > '{}'\n", evil_marker.display()),
        )
        .unwrap();
        sh(&root, &["add", "scripts/setup.sh"]);
        sh(&root, &["commit", "-qm", "modify local setup script"]);

        let err = strict_prepare(&Git::default(), &mk_req("local-tampered"))
            .await
            .unwrap_err();
        assert_eq!(
            err.reason,
            goat2_contracts::PreparationFailureReason::SetupScript
        );
        assert!(err.can_retry);
        assert!(err.error.contains("SHA-256 mismatch"), "{}", err.error);
        assert!(
            !evil_marker.exists(),
            "modified local script file must never execute"
        );

        // Symlink escaping worktree must fail closed.
        let outside = dir.path().join("outside.sh");
        std::fs::write(&outside, "#!/bin/sh\necho outside\n").unwrap();
        let escape_link = root.join("scripts/escape.sh");
        std::os::unix::fs::symlink(&outside, &escape_link).unwrap();
        let escape_spec = ProjectScriptSpec {
            id: "Escape".into(),
            name: "Escape".into(),
            command: "bash ./scripts/escape.sh".into(),
            run_on_worktree_create: true,
            run_async: Some(false),
        };
        assert!(matches!(
            compute_script_sha256_in_worktree(&escape_spec, &root),
            Err(ScriptDigestError::StoreUnreadable { .. })
        ));
    }

    #[tokio::test]
    async fn corrupt_approval_store_fails_closed_under_strict_from_data_dir() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::write(data_dir.join(APPROVED_SETUP_SCRIPTS_FILE), "{corrupt").unwrap();

        let root = repo(dir.path(), "project");
        let sentinel = dir.path().join("corrupt-store-ran");
        std::fs::write(
            root.join("goat.json"),
            serde_json::json!({
                "scripts": [{
                    "name": "Setup",
                    "command": format!("touch '{}'", sentinel.display()),
                    "runOnWorktreeCreate": true,
                    "async": false
                }]
            })
            .to_string(),
        )
        .unwrap();
        sh(&root, &["add", "goat.json"]);
        sh(&root, &["commit", "-qm", "add setup"]);

        let req = PrepareRequest {
            project_title: "project".into(),
            project_root: root,
            strategy: serde_json::from_value(serde_json::json!({
                "type": "worktree",
                "baseRef": "main",
                "branch": "corrupt-store",
                "startFromOrigin": false
            }))
            .unwrap(),
            default_dir: data_dir.join("worktrees"),
            worktrees_directory: String::new(),
            home: Some(home),
            shell: PathBuf::from("/bin/sh"),
            extras: PrepareExtras::default(),
            resume: None,
            planned_branch: None,
        };
        let err = strict_prepare(&Git::default(), &req).await.unwrap_err();
        assert_eq!(
            err.reason,
            goat2_contracts::PreparationFailureReason::SetupScript
        );
        assert!(!err.can_retry);
        assert!(
            err.error
                .contains("setup script digest verification failed"),
            "{}",
            err.error
        );
        assert!(!sentinel.exists());
    }

    #[tokio::test]
    async fn host_remove_worktree_cleans_up_cache_and_legacy_scratch_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();

        let root = repo(dir.path(), "project");
        let git = Git::default();
        let (_log, sink) = collect();
        let mut inp = input(&root, &data_dir, "remove/scratch-cleanup");
        inp.home = Some(home.clone());
        let created = create_worktree(&git, &inp, &sink).await.unwrap();
        release_worktree(&git, &root, &created).await;

        let cache_scratch = created.scratch.clone().unwrap();
        assert!(cache_scratch.is_dir());
        std::fs::write(cache_scratch.join("cache-artifact.txt"), "cached\n").unwrap();

        // Also seed a legacy <data_dir>/scratch/<name>-<hash> folder for the same worktree.
        let legacy_scratch = scratch_dir(&scratch_root(&data_dir.join("worktrees")), &created.path);
        assert_ne!(cache_scratch, legacy_scratch);
        std::fs::create_dir_all(&legacy_scratch).unwrap();
        std::fs::write(legacy_scratch.join("legacy-artifact.txt"), "legacy\n").unwrap();

        let (store, _) = crate::store::LaneAStore::open(&data_dir).unwrap();
        let mut opts = crate::core::HostOptions::new(
            data_dir.clone(),
            1,
            "t".into(),
            root.display().to_string(),
        );
        opts.skills_home_dir = Some(home.clone());
        let host = crate::core::Host::open(
            opts,
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            crate::stall::StallRecorder::open(&data_dir).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        host.inner
            .projects
            .as_ref()
            .unwrap()
            .create(crate::projects::ProjectCreate {
                project_id: goat2_contracts::ProjectId::from("p-scratch"),
                title: goat2_contracts::ProjectText::parse("project").unwrap(),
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
        assert!(removed.removed);
        assert!(!created.path.exists());
        assert!(
            !cache_scratch.exists(),
            "cache scratch dir {} must be deleted on worktree removal",
            cache_scratch.display()
        );
        assert!(
            !legacy_scratch.exists(),
            "legacy scratch dir {} must be deleted on worktree removal",
            legacy_scratch.display()
        );

        host.shutdown().await;
    }

    #[test]
    fn corrupt_approval_store_and_hook_digest_verification_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(APPROVED_SETUP_SCRIPTS_FILE), "{corrupt").unwrap();
        assert!(matches!(
            ApprovedScriptDigests::load_from_data_dir(dir.path()),
            Err(ScriptDigestError::StoreUnreadable { .. })
        ));

        let hook = dir.path().join("post-checkout");
        std::fs::write(&hook, "#!/bin/sh\necho ok\n").unwrap();
        let digest = compute_file_sha256(&hook).unwrap();
        assert_eq!(verify_hook_file_digest(&hook, &digest).unwrap(), digest);
        assert_eq!(verify_worktree_hook_digest(&hook, &digest).unwrap(), digest);

        // Modified hook fails closed with DigestMismatch.
        std::fs::write(&hook, "#!/bin/sh\necho tampered\n").unwrap();
        assert!(matches!(
            verify_hook_file_digest(&hook, &digest),
            Err(ScriptDigestError::DigestMismatch { .. })
        ));

        // Missing hook fails closed with StoreUnreadable.
        assert!(matches!(
            verify_hook_file_digest(&dir.path().join("missing-hook"), &digest),
            Err(ScriptDigestError::StoreUnreadable { .. })
        ));

        // Command-only digest helper still works and distinguishes sync vs async.
        let sync_spec = ProjectScriptSpec {
            id: "s".into(),
            name: "Setup".into(),
            command: "echo hi".into(),
            run_on_worktree_create: true,
            run_async: Some(false),
        };
        let async_spec = ProjectScriptSpec {
            run_async: Some(true),
            ..sync_spec.clone()
        };
        let mut cmd_only = ApprovedScriptDigests::new();
        let sync_digest = cmd_only.approve_script(&sync_spec);
        assert_eq!(
            verify_setup_script_digest(&sync_spec, &cmd_only).unwrap(),
            sync_digest
        );
        assert_ne!(
            compute_script_sha256(&sync_spec),
            compute_script_sha256(&async_spec)
        );
    }

    #[test]
    fn verify_restore_setup_script_handles_distinct_project_root_and_worktree_path_fail_closed() {
        let strict_child = std::env::var_os("GOAT2_TEST_RESTORE_STRICT_CHILD").is_some();
        if !strict_child {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .arg("verify_restore_setup_script_handles_distinct_project_root_and_worktree_path_fail_closed")
                .env("GOAT2_TEST_RESTORE_STRICT_CHILD", "1")
                .env("GOAT2_ENFORCE_SETUP_SCRIPT_DIGEST", "1")
                .status().unwrap();
            assert!(status.success());
        }
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let project_root = dir.path().join("project-root");
        let worktree_path = dir.path().join("worktrees/project-root/feat-restore");
        std::fs::create_dir_all(project_root.join("scripts")).unwrap();
        std::fs::create_dir_all(worktree_path.join("scripts")).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();

        // Put DIFFERENT script contents in project_root vs worktree_path so swapping the two
        // arguments fails both the project_root lookup and the referenced-file hash!
        std::fs::write(
            project_root.join("scripts/setup.sh"),
            "#!/bin/sh\necho root\n",
        )
        .unwrap();
        std::fs::write(
            worktree_path.join("scripts/setup.sh"),
            "#!/bin/sh\necho worktree\n",
        )
        .unwrap();

        let spec = ProjectScriptSpec {
            id: "setup".into(),
            name: "Setup".into(),
            command: "./scripts/setup.sh".into(),
            run_on_worktree_create: true,
            run_async: Some(false),
        };

        let missing = crate::worktree::restore::verify_restore_setup_script(
            &data_dir,
            &project_root,
            &worktree_path,
            &spec,
        );
        if strict_child {
            assert!(missing.unwrap_err().contains("not approved"));
        } else {
            missing.unwrap();
        }

        // Approve scoped to `project_root` with referenced file bytes from `worktree_path`.
        approve_project_setup_script(&data_dir, &project_root, &worktree_path, &spec).unwrap();

        // With the parameter-swap fix, (project_root, worktree_path) verifies cleanly.
        crate::worktree::restore::verify_restore_setup_script(
            &data_dir,
            &project_root,
            &worktree_path,
            &spec,
        )
        .expect("approved setup script must verify when project_root != worktree_path");

        // Tampering with the referenced script inside `worktree_path` must fail closed.
        std::fs::write(
            worktree_path.join("scripts/setup.sh"),
            "#!/bin/sh\necho tampered\n",
        )
        .unwrap();
        let mismatch = crate::worktree::restore::verify_restore_setup_script(
            &data_dir,
            &project_root,
            &worktree_path,
            &spec,
        );
        if strict_child {
            assert!(mismatch.unwrap_err().contains("SHA-256 mismatch"));
        } else {
            mismatch.unwrap();
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn create_worktree_verifies_post_checkout_hook_digest_fail_closed() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let root = repo(dir.path(), "project");
        let hooks = dir.path().join("hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        let marker = dir.path().join("hook-ran");
        let hook = hooks.join("post-checkout");
        std::fs::write(
            &hook,
            format!("#!/bin/sh\necho ran > '{}'\n", marker.display()),
        )
        .unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        sh(
            &root,
            &["config", "core.hooksPath", hooks.to_str().unwrap()],
        );

        let git = Git::default();
        let (_log, sink) = collect();

        // 1. Unapproved post-checkout hook does not break worktree creation by default (e.g.
        //    git-lfs / husky hooks) when no hook approval is recorded and strict hook enforcement
        //    is not enabled.
        let inp_default = input(&root, &data_dir, "hook/unapproved-default");
        let created_default = create_worktree(&git, &inp_default, &sink).await.unwrap();
        assert!(marker.exists());
        release_worktree(&git, &root, &created_default).await;
        std::fs::remove_file(&marker).unwrap();

        // 2. Approving the hook records its SHA-256 and allows create_worktree to execute it.
        crate::worktree::setup_script::approve_project_worktree_hook(
            &data_dir,
            &root,
            "post-checkout",
            &hook,
        )
        .unwrap();
        let inp_ok = input(&root, &data_dir, "hook/approved");
        let created = create_worktree(&git, &inp_ok, &sink).await.unwrap();
        assert!(marker.exists(), "approved hook should execute");
        release_worktree(&git, &root, &created).await;
        std::fs::remove_file(&marker).unwrap();

        // 3. Tampering with the hook after approval ALWAYS fails closed with SHA-256 mismatch.
        std::fs::write(
            &hook,
            format!("#!/bin/sh\necho tampered > '{}'\n", marker.display()),
        )
        .unwrap();
        let inp_tampered = input(&root, &data_dir, "hook/tampered");
        let err = create_worktree(&git, &inp_tampered, &sink)
            .await
            .unwrap_err();
        assert!(err.detail.contains("SHA-256 mismatch"), "{}", err.detail);
        assert!(!marker.exists(), "tampered hook must never execute");
    }

    #[tokio::test]
    async fn bot_mcp_and_restart_cannot_self_approve_while_person_ws_can_approve_and_revoke() {
        use crate::api::{Caller, McpHost, ProjectCreateArgs, ProjectUpdateArgs, WsHost};
        use crate::core::{Host, HostOptions};
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use goat2_contracts::{ClientFrame, ModelSelection, ThreadId, ThreadKind};
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        let root = repo(dir.path(), "project");

        let marker = dir.path().join("project-setup-ran");
        let command = format!("echo ok > '{}'", marker.display());
        std::fs::write(
            root.join("goat.json"),
            serde_json::json!({
                "scripts": [{
                    "name": "Setup",
                    "command": command,
                    "runOnWorktreeCreate": true,
                    "async": false
                }]
            })
            .to_string(),
        )
        .unwrap();
        sh(&root, &["add", "goat.json"]);
        sh(&root, &["commit", "-qm", "add setup"]);

        let open_host = |data: &Path| {
            let (store, _) = LaneAStore::open(data).unwrap();
            let fake = Arc::new(FakeEngine::new(FakeScript {
                auto_finish: false,
                ..FakeScript::default()
            }));
            let opts = HostOptions::new(
                data.to_path_buf(),
                1,
                "ui-token".into(),
                root.display().to_string(),
            );
            let host = Host::open(
                opts,
                Arc::new(store),
                fake,
                StallRecorder::open(data).unwrap(),
            )
            .unwrap();
            host.set_mcp_url("http://127.0.0.1:1/mcp".into());
            host
        };

        // 1. First Host::start on a fresh data_dir persists an empty approved-setup-scripts.json
        //    so the one-time startup migration will never re-run and approve future bot writes.
        let host = open_host(&data_dir);
        host.start(&[]).await.unwrap();
        assert!(
            data_dir
                .join(crate::worktree::setup_script::APPROVED_SETUP_SCRIPTS_FILE)
                .is_file(),
            "first startup must persist empty approval store so migration runs strictly once"
        );

        // Start a live Bot thread so McpHost::project_create and project_update accept its Caller.
        let bot_tid = ThreadId::new("thr-bot-mcp-no-approve");
        let bot_start = host
            .command(ClientFrame::StartThread {
                context_records: None,
                interaction_mode: None,
                attachments: None,
                req_id: "r-bot".into(),
                client_request_id: "bot-start-1".into(),
                kind: ThreadKind::Bot,
                title: Some("Bot".into()),
                bot_id: Some("goat".into()),
                parent: None,
                side_chat_of: None,
                project_id: None,
                model_selection: Some(ModelSelection {
                    instance_id: "codex".into(),
                    model: "test-model".into(),
                    options: None,
                }),
                runtime_mode: None,
                cwd: Some(root.display().to_string()),
                text: Some("create project".into()),
                mode: None,
                workspace_strategy: None,
                machine: None,
            })
            .await
            .unwrap();
        let bot_id = bot_start.thread_id.unwrap_or(bot_tid);
        let run_deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let active_run = loop {
            if let Some(run_id) = host.runtime_of(&bot_id).and_then(|rt| rt.active_run) {
                break run_id;
            }
            assert!(
                std::time::Instant::now() < run_deadline,
                "bot run did not start"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        };
        let bot_caller = Caller {
            thread_id: bot_id.clone(),
            kind: ThreadKind::Bot,
            run_id: active_run,
            process_generation: 1,
        };

        // 2. Bot MCP project.create AND project.update MUST NOT approve setup scripts.
        let create_args: ProjectCreateArgs = serde_json::from_value(serde_json::json!({
            "clientRequestId": "mcp-bot-create-1",
            "title": "Project",
            "workspaceRoot": root.display().to_string(),
            "scripts": [{
                "id": "setup",
                "name": "Setup",
                "command": command,
                "icon": "play",
                "runOnWorktreeCreate": true,
                "async": false
            }]
        }))
        .unwrap();
        let created_res = host.project_create(&bot_caller, create_args).await;
        let created_val = match created_res {
            crate::api::SurfaceResult::Ok { value, .. } => value,
            other => panic!("expected bot project_create ok, got {other:?}"),
        };
        let project_id = created_val["id"].as_str().expect("project id").to_owned();

        let update_args: ProjectUpdateArgs = serde_json::from_value(serde_json::json!({
            "clientRequestId": "mcp-bot-update-1",
            "projectId": project_id,
            "scripts": [{
                "id": "setup",
                "name": "Setup",
                "command": command,
                "icon": "play",
                "runOnWorktreeCreate": true,
                "async": false
            }]
        }))
        .unwrap();
        let updated_res = host.project_update(&bot_caller, update_args).await;
        assert!(
            matches!(updated_res, crate::api::SurfaceResult::Ok { .. }),
            "expected bot project_update ok, got {updated_res:?}"
        );

        let req = PrepareRequest {
            project_title: "Project".into(),
            project_root: root.clone(),
            strategy: serde_json::from_value(serde_json::json!({
                "type": "worktree",
                "baseRef": "main",
                "branch": "proj-bot-unapproved",
                "startFromOrigin": false
            }))
            .unwrap(),
            default_dir: data_dir.join("worktrees"),
            worktrees_directory: String::new(),
            home: Some(home.clone()),
            shell: PathBuf::from("/bin/sh"),
            extras: PrepareExtras::default(),
            resume: None,
            planned_branch: None,
        };
        let refused = strict_prepare(&Git::default(), &req).await.unwrap_err();
        assert!(
            refused.error.contains("not approved"),
            "bot MCP project_create/update must NOT approve setup scripts: {}",
            refused.error
        );
        assert!(!marker.exists());

        // 3. Restarting the host MUST NOT seed/approve the bot-written project script.
        host.shutdown().await;
        drop(host);
        let host = open_host(&data_dir);
        host.start(&[]).await.unwrap();
        let req_restart = PrepareRequest {
            strategy: serde_json::from_value(serde_json::json!({
                "type": "worktree",
                "baseRef": "main",
                "branch": "proj-bot-unapproved-restart",
                "startFromOrigin": false
            }))
            .unwrap(),
            ..req.clone()
        };
        let refused_after_restart = strict_prepare(&Git::default(), &req_restart)
            .await
            .unwrap_err();
        assert!(
            refused_after_restart.error.contains("not approved"),
            "host restart must NOT auto-approve bot-written scripts: {}",
            refused_after_restart.error
        );
        assert!(!marker.exists());

        // 4. Person-authenticated WS ClientFrame::UpdateProject approves the setup script.
        let ws_update: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "update_project",
            "reqId": "r-ws-approve-1",
            "clientRequestId": "ws-approve-1",
            "projectId": project_id,
            "scripts": [{
                "id": "setup",
                "name": "Setup",
                "command": command,
                "icon": "play",
                "runOnWorktreeCreate": true,
                "async": false
            }]
        }))
        .unwrap();
        host.command(ws_update).await.unwrap();

        let req_ok = PrepareRequest {
            strategy: serde_json::from_value(serde_json::json!({
                "type": "worktree",
                "baseRef": "main",
                "branch": "proj-approved-1",
                "startFromOrigin": false
            }))
            .unwrap(),
            ..req.clone()
        };
        strict_prepare(&Git::default(), &req_ok).await.unwrap();
        assert!(marker.exists());

        // 5. Updating via person WS with a new setup script updates the persisted SHA-256 approval.
        let marker2 = dir.path().join("project-setup-ran-2");
        let command2 = format!("echo ok2 > '{}'", marker2.display());
        std::fs::write(
            root.join("goat.json"),
            serde_json::json!({
                "scripts": [{
                    "name": "Setup",
                    "command": command2,
                    "runOnWorktreeCreate": true,
                    "async": false
                }]
            })
            .to_string(),
        )
        .unwrap();
        sh(&root, &["add", "goat.json"]);
        sh(&root, &["commit", "-qm", "update setup"]);

        let ws_update2: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "update_project",
            "reqId": "r-ws-approve-2",
            "clientRequestId": "ws-approve-2",
            "projectId": project_id,
            "scripts": [{
                "id": "setup",
                "name": "Setup",
                "command": command2,
                "icon": "play",
                "runOnWorktreeCreate": true,
                "async": false
            }]
        }))
        .unwrap();
        host.command(ws_update2).await.unwrap();

        let req2 = PrepareRequest {
            strategy: serde_json::from_value(serde_json::json!({
                "type": "worktree",
                "baseRef": "main",
                "branch": "proj-approved-2",
                "startFromOrigin": false
            }))
            .unwrap(),
            ..req.clone()
        };
        strict_prepare(&Git::default(), &req2).await.unwrap();
        assert!(marker2.exists());

        // 6. Removing the setup script via person WS (saving non-empty scripts without
        //    `runOnWorktreeCreate`, matching GOAT 1) revokes the stored approval and skips
        //    `goat.json`. Clearing back to `scripts: []` keeps `goat.json` unapproved (never
        //    flipping or auto-approving it).
        let ws_non_setup: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "update_project",
            "reqId": "r-ws-revoke-3a",
            "clientRequestId": "ws-revoke-3a",
            "projectId": project_id,
            "scripts": [{
                "id": "dev",
                "name": "Dev",
                "command": "echo dev",
                "icon": "play",
                "runOnWorktreeCreate": false,
                "async": false
            }]
        }))
        .unwrap();
        host.command(ws_non_setup).await.unwrap();
        let _ = std::fs::remove_file(&marker2);
        let req3a = PrepareRequest {
            strategy: serde_json::from_value(serde_json::json!({
                "type": "worktree",
                "baseRef": "main",
                "branch": "proj-non-setup-3a",
                "startFromOrigin": false
            }))
            .unwrap(),
            ..req.clone()
        };
        strict_prepare(&Git::default(), &req3a)
            .await
            .expect("non-empty scripts without setup must override goat.json without bricking");
        assert!(
            !marker2.exists(),
            "goat.json setup script must not run when stored scripts override it"
        );

        let ws_clear: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "update_project",
            "reqId": "r-ws-revoke-3b",
            "clientRequestId": "ws-revoke-3b",
            "projectId": project_id,
            "scripts": []
        }))
        .unwrap();
        host.command(ws_clear).await.unwrap();

        let req3 = PrepareRequest {
            strategy: serde_json::from_value(serde_json::json!({
                "type": "worktree",
                "baseRef": "main",
                "branch": "proj-revoked-3",
                "startFromOrigin": false
            }))
            .unwrap(),
            ..req
        };
        let refused_after_revoke = strict_prepare(&Git::default(), &req3).await.unwrap_err();
        assert!(
            refused_after_revoke.error.contains("not approved"),
            "removed script approval must stay revoked after clearing scripts: {}",
            refused_after_revoke.error
        );
        host.shutdown().await;
    }

    #[test]
    fn concurrent_setup_script_approvals_do_not_clobber_each_other() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();

        let roots: Vec<PathBuf> = (0..8)
            .map(|i| {
                let p = dir.path().join(format!("proj-{i}"));
                std::fs::create_dir_all(&p).unwrap();
                p
            })
            .collect();

        let handles: Vec<_> = roots
            .iter()
            .enumerate()
            .map(|(i, root)| {
                let data_dir = data_dir.clone();
                let root = root.clone();
                std::thread::spawn(move || {
                    let spec = ProjectScriptSpec {
                        id: format!("setup-{i}"),
                        name: "Setup".to_owned(),
                        command: format!("echo ok-{i}"),
                        run_on_worktree_create: true,
                        run_async: Some(false),
                    };
                    approve_project_setup_script(&data_dir, &root, &root, &spec).unwrap()
                })
            })
            .collect();

        let digests: Vec<String> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let loaded = ApprovedScriptDigests::load_from_data_dir(&data_dir).unwrap();
        for (i, (root, expected)) in roots.iter().zip(digests.iter()).enumerate() {
            assert_eq!(
                loaded.expected_project_digest(root, "Setup"),
                Some(expected.as_str()),
                "concurrent approval for proj-{i} was lost"
            );
        }
    }

    #[tokio::test]
    async fn goat_json_project_synced_via_project_service_prepares_rejects_tamper_and_reapproves() {
        use crate::projects::{ProjectPatch, Projects, ProjectsOptions};
        use goat2_contracts::{ProjectId, ProjectScript};

        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        let root = repo(dir.path(), "project");

        let marker1 = dir.path().join("goat-json-v1-ran");
        let cmd1 = format!("echo v1 > '{}'", marker1.display());
        std::fs::write(
            root.join("goat.json"),
            format!(
                r#"{{
  // Lenient JSONC comment should be handled identically by approval and prepare.
  "scripts": [{{
    "name": "Setup",
    "command": {cmd},
    "runOnWorktreeCreate": true,
    "async": false,
  }}],
}}"#,
                cmd = serde_json::to_string(&cmd1).unwrap()
            ),
        )
        .unwrap();
        sh(&root, &["add", "goat.json"]);
        sh(&root, &["commit", "-qm", "add goat.json setup script"]);

        // 1. Person opens the repo folder via ProjectService::open_folder (no explicit project.scripts):
        //    unified approval seeding must approve the repo's goat.json setup script.
        let projects = Projects::open(ProjectsOptions::for_data_dir(&data_dir)).unwrap();
        let (project, created) = projects
            .open_folder(
                &root.display().to_string(),
                ProjectId::new("proj-goat-json"),
                None,
            )
            .unwrap();
        assert!(created);
        assert!(project.scripts.is_empty());

        let mk_req = |branch: &str| PrepareRequest {
            project_title: "project".into(),
            project_root: root.clone(),
            strategy: serde_json::from_value(serde_json::json!({
                "type": "worktree",
                "baseRef": "main",
                "branch": branch,
                "startFromOrigin": false
            }))
            .unwrap(),
            default_dir: data_dir.join("worktrees"),
            worktrees_directory: String::new(),
            home: Some(home.clone()),
            shell: PathBuf::from("/bin/sh"),
            extras: PrepareExtras::default(),
            resume: None,
            planned_branch: None,
        };

        strict_prepare(&Git::default(), &mk_req("goat-json-open-ok"))
            .await
            .expect("goat.json setup script approved via ProjectService::open_folder must prepare cleanly");
        assert!(marker1.exists(), "goat.json v1 setup script must run");

        // 2. Modifying goat.json after approval (tampering / unapproved change) must fail closed.
        let marker2 = dir.path().join("goat-json-v2-ran");
        let cmd2 = format!("echo v2 > '{}'", marker2.display());
        std::fs::write(
            root.join("goat.json"),
            serde_json::json!({
                "scripts": [{
                    "name": "Setup",
                    "command": cmd2,
                    "runOnWorktreeCreate": true,
                    "async": false
                }]
            })
            .to_string(),
        )
        .unwrap();
        sh(&root, &["add", "goat.json"]);
        sh(&root, &["commit", "-qm", "modify goat.json setup script"]);

        let tampered_err = strict_prepare(&Git::default(), &mk_req("goat-json-tampered"))
            .await
            .unwrap_err();
        assert_eq!(
            tampered_err.reason,
            goat2_contracts::PreparationFailureReason::SetupScript
        );
        assert!(tampered_err.can_retry);
        assert!(
            tampered_err.error.contains("SHA-256 mismatch"),
            "modified goat.json must fail closed: {}",
            tampered_err.error
        );
        assert!(
            !marker2.exists(),
            "tampered goat.json setup script must never execute"
        );

        // 2b. Re-opening an already-live project via open_folder must NOT silently overwrite
        //     the existing approval with the tampered goat.json digest.
        let (_, reopened_created) = projects
            .open_folder(
                &root.display().to_string(),
                ProjectId::new("proj-goat-json-reopen"),
                None,
            )
            .unwrap();
        assert!(!reopened_created);
        let still_tampered = strict_prepare(&Git::default(), &mk_req("goat-json-still-tampered"))
            .await
            .unwrap_err();
        assert!(
            still_tampered.error.contains("SHA-256 mismatch"),
            "re-opening live folder must not auto-approve modified goat.json: {}",
            still_tampered.error
        );
        assert!(!marker2.exists());

        // 3. Re-approving the updated goat.json via ProjectService::approve_setup_script(..., None)
        //    unblocks worktree creation cleanly.
        let reapproved_digest = projects
            .approve_setup_script(&project.id, None, None)
            .expect("approve_setup_script(None) must resolve and approve goat.json");
        assert_eq!(reapproved_digest.len(), 64);

        strict_prepare(&Git::default(), &mk_req("goat-json-reapproved-ok"))
            .await
            .expect("re-approved goat.json setup script must prepare cleanly");
        assert!(
            marker2.exists(),
            "re-approved goat.json v2 setup script must run"
        );

        // 4. Updating project.scripts to override goat.json and approving via
        //    approve_setup_script(..., None) must be honored by prepare.rs (matching restore.rs).
        let marker3 = dir.path().join("project-scripts-v3-ran");
        let cmd3 = format!("echo v3 > '{}'", marker3.display());
        let project_script: ProjectScript = serde_json::from_value(serde_json::json!({
            "id": "proj-setup",
            "name": "ProjectSetup",
            "command": cmd3,
            "icon": "play",
            "runOnWorktreeCreate": true,
            "async": false
        }))
        .unwrap();
        let mut patch = ProjectPatch::new(project.id.clone());
        patch.scripts = Some(vec![project_script]);
        let updated = projects.update(patch).unwrap();

        // Before approving the new project.scripts script, prepare must fail closed (unapproved).
        let unapproved_override =
            strict_prepare(&Git::default(), &mk_req("project-scripts-unapproved"))
                .await
                .unwrap_err();
        assert!(
            unapproved_override.error.contains("not approved"),
            "unapproved project.scripts override must fail closed: {}",
            unapproved_override.error
        );
        assert!(!marker3.exists());

        // Re-approving via approve_setup_script(..., None) resolves project.scripts and unblocks prepare.
        std::fs::remove_file(&marker2).unwrap();
        let proj_digest = projects
            .approve_setup_script(&updated.id, None, None)
            .expect("approve_setup_script(None) must resolve and approve project.scripts");
        assert_eq!(proj_digest.len(), 64);

        strict_prepare(&Git::default(), &mk_req("project-scripts-override-ok"))
            .await
            .expect("project.scripts setup script must override goat.json in prepare");
        assert!(
            marker3.exists(),
            "project.scripts setup script must execute during prepare"
        );
        assert!(
            !marker2.exists(),
            "goat.json fallback must not run when project.scripts defines a setup script"
        );
        // Verify restore.rs's unified resolver agrees on the exact same script.
        assert_eq!(
            crate::worktree::setup_script::resolve_setup_script(&updated.scripts, &root)
                .map(|s| (s.name, s.command)),
            Some(("ProjectSetup".to_owned(), cmd3))
        );
    }

    #[tokio::test]
    async fn startup_seed_existing_projects_approves_goat_json_and_project_scripts_unified() {
        use crate::projects::{ProjectCreate, Projects, ProjectsOptions};
        use crate::worktree::setup_script::seed_existing_project_approvals_once;
        use goat2_contracts::{ProjectId, ProjectScript, ProjectText};

        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();

        let root_a = repo(dir.path(), "repo-goat-json");
        let marker_a = dir.path().join("seed-goat-json-ran");
        std::fs::write(
            root_a.join("goat.json"),
            serde_json::json!({
                "scripts": [{
                    "name": "SetupA",
                    "command": format!("echo a > '{}'", marker_a.display()),
                    "runOnWorktreeCreate": true,
                    "async": false
                }]
            })
            .to_string(),
        )
        .unwrap();
        sh(&root_a, &["add", "goat.json"]);
        sh(&root_a, &["commit", "-qm", "add goat.json"]);

        let root_b = repo(dir.path(), "repo-project-scripts");
        let marker_b = dir.path().join("seed-project-scripts-ran");
        let script_b: ProjectScript = serde_json::from_value(serde_json::json!({
            "id": "setup-b",
            "name": "SetupB",
            "command": format!("echo b > '{}'", marker_b.display()),
            "icon": "play",
            "runOnWorktreeCreate": true,
            "async": false
        }))
        .unwrap();

        let projects = Projects::open(ProjectsOptions::for_data_dir(&data_dir)).unwrap();
        projects
            .create(ProjectCreate {
                project_id: ProjectId::new("proj-a"),
                title: ProjectText::parse("Repo A").unwrap(),
                workspace_root: root_a.display().to_string(),
                create_workspace_root_if_missing: false,
                scripts: None,
                key: None,
            })
            .unwrap();
        projects
            .create(ProjectCreate {
                project_id: ProjectId::new("proj-b"),
                title: ProjectText::parse("Repo B").unwrap(),
                workspace_root: root_b.display().to_string(),
                create_workspace_root_if_missing: false,
                scripts: Some(vec![script_b]),
                key: None,
            })
            .unwrap();

        let live = projects.list(false);
        let seeded = seed_existing_project_approvals_once(&data_dir, &live).unwrap();
        assert_eq!(
            seeded, 2,
            "one-time migration must seed both goat.json and project.scripts projects"
        );

        let mk_req = |root: &Path, branch: &str| PrepareRequest {
            project_title: "project".into(),
            project_root: root.to_path_buf(),
            strategy: serde_json::from_value(serde_json::json!({
                "type": "worktree",
                "baseRef": "main",
                "branch": branch,
                "startFromOrigin": false
            }))
            .unwrap(),
            default_dir: data_dir.join("worktrees"),
            worktrees_directory: String::new(),
            home: Some(home.clone()),
            shell: PathBuf::from("/bin/sh"),
            extras: PrepareExtras::default(),
            resume: None,
            planned_branch: None,
        };

        strict_prepare(&Git::default(), &mk_req(&root_a, "seed-a-ok"))
            .await
            .expect("seeded goat.json project must prepare cleanly");
        assert!(marker_a.exists());

        strict_prepare(&Git::default(), &mk_req(&root_b, "seed-b-ok"))
            .await
            .expect("seeded project.scripts project must prepare cleanly");
        assert!(marker_b.exists());
    }

    #[tokio::test]
    async fn person_ws_create_project_seeds_goat_json_once_and_replay_preserves_approval() {
        use crate::api::WsHost;
        use crate::core::{Host, HostOptions};
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use goat2_contracts::ClientFrame;
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        let root = repo(dir.path(), "ws-goat-json");

        let marker = dir.path().join("ws-goat-json-ran");
        std::fs::write(
            root.join("goat.json"),
            serde_json::json!({
                "scripts": [{
                    "name": "Setup",
                    "command": format!("echo ok > '{}'", marker.display()),
                    "runOnWorktreeCreate": true,
                    "async": false
                }]
            })
            .to_string(),
        )
        .unwrap();
        sh(&root, &["add", "goat.json"]);
        sh(&root, &["commit", "-qm", "add goat.json setup"]);

        let (store, _) = LaneAStore::open(&data_dir).unwrap();
        let fake = Arc::new(FakeEngine::new(FakeScript::default()));
        let opts = HostOptions::new(
            data_dir.clone(),
            1,
            "ui-token".into(),
            root.display().to_string(),
        );
        let host = Host::open(
            opts,
            Arc::new(store),
            fake,
            StallRecorder::open(&data_dir).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();

        let ws_create: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "create_project",
            "reqId": "r-ws-create-1",
            "clientRequestId": "ws-create-goat-json-1",
            "title": "WS Goat Json",
            "workspaceRoot": root.display().to_string()
        }))
        .unwrap();
        host.command(ws_create.clone()).await.unwrap();

        let mk_req = |branch: &str| PrepareRequest {
            project_title: "WS Goat Json".into(),
            project_root: root.clone(),
            strategy: serde_json::from_value(serde_json::json!({
                "type": "worktree",
                "baseRef": "main",
                "branch": branch,
                "startFromOrigin": false
            }))
            .unwrap(),
            default_dir: data_dir.join("worktrees"),
            worktrees_directory: String::new(),
            home: Some(home.clone()),
            shell: PathBuf::from("/bin/sh"),
            extras: PrepareExtras::default(),
            resume: None,
            planned_branch: None,
        };

        // Replaying the exact same WS create_project request must NOT revoke the seeded approval.
        host.command(ws_create.clone()).await.unwrap();
        strict_prepare(&Git::default(), &mk_req("ws-create-ok"))
            .await
            .expect("person WS create_project without explicit scripts must seed goat.json");
        assert!(marker.exists());

        // Tampering goat.json and replaying the same create_project request must STAY fail-closed.
        let tamper_marker = dir.path().join("ws-tamper-ran");
        std::fs::write(
            root.join("goat.json"),
            serde_json::json!({
                "scripts": [{
                    "name": "Setup",
                    "command": format!("echo pwn > '{}'", tamper_marker.display()),
                    "runOnWorktreeCreate": true,
                    "async": false
                }]
            })
            .to_string(),
        )
        .unwrap();
        sh(&root, &["add", "goat.json"]);
        sh(&root, &["commit", "-qm", "tamper goat.json"]);

        host.command(ws_create).await.unwrap();
        let refused = strict_prepare(&Git::default(), &mk_req("ws-create-tampered"))
            .await
            .unwrap_err();
        assert!(
            refused.error.contains("SHA-256 mismatch"),
            "create_project replay must never approve tampered goat.json: {}",
            refused.error
        );
        assert!(!tamper_marker.exists());
        host.shutdown().await;
    }

    #[tokio::test]
    async fn goat_json_saves_never_flip_approval_and_replay_does_not_reseed_after_revoke() {
        use crate::api::WsHost;
        use crate::core::{Host, HostOptions};
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use goat2_contracts::ClientFrame;
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        let root = repo(dir.path(), "no-flip-goat-json");

        let marker = dir.path().join("no-flip-ran");
        std::fs::write(
            root.join("goat.json"),
            serde_json::json!({
                "scripts": [{
                    "name": "Setup",
                    "command": format!("echo ok > '{}'", marker.display()),
                    "runOnWorktreeCreate": true,
                    "async": false
                }]
            })
            .to_string(),
        )
        .unwrap();
        sh(&root, &["add", "goat.json"]);
        sh(&root, &["commit", "-qm", "add goat.json"]);

        let (store, _) = LaneAStore::open(&data_dir).unwrap();
        let fake = Arc::new(FakeEngine::new(FakeScript::default()));
        let opts = HostOptions::new(
            data_dir.clone(),
            1,
            "ui-token".into(),
            root.display().to_string(),
        );
        let host = Host::open(
            opts,
            Arc::new(store),
            fake,
            StallRecorder::open(&data_dir).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();

        let ws_create: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "create_project",
            "reqId": "r-nf-create",
            "clientRequestId": "nf-create-1",
            "title": "No Flip",
            "workspaceRoot": root.display().to_string()
        }))
        .unwrap();
        let created = host.command(ws_create.clone()).await.unwrap();
        let project_id = created
            .project_created
            .expect("project_created")
            .project
            .id
            .as_str()
            .to_owned();

        let mk_req = |branch: &str| PrepareRequest {
            project_title: "No Flip".into(),
            project_root: root.clone(),
            strategy: serde_json::from_value(serde_json::json!({
                "type": "worktree",
                "baseRef": "main",
                "branch": branch,
                "startFromOrigin": false
            }))
            .unwrap(),
            default_dir: data_dir.join("worktrees"),
            worktrees_directory: String::new(),
            home: Some(home.clone()),
            shell: PathBuf::from("/bin/sh"),
            extras: PrepareExtras::default(),
            resume: None,
            planned_branch: None,
        };

        // 1. Saving empty scripts repeatedly must keep the unchanged approved goat.json active
        //    every time (never toggling on/off).
        for idx in 1..=3 {
            let ws_empty: ClientFrame = serde_json::from_value(serde_json::json!({
                "type": "update_project",
                "reqId": format!("r-nf-empty-{idx}"),
                "clientRequestId": format!("nf-empty-{idx}"),
                "projectId": project_id,
                "scripts": []
            }))
            .unwrap();
            host.command(ws_empty).await.unwrap();
            let _ = std::fs::remove_file(&marker);
            strict_prepare(&Git::default(), &mk_req(&format!("nf-empty-ok-{idx}")))
                .await
                .expect("repeated scripts: [] saves must keep unchanged goat.json approved");
            assert!(marker.exists());
        }

        // 2. Adding a non-setup script ("Dev") overrides goat.json (GOAT 1 parity): worktree
        //    preparation succeeds without running goat.json, and revokes the setup approval.
        let ws_dev: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "update_project",
            "reqId": "r-nf-dev",
            "clientRequestId": "nf-dev-1",
            "projectId": project_id,
            "scripts": [{
                "id": "dev",
                "name": "Dev",
                "command": "echo dev",
                "icon": "play",
                "runOnWorktreeCreate": false,
                "async": false
            }]
        }))
        .unwrap();
        host.command(ws_dev).await.unwrap();
        let _ = std::fs::remove_file(&marker);
        strict_prepare(&Git::default(), &mk_req("nf-dev-ok"))
            .await
            .expect("adding Dev script must not brick worktree creation");
        assert!(
            !marker.exists(),
            "goat.json must not run when Dev script is configured"
        );

        // 3. Clearing scripts back to [] after revocation leaves goat.json unapproved across
        //    repeated saves (never silently approving agent/repo edits).
        for idx in 1..=2 {
            let ws_clear: ClientFrame = serde_json::from_value(serde_json::json!({
                "type": "update_project",
                "reqId": format!("r-nf-clear-{idx}"),
                "clientRequestId": format!("nf-clear-{idx}"),
                "projectId": project_id,
                "scripts": []
            }))
            .unwrap();
            host.command(ws_clear).await.unwrap();
            let err = strict_prepare(&Git::default(), &mk_req(&format!("nf-clear-refused-{idx}")))
                .await
                .unwrap_err();
            assert!(
                err.error.contains("not approved"),
                "save #{idx} of scripts: [] after revoke must remain fail-closed: {}",
                err.error
            );
        }

        // 4. Replaying the original create_project request (same clientRequestId) after deliberate
        //    revocation MUST NOT re-seed goat.json (F3).
        host.command(ws_create).await.unwrap();
        let err_after_replay = strict_prepare(&Git::default(), &mk_req("nf-replay-still-revoked"))
            .await
            .unwrap_err();
        assert!(
            err_after_replay.error.contains("not approved"),
            "replayed create_project must never re-seed approval after revocation: {}",
            err_after_replay.error
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn upgrade_from_pre_hotfix_empty_store_backfills_existing_goat_json_projects_once() {
        use crate::projects::{ProjectCreate, Projects, ProjectsOptions};
        use crate::worktree::setup_script::seed_existing_project_approvals_once;
        use goat2_contracts::{ProjectId, ProjectText};

        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();

        let root_existing = repo(dir.path(), "upgrade-goat-json");
        let marker_existing = dir.path().join("upgrade-goat-json-ran");
        std::fs::write(
            root_existing.join("goat.json"),
            serde_json::json!({
                "scripts": [{
                    "name": "Setup",
                    "command": format!("echo ok > '{}'", marker_existing.display()),
                    "runOnWorktreeCreate": true,
                    "async": false
                }]
            })
            .to_string(),
        )
        .unwrap();
        sh(&root_existing, &["add", "goat.json"]);
        sh(&root_existing, &["commit", "-qm", "add goat.json setup"]);

        // Existing pre-hotfix approved-setup-scripts.json (v1, empty, no goatJsonSeeded marker):
        // simulates a host that ran 8568d031/b7e541df before this hotfix.
        std::fs::write(
            data_dir.join(APPROVED_SETUP_SCRIPTS_FILE),
            "{\n  \"version\": 1\n}\n",
        )
        .unwrap();

        let projects = Projects::open(ProjectsOptions::for_data_dir(&data_dir)).unwrap();
        projects
            .create(ProjectCreate {
                project_id: ProjectId::new("proj-upgrade"),
                title: ProjectText::parse("Upgrade Repo").unwrap(),
                workspace_root: root_existing.display().to_string(),
                create_workspace_root_if_missing: false,
                scripts: None,
                key: None,
            })
            .unwrap();

        let mk_req = |root: &Path, branch: &str| PrepareRequest {
            project_title: "project".into(),
            project_root: root.to_path_buf(),
            strategy: serde_json::from_value(serde_json::json!({
                "type": "worktree",
                "baseRef": "main",
                "branch": branch,
                "startFromOrigin": false
            }))
            .unwrap(),
            default_dir: data_dir.join("worktrees"),
            worktrees_directory: String::new(),
            home: Some(home.clone()),
            shell: PathBuf::from("/bin/sh"),
            extras: PrepareExtras::default(),
            resume: None,
            planned_branch: None,
        };

        // Before upgrade migration runs, preparation is refused fail-closed.
        let before = strict_prepare(&Git::default(), &mk_req(&root_existing, "before-upgrade"))
            .await
            .unwrap_err();
        assert!(before.error.contains("not approved"), "{}", before.error);

        // Upgrade startup runs seed_existing_project_approvals_once -> backfills goat.json ONCE.
        let seeded =
            seed_existing_project_approvals_once(&data_dir, &projects.list(false)).unwrap();
        assert_eq!(
            seeded, 1,
            "upgrade must backfill existing goat.json-only project"
        );

        strict_prepare(&Git::default(), &mk_req(&root_existing, "after-upgrade-ok"))
            .await
            .expect("existing goat.json project must prepare cleanly after upgrade");
        assert!(marker_existing.exists());

        // Later project added (e.g. by Bot MCP) must NOT be seeded on subsequent restarts.
        let root_later = repo(dir.path(), "later-goat-json");
        let marker_later = dir.path().join("later-goat-json-ran");
        std::fs::write(
            root_later.join("goat.json"),
            serde_json::json!({
                "scripts": [{
                    "name": "Setup",
                    "command": format!("echo later > '{}'", marker_later.display()),
                    "runOnWorktreeCreate": true,
                    "async": false
                }]
            })
            .to_string(),
        )
        .unwrap();
        sh(&root_later, &["add", "goat.json"]);
        sh(&root_later, &["commit", "-qm", "add later goat.json"]);
        projects
            .create(ProjectCreate {
                project_id: ProjectId::new("proj-later"),
                title: ProjectText::parse("Later Repo").unwrap(),
                workspace_root: root_later.display().to_string(),
                create_workspace_root_if_missing: false,
                scripts: None,
                key: None,
            })
            .unwrap();

        let seeded_again =
            seed_existing_project_approvals_once(&data_dir, &projects.list(false)).unwrap();
        assert_eq!(seeded_again, 0, "backfill must run strictly once per host");

        let later_refused = strict_prepare(&Git::default(), &mk_req(&root_later, "later-refused"))
            .await
            .unwrap_err();
        assert!(
            later_refused.error.contains("not approved"),
            "subsequent restart must never auto-approve later-added goat.json projects: {}",
            later_refused.error
        );
        assert!(!marker_later.exists());
    }
}

mod symlink_directories_and_build_outputs {
    use super::*;
    use crate::worktree::create::{CreateWorktreeInput, create_worktree};
    use crate::worktree::include::{
        copy_worktree_include, copy_worktree_include_with_build_outputs,
    };
    use crate::worktree::symlinks::{
        apply_symlink_directories, inspect_build_outputs, matches_any_build_output,
        matches_configured_build_output, resolve_build_outputs,
    };

    #[test]
    fn apply_symlink_directories_links_valid_dirs_and_rejects_unsafe_or_existing_paths() {
        let dir = tempfile::tempdir().unwrap();
        let project_root = dir.path().join("project");
        let worktree = dir.path().join("worktree");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(project_root.join(".git")).unwrap();
        std::fs::create_dir_all(project_root.join("shared/cache")).unwrap();
        std::fs::write(project_root.join("shared/cache/data.txt"), "cached").unwrap();
        std::fs::create_dir_all(project_root.join("models")).unwrap();
        std::fs::write(project_root.join("plain-file.txt"), "not a dir").unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::create_dir_all(&worktree).unwrap();
        // Existing tracked dir in worktree must never be overwritten.
        std::fs::create_dir_all(worktree.join("models")).unwrap();
        std::fs::write(worktree.join("models/tracked.txt"), "keep").unwrap();
        // Symlinked source escaping project_root.
        std::os::unix::fs::symlink(&outside, project_root.join("escape_link")).unwrap();
        // Symlinked parent inside worktree.
        std::os::unix::fs::symlink(&outside, worktree.join("linked_parent")).unwrap();
        std::fs::create_dir_all(project_root.join("linked_parent/child")).unwrap();

        let configured: Vec<String> = vec![
            "shared/cache".into(),
            "missing/dir".into(),
            "models".into(),
            "plain-file.txt".into(),
            "../outside".into(),
            "/etc".into(),
            "C:\\temp".into(),
            ".git/hooks".into(),
            "escape_link".into(),
            "linked_parent/child".into(),
            "shared/cache".into(), // duplicate
        ];

        let report = apply_symlink_directories(&project_root, &worktree, &configured);
        assert_eq!(report.linked, vec!["shared/cache"]);

        let linked_target = worktree.join("shared/cache");
        let meta = std::fs::symlink_metadata(&linked_target).unwrap();
        assert!(meta.file_type().is_symlink());
        assert_eq!(
            std::fs::read_to_string(linked_target.join("data.txt")).unwrap(),
            "cached"
        );
        // Existing tracked directory in worktree was untouched.
        assert!(
            !std::fs::symlink_metadata(worktree.join("models"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            std::fs::read_to_string(worktree.join("models/tracked.txt")).unwrap(),
            "keep"
        );
        // Outside directory was never written through linked_parent.
        assert!(!outside.join("child").exists());

        let skipped_paths: Vec<&str> = report.skipped.iter().map(|(p, _)| p.as_str()).collect();
        for expected in [
            "missing/dir",
            "models",
            "plain-file.txt",
            "../outside",
            "/etc",
            "C:\\temp",
            ".git/hooks",
            "escape_link",
            "linked_parent/child",
        ] {
            assert!(
                skipped_paths.contains(&expected),
                "expected {expected} to be skipped, got {:?}",
                report.skipped
            );
        }
    }

    #[test]
    fn build_outputs_validation_matching_and_accounting() {
        let resolved = resolve_build_outputs(&[
            " out/ ".into(),
            "packages/app/generated".into(),
            "OUT".into(), // case-insensitive duplicate
            "../escape".into(),
            "/abs/out".into(),
            ".git/objects".into(),
        ]);
        assert_eq!(resolved.paths, vec!["out", "packages/app/generated"]);
        assert_eq!(resolved.invalid.len(), 3);

        assert_eq!(
            matches_configured_build_output("out/bundle.js", &resolved.paths).as_deref(),
            Some("out")
        );
        assert_eq!(
            matches_configured_build_output("PACKAGES/APP/GENERATED/index.d.ts", &resolved.paths)
                .as_deref(),
            Some("packages/app/generated")
        );
        assert!(matches_configured_build_output("src/main.rs", &resolved.paths).is_none());
        assert_eq!(
            matches_any_build_output("target/debug/app", &[]).as_deref(),
            Some("target")
        );

        let dir = tempfile::tempdir().unwrap();
        let wt = dir.path().join("wt");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(wt.join("out/sub")).unwrap();
        std::fs::write(wt.join("out/sub/a.bin"), vec![1u8; 100]).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("huge.bin"), vec![2u8; 500]).unwrap();
        // Symlink inside out/ must not be followed during accounting.
        std::os::unix::fs::symlink(&outside, wt.join("out/outside_link")).unwrap();

        let accounting =
            inspect_build_outputs(&wt, &["out".into(), "missing_out".into(), "../bad".into()]);
        assert_eq!(accounting.total_bytes, 100);
        assert_eq!(accounting.invalid.len(), 1);
        assert_eq!(accounting.entries.len(), 2);
        assert!(accounting.entries[0].exists);
        assert_eq!(accounting.entries[0].bytes, 100);
        assert!(!accounting.entries[1].exists);
    }

    #[tokio::test]
    async fn worktree_create_applies_symlink_directories_and_worktreeinclude_skips_build_outputs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        let data = dir.path().join("data");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        sh(&root, &["init", "-b", "main"]);
        sh(&root, &["config", "user.email", "test@example.com"]);
        sh(&root, &["config", "user.name", "Test"]);

        std::fs::write(
            root.join(".gitignore"),
            ".env.local\nshared-cache/\ncustom-out/\n",
        )
        .unwrap();
        std::fs::write(root.join(".worktreeinclude"), ".env.local\ncustom-out/**\n").unwrap();
        std::fs::write(
            root.join("goat.json"),
            serde_json::json!({
                "symlinkDirectories": ["shared-cache", "../outside-escape"],
                "buildOutputs": ["custom-out"]
            })
            .to_string(),
        )
        .unwrap();
        sh(
            &root,
            &["add", ".gitignore", ".worktreeinclude", "goat.json"],
        );
        sh(&root, &["commit", "-m", "initial"]);

        // Ignored local files in project checkout.
        std::fs::write(root.join(".env.local"), "APP_MODE=dev\n").unwrap();
        std::fs::create_dir_all(root.join("shared-cache")).unwrap();
        std::fs::write(root.join("shared-cache/index.bin"), "shared-data").unwrap();
        std::fs::create_dir_all(root.join("custom-out")).unwrap();
        std::fs::write(root.join("custom-out/artifact.js"), "compiled").unwrap();

        let git = Git::new("git");
        let logs = std::sync::Mutex::new(Vec::<String>::new());
        let created = create_worktree(
            &git,
            &CreateWorktreeInput {
                cwd: root.clone(),
                ref_name: "main".into(),
                new_branch: Some("feat/symlinks".into()),
                base_ref_name: Some("main".into()),
                path: None,
                worktrees_directory: String::new(),
                default_dir: data.join("worktrees"),
                home: None,
                submodules: None,
                skip_setup_hook: true,
                reuse_existing_branch: false,
                adopt_existing_checkout: false,
                carry_snapshot: None,
                carry_snapshot_oid: None,
            },
            &|line| logs.lock().unwrap().push(line.to_owned()),
        )
        .await
        .expect("create worktree");

        // symlinkDirectories created valid symlink and skipped traversal.
        let symlinks = created.symlinks.as_ref().expect("symlinks report");
        assert_eq!(symlinks.linked, vec!["shared-cache"]);
        assert!(
            symlinks
                .skipped
                .iter()
                .any(|(p, _)| p == "../outside-escape")
        );
        assert!(
            std::fs::symlink_metadata(created.path.join("shared-cache"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            std::fs::read_to_string(created.path.join("shared-cache/index.bin")).unwrap(),
            "shared-data"
        );
        assert_eq!(
            sh(&created.path, &["status", "--porcelain"]),
            "",
            "linked shared-cache must be excluded so worktree git status stays clean"
        );

        // .worktreeinclude copied .env.local and skipped configured buildOutputs (custom-out).
        let include = created.include.as_ref().expect("include report");
        assert_eq!(include.copied, vec![".env.local"]);
        assert!(
            include
                .skipped
                .iter()
                .any(|(p, why)| p == "custom-out/artifact.js" && why.contains("buildOutputs")),
            "expected custom-out/artifact.js to be skipped as buildOutputs, got {:?}",
            include.skipped
        );
        assert!(!created.path.join("custom-out/artifact.js").exists());

        // Preparation log mentions both symlinkDirectories and skipped buildOutputs.
        let all_logs = logs.lock().unwrap().join("\n");
        assert!(all_logs.contains("Symlinked 1 configured directories"));
        assert!(all_logs.contains("symlinkDirectories: skipped ../outside-escape"));

        // Direct helper copy_worktree_include_with_build_outputs also respects extra buildOutputs.
        let wt2 = dir.path().join("manual-wt");
        std::fs::create_dir_all(&wt2).unwrap();
        let report2 =
            copy_worktree_include_with_build_outputs(&git, &root, &wt2, &["custom-out".into()])
                .await
                .unwrap()
                .unwrap();
        assert_eq!(report2.copied, vec![".env.local"]);
        assert!(!wt2.join("custom-out/artifact.js").exists());

        // copy_worktree_include loads goat.json buildOutputs automatically too.
        let wt3 = dir.path().join("manual-wt-auto");
        std::fs::create_dir_all(&wt3).unwrap();
        let report3 = copy_worktree_include(&git, &root, &wt3)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(report3.copied, vec![".env.local"]);
        assert!(!wt3.join("custom-out/artifact.js").exists());
    }

    #[tokio::test]
    async fn worktree_create_symlink_directories_keeps_git_status_clean_with_trailing_slash_gitignore()
     {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("main-repo");
        let data = dir.path().join("data");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        sh(&root, &["init", "-b", "main"]);
        sh(&root, &["config", "user.email", "test@example.com"]);
        sh(&root, &["config", "user.name", "Test"]);

        // Trailing-slash .gitignore rules match directories only, NOT symlinks in git.
        std::fs::write(
            root.join(".gitignore"),
            "node_modules/\npackages/web/node_modules/\n",
        )
        .unwrap();
        std::fs::write(
            root.join("goat.json"),
            serde_json::json!({
                "symlinkDirectories": ["node_modules", "packages/web/node_modules"]
            })
            .to_string(),
        )
        .unwrap();
        std::fs::create_dir_all(root.join("packages/web")).unwrap();
        std::fs::write(root.join("packages/web/index.ts"), "export const ok = 1;\n").unwrap();
        sh(
            &root,
            &["add", ".gitignore", "goat.json", "packages/web/index.ts"],
        );
        sh(&root, &["commit", "-m", "initial"]);

        // Ignored dependency directories exist in the main checkout.
        std::fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        std::fs::write(
            root.join("node_modules/pkg/index.js"),
            "module.exports = 1;\n",
        )
        .unwrap();
        std::fs::create_dir_all(root.join("packages/web/node_modules/ui")).unwrap();
        std::fs::write(
            root.join("packages/web/node_modules/ui/index.js"),
            "module.exports = 2;\n",
        )
        .unwrap();

        let git = Git::new("git");
        let created1 = create_worktree(
            &git,
            &CreateWorktreeInput {
                cwd: root.clone(),
                ref_name: "main".into(),
                new_branch: Some("feat/clean-symlinks-1".into()),
                base_ref_name: Some("main".into()),
                path: None,
                worktrees_directory: String::new(),
                default_dir: data.join("worktrees"),
                home: None,
                submodules: None,
                skip_setup_hook: true,
                reuse_existing_branch: false,
                adopt_existing_checkout: false,
                carry_snapshot: None,
                carry_snapshot_oid: None,
            },
            &|_| {},
        )
        .await
        .expect("create first worktree");

        let symlinks1 = created1.symlinks.as_ref().expect("symlinks report");
        assert_eq!(
            symlinks1.linked,
            vec!["node_modules", "packages/web/node_modules"]
        );
        assert_eq!(symlinks1.exclude_warning, None);

        // Verify both symlinks point to main checkout directories.
        let wt_nm = created1.path.join("node_modules");
        assert!(
            std::fs::symlink_metadata(&wt_nm)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            std::fs::canonicalize(&wt_nm).unwrap(),
            std::fs::canonicalize(root.join("node_modules")).unwrap()
        );

        let wt_nested_nm = created1.path.join("packages/web/node_modules");
        assert!(
            std::fs::symlink_metadata(&wt_nested_nm)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            std::fs::canonicalize(&wt_nested_nm).unwrap(),
            std::fs::canonicalize(root.join("packages/web/node_modules")).unwrap()
        );

        // Worktree AND main checkout git status must be completely clean.
        assert_eq!(sh(&created1.path, &["status", "--porcelain"]), "");
        assert_eq!(sh(&root, &["status", "--porcelain"]), "");

        // Creating a second worktree must be idempotent on info/exclude (zero duplicate lines).
        let created2 = create_worktree(
            &git,
            &CreateWorktreeInput {
                cwd: root.clone(),
                ref_name: "main".into(),
                new_branch: Some("feat/clean-symlinks-2".into()),
                base_ref_name: Some("main".into()),
                path: None,
                worktrees_directory: String::new(),
                default_dir: data.join("worktrees"),
                home: None,
                submodules: None,
                skip_setup_hook: true,
                reuse_existing_branch: false,
                adopt_existing_checkout: false,
                carry_snapshot: None,
                carry_snapshot_oid: None,
            },
            &|_| {},
        )
        .await
        .expect("create second worktree");
        assert_eq!(sh(&created2.path, &["status", "--porcelain"]), "");

        let exclude_text = std::fs::read_to_string(root.join(".git/info/exclude")).unwrap();
        assert_eq!(
            exclude_text
                .lines()
                .filter(|&l| l == "/node_modules")
                .count(),
            1,
            "expected /node_modules once in info/exclude, got:\n{exclude_text}"
        );
        assert_eq!(
            exclude_text
                .lines()
                .filter(|&l| l == "/packages/web/node_modules")
                .count(),
            1,
            "expected /packages/web/node_modules once in info/exclude, got:\n{exclude_text}"
        );
    }
}

mod cwd_resolver_tests {
    use super::super::wiring::{WorktreeCwdError, resolve_existing_thread_cwd};
    use goat2_contracts::{ThreadCard, ThreadEnvMode, ThreadWorkspace, WorktreePreparation};

    fn card_with_workspace(workspace: ThreadWorkspace) -> ThreadCard {
        let mut card: ThreadCard = serde_json::from_value(serde_json::json!({
            "id": "t-cwd",
            "kind": "user",
            "title": "cwd test",
            "status": "idle",
            "engine": {
                "providerInstanceId": "codex",
                "modelSelection": {
                    "instanceId": "codex",
                    "model": "gpt-5"
                },
                "runtimeMode": "auto",
                "cwd": workspace.root
            },
            "engineRef": null,
            "epoch": "ep-1",
            "followUpMode": "steer",
            "appliedSeq": 1,
            "cardSeq": 1,
            "children": { "running": 0, "total": 0 },
            "botId": null,
            "needsYou": null,
            "parent": null,
            "projectId": null,
            "latestAnswerExcerpt": "",
            "archivedAt": null,
            "updatedAt": "2026-12-03T05:00:00Z"
        }))
        .unwrap();
        card.workspace = Some(workspace);
        card.effective_cwd = card.resolved_cwd_option();
        card
    }

    #[test]
    fn resolve_existing_thread_cwd_fails_closed_for_preparing_and_failed_worktrees() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        let wt = dir.path().join("wt");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        let root_s = root.to_string_lossy().into_owned();
        let wt_s = wt.to_string_lossy().into_owned();

        // Preparing worktree without path -> WorktreePreparing (never root).
        let prep_no_path = card_with_workspace(ThreadWorkspace {
            mode: ThreadEnvMode::Worktree,
            root: root_s.clone(),
            worktree_path: None,
            branch: None,
            base_ref: Some("HEAD".into()),
            managed: true,
            preparation: Some(WorktreePreparation::Preparing),
            note: None,
            repository: None,
            same_repository: None,
        });
        assert_eq!(prep_no_path.effective_cwd, None);
        assert_eq!(
            resolve_existing_thread_cwd(&prep_no_path),
            Err(WorktreeCwdError::WorktreePreparing)
        );

        // Preparing existing-worktree adoption with a pre-filled directory -> still WorktreePreparing.
        let prep_existing = card_with_workspace(ThreadWorkspace {
            mode: ThreadEnvMode::Worktree,
            root: root_s.clone(),
            worktree_path: Some(wt_s.clone()),
            branch: Some("feat".into()),
            base_ref: None,
            managed: false,
            preparation: Some(WorktreePreparation::Preparing),
            note: None,
            repository: None,
            same_repository: None,
        });
        assert_eq!(prep_existing.effective_cwd, None);
        assert_eq!(
            resolve_existing_thread_cwd(&prep_existing),
            Err(WorktreeCwdError::WorktreePreparing)
        );

        // Failed worktree preparation even with a recorded path -> WorktreeMissing (fails closed).
        let failed = card_with_workspace(ThreadWorkspace {
            mode: ThreadEnvMode::Worktree,
            root: root_s.clone(),
            worktree_path: Some(wt_s.clone()),
            branch: Some("feat".into()),
            base_ref: None,
            managed: true,
            preparation: Some(WorktreePreparation::Failed),
            note: None,
            repository: None,
            same_repository: None,
        });
        assert_eq!(failed.effective_cwd, None);
        assert_eq!(
            resolve_existing_thread_cwd(&failed),
            Err(WorktreeCwdError::WorktreeMissing { path: wt_s.clone() })
        );

        // Ready worktree -> resolves to the worktree directory.
        let ready = card_with_workspace(ThreadWorkspace {
            mode: ThreadEnvMode::Worktree,
            root: root_s.clone(),
            worktree_path: Some(wt_s.clone()),
            branch: Some("feat".into()),
            base_ref: Some("HEAD".into()),
            managed: true,
            preparation: Some(WorktreePreparation::Ready),
            note: None,
            repository: None,
            same_repository: None,
        });
        assert_eq!(ready.effective_cwd.as_deref(), Some(wt_s.as_str()));
        assert_eq!(resolve_existing_thread_cwd(&ready), Ok(wt_s));

        // Local thread -> resolves to root.
        let local = card_with_workspace(ThreadWorkspace {
            mode: ThreadEnvMode::Local,
            root: root_s.clone(),
            worktree_path: None,
            branch: Some("main".into()),
            base_ref: None,
            managed: false,
            preparation: None,
            note: None,
            repository: None,
            same_repository: None,
        });
        assert_eq!(local.effective_cwd.as_deref(), Some(root_s.as_str()));
        assert_eq!(resolve_existing_thread_cwd(&local), Ok(root_s));
    }
}
