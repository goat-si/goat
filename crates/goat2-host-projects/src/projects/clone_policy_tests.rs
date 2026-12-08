//! Security tests for clone destination hard denylist and TOCTOU pinned-root `openat`/`O_NOFOLLOW`.

#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
#[cfg(unix)]
use std::sync::Arc;
#[cfg(unix)]
use std::time::Duration;

use goat2_contracts::ProjectCloneFailureReason as Reason;
#[cfg(unix)]
use goat2_contracts::{ProjectCloneInput, ProjectClonePhase as Phase, ProjectText};

#[cfg(unix)]
use super::clone::{self, CloneEffect, CloneOptions};
#[cfg(unix)]
use super::clone_policy::check_hard_denylist;
use super::clone_policy::{
    ClonePathPolicy, DENIED_HOME_CREDENTIAL_STORES, DENIED_HOME_GOAT_DATA_DIRS,
    validate_ws_clone_destination_with_policy_struct,
};
#[cfg(unix)]
use super::clone_race_tests::hook;
use super::clone_race_tests::test_home;
#[cfg(unix)]
use super::clone_tracker::{ProjectCloneTracker, StartProjectCloneRequest};
#[cfg(unix)]
use super::{Projects, ProjectsOptions};

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        let path = test_home()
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

#[cfg(unix)]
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

/// Security regression (P1-1 attack 1): after `mkdir_at_mode` creates the private staging
/// directory, a racing writer drops a file into the new staging dir (causing the emptiness check
/// to fail) AND swaps the intermediate parent for a symlink pointing at a real `.git` repository
/// inside the allowed root. Early refusal must roll back strictly via
/// `unlinkat(parent_fd, staging_name, AT_REMOVEDIR)` and return `CloneEffect::None` so path-based
/// cleanup never runs and the victim repository is untouched.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn toctou_after_staging_mkdir_parent_swapped_to_victim_git_repo_leaves_victim_untouched() {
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
    let (arrived, release) = hook(&dest, "after_staging_mkdir");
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
    // 1. Find the freshly created staging dir and drop a file into it so the empty check fails.
    let staging = std::fs::read_dir(&shared_x)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(super::clone_cleanup::CLONE_STAGING_PREFIX))
        })
        .expect("staging dir should exist");
    std::fs::write(staging.join("racer.txt"), "concurrent file\n").unwrap();
    let staging_name = staging.file_name().unwrap().to_os_string();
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
        shared_x_old.join(&staging_name).join("racer.txt").exists(),
        "racer file in non-empty dir must not be destructively deleted"
    );
}

/// Security regression (P1-1 attack 2): `git` fails after writing partial `.git` data inside the
/// private staging directory, and before cleanup runs the attacker swaps the parent directory for
/// a symlink pointing at a real `.git` repository inside the allowed root. Fd-anchored cleanup
/// must delete only the pinned private staging dir and leave the victim repository untouched.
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
        "#!/bin/sh\nmkdir -p .git/objects/pack\nprintf 'ref: refs/heads/main\\n' > .git/HEAD\nprintf 'pack\\n' > .git/objects/pack/tmp_pack\nchmod 444 .git/HEAD\nexit 1\n",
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
    assert_eq!(
        std::fs::read_dir(&shared_x_old).unwrap().count(),
        0,
        "pinned staging directory must be completely removed through its pinned handles"
    );
    assert_eq!(
        std::fs::read_to_string(victim_repo.join("important.txt")).unwrap(),
        "do not delete\n",
        "victim repository reached through swapped parent symlink must be untouched"
    );
    assert!(victim_repo.join(".git/HEAD").exists());
}

/// Security regression (P2-1): MCP post-clone abort uses `StagedCloneHandle`; swapping the
/// staging entry for a symlink pointing at another project inside `projects_root` must leave the
/// victim project and swapped symlink untouched while emptying only the pinned staging fd.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pinned_staging_handle_refuses_to_unlink_replaced_staging_and_leaves_victim_untouched() {
    use std::os::unix::fs::symlink;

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

    let source = init_real_bare_repo(&tmp.0, "src-mcp");
    let dest = sub.join("app");
    let policy = ClonePathPolicy::new(
        None,
        vec![projects_root.clone()],
        data,
        projects_root.clone(),
        Vec::new(),
    );
    let permit = clone::admit_clone_with_policy(
        &clone_input(&format!("file://{}", source.display()), &dest),
        policy.clone(),
    )
    .unwrap();
    let staged_res = clone::execute_admitted_clone_staged(permit, CloneOptions::default())
        .await
        .map_err(|(e, _, _)| e)
        .unwrap();
    let handle = staged_res.staged.expect("staged handle must be returned");
    assert!(
        !dest.exists(),
        "destination must remain untouched until publish"
    );

    let staging_path = handle.staging_path_for_test();
    let moved_staging = sub.join("staging_old");
    // Attacker replaces the staging entry with a symlink to `victim_app` before abort cleanup.
    std::fs::rename(&staging_path, &moved_staging).unwrap();
    symlink(&victim, &staging_path).unwrap();

    let err = handle.discard(&policy).unwrap_err();
    assert!(
        err.detail.contains("moved clone staging directory")
            || err.detail.contains("replaced clone staging directory"),
        "expected moved/replaced staging refusal, got: {}",
        err.detail
    );
    assert!(
        err.leftover_notice
            .as_deref()
            .is_some_and(|n| n.contains(&moved_staging.display().to_string())),
        "moved staging refusal must report leftover path {}, got: {:?}",
        moved_staging.display(),
        err.leftover_notice
    );
    assert_eq!(
        std::fs::read_to_string(victim.join("keep.txt")).unwrap(),
        "victim data\n",
        "victim project must be untouched"
    );
    assert!(victim.join(".git/HEAD").exists());
    assert!(
        std::fs::symlink_metadata(&staging_path)
            .unwrap()
            .file_type()
            .is_symlink(),
        "replaced staging symlink must not be unlinked"
    );
    assert!(
        moved_staging.join("README.md").exists(),
        "moved staging directory must not be emptied once it leaves its private staging name"
    );
}

#[cfg(unix)]
fn init_real_bare_repo(root: &Path, name: &str) -> PathBuf {
    let seed = root.join(format!("{name}-seed"));
    let bare = root.join(format!("{name}.git"));
    std::fs::create_dir_all(seed.join("sub")).unwrap();
    std::fs::write(seed.join("README.md"), "hello from repo\n").unwrap();
    std::fs::write(seed.join("sub/a.txt"), "nested file\n").unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["add", "."][..],
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "initial",
        ][..],
    ] {
        assert!(
            goat2_host_testkit::git()
                .args(args)
                .current_dir(&seed)
                .status()
                .unwrap()
                .success()
        );
    }
    assert!(
        goat2_host_testkit::git()
            .args([
                "clone",
                "--bare",
                "-q",
                seed.to_str().unwrap(),
                bare.to_str().unwrap(),
            ])
            .status()
            .unwrap()
            .success()
    );
    bare
}

#[cfg(unix)]
fn count_staging_dirs(parent: &Path) -> usize {
    std::fs::read_dir(parent)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| n.starts_with(super::clone_cleanup::CLONE_STAGING_PREFIX))
        })
        .count()
}

/// Start a local 127.0.0.1 HTTP server that waits for REAL `git` to send its first request
/// (after `git clone` has initialized `.git` and armed its `KEEP_TOPLEVEL` cleanup handler),
/// signals `connected_tx`, waits for `release_rx`, and then responds HTTP 500 so REAL `git`
/// fails pre-checkout and executes its `remove_junk()` exit handler.
#[cfg(unix)]
fn spawn_failing_git_http_server() -> (
    String,
    tokio::sync::oneshot::Receiver<()>,
    tokio::sync::oneshot::Sender<()>,
    tokio::task::JoinHandle<()>,
) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let std_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    std_listener.set_nonblocking(true).unwrap();
    let addr = std_listener.local_addr().unwrap();
    let listener = tokio::net::TcpListener::from_std(std_listener).unwrap();
    let (connected_tx, connected_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();

    let task = tokio::spawn(async move {
        let Ok((mut stream, _)) = listener.accept().await else {
            return;
        };
        let mut buf = [0u8; 1024];
        let _ = stream.read(&mut buf).await;
        let _ = connected_tx.send(());
        let _ = release_rx.await;
        let _ = stream
            .write_all(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await;
        let _ = stream.shutdown().await;
    });

    (
        format!("http://{addr}/repo.git"),
        connected_rx,
        release_tx,
        task,
    )
}

/// Data-loss regression (CORE-P5-CLONE-CLEANUP-CONCURRENT + R1 P1-1/P1-2): run REAL `git clone`
/// against a failing local HTTP server targeting a pre-existing empty destination. Once real `git`
/// has started (after `init_db` and registering its `KEEP_TOPLEVEL` cleanup handler), drop stray
/// files, a stray subfolder, AND an unrelated `.git` directory into the destination, then let real
/// `git` fail. Because `git` runs inside our private staging directory, neither real `git`'s exit
/// handler nor host cleanup touches the destination, and the private staging dir is removed cleanly.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_git_pre_checkout_failure_preserves_stray_files_and_unrelated_git_in_destination() {
    let tmp = Scratch::new();
    let root = tmp.0.join("allowed");
    let data = tmp.0.join("data");
    let named = data.join("projects");
    let dest = root.join("stray-real-git");
    std::fs::create_dir_all(&dest).unwrap();
    std::fs::create_dir_all(&named).unwrap();

    let (url, connected_rx, release_tx, server) = spawn_failing_git_http_server();
    let policy = ClonePathPolicy::new(
        None,
        vec![root.clone()],
        data.clone(),
        named.clone(),
        Vec::new(),
    );
    let permit = clone::admit_clone_with_policy(&clone_input(&url, &dest), policy).unwrap();
    let (_cancel, rx) = tokio::sync::watch::channel(false);

    let run = tokio::spawn(clone::execute_ws_clone_with_cleanup(
        permit,
        CloneOptions::default(),
        rx,
        vec![root.clone()],
        data,
        named,
    ));

    // Wait boundedly for REAL `git` to prove it started and contacted the server.
    tokio::time::timeout(Duration::from_secs(10), connected_rx)
        .await
        .expect("real git should contact local HTTP server")
        .unwrap();

    // Another process drops unrelated files, a subfolder, AND an unrelated `.git` into `dest`.
    std::fs::write(dest.join("user-notes.txt"), "precious user data\n").unwrap();
    std::fs::create_dir_all(dest.join("user-work")).unwrap();
    std::fs::write(dest.join("user-work/secret.txt"), "keep me\n").unwrap();
    std::fs::create_dir_all(dest.join(".git")).unwrap();
    std::fs::write(dest.join(".git/HEAD"), "ref: refs/heads/user-branch\n").unwrap();

    let _ = release_tx.send(());
    let (err, created) = run.await.unwrap().unwrap_err();
    let _ = server.await;

    assert!(!created, "destination pre-existed as empty");
    assert_eq!(err.effect, CloneEffect::Unknown);
    assert_eq!(
        std::fs::read_to_string(dest.join("user-notes.txt")).unwrap(),
        "precious user data\n",
        "stray top-level file must survive real git failure"
    );
    assert_eq!(
        std::fs::read_to_string(dest.join("user-work/secret.txt")).unwrap(),
        "keep me\n",
        "stray subdirectory file must survive real git failure"
    );
    assert_eq!(
        std::fs::read_to_string(dest.join(".git/HEAD")).unwrap(),
        "ref: refs/heads/user-branch\n",
        "unrelated .git created concurrently in destination must not be deleted"
    );
    assert_eq!(
        count_staging_dirs(&root),
        0,
        "private staging directory must be completely removed on failure"
    );
}

/// Clean failure regression with REAL `git`: when cloning to a new destination fails cleanly,
/// neither the destination nor any private staging directory is left behind.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_git_clean_failure_removes_staging_and_leaves_no_destination() {
    let tmp = Scratch::new();
    let root = tmp.0.join("allowed");
    let data = tmp.0.join("data");
    let named = data.join("projects");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&named).unwrap();

    let (url, connected_rx, release_tx, server) = spawn_failing_git_http_server();
    let dest = root.join("clean-fail-real");
    let policy = ClonePathPolicy::new(
        None,
        vec![root.clone()],
        data.clone(),
        named.clone(),
        Vec::new(),
    );
    let permit = clone::admit_clone_with_policy(&clone_input(&url, &dest), policy).unwrap();
    let (_cancel, rx) = tokio::sync::watch::channel(false);

    let run = tokio::spawn(clone::execute_ws_clone_with_cleanup(
        permit,
        CloneOptions::default(),
        rx,
        vec![root.clone()],
        data,
        named,
    ));

    tokio::time::timeout(Duration::from_secs(10), connected_rx)
        .await
        .expect("real git should contact local HTTP server")
        .unwrap();
    let _ = release_tx.send(());

    let (err, created) = run.await.unwrap().unwrap_err();
    let _ = server.await;

    assert!(created);
    assert!(
        !dest.exists(),
        "failed clone must not leave destination behind"
    );
    assert_eq!(
        count_staging_dirs(&root),
        0,
        "clean failure must remove private staging directory"
    );
    assert!(
        err.leftover_notice.is_none() && !err.detail.contains("Partial clone left on disk"),
        "clean removal must not report a leftover folder: {}",
        err.detail
    );
}

/// Atomic publish regressions with REAL `git`:
/// - A: pre-existing empty destination receives a stray file before publish -> `renameat` fails
///      atomically with `ENOTEMPTY`, keeping the stray file intact, removing staging, and
///      reporting the destination path.
/// - B: absent destination is created concurrently with files before publish -> `RENAME_NOREPLACE`
///      / `RENAME_EXCL` fails atomically with `EEXIST`, keeping concurrent files intact, removing
///      staging, and reporting the destination path.
/// - C: symlink to a victim repo is placed at destination before publish -> atomic publish refuses
///      with `DestinationOutsideAllowedRoots`, keeping victim and symlink untouched and removing
///      staging.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_git_atomic_publish_preserves_concurrent_stray_files_and_refuses_symlinks() {
    use std::os::unix::fs::symlink;

    let tmp = Scratch::new();
    let root = tmp.0.join("allowed");
    let data = tmp.0.join("data");
    let named = data.join("projects");
    let victim = root.join("victim");
    std::fs::create_dir_all(victim.join(".git")).unwrap();
    std::fs::write(victim.join("keep.txt"), "victim data\n").unwrap();
    std::fs::create_dir_all(&named).unwrap();

    let bare = init_real_bare_repo(&tmp.0, "src-publish");
    let url = format!("file://{}", bare.display());
    let policy = ClonePathPolicy::new(
        None,
        vec![root.clone()],
        data.clone(),
        named.clone(),
        Vec::new(),
    );

    // Subcase A: pre-existing empty destination gets a stray file before publish.
    {
        let dest = root.join("preexisting-empty");
        std::fs::create_dir_all(&dest).unwrap();
        let permit =
            clone::admit_clone_with_policy(&clone_input(&url, &dest), policy.clone()).unwrap();
        let (arrived, release) = hook(&dest, "before_publish");
        let (_cancel, rx) = tokio::sync::watch::channel(false);
        let run = tokio::spawn(clone::execute_ws_clone_with_cleanup(
            permit,
            CloneOptions::default(),
            rx,
            vec![root.clone()],
            data.clone(),
            named.clone(),
        ));
        arrived.recv_timeout(Duration::from_secs(10)).unwrap();
        std::fs::write(dest.join("stray.txt"), "do not overwrite\n").unwrap();
        release.send(()).unwrap();

        let (err, created) = run.await.unwrap().unwrap_err();
        assert!(!created);
        assert_eq!(err.reason, Reason::DestinationNotEmpty, "{}", err.detail);
        assert!(
            err.detail.contains(&dest.display().to_string()),
            "publish refusal must report destination path {}, got: {}",
            dest.display(),
            err.detail
        );
        assert_eq!(
            std::fs::read_to_string(dest.join("stray.txt")).unwrap(),
            "do not overwrite\n"
        );
        assert!(!dest.join("README.md").exists());
        assert_eq!(count_staging_dirs(&root), 0);
    }

    // Subcase B: absent destination is created concurrently with files before publish.
    {
        let dest = root.join("concurrent-create");
        let permit =
            clone::admit_clone_with_policy(&clone_input(&url, &dest), policy.clone()).unwrap();
        let (arrived, release) = hook(&dest, "before_publish");
        let (_cancel, rx) = tokio::sync::watch::channel(false);
        let run = tokio::spawn(clone::execute_ws_clone_with_cleanup(
            permit,
            CloneOptions::default(),
            rx,
            vec![root.clone()],
            data.clone(),
            named.clone(),
        ));
        arrived.recv_timeout(Duration::from_secs(10)).unwrap();
        std::fs::create_dir_all(dest.join(".git")).unwrap();
        std::fs::write(dest.join("concurrent.txt"), "keep concurrent\n").unwrap();
        release.send(()).unwrap();

        let (err, created) = run.await.unwrap().unwrap_err();
        assert!(created);
        assert_eq!(err.reason, Reason::DestinationNotEmpty, "{}", err.detail);
        assert!(
            err.detail.contains(&dest.display().to_string()),
            "publish refusal must report destination path {}, got: {}",
            dest.display(),
            err.detail
        );
        assert_eq!(
            std::fs::read_to_string(dest.join("concurrent.txt")).unwrap(),
            "keep concurrent\n"
        );
        assert!(!dest.join("README.md").exists());
        assert_eq!(count_staging_dirs(&root), 0);
    }

    // Subcase C: symlink to victim repo placed at destination before publish.
    {
        let dest = root.join("symlink-publish");
        let permit =
            clone::admit_clone_with_policy(&clone_input(&url, &dest), policy.clone()).unwrap();
        let (arrived, release) = hook(&dest, "before_publish");
        let (_cancel, rx) = tokio::sync::watch::channel(false);
        let run = tokio::spawn(clone::execute_ws_clone_with_cleanup(
            permit,
            CloneOptions::default(),
            rx,
            vec![root.clone()],
            data,
            named,
        ));
        arrived.recv_timeout(Duration::from_secs(10)).unwrap();
        symlink(&victim, &dest).unwrap();
        release.send(()).unwrap();

        let (err, _created) = run.await.unwrap().unwrap_err();
        assert_eq!(
            err.reason,
            Reason::DestinationOutsideAllowedRoots,
            "{}",
            err.detail
        );
        assert_eq!(
            std::fs::read_to_string(victim.join("keep.txt")).unwrap(),
            "victim data\n"
        );
        assert!(
            std::fs::symlink_metadata(&dest)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(count_staging_dirs(&root), 0);
    }
}

/// Reporting & redaction regression (R1 P2-1): long Git stderr never truncates the leftover
/// notice, and any secret-looking token embedded in a path is redacted.
#[test]
fn leftover_formatting_preserves_path_and_redacts_secrets() {
    let long_stderr = format!("fatal: {}", "x".repeat(1500));
    let raw_leftover = "Partial clone left on disk at /home/user/ghp_0123456789abcdefghij/.goat-clone-staging-123 (EACCES).";
    let combined = super::clone_cleanup::format_error_with_leftover(
        &long_stderr,
        raw_leftover,
        goat2_contracts::PROJECT_CLONE_ERROR_MAX_LENGTH,
    );
    assert!(
        combined.chars().count() <= goat2_contracts::PROJECT_CLONE_ERROR_MAX_LENGTH,
        "combined error must respect max length: {}",
        combined.chars().count()
    );
    assert!(
        !combined.contains("ghp_0123456789abcdefghij"),
        "secret token in path must be redacted: {combined}"
    );
    assert!(
        combined.contains("[REDACTED]/.goat-clone-staging-123"),
        "redacted leftover path must survive long stderr: {combined}"
    );
    let compact = super::clone_cleanup::clamp_leftover_notice_bytes(
        &format!(
            "Partial clone left on disk at /{}/경로/.goat-clone-staging-abc (EACCES).",
            "한글디렉터리/".repeat(25)
        ),
        220,
    );
    assert!(
        compact.len() <= 220,
        "compacted MCP leftover notice must fit byte cap: {} bytes",
        compact.len()
    );
    assert!(
        compact.contains("경로/.goat-clone-staging-abc"),
        "compacted MCP leftover notice must preserve multibyte path tail: {compact}"
    );
}

/// Security & permissions regression (R2-P1-1 / R2-P1-3 / R2-P2-2):
/// - Moving the staging directory away (leaving `staging_name` missing) must refuse to delete the
///   moved directory and report its path in `leftover_notice` instead of returning Ok.
/// - A read-only user parent directory (`0o555`) must NEVER be `fchmod`ed to `0o700` when final
///   staging unlink fails with `EACCES`.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn moved_staging_and_readonly_parent_preserve_files_and_parent_permissions() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = Scratch::new();
    let projects_root = tmp.0.join("projects");
    let data = tmp.0.join("data");
    std::fs::create_dir_all(&projects_root).unwrap();
    std::fs::create_dir_all(&data).unwrap();

    let source = init_real_bare_repo(&tmp.0, "src-r2");
    let url = format!("file://{}", source.display());
    let policy = ClonePathPolicy::new(
        None,
        vec![projects_root.clone()],
        data,
        projects_root.clone(),
        Vec::new(),
    );

    // A. Staging moved away (original staging name missing) -> refuses & reports moved path.
    {
        let dest = projects_root.join("moved-away");
        let permit =
            clone::admit_clone_with_policy(&clone_input(&url, &dest), policy.clone()).unwrap();
        let staged_res = clone::execute_admitted_clone_staged(permit, CloneOptions::default())
            .await
            .map_err(|(e, _, _)| e)
            .unwrap();
        let handle = staged_res.staged.unwrap();
        let staging_path = handle.staging_path_for_test();
        let renamed_to_dest = projects_root.join("moved-away");
        std::fs::rename(&staging_path, &renamed_to_dest).unwrap();
        std::fs::write(renamed_to_dest.join("user.txt"), "user data\n").unwrap();

        let err = handle.discard(&policy).unwrap_err();
        assert!(
            err.leftover_notice
                .as_deref()
                .is_some_and(|n| n.contains(&renamed_to_dest.display().to_string())),
            "moved staging must report leftover path, got: {err:?}"
        );
        assert_eq!(
            std::fs::read_to_string(renamed_to_dest.join("user.txt")).unwrap(),
            "user data\n"
        );
    }

    // B. Read-only user parent (`0o555`) must keep its exact mode (never `fchmod`ed to `0o700`).
    {
        let parent = projects_root.join("shared-parent");
        std::fs::create_dir_all(&parent).unwrap();
        let dest = parent.join("repo");
        let permit =
            clone::admit_clone_with_policy(&clone_input(&url, &dest), policy.clone()).unwrap();
        let staged_res = clone::execute_admitted_clone_staged(permit, CloneOptions::default())
            .await
            .map_err(|(e, _, _)| e)
            .unwrap();
        let handle = staged_res.staged.unwrap();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o555)).unwrap();

        let res = handle.discard(&policy);
        let mode_after = std::fs::metadata(&parent).unwrap().permissions().mode() & 0o777;
        // Restore write permission so Scratch Drop can clean up.
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755)).unwrap();

        assert_eq!(
            mode_after, 0o555,
            "cleanup must never chmod the user's parent directory"
        );
        // On non-root Linux/macOS, unlink fails with EACCES and reports leftover; root ignores 0555.
        if unsafe { libc::geteuid() } != 0 {
            let err = res.unwrap_err();
            assert!(err.leftover_notice.is_some(), "{err:?}");
        }
    }

    // C. Nested subdirectory moved outside staging while its descriptor is already open ->
    //    `remove_dir_contents_at` refuses immediately via descendant containment check and leaves
    //    files inside the moved subdirectory untouched (Terra P1-1 regression).
    {
        use crate::files::anchored::{identity_of, open_dir_at, open_root};
        use std::ffi::OsStr;

        let parent = projects_root.join("nested-parent");
        let staging_name = format!("{}nested-test", super::clone_cleanup::CLONE_STAGING_PREFIX);
        let staging = parent.join(&staging_name);
        let nested = staging.join("sub");
        let escaped = projects_root.join("escaped-sub");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("precious.txt"), "keep nested\n").unwrap();

        let parent_fd = open_root(&parent).unwrap();
        let staging_fd = open_dir_at(&parent_fd, OsStr::new(&staging_name)).unwrap();
        let staging_id = identity_of(&staging_fd).unwrap();
        let nested_fd = open_dir_at(&staging_fd, OsStr::new("sub")).unwrap();

        // Concurrent process moves the already-opened nested directory outside staging while
        // leaving the top-level staging directory untouched.
        std::fs::rename(&nested, &escaped).unwrap();
        std::fs::write(escaped.join("added.txt"), "unrelated user data\n").unwrap();

        let err = super::clone_unix_fd::remove_dir_contents_at(
            &nested_fd,
            1,
            (&parent_fd, OsStr::new(&staging_name), staging_id),
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("moved outside staging root"),
            "expected descendant-escape refusal, got: {err}"
        );
        assert_eq!(
            std::fs::read_to_string(escaped.join("precious.txt")).unwrap(),
            "keep nested\n"
        );
        assert_eq!(
            std::fs::read_to_string(escaped.join("added.txt")).unwrap(),
            "unrelated user data\n"
        );
    }
}
