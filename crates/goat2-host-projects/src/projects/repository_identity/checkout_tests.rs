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
    assert!(matches!(
        workspace(repo).unwrap(),
        Workspace::GitOrPlain { .. }
    ));
    std::fs::remove_file(&marker).unwrap();
    std::fs::write(&marker, "../other/.jj/repo").unwrap();
    assert!(matches!(workspace(repo).unwrap(), Workspace::Jujutsu(_)));
}

#[tokio::test]
async fn bare_repository_resolves_checkout_and_identity_under_explicit_hardening() {
    let tmp = tempfile::tempdir().unwrap();
    let bare = tmp.path().join("goat--daba010135ed.git");
    std::fs::create_dir(&bare).unwrap();
    git(&bare, &["init", "--bare", "-q"]);
    git(
        &bare,
        &[
            "--git-dir=.",
            "remote",
            "add",
            "origin",
            "https://github.com/goat-si/goat.git",
        ],
    );
    let client = Git::default();
    let checkout = resolve_main_checkout(&client, &bare)
        .await
        .unwrap()
        .expect("bare dir exists");
    let expected_root =
        goat2_engine_api::verbatim::plain_path(&std::fs::canonicalize(&bare).unwrap())
            .to_str()
            .unwrap()
            .to_owned();
    assert_eq!(checkout.main_root.as_deref(), Some(expected_root.as_str()));
    let id = resolve_repository_identity(&client, &bare)
        .await
        .unwrap()
        .expect("bare identity");
    assert_eq!(id.canonical_key.as_str(), "github.com/goat-si/goat");
    assert_eq!(id.grouping_key(), "github.com/goat-si/goat");

    // Managed bare repo whose origin is a local fixture falls back to goat2.managedCanonicalUrl.
    let managed = tmp.path().join("managed--0123456789ab.git");
    std::fs::create_dir(&managed).unwrap();
    git(&managed, &["init", "--bare", "-q"]);
    git(
        &managed,
        &["--git-dir=.", "remote", "add", "origin", "../local-fixture"],
    );
    git(
        &managed,
        &[
            "--git-dir=.",
            "config",
            "goat2.managedCanonicalUrl",
            "https://x-access-token:SEKRET@github.com/Goat-SI/Goat.git",
        ],
    );
    let managed_id = resolve_repository_identity(&client, &managed)
        .await
        .unwrap()
        .expect("managed canonical url identity");
    assert_eq!(managed_id.canonical_key.as_str(), "github.com/goat-si/goat");
    let wire = serde_json::to_string(&managed_id).unwrap();
    assert!(!wire.contains("SEKRET") && !wire.contains("x-access-token"));

    // A normal non-bare repo with goat2.managedCanonicalUrl (e.g. from local or global config)
    // and no network remote MUST NOT inherit an identity from managedCanonicalUrl.
    let non_bare_no_remote = tmp.path().join("plain-repo");
    std::fs::create_dir(&non_bare_no_remote).unwrap();
    git(&non_bare_no_remote, &["init", "-q"]);
    git(
        &non_bare_no_remote,
        &[
            "config",
            "goat2.managedCanonicalUrl",
            "https://github.com/goat-si/goat.git",
        ],
    );
    assert!(
        resolve_repository_identity(&client, &non_bare_no_remote)
            .await
            .unwrap()
            .is_none()
    );

    // A normal repo's .git directory is NOT a bare repo and yields no bare identity/checkout.
    let normal = tmp.path().join("normal");
    std::fs::create_dir(&normal).unwrap();
    git(&normal, &["init", "-q"]);
    git(
        &normal,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/goat-si/goat.git",
        ],
    );
    let dot_git = normal.join(".git");
    assert_eq!(
        resolve_main_checkout(&client, &dot_git)
            .await
            .unwrap()
            .unwrap()
            .main_root,
        None
    );
    assert!(
        resolve_repository_identity(&client, &dot_git)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn root_commit_sha_resolves_non_shallow_and_bare_repos_and_skips_shallow_or_unborn() {
    let tmp = tempfile::tempdir().unwrap();
    let client = Git::default();

    // Unborn repository (no commits yet) -> None.
    let unborn = tmp.path().join("unborn");
    std::fs::create_dir(&unborn).unwrap();
    git(&unborn, &["init", "-q"]);
    assert_eq!(
        resolve_root_commit_sha(&client, &unborn).await.unwrap(),
        None
    );

    // Normal repository with 2 commits + merged unrelated orphan branch: `--first-parent` keeps primary root.
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["config", "user.email", "test@example.com"]);
    git(&repo, &["config", "user.name", "Test"]);
    std::fs::write(repo.join("a.txt"), "root").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "root"]);
    let expected_root = String::from_utf8(
        goat2_host_testkit::git()
            .args(["rev-parse", "HEAD"])
            .current_dir(&repo)
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_owned();
    std::fs::write(repo.join("b.txt"), "second").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "second"]);

    // Merge an unrelated orphan history; primary first-parent root must stay unchanged.
    git(&repo, &["checkout", "-q", "--orphan", "other-root"]);
    git(&repo, &["rm", "-rf", "-q", "."]);
    std::fs::write(repo.join("orphan.txt"), "other").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "other-root"]);
    git(&repo, &["checkout", "-q", "main"]);
    git(
        &repo,
        &[
            "merge",
            "-q",
            "--allow-unrelated-histories",
            "-m",
            "merge-other",
            "other-root",
        ],
    );

    assert_eq!(
        resolve_root_commit_sha(&client, &repo)
            .await
            .unwrap()
            .as_deref(),
        Some(expected_root.as_str())
    );

    // Bare clone resolves the same root commit SHA under `safe.bareRepository=explicit`.
    let bare = tmp.path().join("repo.git");
    git(
        tmp.path(),
        &[
            "clone",
            "-q",
            "--bare",
            repo.to_str().unwrap(),
            bare.to_str().unwrap(),
        ],
    );
    assert_eq!(
        resolve_root_commit_sha(&client, &bare)
            .await
            .unwrap()
            .as_deref(),
        Some(expected_root.as_str())
    );

    // Shallow clone (`--depth=1` via file:// URL) MUST return None so grafted commits never act as root identity.
    let shallow = tmp.path().join("shallow");
    let file_url = format!("file://{}", repo.display());
    git(
        tmp.path(),
        &[
            "clone",
            "-q",
            "--depth=1",
            &file_url,
            shallow.to_str().unwrap(),
        ],
    );
    assert_eq!(
        resolve_root_commit_sha(&client, &shallow).await.unwrap(),
        None
    );
}
