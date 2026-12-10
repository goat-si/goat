use super::*;
use goat2_contracts::GitApplyPatchAction;
use std::path::Path;

fn git(cwd: &Path, args: &[&str]) -> String {
    let out = goat2_host_testkit::git()
        .current_dir(cwd)
        .args(args)
        .env("GIT_AUTHOR_NAME", "GOAT Test")
        .env("GIT_AUTHOR_EMAIL", "test@goat.local")
        .env("GIT_COMMITTER_NAME", "GOAT Test")
        .env("GIT_COMMITTER_EMAIL", "test@goat.local")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn lines(changed: &[(usize, &str)]) -> String {
    (1..=20)
        .map(|n| {
            changed
                .iter()
                .find(|(at, _)| *at == n)
                .map(|(_, text)| (*text).to_owned())
                .unwrap_or_else(|| format!("line{n}"))
        })
        .map(|line| format!("{line}\n"))
        .collect()
}

/// A repository whose notes.txt has two separate unstaged hunks (lines 2 and 18).
fn repo() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir(&work).unwrap();
    git(&work, &["init", "--initial-branch=main"]);
    git(&work, &["config", "core.autocrlf", "false"]);
    std::fs::write(work.join("notes.txt"), lines(&[])).unwrap();
    git(&work, &["add", "notes.txt"]);
    git(&work, &["commit", "-m", "initial"]);
    std::fs::write(
        work.join("notes.txt"),
        lines(&[(2, "LINE2"), (18, "LINE18")]),
    )
    .unwrap();
    (dir, work)
}

/// The first hunk alone, as the Changes panel builds it.
const FIRST_HUNK: &str = "diff --git a/notes.txt b/notes.txt\n--- a/notes.txt\n+++ b/notes.txt\n@@ -1,5 +1,5 @@\n line1\n-line2\n+LINE2\n line3\n line4\n line5\n";

#[tokio::test]
async fn staging_one_hunk_leaves_the_other_unstaged_and_unstage_restores() {
    let (_dir, work) = repo();
    let result = apply_patch(
        &Git::default(),
        &work,
        FIRST_HUNK,
        GitApplyPatchAction::Stage,
    )
    .await
    .expect("stage");
    assert_eq!(result.files, vec!["notes.txt".to_owned()]);
    let staged = git(&work, &["diff", "--cached"]);
    assert!(
        staged.contains("+LINE2") && !staged.contains("+LINE18"),
        "{staged}"
    );
    let unstaged = git(&work, &["diff"]);
    assert!(
        unstaged.contains("+LINE18") && !unstaged.contains("+LINE2"),
        "{unstaged}"
    );

    apply_patch(
        &Git::default(),
        &work,
        FIRST_HUNK,
        GitApplyPatchAction::Unstage,
    )
    .await
    .expect("unstage");
    assert_eq!(git(&work, &["diff", "--cached"]), "");
    assert_eq!(
        std::fs::read_to_string(work.join("notes.txt")).unwrap(),
        lines(&[(2, "LINE2"), (18, "LINE18")]),
        "staging never touches the working tree"
    );
}

#[tokio::test]
async fn revert_drops_one_hunk_and_reapply_brings_it_back_byte_identical() {
    let (_dir, work) = repo();
    let before = std::fs::read(work.join("notes.txt")).unwrap();
    apply_patch(
        &Git::default(),
        &work,
        FIRST_HUNK,
        GitApplyPatchAction::Revert,
    )
    .await
    .expect("revert");
    assert_eq!(
        std::fs::read_to_string(work.join("notes.txt")).unwrap(),
        lines(&[(18, "LINE18")])
    );
    apply_patch(
        &Git::default(),
        &work,
        FIRST_HUNK,
        GitApplyPatchAction::Reapply,
    )
    .await
    .expect("reapply");
    assert_eq!(std::fs::read(work.join("notes.txt")).unwrap(), before);
}

#[tokio::test]
async fn a_stale_patch_changes_nothing() {
    let (_dir, work) = repo();
    apply_patch(
        &Git::default(),
        &work,
        FIRST_HUNK,
        GitApplyPatchAction::Revert,
    )
    .await
    .expect("revert");
    let after_revert = std::fs::read(work.join("notes.txt")).unwrap();
    let err = apply_patch(
        &Git::default(),
        &work,
        FIRST_HUNK,
        GitApplyPatchAction::Revert,
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ApplyPatchError::DoesNotApply(_)), "{err:?}");
    if let ApplyPatchError::DoesNotApply(message) = &err {
        assert!(!message.contains(&*work.to_string_lossy()), "{message}");
    }
    assert_eq!(std::fs::read(work.join("notes.txt")).unwrap(), after_revert);
    assert_eq!(git(&work, &["diff", "--cached"]), "");
}

#[tokio::test]
async fn unsafe_or_binary_patches_are_refused_before_git_runs() {
    let (_dir, work) = repo();
    let before = std::fs::read(work.join("notes.txt")).unwrap();
    for patch in [
        "",
        "diff --git a/../escape.txt b/../escape.txt\n--- a/../escape.txt\n+++ b/../escape.txt\n@@ -1 +1 @@\n-a\n+b\n",
        "--- a//etc/passwd\n+++ b//etc/passwd\n@@ -1 +1 @@\n-a\n+b\n",
        "--- /etc/passwd\n+++ /etc/passwd\n@@ -1 +1 @@\n-a\n+b\n",
        "diff --git a/.git/config b/.git/config\n--- a/.git/config\n+++ b/.git/config\n@@ -1 +1 @@\n-a\n+b\n",
        "diff --git a/img.png b/img.png\nGIT binary patch\nliteral 1\nIcmZ?l000310RR91\n",
        "diff --git a/img.png b/img.png\nBinary files a/img.png and b/img.png differ\n",
        "diff --git a/x b/x\nrename from x\nrename to ../y\n--- a/x\n+++ b/x\n",
        "no headers at all\n",
    ] {
        let err = apply_patch(&Git::default(), &work, patch, GitApplyPatchAction::Revert)
            .await
            .unwrap_err();
        assert!(
            matches!(err, ApplyPatchError::InvalidRequest(_)),
            "{patch:?}: {err:?}"
        );
    }
    assert_eq!(std::fs::read(work.join("notes.txt")).unwrap(), before);
}

#[tokio::test]
async fn a_folder_outside_git_is_not_a_repository() {
    let dir = tempfile::tempdir().unwrap();
    let err = apply_patch(
        &Git::default(),
        dir.path(),
        FIRST_HUNK,
        GitApplyPatchAction::Stage,
    )
    .await
    .unwrap_err();
    assert_eq!(err, ApplyPatchError::NotRepository);
}

/// A one-line text edit to `path`, with optional extended header lines before `---`.
fn edit_patch(path: &str, extended: &str) -> String {
    format!(
        "diff --git a/{path} b/{path}\n{extended}--- a/{path}\n+++ b/{path}\n@@ -1 +1 @@\n-a\n+b\n"
    )
}

/// Refused patches are refused before git runs: in a folder that is not a repository, a patch that
/// reached git would report `NotRepository` instead.
async fn assert_refused_before_git(patch: &str) {
    let dir = tempfile::tempdir().unwrap();
    let err = apply_patch(
        &Git::default(),
        dir.path(),
        patch,
        GitApplyPatchAction::Stage,
    )
    .await
    .unwrap_err();
    assert!(
        matches!(err, ApplyPatchError::InvalidRequest(_)),
        "{patch:?}: {err:?}"
    );
    assert!(
        matches!(patch_paths(patch), Err(ApplyPatchError::InvalidRequest(_))),
        "{patch:?}"
    );
}

#[tokio::test]
async fn symlink_and_gitlink_modes_are_refused_before_git_runs() {
    for extended in [
        "new file mode 120000\n",
        "new file mode 160000\n",
        "deleted file mode 120000\n",
        "deleted file mode 160000\n",
        "old mode 100644\nnew mode 120000\n",
        "old mode 120000\nnew mode 100644\n",
        "old mode 100644\nnew mode 160000\n",
        "old mode 160000\nnew mode 100644\n",
        "index 1111111..2222222 120000\n",
        "index 1111111..2222222 160000\n",
    ] {
        assert_refused_before_git(&edit_patch("link", extended)).await;
    }
}

#[tokio::test]
async fn nested_and_disguised_git_folders_are_refused_before_git_runs() {
    for path in [
        "sub/.git/config",
        "sub/.GIT/hooks/pre-commit",
        ".Git/config",
        ".git./config",
        ".git. ./config",
        "sub/.git /config",
        "sub/.git",
        "git~1/config",
        "sub/GIT~1/hooks/post-checkout",
        "GIT~2/config",
        "notes.txt:stream",
        "sub/notes.txt::$DATA",
        "sub/a:b/notes.txt",
    ] {
        assert_refused_before_git(&edit_patch(path, "")).await;
    }
    for header in ["rename to sub/.git/config\n", "copy to sub/GIT~1/config\n"] {
        assert_refused_before_git(&edit_patch("notes.txt", header)).await;
    }
}

#[test]
fn ordinary_modes_and_look_alike_names_still_pass() {
    for (path, extended) in [
        ("notes.txt", "old mode 100644\nnew mode 100755\n"),
        ("run.sh", "new file mode 100755\n"),
        ("notes.txt", "index 1111111..2222222 100644\n"),
        (".gitignore", ""),
        ("sub/.github/workflows/ci.yml", ""),
        ("docs/git~1.md", ""),
        ("sub/.gitmodules.bak", ""),
        ("sub/my.git/readme", ""),
        ("sub/gé~1/readme", ""),
    ] {
        assert_eq!(
            patch_paths(&edit_patch(path, extended)).unwrap(),
            vec![path.to_owned()],
            "{path} {extended:?}"
        );
    }
}

#[test]
fn patch_paths_lists_new_side_then_deleted_old_side() {
    let patch = "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-a\n+b\ndiff --git a/gone.txt b/gone.txt\n--- a/gone.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-x\n";
    assert_eq!(
        patch_paths(patch).unwrap(),
        vec!["a.txt".to_owned(), "gone.txt".to_owned()]
    );
}
