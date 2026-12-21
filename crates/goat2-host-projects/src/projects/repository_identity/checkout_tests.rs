use super::*;
use std::path::Path;

fn git(cwd: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .current_dir(cwd)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

#[tokio::test]
async fn checkout_placement_for_worktrees() {
    let tmp = tempfile::tempdir().unwrap();
    let main = tmp.path().join("main");
    std::fs::create_dir(&main).unwrap();
    git(&main, &["init", "-q"]);
    git(&main, &["commit", "-q", "--allow-empty", "-m", "initial"]);
    let linked = tmp.path().join("linked");
    git(
        &main,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "linked",
            linked.to_str().unwrap(),
        ],
    );
    let second = tmp.path().join("second");
    git(
        &linked,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "second",
            second.to_str().unwrap(),
        ],
    );
    let git_client = Git::default();
    // Plain on Windows (R-FP-8a canonicalize-verbatim-path): no `\\?\` prefix reaches the client.
    let plain = |path: &Path| {
        goat2_engine_api::verbatim::plain_path(&std::fs::canonicalize(path).unwrap())
            .to_str()
            .unwrap()
            .to_owned()
    };
    let root = plain(&main);
    assert!(!root.starts_with(r"\\?\"), "{root}");
    for path in [&main, &linked, &second] {
        assert_eq!(
            resolve_main_checkout(&git_client, path)
                .await
                .unwrap()
                .unwrap()
                .main_root
                .as_deref(),
            Some(root.as_str())
        );
    }
    assert_eq!(
        resolve_main_checkout(&git_client, tmp.path())
            .await
            .unwrap()
            .unwrap()
            .main_root,
        None
    );
    assert_eq!(
        resolve_main_checkout(&git_client, &tmp.path().join("missing"))
            .await
            .unwrap(),
        None
    );
    let bare = tmp.path().join("bare.git");
    git(
        tmp.path(),
        &[
            "clone",
            "-q",
            "--bare",
            main.to_str().unwrap(),
            bare.to_str().unwrap(),
        ],
    );
    let bare_worktree = tmp.path().join("bare-worktree");
    git(
        &bare,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "bare-linked",
            bare_worktree.to_str().unwrap(),
        ],
    );
    assert_eq!(
        resolve_main_checkout(&git_client, &bare_worktree)
            .await
            .unwrap()
            .unwrap()
            .main_root
            .as_deref(),
        Some(plain(&bare_worktree).as_str())
    );
    // An unauthorized bare repo root stays fail-closed (no implicit GIT_DIR).
    assert_eq!(
        resolve_main_checkout(&git_client, &bare)
            .await
            .unwrap()
            .unwrap()
            .main_root,
        None
    );
    assert_eq!(
        resolve_repository_identity_probed(&git_client, &bare)
            .await
            .unwrap(),
        None
    );
    // An explicitly authorized bare repo root resolves both its checkout root and remote identity.
    git(
        &bare,
        &[
            "remote",
            "set-url",
            "origin",
            "https://github.com/goat-si/goat.git",
        ],
    );
    let bare_git = git_client.for_bare_repo(&bare);
    assert_eq!(
        resolve_main_checkout(&bare_git, &bare)
            .await
            .unwrap()
            .unwrap()
            .main_root
            .as_deref(),
        Some(plain(&bare).as_str())
    );
    let bare_identity = resolve_repository_identity_probed(&bare_git, &bare)
        .await
        .unwrap()
        .expect("authorized bare repo resolves identity");
    assert_eq!(bare_identity.grouping_key(), "github.com/goat-si/goat");
}

#[cfg(unix)]
#[tokio::test]
async fn checkout_placement_canonicalizes_symlinked_parent() {
    let tmp = tempfile::tempdir().unwrap();
    let real = tmp.path().join("real");
    std::fs::create_dir(&real).unwrap();
    let alias = tmp.path().join("alias");
    std::os::unix::fs::symlink(&real, &alias).unwrap();
    let repo = alias.join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "initial"]);
    let bare = alias.join("bare.git");
    git(
        &alias,
        &[
            "clone",
            "-q",
            "--bare",
            repo.to_str().unwrap(),
            bare.to_str().unwrap(),
        ],
    );
    let linked = alias.join("linked");
    git(
        &bare,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "linked",
            linked.to_str().unwrap(),
        ],
    );
    for path in [&repo, &linked] {
        assert_eq!(
            resolve_main_checkout(&Git::default(), path)
                .await
                .unwrap()
                .unwrap()
                .main_root
                .as_deref(),
            std::fs::canonicalize(path).unwrap().to_str()
        );
    }
}

#[tokio::test]
async fn lane_d_pure_jj_stops_at_nearest_real_marker() {
    let tmp = tempfile::tempdir().unwrap();
    let outer = tmp.path();
    git(outer, &["init", "-q"]);
    git(
        outer,
        &["remote", "add", "origin", "https://example.org/parent/repo"],
    );
    let repo = outer.join("nested");
    let child = repo.join("src");
    std::fs::create_dir_all(&child).unwrap();
    std::fs::create_dir_all(repo.join(".jj/repo")).unwrap();
    let client = Git::default();
    let root = resolve_main_checkout(&client, &child)
        .await
        .unwrap()
        .unwrap()
        .main_root
        .unwrap();
    assert_eq!(
        std::fs::canonicalize(root).unwrap(),
        std::fs::canonicalize(&repo).unwrap()
    );
    assert!(
        resolve_repository_identity(&client, &child)
            .await
            .unwrap()
            .is_none()
    );
    assert!(!repo.join(".git").exists());
    git(&repo, &["init", "-q"]);
    git(
        &repo,
        &[
            "remote",
            "add",
            "origin",
            "https://example.org/team/project",
        ],
    );
    assert!(
        resolve_repository_identity(&client, &child)
            .await
            .unwrap()
            .is_some()
    );
}

#[cfg(unix)]
#[test]
fn jj_workspace_pointer_is_not_followed_and_symlinks_are_ignored() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path();
    std::fs::create_dir(repo.join(".jj")).unwrap();
    let marker = repo.join(".jj/repo");
    std::os::unix::fs::symlink(repo, &marker).unwrap();
    assert!(matches!(workspace(repo).unwrap(), Workspace::GitOrPlain));
    std::fs::remove_file(&marker).unwrap();
    std::fs::write(&marker, "../other/.jj/repo").unwrap();
    assert!(matches!(workspace(repo).unwrap(), Workspace::Jujutsu(_)));
}
