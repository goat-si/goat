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

#[tokio::test]
async fn three_tier_section_and_hunk_actions_stage_unstage_and_revert_precisely() {
    let (_dir, work) = repo();
    // Create 3 distinct hunks in notes.txt (lines 2, 10, 18).
    std::fs::write(
        work.join("notes.txt"),
        lines(&[(2, "HUNK_A"), (10, "HUNK_B"), (18, "HUNK_C")]),
    )
    .unwrap();
    let full_diff = git(&work, &["diff", "--", "notes.txt"]);
    let parsed = parse_file_diff(&full_diff).expect("parse 3-hunk diff");
    assert_eq!(parsed.hunks.len(), 3);

    // Tier 2 (Section): stage hunks 0 and 2, leaving hunk 1 unstaged.
    apply_section_action(
        &Git::default(),
        &work,
        &full_diff,
        &[0, 2],
        GitApplyPatchAction::Stage,
    )
    .await
    .expect("stage section [0, 2]");
    let staged = git(&work, &["diff", "--cached"]);
    assert!(
        staged.contains("+HUNK_A") && staged.contains("+HUNK_C") && !staged.contains("+HUNK_B"),
        "{staged}"
    );

    // Tier 3 (Hunk): unstage only hunk 2; hunk 0 stays staged.
    let staged_diff = git(&work, &["diff", "--cached", "--", "notes.txt"]);
    apply_hunk_action(
        &Git::default(),
        &work,
        &staged_diff,
        1,
        GitApplyPatchAction::Unstage,
    )
    .await
    .expect("unstage second staged hunk");
    let staged_after = git(&work, &["diff", "--cached"]);
    assert!(
        staged_after.contains("+HUNK_A") && !staged_after.contains("+HUNK_C"),
        "{staged_after}"
    );

    // Tier 3 (Hunk): revert hunk 1 (HUNK_B) in working tree.
    let unstaged_diff = git(&work, &["diff", "--", "notes.txt"]);
    apply_hunk_action(
        &Git::default(),
        &work,
        &unstaged_diff,
        0,
        GitApplyPatchAction::Revert,
    )
    .await
    .expect("revert first unstaged hunk");
    let wt = std::fs::read_to_string(work.join("notes.txt")).unwrap();
    assert!(wt.contains("HUNK_A") && !wt.contains("HUNK_B") && wt.contains("HUNK_C"));
}

#[test]
fn section_slicing_preserves_no_newline_marker_and_rejects_partial_new_or_deleted_file() {
    let no_eof = "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1,2 +1,2 @@\n line1\n-end\n\\ No newline at end of file\n+END\n\\ No newline at end of file\n";
    let parsed = parse_file_diff(no_eof).expect("parse no-newline hunk");
    let rebuilt = build_hunk_patch(&parsed, 0, GitApplyPatchAction::Stage).expect("rebuild hunk");
    assert!(rebuilt.contains("\\ No newline at end of file"));

    let new_file_two_hunks = "diff --git a/new.txt b/new.txt\nnew file mode 100644\n--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1,1 @@\n+a\n@@ -0,0 +2,1 @@\n+b\n";
    let parsed_new = parse_file_diff(new_file_two_hunks).expect("parse new file");
    assert!(matches!(
        build_hunk_patch(&parsed_new, 0, GitApplyPatchAction::Stage),
        Err(ApplyPatchError::InvalidRequest(_))
    ));
    assert!(build_section_patch(&parsed_new, &[0, 1], GitApplyPatchAction::Stage).is_ok());

    // Partial slicing on renamed files must also be refused.
    let renamed_two_hunks = "diff --git a/old.txt b/new.txt\nsimilarity index 80%\nrename from old.txt\nrename to new.txt\n--- a/old.txt\n+++ b/new.txt\n@@ -1,2 +1,2 @@\n-a\n+A\n ctx\n@@ -10,2 +10,2 @@\n-b\n+B\n ctx\n";
    let parsed_ren = parse_file_diff(renamed_two_hunks).expect("parse renamed file");
    assert!(parsed_ren.is_rename_or_copy);
    assert!(matches!(
        build_hunk_patch(&parsed_ren, 0, GitApplyPatchAction::Unstage),
        Err(ApplyPatchError::InvalidRequest(_))
    ));
    assert!(build_section_patch(&parsed_ren, &[0, 1], GitApplyPatchAction::Unstage).is_ok());
}

#[tokio::test]
async fn tier1_file_actions_stage_unstage_revert_and_preserve_unborn_and_untracked() {
    let (_dir, work) = repo();
    std::fs::write(work.join("other.txt"), "keep staged\n").unwrap();
    git(&work, &["add", "other.txt"]);
    std::fs::write(work.join("untracked.txt"), "do not delete\n").unwrap();

    // File-tier Revert must refuse untracked files without deleting them.
    let err = apply_file_action(
        &Git::default(),
        &work,
        "untracked.txt",
        GitApplyPatchAction::Revert,
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ApplyPatchError::DoesNotApply(_)), "{err:?}");
    assert!(work.join("untracked.txt").is_file());

    // File-tier Stage stages whole file without dropping other.txt.
    apply_file_action(
        &Git::default(),
        &work,
        "notes.txt",
        GitApplyPatchAction::Stage,
    )
    .await
    .expect("stage file");
    let staged_files = git(&work, &["diff", "--cached", "--name-only"]);
    assert!(staged_files.contains("notes.txt") && staged_files.contains("other.txt"));

    // File-tier Unstage removes only notes.txt from index, preserving other.txt.
    apply_file_action(
        &Git::default(),
        &work,
        "notes.txt",
        GitApplyPatchAction::Unstage,
    )
    .await
    .expect("unstage file");
    let staged_files_after = git(&work, &["diff", "--cached", "--name-only"]);
    assert!(!staged_files_after.contains("notes.txt") && staged_files_after.contains("other.txt"));

    // File-tier Revert restores tracked notes.txt cleanly.
    apply_file_action(
        &Git::default(),
        &work,
        "notes.txt",
        GitApplyPatchAction::Revert,
    )
    .await
    .expect("revert tracked file");
    assert_eq!(git(&work, &["diff", "--", "notes.txt"]), "");

    // Unborn-HEAD File-tier Stage & Unstage (uses git rm --cached).
    let unborn_dir = tempfile::tempdir().unwrap();
    git(unborn_dir.path(), &["init", "--initial-branch=main"]);
    std::fs::write(unborn_dir.path().join("first.txt"), "hello\n").unwrap();
    apply_file_action(
        &Git::default(),
        unborn_dir.path(),
        "first.txt",
        GitApplyPatchAction::Stage,
    )
    .await
    .expect("stage on unborn HEAD");
    assert_eq!(
        git(unborn_dir.path(), &["diff", "--cached", "--name-only"]).trim(),
        "first.txt"
    );
    apply_file_action(
        &Git::default(),
        unborn_dir.path(),
        "first.txt",
        GitApplyPatchAction::Unstage,
    )
    .await
    .expect("unstage on unborn HEAD");
    assert_eq!(
        git(unborn_dir.path(), &["diff", "--cached", "--name-only"]).trim(),
        ""
    );
}

#[cfg(unix)]
#[tokio::test]
async fn apply_file_stage_locked_file_preserves_prestaged_index_and_returns_locked_error() {
    use std::os::unix::fs::PermissionsExt;

    let (dir, work) = repo();
    std::fs::write(work.join("kept.txt"), "staged hunk\n").unwrap();
    git(&work, &["add", "kept.txt"]);
    let index_tree = git(&work, &["write-tree"]).trim().to_owned();

    let real_git = String::from_utf8(
        std::process::Command::new("which")
            .arg("git")
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let real_git = real_git.trim();
    let wrapper = dir.path().join("fake-git-ebusy.sh");
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nfor arg in \"$@\"; do\n  if [ \"$arg\" = \"add\" ]; then\n    echo 'error: open(\"notes.txt\"): EBUSY (Resource busy)' >&2\n    exit 128\n  fi\ndone\nexec '{real_git}' \"$@\"\n"
        ),
    )
    .unwrap();
    let mut perms = std::fs::metadata(&wrapper).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&wrapper, perms).unwrap();

    let err = apply_file_action(
        &Git::new(&wrapper),
        &work,
        "notes.txt",
        GitApplyPatchAction::Stage,
    )
    .await
    .unwrap_err();
    assert!(
        matches!(
            err,
            ApplyPatchError::Git(GitActionError::LockedFile(ref locked))
                if locked.locked_path.as_deref() == Some("notes.txt")
                    && locked.preserved_index_tree.as_deref() == Some(index_tree.as_str())
        ),
        "expected LockedFile error, got {err:?}"
    );
    assert_eq!(git(&work, &["write-tree"]).trim(), index_tree);
    assert_eq!(git(&work, &["show", ":kept.txt"]), "staged hunk\n");
}

#[tokio::test]
async fn hunk_slicing_recomputes_line_starts_on_repeated_blocks_and_preserves_crlf_and_mode() {
    let (_dir, work) = repo();

    // 1. Repeated blocks where Hunk 0 adds 8 lines before Hunk 1 edits block 10.
    //    Staging or reverting Hunk 1 alone must target block 10, never drifting onto block 12/8.
    let mut blocks = String::new();
    for i in 1..=15 {
        blocks.push_str(&format!("start\nbody\nitem\nend_{i:02}\n"));
    }
    std::fs::write(work.join("repeat.txt"), &blocks).unwrap();
    git(&work, &["add", "repeat.txt"]);
    git(&work, &["commit", "-qm", "add repeat"]);

    let mut edited = String::new();
    for i in 1..=15 {
        if i == 1 {
            edited.push_str("start\nbody\nitem\n+a\n+b\n+c\n+d\n+e\n+f\n+g\n+h\nend_01\n");
        } else if i == 10 {
            edited.push_str("start\nbody\nCHANGED_BLOCK_10\nend_10\n");
        } else {
            edited.push_str(&format!("start\nbody\nitem\nend_{i:02}\n"));
        }
    }
    std::fs::write(work.join("repeat.txt"), &edited).unwrap();
    let full_diff = git(&work, &["diff", "--", "repeat.txt"]);

    // Forward (Stage): only block 10 is staged.
    apply_hunk_action(
        &Git::default(),
        &work,
        &full_diff,
        1,
        GitApplyPatchAction::Stage,
    )
    .await
    .expect("stage hunk 1");
    let staged_content = git(&work, &["show", ":repeat.txt"]);
    assert!(staged_content.contains("CHANGED_BLOCK_10\nend_10\n"));
    assert!(!staged_content.contains("+a\n"));

    // Reverse (Revert): revert hunk 1 in working tree; block 10 reverts cleanly, block 8 untouched.
    apply_hunk_action(
        &Git::default(),
        &work,
        &full_diff,
        1,
        GitApplyPatchAction::Revert,
    )
    .await
    .expect("revert hunk 1");
    let wt = std::fs::read_to_string(work.join("repeat.txt")).unwrap();
    assert!(wt.contains("item\nend_10\n"));
    assert!(wt.contains("item\nend_08\n"));
    assert!(wt.contains("+a\n+b\n"));

    // 2. CRLF preservation: hunk stage succeeds and preserves exact \r\n bytes.
    let crlf_base = (1..=12).map(|i| format!("line{i}\r\n")).collect::<String>();
    std::fs::write(work.join("crlf.txt"), &crlf_base).unwrap();
    git(&work, &["add", "crlf.txt"]);
    git(&work, &["commit", "-qm", "add crlf"]);
    let crlf_edited = crlf_base
        .replace("line2\r\n", "TWO\r\n")
        .replace("line11\r\n", "ELEVEN\r\n");
    std::fs::write(work.join("crlf.txt"), &crlf_edited).unwrap();
    let crlf_diff = git(&work, &["diff", "--", "crlf.txt"]);
    apply_hunk_action(
        &Git::default(),
        &work,
        &crlf_diff,
        1,
        GitApplyPatchAction::Stage,
    )
    .await
    .expect("stage CRLF hunk 1");
    let staged_crlf = git(&work, &["show", ":crlf.txt"]);
    assert!(
        staged_crlf.contains("ELEVEN\r\n") && staged_crlf.contains("line2\r\n"),
        "CRLF must be preserved verbatim: {staged_crlf:?}"
    );

    // 3. Mode-change file: partial slice strips old/new mode so reverting 1 of 2 hunks keeps mode.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let base_script = (1..=14).map(|i| format!("echo {i}\n")).collect::<String>();
        std::fs::write(work.join("run.sh"), &base_script).unwrap();
        git(&work, &["add", "run.sh"]);
        git(&work, &["commit", "-qm", "add run.sh"]);

        let edited_script = base_script
            .replace("echo 2\n", "echo TWO\n")
            .replace("echo 13\n", "echo THIRTEEN\n");
        std::fs::write(work.join("run.sh"), &edited_script).unwrap();
        let mut perms = std::fs::metadata(work.join("run.sh"))
            .unwrap()
            .permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(work.join("run.sh"), perms).unwrap();

        let mode_diff = git(&work, &["diff", "--", "run.sh"]);
        apply_hunk_action(
            &Git::default(),
            &work,
            &mode_diff,
            0,
            GitApplyPatchAction::Revert,
        )
        .await
        .expect("revert hunk 0 on mode-changed file");
        let mode_after = std::fs::metadata(work.join("run.sh"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(
            mode_after & 0o111,
            0o111,
            "partial hunk revert must not drop executable mode bit"
        );
    }

    // 4. Unborn repo no-op Unstage (no .git/index exists at all) succeeds cleanly.
    let fresh = tempfile::tempdir().unwrap();
    git(fresh.path(), &["init", "--initial-branch=main"]);
    std::fs::write(fresh.path().join("only.txt"), "hi\n").unwrap();
    assert!(!fresh.path().join(".git/index").exists());
    apply_file_action(
        &Git::default(),
        fresh.path(),
        "only.txt",
        GitApplyPatchAction::Unstage,
    )
    .await
    .expect("no-op unstage on fresh unborn repo without .git/index must succeed");
    assert!(!fresh.path().join(".git/index.lock").exists());
}
