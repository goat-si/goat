//! A pull request action whose base remote is on a forge GOAT cannot create pull requests on yet
//! (GitLab, Azure DevOps, Bitbucket, Forgejo/Gitea, ...) must stop before it commits or pushes:
//! the host's default PR driver is the GitHub CLI, so the create step could only fail afterwards.

use super::*;
use goat2_contracts::GitStackedAction;

use crate::forge::git_actions::{StackedActionInput, run_stacked_action};

#[cfg(unix)]
fn git(dir: &Path, args: &[&str]) -> String {
    let out = goat2_host_testkit::git()
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?} failed: {out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

#[cfg(unix)]
struct Repo {
    _dir: tempfile::TempDir,
    work: PathBuf,
    bare: PathBuf,
    log: PathBuf,
    forge: Arc<ForgeHost>,
}

/// A work tree on `feat/x` with an uncommitted change, whose origin fetch URL names `origin_url` and
/// whose pushes land in a local bare repository; the host runs a fake `gh` that logs every call and
/// reports a signed-in account.
#[cfg(unix)]
fn repo(origin_url: &str) -> Repo {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let bare = dir.path().join("bare.git");
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    git(
        dir.path(),
        &["init", "-q", "--bare", bare.to_str().unwrap()],
    );
    git(&work, &["init", "-q", "-b", "main"]);
    git(&work, &["config", "user.name", "Test"]);
    git(&work, &["config", "user.email", "test@example.invalid"]);
    std::fs::write(work.join("a.txt"), "a\n").unwrap();
    git(&work, &["add", "a.txt"]);
    git(&work, &["commit", "-q", "-m", "init"]);
    git(&work, &["remote", "add", "origin", origin_url]);
    git(
        &work,
        &["config", "remote.origin.pushurl", bare.to_str().unwrap()],
    );
    git(&work, &["push", "-q", "-u", "origin", "main"]);
    git(
        &work,
        &["checkout", "-q", "-b", "feat/x", "--track", "origin/main"],
    );
    std::fs::write(work.join("b.txt"), "b\n").unwrap();
    let log = dir.path().join("gh.log");
    let gh = dir.path().join("gh");
    std::fs::write(
        &gh,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\n[ \"$1 $2\" = 'auth status' ] && exit 0\nexit 1\n",
            log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let forge = ForgeHost::open(
        dir.path().join("data"),
        Some(ForgeHostConfig {
            gh_program: Some(gh),
            ..Default::default()
        }),
        None,
    );
    Repo {
        _dir: dir,
        work,
        bare,
        log,
        forge,
    }
}

#[cfg(unix)]
fn commit_push_pr(work: &Path) -> StackedActionInput {
    StackedActionInput {
        cwd: work.to_path_buf(),
        action: GitStackedAction::CommitPushPr,
        commit_message: Some("Add b".into()),
        feature_branch: false,
        branch_name: None,
        file_paths: None,
        pr_title: Some("Add b".into()),
        pr_body: Some("Body".into()),
        pr_base_branch: None,
        pr_template_path: None,
        pr_target_parent: false,
        validated_fork_target: None,
        pr_draft: false,
    }
}

#[cfg(unix)]
#[tokio::test]
async fn pr_action_on_a_non_github_base_stops_before_commit_or_push() {
    for (origin, forge_name) in [
        ("https://gitlab.com/group/sub/repo.git", "GitLab"),
        ("git@gitlab.com:group/repo.git", "GitLab"),
        ("https://dev.azure.com/org/proj/_git/repo", "Azure DevOps"),
        ("git@bitbucket.org:org/repo.git", "Bitbucket"),
        ("https://codeberg.org/org/repo.git", "Forgejo"),
    ] {
        let repo = repo(origin);
        let head_before = git(&repo.work, &["rev-parse", "HEAD"]);
        let failure = run_stacked_action(
            &Git::default(),
            repo.forge.pr_driver.as_ref(),
            commit_push_pr(&repo.work),
        )
        .await
        .expect_err("a PR action on a non-GitHub base must fail");
        let message = failure.error.to_string();
        assert!(
            !failure.mutated,
            "{origin}: the refusal must come before any mutation"
        );
        assert!(
            message.contains(forge_name),
            "{origin}: the refusal must name {forge_name}: {message}"
        );
        assert_eq!(
            git(&repo.work, &["rev-parse", "HEAD"]),
            head_before,
            "{origin}: nothing may be committed"
        );
        assert_eq!(
            git(&repo.work, &["status", "--porcelain"]),
            "?? b.txt",
            "{origin}: the change stays uncommitted"
        );
        assert_eq!(
            git(&repo.bare, &["branch", "--list", "feat/x"]),
            "",
            "{origin}: nothing may be pushed"
        );
        let calls = std::fs::read_to_string(&repo.log).unwrap_or_default();
        assert!(
            !calls.contains("pr "),
            "{origin}: gh must not be asked about pull requests: {calls}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn pr_action_on_a_github_or_unrecognized_base_still_reaches_gh() {
    for origin in [
        "https://github.com/org/repo.git",
        "https://git.example.com/org/repo.git",
    ] {
        let repo = repo(origin);
        let _ = run_stacked_action(
            &Git::default(),
            repo.forge.pr_driver.as_ref(),
            commit_push_pr(&repo.work),
        )
        .await;
        let calls = std::fs::read_to_string(&repo.log).unwrap_or_default();
        assert!(
            calls.lines().any(|l| l == "auth status"),
            "{origin}: the GitHub CLI preflight must still run: {calls}"
        );
    }
}
