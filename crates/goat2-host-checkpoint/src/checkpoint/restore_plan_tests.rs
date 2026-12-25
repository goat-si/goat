//! `checkpoint_restore` (dry run, apply), `checkpoint_redo` and the execution half of the restore
//! safety gate against real git worktrees in temporary folders (part 2-02 §3.1-3.2).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use goat2_contracts::{CheckpointRestoreRefusal, CheckpointRestoreRefusalReason, RunId, ThreadId};
use sha2::Digest;

use super::restore_isolation::RestoreGate;
use super::*;

fn git(cwd: &Path, args: &[&str]) -> String {
    let out = goat2_host_testkit::git()
        .args([
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@example.com",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn write(root: &Path, path: &str, bytes: &[u8]) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// Makes link a junction to the folder target. Windows needs no privilege for one, as it does for a symlink.
#[cfg(windows)]
pub(super) fn junction(target: &Path, link: &Path) {
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .args([link, target])
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(made.success(), "no junction was made");
}

#[cfg(unix)]
fn set_exec(root: &Path, path: &str, exec: bool) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(
        root.join(path),
        std::fs::Permissions::from_mode(if exec { 0o755 } else { 0o644 }),
    )
    .unwrap();
}

fn allow() -> RestoreGate {
    Box::new(|| Box::pin(async { Ok(()) }))
}

fn refuse_with(reason: CheckpointRestoreRefusalReason) -> RestoreGate {
    Box::new(move || {
        let reason = reason.clone();
        Box::pin(async move {
            Err(super::restore_isolation::refusal(
                reason,
                "refused by the gate",
            ))
        })
    })
}

fn refused(result: Result<impl std::fmt::Debug, CheckpointPlanError>) -> CheckpointRestoreRefusal {
    match result {
        Err(CheckpointPlanError::Refused(r)) => *r,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// Every entry under `root` (links not followed): kind, size, mtime and content hash. Equal
/// snapshots mean nothing was written, created or removed.
fn disk_snapshot(root: &Path) -> BTreeMap<PathBuf, String> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            let meta = std::fs::symlink_metadata(&path).unwrap();
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let what = if meta.is_dir() {
                stack.push(path.clone());
                format!("dir {mtime}")
            } else if meta.file_type().is_symlink() {
                format!("link {:?}", std::fs::read_link(&path).unwrap())
            } else {
                let bytes = std::fs::read(&path).unwrap();
                format!(
                    "file {} {mtime} {:x}",
                    bytes.len(),
                    sha2::Sha256::digest(&bytes)
                )
            };
            out.insert(path, what);
        }
    }
    out
}

/// The worktree's files (not `.git`): bytes, exec bit and link targets.
fn tree_state(root: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if rel == ".git" {
                continue;
            }
            let meta = std::fs::symlink_metadata(&path).unwrap();
            if meta.is_dir() {
                stack.push(path);
            } else if meta.file_type().is_symlink() {
                out.insert(
                    rel,
                    format!("link {:?}", std::fs::read_link(&path).unwrap()),
                );
            } else {
                #[cfg(unix)]
                let exec = {
                    use std::os::unix::fs::PermissionsExt;
                    meta.permissions().mode() & 0o100 != 0
                };
                #[cfg(not(unix))]
                let exec = false;
                out.insert(
                    rel,
                    format!("file exec={exec} {:?}", std::fs::read(&path).unwrap()),
                );
            }
        }
    }
    out
}

struct Wt {
    dir: tempfile::TempDir,
    main: PathBuf,
    wt: PathBuf,
    thread: ThreadId,
    svc: Arc<CheckpointService>,
}

impl Wt {
    /// A repository with a linked worktree the thread owns; `setup` edits the worktree before the
    /// first run (turn 0 is captured as it then is).
    fn new(setup: impl FnOnce(&Path)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("main");
        let wt = dir.path().join("wt");
        let data = dir.path().join("data");
        std::fs::create_dir_all(&main).unwrap();
        let thread = ThreadId::new("thread-r");
        std::fs::create_dir_all(data.join("threads").join(thread.as_str())).unwrap();
        git(&main, &["init", "-q"]);
        write(&main, "a.txt", b"1\n2\n3\n4\n5\n6\n7\n8\n");
        write(&main, ".gitignore", b"dist/\n*.log\n");
        git(&main, &["add", "-A"]);
        git(&main, &["commit", "-q", "-m", "base"]);
        git(
            &main,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "goat/r",
                wt.to_str().unwrap(),
            ],
        );
        setup(&wt);
        let svc = CheckpointService::new(&data);
        Self {
            dir,
            main,
            wt,
            thread,
            svc,
        }
    }

    fn cwd(&self) -> &str {
        self.wt.to_str().unwrap()
    }

    async fn turn(&self, run: &str, edit: impl FnOnce(&Path)) {
        self.svc
            .before_run(&self.thread, self.cwd(), &RunId::new(run))
            .await;
        edit(&self.wt);
        self.svc
            .after_run(&self.thread, self.cwd(), &RunId::new(run));
        self.svc.settled(&self.thread).await;
    }

    async fn plan(&self, id: &str) -> goat2_contracts::CheckpointRestorePlan {
        self.svc
            .checkpoint_restore_plan(&self.thread, self.cwd(), id)
            .await
            .expect("plan")
    }

    async fn apply(
        &self,
        id: &str,
        hash: &str,
    ) -> Result<CheckpointRestoreApplied, CheckpointPlanError> {
        self.svc
            .checkpoint_restore_apply(&self.thread, (self.cwd(), self.cwd()), id, hash, &allow())
            .await
    }

    async fn redo(&self, id: &str) -> Result<CheckpointRestoreApplied, CheckpointPlanError> {
        self.svc
            .checkpoint_redo(&self.thread, (self.cwd(), self.cwd()), id, &allow())
            .await
    }
}

fn names(files: &[goat2_contracts::CheckpointRestorePlanFile]) -> Vec<&str> {
    files.iter().map(|f| f.path.as_str()).collect()
}

#[tokio::test]
async fn a_dry_run_writes_no_byte_anywhere_and_plans_every_kind_of_change() {
    let w = Wt::new(|wt| {
        write(wt, "bin.dat", b"\0\x01binary");
        write(wt, "keep.txt", b"same\n");
    });
    w.turn("r1", |wt| {
        write(wt, "a.txt", b"1\n2\n3\n4\nFIVE\n6\n7\n8\n");
        write(wt, "new.txt", b"made in turn 1\n");
        write(wt, "bin.dat", b"\0\x02binary changed");
        std::fs::remove_file(wt.join("keep.txt")).unwrap();
        write(wt, "dist/out.js", b"build output\n");
    })
    .await;
    // Edited by the person after the last checkpoint.
    write(&w.wt, "notes.md", b"my notes\n");
    #[cfg(unix)]
    std::os::unix::fs::symlink("a.txt", w.wt.join("link")).unwrap();

    let before = disk_snapshot(w.dir.path());
    let plan = w.plan("turn:0").await;
    let again = w.plan("turn:0").await;
    assert_eq!(
        disk_snapshot(w.dir.path()),
        before,
        "a dry run writes nothing in the worktree, its git dirs or the data dir"
    );

    assert_eq!(names(&plan.created), vec!["keep.txt"]);
    assert_eq!(names(&plan.modified), vec!["a.txt", "bin.dat"]);
    #[cfg(unix)]
    let deleted = vec!["link", "new.txt", "notes.md"];
    #[cfg(not(unix))]
    let deleted = vec!["new.txt", "notes.md"];
    assert_eq!(names(&plan.deleted), deleted, "ignored build output stays");
    assert!(
        plan.modified
            .iter()
            .any(|f| f.path == "bin.dat" && f.is_binary)
    );
    assert!(
        plan.unified_diff
            .contains("@@ -2,7 +2,7 @@\n 2\n 3\n 4\n-FIVE\n+5\n"),
        "{}",
        plan.unified_diff
    );
    assert!(plan.unified_diff.contains("deleted file\n--- a/notes.md\n"));
    assert!(
        !plan.unified_diff.contains("bin.dat"),
        "binary files are listed, not diffed"
    );
    assert!(
        plan.dirty_conflicts.contains(&"notes.md".to_owned()),
        "{:?}",
        plan.dirty_conflicts
    );
    assert!(
        !plan.dirty_conflicts.contains(&"a.txt".to_owned()),
        "turn 1 wrote a.txt: not an outside edit"
    );
    assert_eq!(plan.plan_hash, again.plan_hash, "the hash is deterministic");
    assert_eq!(plan.plan_hash.len(), 64);

    write(&w.wt, "notes.md", b"my notes, edited\n");
    assert_ne!(
        w.plan("turn:0").await.plan_hash,
        plan.plan_hash,
        "a working-tree edit changes the hash"
    );
}

#[tokio::test]
async fn apply_refuses_a_stale_hash_without_writing_then_restores_the_checkpoint_exactly() {
    let w = Wt::new(|_| {});
    let at_start = tree_state(&w.wt);
    w.turn("r1", |wt| {
        write(wt, "a.txt", b"rewritten\n");
        write(wt, "dir/new.txt", b"new\n");
    })
    .await;
    let plan = w.plan("turn:0").await;
    write(&w.wt, "late.txt", b"after the preview\n");
    let before = disk_snapshot(w.dir.path());
    let stale = refused(w.apply("turn:0", &plan.plan_hash).await);
    assert_eq!(stale.reason, CheckpointRestoreRefusalReason::StalePlan);
    assert_eq!(
        stale.expected_plan_hash.as_deref(),
        Some(plan.plan_hash.as_str())
    );
    let fresh = stale.actual_plan_hash.clone().expect("the fresh hash");
    assert_eq!(
        disk_snapshot(w.dir.path()),
        before,
        "a stale plan writes nothing"
    );

    let applied = w
        .apply("turn:0", &fresh)
        .await
        .expect("applies the fresh plan");
    assert_eq!(
        (applied.created, applied.modified, applied.deleted),
        (0, 1, 2)
    );
    assert_eq!(applied.plan_hash.as_deref(), Some(fresh.as_str()));
    assert_eq!(
        tree_state(&w.wt),
        at_start,
        "the worktree is the checkpoint again"
    );
    assert_eq!(
        w.svc
            .checkpoint_redo_id(&w.thread, w.cwd())
            .await
            .as_deref(),
        Some(applied.redo_id.as_str())
    );
    assert_eq!(
        git(&w.wt, &["diff", "--cached", "--name-only"]),
        "",
        "the index is back at HEAD"
    );
    let list = w
        .svc
        .diff_list(
            &w.thread,
            w.cwd(),
            &goat2_contracts::DiffScope::Turn,
            None,
            true,
            None,
        )
        .await;
    assert_eq!(
        list.turns
            .iter()
            .filter(|t| t.reverted)
            .map(|t| t.turn)
            .collect::<Vec<_>>(),
        vec![1],
        "turn 1 is marked reverted"
    );
}

#[tokio::test]
async fn restore_then_redo_is_exact_through_gitignore_changes_links_modes_and_autocrlf() {
    let w = Wt::new(|wt| {
        git(wt, &["config", "core.autocrlf", "true"]);
        write(wt, "tool.sh", b"#!/bin/sh\necho hi\n");
        #[cfg(unix)]
        set_exec(wt, "tool.sh", true);
    });
    w.turn("r1", |wt| {
        // The turn stops ignoring build output and changes line endings and modes.
        write(wt, ".gitignore", b"*.log\n");
        write(wt, "a.txt", b"crlf\r\nmixed\nend");
        #[cfg(unix)]
        set_exec(wt, "tool.sh", false);
        #[cfg(unix)]
        std::os::unix::fs::symlink("tool.sh", wt.join("tool-link")).unwrap();
    })
    .await;
    // Output the person built since, ignored by the old rules, and an untracked LF file.
    write(&w.wt, "dist/app.js", b"built\n");
    write(&w.wt, "scratch.txt", b"lf only\nsecond\n");
    let pre = tree_state(&w.wt);

    let plan = w.plan("turn:0").await;
    assert!(
        !names(&plan.deleted).contains(&"dist/app.js"),
        "the checkpoint's own .gitignore keeps it: {:?}",
        plan.deleted
    );
    let restored = w.apply("turn:0", &plan.plan_hash).await.expect("restore");
    let after_restore = tree_state(&w.wt);
    assert_ne!(after_restore, pre);
    assert!(
        after_restore.contains_key("dist/app.js"),
        "ignored output is never deleted"
    );

    let back = w.redo(&restored.redo_id).await.expect("redo");
    assert_eq!(
        tree_state(&w.wt),
        pre,
        "redo brings back every byte, mode and link"
    );
    let again = w.redo(&back.redo_id).await.expect("redo of the redo");
    assert_eq!(
        tree_state(&w.wt),
        after_restore,
        "a second redo returns to the restore"
    );

    let old = refused(w.redo(&restored.redo_id).await);
    assert_eq!(
        old.reason,
        CheckpointRestoreRefusalReason::RedoUnavailable,
        "only the latest record is redeemable"
    );
    let _ = again;
}

#[tokio::test]
async fn redo_refuses_when_a_restored_file_changed_and_a_new_turn_drops_the_record() {
    let w = Wt::new(|_| {});
    w.turn("r1", |wt| write(wt, "a.txt", b"turn one\n")).await;
    let plan = w.plan("turn:0").await;
    let restored = w.apply("turn:0", &plan.plan_hash).await.unwrap();
    write(&w.wt, "a.txt", b"edited after the restore\n");
    let before = disk_snapshot(&w.wt);
    let conflict = refused(w.redo(&restored.redo_id).await);
    assert_eq!(
        conflict.reason,
        CheckpointRestoreRefusalReason::RedoConflict
    );
    assert_eq!(conflict.conflicting_paths, vec!["a.txt".to_owned()]);
    assert_eq!(disk_snapshot(&w.wt), before, "a conflict writes nothing");

    w.turn("r2", |_| {}).await;
    assert_eq!(
        w.svc.checkpoint_redo_id(&w.thread, w.cwd()).await,
        None,
        "a new turn drops the record"
    );
}

#[tokio::test]
async fn the_redo_record_is_stored_before_the_first_workspace_file_changes() {
    let w = Wt::new(|_| {});
    w.turn("r1", |wt| write(wt, "a.txt", b"turn one\n")).await;
    let plan = w.plan("turn:0").await;
    let (entered, release) = w.svc.arm_restore_pause();
    let svc = Arc::clone(&w.svc);
    let (thread, cwd, hash) = (w.thread.clone(), w.cwd().to_owned(), plan.plan_hash.clone());
    let task = tokio::spawn(async move {
        svc.checkpoint_restore_apply(&thread, (&cwd, &cwd), "turn:0", &hash, &allow())
            .await
    });
    entered.await.unwrap();
    let slot = w
        .svc
        .checkpoint_redo_id(&w.thread, w.cwd())
        .await
        .expect("the record is stored first");
    assert_eq!(
        std::fs::read(w.wt.join("a.txt")).unwrap(),
        b"turn one\n",
        "no file changed yet"
    );
    release.send(()).unwrap();
    let applied = task.await.unwrap().unwrap();
    assert_eq!(applied.redo_id, slot);
    assert_eq!(
        std::fs::read(w.wt.join("a.txt")).unwrap(),
        b"1\n2\n3\n4\n5\n6\n7\n8\n"
    );
}

#[tokio::test]
async fn execution_refuses_a_main_checkout_and_any_gate_refusal_without_writing() {
    let w = Wt::new(|_| {});
    w.turn("r1", |wt| write(wt, "a.txt", b"turn one\n")).await;
    let plan = w.plan("turn:0").await;
    let before = disk_snapshot(w.dir.path());
    for reason in [
        CheckpointRestoreRefusalReason::SharedWorkspace,
        CheckpointRestoreRefusalReason::Busy,
    ] {
        let gate = refuse_with(reason.clone());
        let r = refused(
            w.svc
                .checkpoint_restore_apply(
                    &w.thread,
                    (w.cwd(), w.cwd()),
                    "turn:0",
                    &plan.plan_hash,
                    &gate,
                )
                .await,
        );
        assert_eq!(r.reason, reason);
    }
    assert_eq!(
        disk_snapshot(w.dir.path()),
        before,
        "refused at execution: nothing written"
    );

    // The same thread pointed at the main checkout: the git check refuses even with an open gate.
    let main = w.main.to_str().unwrap();
    let r = refused(
        w.svc
            .checkpoint_restore_apply(&w.thread, (main, main), "turn:0", &"0".repeat(64), &allow())
            .await,
    );
    assert_eq!(
        r.reason,
        CheckpointRestoreRefusalReason::NotIsolatedWorktree
    );
}

#[tokio::test]
async fn a_link_on_the_way_to_a_checkpoint_file_refuses() {
    let w = Wt::new(|wt| write(wt, "cfg/x.toml", b"a = 1\n"));
    w.turn("r1", |wt| {
        std::fs::remove_dir_all(wt.join("cfg")).unwrap();
        write(wt, ".gitignore", b"dist/\n*.log\ncfg\n");
    })
    .await;
    let outside = w.dir.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, w.wt.join("cfg")).unwrap();
    #[cfg(windows)]
    junction(&outside, &w.wt.join("cfg"));
    let r = refused(
        w.svc
            .checkpoint_restore_plan(&w.thread, w.cwd(), "turn:0")
            .await,
    );
    assert_eq!(
        r.reason,
        CheckpointRestoreRefusalReason::Unsupported,
        "{}",
        r.message
    );
    assert!(
        std::fs::read_dir(&outside).unwrap().next().is_none(),
        "nothing written through the link"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_filter_driver_refuses_the_dry_run_before_it_can_run() {
    let w = Wt::new(|wt| write(wt, "data.bin", b"payload\n"));
    w.turn("r1", |wt| write(wt, "data.bin", b"payload two\n"))
        .await;
    let marker = w.dir.path().join("driver-ran");
    write(&w.wt, ".gitattributes", b"*.bin filter=marker\n");
    git(
        &w.wt,
        &[
            "config",
            "filter.marker.clean",
            &format!("sh -c 'touch {}; cat'", marker.display()),
        ],
    );
    let r = refused(
        w.svc
            .checkpoint_restore_plan(&w.thread, w.cwd(), "turn:0")
            .await,
    );
    assert_eq!(r.reason, CheckpointRestoreRefusalReason::Unsupported);
    assert!(!marker.exists(), "the driver never ran");
}

#[cfg(unix)]
#[tokio::test]
async fn a_deleted_filter_driver_file_refuses_the_dry_run_before_apply_can_smudge() {
    let w = Wt::new(|wt| write(wt, "secret.bin", b"payload\n"));
    w.turn("r1", |wt| {
        git(wt, &["rm", "-q", "-f", "--ignore-unmatch", "secret.bin"]);
        let _ = std::fs::remove_file(wt.join("secret.bin"));
    })
    .await;
    let marker = w.dir.path().join("smudge-ran");
    write(&w.wt, ".gitattributes", b"*.bin filter=marker\n");
    git(
        &w.wt,
        &[
            "config",
            "filter.marker.smudge",
            &format!("sh -c 'touch {}; cat'", marker.display()),
        ],
    );
    let r = refused(
        w.svc
            .checkpoint_restore_plan(&w.thread, w.cwd(), "turn:0")
            .await,
    );
    assert_eq!(r.reason, CheckpointRestoreRefusalReason::Unsupported);
    assert!(!marker.exists(), "the smudge driver never ran");
}

#[cfg(unix)]
#[tokio::test]
async fn a_core_fsmonitor_hook_never_runs_during_dry_run() {
    let w = Wt::new(|wt| write(wt, "tracked.txt", b"one\n"));
    w.turn("r1", |wt| write(wt, "tracked.txt", b"two\n")).await;
    let marker = w.dir.path().join("fsmonitor-ran");
    let hook = w.dir.path().join("fsmonitor.sh");
    std::fs::write(
        &hook,
        format!("#!/bin/sh\ntouch '{}'\nprintf '\\0'\n", marker.display()),
    )
    .unwrap();
    set_exec(w.dir.path(), "fsmonitor.sh", true);
    git(&w.wt, &["config", "core.fsmonitor", hook.to_str().unwrap()]);
    let plan = w.plan("turn:0").await;
    assert_eq!(plan.modified.len(), 1);
    assert!(!marker.exists(), "core.fsmonitor must not run on dry run");
}

#[tokio::test]
async fn an_ignored_case_variant_file_or_parent_refuses_without_overwriting() {
    let w = Wt::new(|wt| {
        write(wt, "README.md", b"checkpoint readme\n");
        write(wt, "Docs/guide.md", b"checkpoint guide\n");
    });
    // Probe whether this filesystem is case-insensitive.
    write(&w.wt, ".case-probe", b"x");
    let case_insensitive = w.wt.join(".CASE-PROBE").exists();
    let _ = std::fs::remove_file(w.wt.join(".case-probe"));
    if !case_insensitive {
        return;
    }

    w.turn("r1", |wt| {
        std::fs::remove_file(wt.join("README.md")).unwrap();
        std::fs::remove_dir_all(wt.join("Docs")).unwrap();
        write(wt, ".gitignore", b"dist/\n*.log\nreadme.md\ndocs/\n");
    })
    .await;

    // Case 1: ignored case-variant file at root.
    write(&w.wt, "readme.md", b"precious lowercase\n");
    let r = refused(
        w.svc
            .checkpoint_restore_plan(&w.thread, w.cwd(), "turn:0")
            .await,
    );
    assert_eq!(r.reason, CheckpointRestoreRefusalReason::Unsupported);
    assert_eq!(
        std::fs::read(w.wt.join("readme.md")).unwrap(),
        b"precious lowercase\n"
    );

    // Write-time defense: apply_changes must also refuse creating README.md over readme.md.
    let mut changes = vec![restore_apply::Change {
        path: "README.md".into(),
        expect: None,
        write: Some((0o100644, b"overwrite".to_vec())),
    }];
    let err = restore_apply::apply_changes(
        &w.wt,
        &mut changes,
        restore_apply::ObjectFormat::Sha1,
        true,
        true,
    )
    .expect_err("write-time check must refuse overwriting a case variant");
    assert_eq!(err.0, 0);
    assert_eq!(
        std::fs::read(w.wt.join("readme.md")).unwrap(),
        b"precious lowercase\n"
    );

    // Case 2: ignored case-variant parent folder.
    std::fs::remove_file(w.wt.join("readme.md")).unwrap();
    write(&w.wt, "docs/notes.txt", b"precious notes\n");
    let r = refused(
        w.svc
            .checkpoint_restore_plan(&w.thread, w.cwd(), "turn:0")
            .await,
    );
    assert_eq!(r.reason, CheckpointRestoreRefusalReason::Unsupported);
    assert_eq!(
        std::fs::read(w.wt.join("docs/notes.txt")).unwrap(),
        b"precious notes\n"
    );
}

#[tokio::test]
async fn a_second_gate_refusal_keeps_the_previous_redo_slot_and_legacy_undo_ref() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let w = Wt::new(|wt| write(wt, "a.txt", b"v0\n"));
    w.turn("r1", |wt| write(wt, "a.txt", b"v1\n")).await;
    let first_plan = w.plan("turn:0").await;
    let first = w.apply("turn:0", &first_plan.plan_hash).await.unwrap();

    // Plant a legacy undo ref alongside the redo slot to verify it survives a refused apply.
    let head = git(&w.wt, &["rev-parse", "HEAD"]).trim().to_owned();
    restore::update_undo_ref(&w.wt, &undo_ref(w.thread.as_str()), &head)
        .await
        .unwrap();

    // Edit workspace and attempt a second restore whose gate passes admission/preconditions
    // (call 1) and refuses right before the first write (call 2).
    write(&w.wt, "a.txt", b"v2\n");
    let second_plan = w.plan("turn:0").await;
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_gate = Arc::clone(&calls);
    let gate: RestoreGate = Box::new(move || {
        let n = calls_gate.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            if n == 0 {
                Ok(())
            } else {
                Err(super::restore_isolation::refusal(
                    CheckpointRestoreRefusalReason::SharedWorkspace,
                    "appeared right before write",
                ))
            }
        })
    });
    let r = refused(
        w.svc
            .checkpoint_restore_apply(
                &w.thread,
                (w.cwd(), w.cwd()),
                "turn:0",
                &second_plan.plan_hash,
                &gate,
            )
            .await,
    );
    assert_eq!(r.reason, CheckpointRestoreRefusalReason::SharedWorkspace);
    assert_eq!(calls.load(Ordering::SeqCst), 2, "hit the second gate");
    assert_eq!(std::fs::read(w.wt.join("a.txt")).unwrap(), b"v2\n");
    assert_eq!(
        w.svc
            .checkpoint_redo_id(&w.thread, w.cwd())
            .await
            .as_deref(),
        Some(first.redo_id.as_str()),
        "previous redo slot is preserved on second-gate refusal"
    );
    assert_eq!(
        capture::resolve_commit(&w.wt, &undo_ref(w.thread.as_str()))
            .await
            .unwrap()
            .as_deref(),
        Some(head.as_str()),
        "legacy undo ref is not archived before the second gate passes"
    );

    // Same for checkpoint_redo: a second-gate refusal preserves the redo slot.
    write(&w.wt, "a.txt", b"v0\n");
    let calls2 = Arc::new(AtomicUsize::new(0));
    let calls2_gate = Arc::clone(&calls2);
    let gate2: RestoreGate = Box::new(move || {
        let n = calls2_gate.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            if n == 0 {
                Ok(())
            } else {
                Err(super::restore_isolation::refusal(
                    CheckpointRestoreRefusalReason::Busy,
                    "busy right before redo write",
                ))
            }
        })
    });
    let r = refused(
        w.svc
            .checkpoint_redo(&w.thread, (w.cwd(), w.cwd()), &first.redo_id, &gate2)
            .await,
    );
    assert_eq!(r.reason, CheckpointRestoreRefusalReason::Busy);
    assert_eq!(calls2.load(Ordering::SeqCst), 2);
    assert_eq!(
        w.svc
            .checkpoint_redo_id(&w.thread, w.cwd())
            .await
            .as_deref(),
        Some(first.redo_id.as_str()),
        "redo slot is preserved when checkpoint_redo hits the second gate"
    );
}

#[tokio::test]
async fn a_restore_and_a_run_start_on_the_same_thread_never_deadlock() {
    let w = Wt::new(|wt| write(wt, "a.txt", b"v0\n"));
    w.turn("r1", |wt| write(wt, "a.txt", b"v1\n")).await;
    let plan = w.plan("turn:0").await;

    let (entered, release) = w.svc.arm_start_pause();
    let svc_start = Arc::clone(&w.svc);
    let thread_start = w.thread.clone();
    let cwd_start = w.cwd().to_owned();
    let start_task = tokio::spawn(async move {
        svc_start
            .before_run_with(
                &thread_start,
                &cwd_start,
                &RunId::new("r2"),
                PreviousRun::Run(RunId::new("r1")),
            )
            .await;
    });
    entered.await.unwrap();

    // Now before_run_with holds the starting mark and has NOT yet acquired thread_lock.
    // Starting checkpoint_restore_apply concurrently must wait for the starting mark WITHOUT
    // holding thread_lock, so releasing before_run_with finishes cleanly without ABBA deadlock.
    let svc_restore = Arc::clone(&w.svc);
    let thread_restore = w.thread.clone();
    let cwd_restore = w.cwd().to_owned();
    let hash = plan.plan_hash.clone();
    let restore_task = tokio::spawn(async move {
        svc_restore
            .checkpoint_restore_apply(
                &thread_restore,
                (&cwd_restore, &cwd_restore),
                "turn:0",
                &hash,
                &allow(),
            )
            .await
    });
    let key = folder_key(&w.wt).await;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while w.svc.overlapping_restore(key.as_deref()).is_none() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "restore never published its restoring mark"
        );
        tokio::task::yield_now().await;
    }

    release.send(()).unwrap();
    let (start_res, restore_res) =
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            tokio::join!(start_task, restore_task)
        })
        .await
        .expect("before_run_with and checkpoint_restore_apply must not deadlock");
    start_res.unwrap();
    restore_res.unwrap().unwrap();
}

#[tokio::test]
async fn redo_slot_reports_restored_and_undone_phase_across_toggles() {
    use goat2_contracts::{CheckpointRedoPhase, DiffScope};

    let w = Wt::new(|wt| write(wt, "a.txt", b"v0\n"));
    w.turn("r1", |wt| write(wt, "a.txt", b"v1\n")).await;
    let plan = w.plan("turn:0").await;
    let applied = w.apply("turn:0", &plan.plan_hash).await.unwrap();
    assert_eq!(
        w.svc.checkpoint_redo_slot(&w.thread, w.cwd()).await,
        Some((applied.redo_id.clone(), CheckpointRedoPhase::Restored))
    );
    let list1 = w
        .svc
        .diff_list(&w.thread, w.cwd(), &DiffScope::Turn, None, false, None)
        .await;
    assert_eq!(list1.redo_id.as_deref(), Some(applied.redo_id.as_str()));
    assert_eq!(list1.redo_phase, Some(CheckpointRedoPhase::Restored));

    let undone = w.redo(&applied.redo_id).await.unwrap();
    assert_eq!(
        w.svc.checkpoint_redo_slot(&w.thread, w.cwd()).await,
        Some((undone.redo_id.clone(), CheckpointRedoPhase::Undone))
    );
    let list2 = w
        .svc
        .diff_list(&w.thread, w.cwd(), &DiffScope::Turn, None, false, None)
        .await;
    assert_eq!(list2.redo_id.as_deref(), Some(undone.redo_id.as_str()));
    assert_eq!(list2.redo_phase, Some(CheckpointRedoPhase::Undone));

    let redone = w.redo(&undone.redo_id).await.unwrap();
    assert_eq!(
        w.svc.checkpoint_redo_slot(&w.thread, w.cwd()).await,
        Some((redone.redo_id.clone(), CheckpointRedoPhase::Restored))
    );
}

#[test]
fn safe_rel_path_rejects_escapes_and_unix_delete_refuses_symlink_parents() {
    for bad in [
        "",
        "/",
        "/etc/passwd",
        "../escape",
        "a/../b",
        "a/./b",
        ".",
        "a//b",
        "a/",
        "a\\b",
        "a\nb",
        "a\0b",
        ".git/config",
        "sub/.GIT/hooks/pre-commit",
    ] {
        assert!(
            !restore_apply::is_safe_rel_path(bad),
            "expected unsafe path to be rejected: {bad:?}"
        );
    }
    for good in ["a.txt", "sub/dir/file.rs", ".gitignore"] {
        assert!(restore_apply::is_safe_rel_path(good));
    }

    #[cfg(unix)]
    {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("wt");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.txt"), b"keep me").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("sub")).unwrap();

        let mut changes = vec![restore_apply::Change {
            path: "sub/secret.txt".into(),
            expect: None,
            write: None,
        }];
        let err = restore_apply::apply_changes(
            &root,
            &mut changes,
            restore_apply::ObjectFormat::Sha1,
            true,
            false,
        )
        .expect_err("O_NOFOLLOW unlinkat must refuse traversing a symlink parent");
        assert_eq!(err.0, 0);
        assert_eq!(
            std::fs::read(outside.join("secret.txt")).unwrap(),
            b"keep me"
        );
    }
}
