//! Security tests for clone destination hard denylist and TOCTOU pinned-root `openat`/`O_NOFOLLOW`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    ProjectCloneFailureReason as Reason, ProjectCloneInput, ProjectClonePhase as Phase, ProjectText,
};

use super::clone::{self, CloneEffect, CloneOptions};
use super::clone_policy::{
    ClonePathPolicy, DENIED_HOME_CREDENTIAL_STORES, DENIED_HOME_GOAT_DATA_DIRS,
    check_hard_denylist, validate_ws_clone_destination_with_policy_struct,
};
use super::clone_race_tests::hook;
use super::clone_tracker::{ProjectCloneTracker, StartProjectCloneRequest};
use super::{Projects, ProjectsOptions};

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        let path = PathBuf::from(std::env::var_os("HOME").unwrap())
            .join(".cache/goat2/scratch/cl")
            .join(format!("clone-policy-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&path).unwrap();
        Self(std::fs::canonicalize(&path).unwrap_or(path))
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn clone_input(url: &str, dest: &Path) -> ProjectCloneInput {
    serde_json::from_value(serde_json::json!({
        "remoteUrl": url,
        "destinationPath": dest.to_str().unwrap(),
    }))
    .unwrap()
}

#[test]
fn hard_denylist_refuses_every_credential_store_and_keychains_even_with_explicit_roots() {
    let tmp = Scratch::new();
    let home = tmp.0.join("home");
    let data = tmp.0.join("host-data");
    let named = data.join("projects");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&named).unwrap();

    for (rel, expected_label) in DENIED_HOME_CREDENTIAL_STORES {
        let denied_dir = home.join(rel);
        // Even if an explicit allowed root OR projects_root points straight at or above the
        // credential store, the hard denylist MUST refuse it with a readable reason.
        let policy = ClonePathPolicy::new(
            Some(home.clone()),
            vec![home.clone(), denied_dir.clone()],
            data.clone(),
            denied_dir.clone(),
            Vec::new(),
        );
        for target in [
            denied_dir.clone(),
            denied_dir.join("repo"),
            denied_dir.join("nested/repo"),
        ] {
            let err =
                validate_ws_clone_destination_with_policy_struct(target.to_str().unwrap(), &policy)
                    .expect_err(&format!(
                        "credential store target {} must be refused",
                        target.display()
                    ));
            assert_eq!(err.reason, Reason::DestinationOutsideAllowedRoots);
            assert!(
                err.detail.contains("credential store") && err.detail.contains(expected_label),
                "unexpected refusal message for {}: {}",
                target.display(),
                err.detail
            );
        }
    }

    // Verify case-insensitive policy (APFS/macOS) catches mixed-case spellings deterministically on Linux.
    let apfs_policy = ClonePathPolicy::new(
        Some(home.clone()),
        vec![home.clone(), home.join("Library"), home.join(".config")],
        data.clone(),
        named.clone(),
        Vec::new(),
    )
    .with_case_policy(true);
    for mixed in [
        "library/keychains/repo",
        "LIBRARY/KEYCHAINS/sub/repo",
        ".SSH/repo",
        ".GnuPG/repo",
        ".AWS/repo",
        ".CONFIG/GH/repo",
    ] {
        let target = home.join(mixed);
        let err = validate_ws_clone_destination_with_policy_struct(
            target.to_str().unwrap(),
            &apfs_policy,
        )
        .expect_err(&format!(
            "mixed-case {mixed} must be refused under APFS policy"
        ));
        assert_eq!(err.reason, Reason::DestinationOutsideAllowedRoots);
        assert!(err.detail.contains("credential store"), "{}", err.detail);
    }
}

#[test]
fn hard_denylist_refuses_all_goat_data_dirs_and_managed_worktrees_roots() {
    let tmp = Scratch::new();
    let home = tmp.0.join("home");
    let custom_data = tmp.0.join("custom-host-data");
    let custom_named = custom_data.join("projects");
    let external_wt = tmp.0.join("allowed/custom-worktrees");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&custom_named).unwrap();
    std::fs::create_dir_all(&external_wt).unwrap();

    // 1. Well-known ~/.goat, ~/.goat2, ~/.goat2-dev are refused when running host data_dir is elsewhere,
    //    even if explicitly listed in allowed_roots or named_projects_root.
    for (rel, label) in DENIED_HOME_GOAT_DATA_DIRS {
        let goat_dir = home.join(rel);
        let policy = ClonePathPolicy::new(
            Some(home.clone()),
            vec![home.clone(), goat_dir.clone(), goat_dir.join("projects")],
            custom_data.clone(),
            custom_named.clone(),
            Vec::new(),
        );
        for target in [
            goat_dir.clone(),
            goat_dir.join("repo"),
            goat_dir.join("projects/repo"),
            goat_dir.join("threads/t1"),
        ] {
            let err =
                validate_ws_clone_destination_with_policy_struct(target.to_str().unwrap(), &policy)
                    .expect_err(&format!("{} must be refused", target.display()));
            assert_eq!(err.reason, Reason::DestinationOutsideAllowedRoots);
            assert!(err.detail.contains(label), "{}", err.detail);
        }
        // Worktrees inside ~/.goat* also refused with readable worktrees message.
        let wt_err = validate_ws_clone_destination_with_policy_struct(
            goat_dir.join("worktrees/repo").to_str().unwrap(),
            &policy,
        )
        .unwrap_err();
        assert_eq!(wt_err.reason, Reason::DestinationOutsideAllowedRoots);
        assert!(wt_err.detail.contains("worktrees"), "{}", wt_err.detail);
    }

    // 2. Running host's own custom data_dir is refused outside <data_dir>/projects even if explicitly allowed.
    let policy_custom = ClonePathPolicy::new(
        Some(home.clone()),
        vec![
            tmp.0.join("allowed"),
            custom_data.clone(),
            custom_named.clone(),
        ],
        custom_data.clone(),
        custom_named.clone(),
        vec![external_wt.clone()],
    );
    for target in [
        custom_data.clone(),
        custom_data.join("threads/evil"),
        custom_data.join("state/repo"),
        custom_named.clone(),
    ] {
        let err = validate_ws_clone_destination_with_policy_struct(
            target.to_str().unwrap(),
            &policy_custom,
        )
        .expect_err(&format!("{} must be refused", target.display()));
        assert_eq!(err.reason, Reason::DestinationOutsideAllowedRoots);
    }
    // Dedicated <data_dir>/projects/<repo> stays usable!
    assert!(
        validate_ws_clone_destination_with_policy_struct(
            custom_named.join("legit-repo").to_str().unwrap(),
            &policy_custom,
        )
        .is_ok()
    );

    // 3. When running host's own data_dir IS ~/.goat2, ~/.goat2/projects/<repo> stays usable,
    //    while ~/.goat2/threads/<repo>, ~/.goat2/worktrees/<repo>, ~/.goat/projects/<repo>,
    //    and ~/.goat2-dev/projects/<repo> remain refused.
    let home_goat2 = home.join(".goat2");
    let home_goat2_projects = home_goat2.join("projects");
    std::fs::create_dir_all(&home_goat2_projects).unwrap();
    let policy_home_goat2 = ClonePathPolicy::new(
        Some(home.clone()),
        vec![
            home.clone(),
            home_goat2.clone(),
            home_goat2_projects.clone(),
        ],
        home_goat2.clone(),
        home_goat2_projects.clone(),
        Vec::new(),
    );
    assert!(
        validate_ws_clone_destination_with_policy_struct(
            home_goat2_projects.join("my-app").to_str().unwrap(),
            &policy_home_goat2,
        )
        .is_ok()
    );
    for blocked in [
        home_goat2.join("threads/x"),
        home_goat2.join("worktrees/x"),
        home.join(".goat/projects/x"),
        home.join(".goat2-dev/projects/x"),
    ] {
        let err = validate_ws_clone_destination_with_policy_struct(
            blocked.to_str().unwrap(),
            &policy_home_goat2,
        )
        .expect_err(&format!("{} must be refused", blocked.display()));
        assert_eq!(err.reason, Reason::DestinationOutsideAllowedRoots);
    }

    // 3b. When running host's own data_dir is a nested channel folder under `~/.goat` (e.g.
    //     `~/.goat/desktop-nightly`), its own `<data_dir>/projects/<repo>` stays usable while
    //     sibling `~/.goat` folders and internals remain refused.
    let nightly_data = home.join(".goat/desktop-nightly");
    let nightly_projects = nightly_data.join("projects");
    std::fs::create_dir_all(&nightly_projects).unwrap();
    let policy_nightly = ClonePathPolicy::new(
        Some(home.clone()),
        vec![home.clone(), nightly_projects.clone()],
        nightly_data.clone(),
        nightly_projects.clone(),
        Vec::new(),
    );
    assert!(
        validate_ws_clone_destination_with_policy_struct(
            nightly_projects.join("my-app").to_str().unwrap(),
            &policy_nightly,
        )
        .is_ok()
    );
    for blocked in [
        nightly_data.join("threads/x"),
        nightly_data.join("worktrees/x"),
        home.join(".goat/projects/x"),
        home.join(".goat2/projects/x"),
    ] {
        let err = validate_ws_clone_destination_with_policy_struct(
            blocked.to_str().unwrap(),
            &policy_nightly,
        )
        .expect_err(&format!("{} must be refused", blocked.display()));
        assert_eq!(err.reason, Reason::DestinationOutsideAllowedRoots);
    }

    // 4. Managed worktrees roots (both <data_dir>/worktrees and external configured worktrees root)
    //    are refused even when contained inside an explicitly allowed root.
    for wt_target in [
        custom_data.join("worktrees/other-thread/repo"),
        external_wt.clone(),
        external_wt.join("proj/wt-1/nested"),
    ] {
        let err = validate_ws_clone_destination_with_policy_struct(
            wt_target.to_str().unwrap(),
            &policy_custom,
        )
        .expect_err(&format!(
            "worktree path {} must be refused",
            wt_target.display()
        ));
        assert_eq!(err.reason, Reason::DestinationOutsideAllowedRoots);
        assert!(err.detail.contains("worktrees"), "{}", err.detail);
    }
}

#[test]
fn explicit_allowed_root_containing_denied_subtrees_keeps_siblings_usable_and_refuses_subtrees() {
    let tmp = Scratch::new();
    let home = tmp.0.join("home");
    let explicit_parent = home.join("workspace");
    let nested_data = explicit_parent.join("goat-data");
    let nested_named = nested_data.join("projects");
    let nested_wt = explicit_parent.join("managed-worktrees");
    std::fs::create_dir_all(&nested_named).unwrap();
    std::fs::create_dir_all(&nested_wt).unwrap();
    std::fs::create_dir_all(home.join(".config")).unwrap();
    std::fs::create_dir_all(home.join("Library")).unwrap();

    // Explicit roots contain denied subtrees:
    // - `home/.config` contains `.config/gh`, `.config/gcloud`, `.config/git`
    // - `home/Library` contains `Library/Keychains`
    // - `explicit_parent` contains `nested_data` and `nested_wt`
    let policy = ClonePathPolicy::new(
        Some(home.clone()),
        vec![
            home.clone(),
            home.join(".config"),
            home.join("Library"),
            explicit_parent.clone(),
        ],
        nested_data.clone(),
        nested_named.clone(),
        vec![nested_wt.clone()],
    );

    // Sibling destinations inside those exact explicit roots stay usable!
    for allowed_sibling in [
        home.join("code/app"),
        home.join(".config/custom-repos/app"),
        home.join("Library/DeveloperRepos/app"),
        explicit_parent.join("sibling-app"),
        nested_named.join("managed-app"),
    ] {
        assert!(
            validate_ws_clone_destination_with_policy_struct(
                allowed_sibling.to_str().unwrap(),
                &policy,
            )
            .is_ok(),
            "expected sibling {} to be allowed",
            allowed_sibling.display()
        );
    }

    // Denied subtrees inside those same explicit roots stay strictly refused!
    for denied_subtree in [
        home.join(".ssh/app"),
        home.join(".config/gh/app"),
        home.join(".config/gcloud/app"),
        home.join(".config/git/app"),
        home.join("Library/Keychains/app"),
        nested_data.join("threads/app"),
        nested_wt.join("thread-1/app"),
    ] {
        let err = validate_ws_clone_destination_with_policy_struct(
            denied_subtree.to_str().unwrap(),
            &policy,
        )
        .expect_err(&format!(
            "denied subtree {} must stay refused",
            denied_subtree.display()
        ));
        assert_eq!(err.reason, Reason::DestinationOutsideAllowedRoots);
    }
}

#[cfg(unix)]
#[test]
fn symlink_pointing_into_denied_subtree_is_refused() {
    use std::os::unix::fs::symlink;

    let tmp = Scratch::new();
    let home = tmp.0.join("home");
    let allowed = tmp.0.join("allowed");
    let data = tmp.0.join("data");
    let named = data.join("projects");
    std::fs::create_dir_all(home.join(".ssh")).unwrap();
    std::fs::create_dir_all(&allowed).unwrap();
    std::fs::create_dir_all(&named).unwrap();

    symlink(home.join(".ssh"), allowed.join("ssh-link")).unwrap();
    let policy = ClonePathPolicy::new(
        Some(home.clone()),
        vec![allowed.clone()],
        data,
        named,
        Vec::new(),
    );
    let err = validate_ws_clone_destination_with_policy_struct(
        allowed.join("ssh-link/repo").to_str().unwrap(),
        &policy,
    )
    .unwrap_err();
    assert_eq!(err.reason, Reason::DestinationOutsideAllowedRoots);
    assert!(err.detail.contains("credential store"), "{}", err.detail);
    assert!(check_hard_denylist(&home.join(".ssh/repo"), &policy).is_err());
}

/// Security regression (audit sweep 5aff11ceb4c):
/// Swapping an intermediate parent folder for a symlink pointing OUTSIDE the allowed root
/// between `clone_tracker.rs` validation and async creation MUST be refused by pinned-root
/// `openat(O_NOFOLLOW | O_DIRECTORY)` before creating any folder or running git.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn toctou_parent_swapped_for_symlink_outside_root_is_refused_without_writes() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let tmp = Scratch::new();
    let root = tmp.0.join("allowed");
    let parent = root.join("parent");
    let outside = tmp.0.join("outside");
    let data = tmp.0.join("data");
    let git_ran = tmp.0.join("git-ran-marker");
    std::fs::create_dir_all(&parent).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::create_dir_all(&data).unwrap();

    let fake_git = tmp.0.join("fake-git");
    std::fs::write(
        &fake_git,
        format!("#!/bin/sh\ntouch '{}'\nexit 0\n", git_ran.display()),
    )
    .unwrap();
    std::fs::set_permissions(&fake_git, std::fs::Permissions::from_mode(0o755)).unwrap();

    let projects = Arc::new(Projects::open(ProjectsOptions::for_data_dir(&data)).unwrap());
    let tracker = ProjectCloneTracker::new(
        Ok(projects.clone()),
        data.clone(),
        Some(vec![root.clone()]),
        Some(fake_git),
    );
    let dest = parent.join("repo");
    let (arrived, release) = hook(&dest, "before_create");

    let started = tracker
        .start(StartProjectCloneRequest {
            client_request_id: "toctou-parent-swap".into(),
            remote_url: ProjectText::parse("https://example.invalid/o/r.git").unwrap(),
            destination_path: ProjectText::parse(dest.to_str().unwrap()).unwrap(),
            title: None,
            protocol: None,
        })
        .unwrap();

    // Validation succeeded and async clone paused at dispatch point before folder creation.
    arrived.recv_timeout(Duration::from_secs(10)).unwrap();

    // Attacker swaps intermediate parent `allowed/parent` for a symlink pointing to `outside`!
    std::fs::remove_dir(&parent).unwrap();
    symlink(&outside, &parent).unwrap();

    release.send(()).unwrap();

    // Wait for clone tracker to reach terminal Failed state.
    let mut changes = tracker.subscribe();
    let snapshot = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(snap) = changes
                .borrow_and_update()
                .iter()
                .find(|s| s.clone_id == started.clone_id && s.phase != Phase::Running)
                .cloned()
            {
                return snap;
            }
            changes.changed().await.unwrap();
        }
    })
    .await
    .expect("clone settles");

    assert_eq!(snapshot.phase, Phase::Failed);
    assert_eq!(
        snapshot.error_reason,
        Some(Reason::DestinationOutsideAllowedRoots),
        "snapshot: {snapshot:?}"
    );
    assert!(
        snapshot
            .error
            .as_deref()
            .is_some_and(|m| m.to_lowercase().contains("symlink")),
        "expected readable symlink refusal, got: {:?}",
        snapshot.error
    );
    assert!(
        !outside.join("repo").exists(),
        "nothing may be created outside the allowed root"
    );
    assert!(
        !git_ran.exists(),
        "git clone must never run after symlink swap"
    );
    assert!(projects.list(false).is_empty());
}

/// Security regression: final destination component swapped for a symlink pointing outside the
/// allowed root between validation and creation MUST be refused by `openat(O_NOFOLLOW | O_DIRECTORY)`.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn toctou_final_component_swapped_for_symlink_is_refused_without_writes() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let tmp = Scratch::new();
    let root = tmp.0.join("allowed");
    let outside_target = tmp.0.join("outside-target");
    let data = tmp.0.join("data");
    let named = data.join("projects");
    let git_ran = tmp.0.join("git-ran-final");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&outside_target).unwrap();
    std::fs::create_dir_all(&named).unwrap();

    let fake_git = tmp.0.join("fake-git");
    std::fs::write(
        &fake_git,
        format!("#!/bin/sh\ntouch '{}'\nexit 0\n", git_ran.display()),
    )
    .unwrap();
    std::fs::set_permissions(&fake_git, std::fs::Permissions::from_mode(0o755)).unwrap();

    let dest = root.join("repo");
    let policy = ClonePathPolicy::new(
        None,
        vec![root.clone()],
        data.clone(),
        named.clone(),
        Vec::new(),
    );
    let permit = clone::admit_clone_with_policy(
        &clone_input("https://example.invalid/o/r.git", &dest),
        policy,
    )
    .unwrap();
    let (arrived, release) = hook(&dest, "before_create");
    let (_cancel, rx) = tokio::sync::watch::channel(false);

    let run = tokio::spawn(clone::execute_ws_clone_with_cleanup(
        permit,
        CloneOptions {
            git: Some(fake_git),
            ..Default::default()
        },
        rx,
        vec![root.clone()],
        data,
        named,
    ));

    arrived.recv_timeout(Duration::from_secs(10)).unwrap();
    // Attacker places a symlink as the final destination component pointing outside the root!
    symlink(&outside_target, &dest).unwrap();
    release.send(()).unwrap();

    let (err, created) = run.await.unwrap().unwrap_err();
    assert_eq!(err.reason, Reason::DestinationOutsideAllowedRoots);
    assert_eq!(err.effect, CloneEffect::None);
    assert!(!created);
    assert!(
        !git_ran.exists(),
        "git must never run through a final symlink"
    );
    assert_eq!(std::fs::read_dir(&outside_target).unwrap().count(), 0);
}

/// Security regression: a symlink directly as the final component is also refused at admission.
#[cfg(unix)]
#[test]
fn symlink_as_final_component_is_refused_at_validation() {
    use std::os::unix::fs::symlink;

    let tmp = Scratch::new();
    let root = tmp.0.join("allowed");
    let target = tmp.0.join("outside-empty");
    let data = tmp.0.join("data");
    let named = data.join("projects");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&target).unwrap();
    std::fs::create_dir_all(&named).unwrap();

    let link = root.join("repo-link");
    symlink(&target, &link).unwrap();
    let policy = ClonePathPolicy::new(None, vec![root], data, named, Vec::new());
    let err = validate_ws_clone_destination_with_policy_struct(link.to_str().unwrap(), &policy)
        .unwrap_err();
    assert_eq!(err.reason, Reason::DestinationOutsideAllowedRoots);
}

/// Security regression (P1-1 attack 1): after `mkdir_at` creates the leaf directory, a racing
/// writer drops a file into the new leaf (causing the emptiness check to fail) AND swaps the
/// intermediate parent for a symlink pointing at a real `.git` repository inside the allowed root.
/// Early refusal must roll back strictly via `unlinkat(parent_fd, leaf, AT_REMOVEDIR)` and return
/// `CloneEffect::None` so path-based cleanup never runs and the victim repository is untouched.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn toctou_after_leaf_mkdir_parent_swapped_to_victim_git_repo_leaves_victim_untouched() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let tmp = Scratch::new();
    let root = tmp.0.join("allowed");
    let shared_x = root.join("shared/x");
    let shared_x_old = root.join("shared/x_old");
    let victim_parent = root.join("code");
    let victim_repo = victim_parent.join("foo");
    let data = tmp.0.join("data");
    let named = data.join("projects");
    std::fs::create_dir_all(&shared_x).unwrap();
    std::fs::create_dir_all(victim_repo.join(".git")).unwrap();
    std::fs::write(victim_repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(victim_repo.join("important.txt"), "do not delete\n").unwrap();
    std::fs::create_dir_all(&named).unwrap();

    let fake_git = tmp.0.join("fake-git");
    std::fs::write(&fake_git, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&fake_git, std::fs::Permissions::from_mode(0o755)).unwrap();

    let dest = shared_x.join("foo");
    let policy = ClonePathPolicy::new(
        None,
        vec![root.clone()],
        data.clone(),
        named.clone(),
        Vec::new(),
    );
    let permit = clone::admit_clone_with_policy(
        &clone_input("https://example.invalid/o/r.git", &dest),
        policy,
    )
    .unwrap();
    let (arrived, release) = hook(&dest, "after_leaf_mkdir");
    let (_cancel, rx) = tokio::sync::watch::channel(false);

    let run = tokio::spawn(clone::execute_ws_clone_with_cleanup(
        permit,
        CloneOptions {
            git: Some(fake_git),
            ..Default::default()
        },
        rx,
        vec![root.clone()],
        data,
        named,
    ));

    arrived.recv_timeout(Duration::from_secs(10)).unwrap();
    // 1. Racing writer drops a file into the newly created leaf so the empty check fails.
    std::fs::write(dest.join("racer.txt"), "concurrent file\n").unwrap();
    // 2. Racing writer swaps `shared/x` for a symlink to `code` (which contains a real `.git` repo `foo`).
    std::fs::rename(&shared_x, &shared_x_old).unwrap();
    symlink(&victim_parent, &shared_x).unwrap();
    release.send(()).unwrap();

    let (err, created) = run.await.unwrap().unwrap_err();
    assert_eq!(err.reason, Reason::DestinationNotEmpty);
    assert_eq!(err.effect, CloneEffect::None);
    assert!(!created);
    assert_eq!(
        std::fs::read_to_string(victim_repo.join("important.txt")).unwrap(),
        "do not delete\n",
        "victim repository inside allowed root must be untouched"
    );
    assert!(victim_repo.join(".git/HEAD").exists());
    assert!(
        shared_x_old.join("foo/racer.txt").exists(),
        "racer file in non-empty dir must not be destructively deleted"
    );
}

/// Security regression (P1-1 attack 2): `git` fails after writing partial `.git` data, and before
/// cleanup runs the attacker swaps the parent directory for a symlink pointing at a real `.git`
/// repository inside the allowed root. Fd-anchored cleanup must delete only the pinned partial
/// clone and leave the victim repository untouched.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn toctou_before_cleanup_parent_swapped_to_victim_git_repo_deletes_only_pinned_clone() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let tmp = Scratch::new();
    let root = tmp.0.join("allowed");
    let shared_x = root.join("shared/x");
    let shared_x_old = root.join("shared/x_old");
    let victim_parent = root.join("code");
    let victim_repo = victim_parent.join("foo");
    let data = tmp.0.join("data");
    let named = data.join("projects");
    std::fs::create_dir_all(&shared_x).unwrap();
    std::fs::create_dir_all(victim_repo.join(".git")).unwrap();
    std::fs::write(victim_repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(victim_repo.join("important.txt"), "do not delete\n").unwrap();
    std::fs::create_dir_all(&named).unwrap();

    let fake_git = tmp.0.join("fake-git");
    std::fs::write(
        &fake_git,
        "#!/bin/sh\nmkdir -p .git/objects/pack\nprintf 'ref: refs/heads/main\\n' > .git/HEAD\nprintf 'partial\\n' > partial.txt\nchmod 444 .git/HEAD\nexit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&fake_git, std::fs::Permissions::from_mode(0o755)).unwrap();

    let dest = shared_x.join("foo");
    let policy = ClonePathPolicy::new(
        None,
        vec![root.clone()],
        data.clone(),
        named.clone(),
        Vec::new(),
    );
    let permit = clone::admit_clone_with_policy(
        &clone_input("https://example.invalid/o/r.git", &dest),
        policy,
    )
    .unwrap();
    let (arrived, release) = hook(&dest, "before_cleanup");
    let (_cancel, rx) = tokio::sync::watch::channel(false);

    let run = tokio::spawn(clone::execute_ws_clone_with_cleanup(
        permit,
        CloneOptions {
            git: Some(fake_git),
            ..Default::default()
        },
        rx,
        vec![root.clone()],
        data,
        named,
    ));

    arrived.recv_timeout(Duration::from_secs(10)).unwrap();
    // Swap `shared/x` for a symlink to `code` (containing real `.git` repo `foo`) right before cleanup!
    std::fs::rename(&shared_x, &shared_x_old).unwrap();
    symlink(&victim_parent, &shared_x).unwrap();
    release.send(()).unwrap();

    let (err, created) = run.await.unwrap().unwrap_err();
    assert_eq!(err.effect, CloneEffect::Unknown);
    assert!(created);
    assert!(
        !shared_x_old.join("foo").exists(),
        "pinned partial clone must be removed through its pinned handles"
    );
    assert_eq!(
        std::fs::read_to_string(victim_repo.join("important.txt")).unwrap(),
        "do not delete\n",
        "victim repository reached through swapped parent symlink must be untouched"
    );
    assert!(victim_repo.join(".git/HEAD").exists());
}

/// Security regression (P2-1): MCP post-clone cleanup uses `PinnedCleanupHandle`; swapping the
/// cloned leaf for a symlink pointing at another project inside `projects_root` must leave the
/// victim project and swapped symlink untouched while emptying only the pinned clone fd.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pinned_cleanup_handle_refuses_to_unlink_replaced_leaf_and_leaves_victim_untouched() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let tmp = Scratch::new();
    let projects_root = tmp.0.join("projects");
    let sub = projects_root.join("sub");
    let victim = projects_root.join("victim_app");
    let data = tmp.0.join("data");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::create_dir_all(victim.join(".git")).unwrap();
    std::fs::write(victim.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(victim.join("keep.txt"), "victim data\n").unwrap();
    std::fs::create_dir_all(&data).unwrap();

    let fake_git = tmp.0.join("fake-git");
    std::fs::write(
        &fake_git,
        "#!/bin/sh\nmkdir -p .git\nprintf 'ref: refs/heads/main\\n' > .git/HEAD\nprintf 'cloned\\n' > README.md\nexit 0\n",
    )
    .unwrap();
    std::fs::set_permissions(&fake_git, std::fs::Permissions::from_mode(0o755)).unwrap();

    let dest = sub.join("app");
    let moved_dest = sub.join("app_old");
    let policy = ClonePathPolicy::new(
        None,
        vec![projects_root.clone()],
        data,
        projects_root.clone(),
        Vec::new(),
    );
    let permit = clone::admit_clone_with_policy(
        &clone_input("https://example.invalid/o/r.git", &dest),
        policy.clone(),
    )
    .unwrap();
    let (_cloned, cleanup_handle) = clone::execute_admitted_clone_with_cleanup_handle(
        permit,
        CloneOptions {
            git: Some(fake_git),
            ..Default::default()
        },
    )
    .await
    .map_err(|(e, _)| e)
    .unwrap();
    let handle = cleanup_handle.expect("pinned cleanup handle must be returned");

    // Attacker replaces `sub/app` with a symlink to `victim_app` before post-clone abort cleanup.
    std::fs::rename(&dest, &moved_dest).unwrap();
    symlink(&victim, &dest).unwrap();

    let err = handle.discard(&policy).unwrap_err();
    assert!(
        err.detail.contains("replaced clone destination"),
        "expected replaced destination refusal, got: {}",
        err.detail
    );
    assert_eq!(
        std::fs::read_to_string(victim.join("keep.txt")).unwrap(),
        "victim data\n",
        "victim project must be untouched"
    );
    assert!(victim.join(".git/HEAD").exists());
    assert!(
        std::fs::symlink_metadata(&dest)
            .unwrap()
            .file_type()
            .is_symlink(),
        "replaced leaf symlink must not be unlinked"
    );
    assert_eq!(
        std::fs::read_dir(&moved_dest).unwrap().count(),
        0,
        "only our own pinned clone directory contents should have been emptied"
    );
}
