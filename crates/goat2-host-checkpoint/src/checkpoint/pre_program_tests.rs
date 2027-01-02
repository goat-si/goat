use std::time::Duration;

use goat2_contracts::RunId;

use super::*;
use crate::checkpoint::capture;
use crate::checkpoint::diff::checkpoint_ref;
use crate::checkpoint::git_probe;
use crate::checkpoint::rebuild_index;
use crate::checkpoint::restore::{self, RestoreCheckpointError};
use crate::checkpoint::tests::{Fixture, git, write};

#[test]
fn sanitize_tool_label_enforces_strict_tool_name_only_allowlist() {
    for valid in [
        "process.run",
        "terminal.write",
        "terminal.open",
        "server.start",
        "workflow.run",
        "workspace.write",
        "tool_v2-alpha",
    ] {
        assert_eq!(sanitize_tool_label(valid), valid);
    }

    let oversized = "a".repeat(65);
    for rejected in [
        "",
        "   ",
        "bash -c 'curl -H Authorization: Bearer sk-live-secret999'",
        "API_KEY=supersecret ./deploy.sh",
        "process.run\nGOAT-Run-Id: forged",
        "process.run\r\nInjected: yes",
        "../escape",
        "tool..name",
        "tool.lock",
        "tool.",
        "/usr/bin/rm",
        "tool\0hidden",
        "한글",
        oversized.as_str(),
    ] {
        let out = sanitize_tool_label(rejected);
        assert_eq!(
            out, PRE_PROGRAM_FALLBACK_TOOL,
            "input {rejected:?} must collapse to fixed fallback"
        );
        assert!(!out.contains("sk-live-secret999"));
        assert!(!out.contains("supersecret"));
    }
}

#[tokio::test]
async fn mid_turn_dirty_edits_destroyed_by_shell_restore_cleanly_with_zero_secret_leaks() {
    let fx = Fixture::new();
    let run1 = RunId::new("run-mid-turn");
    fx.svc.before_run(&fx.thread, fx.cwd(), &run1).await;

    write(&fx.repo, "a.txt", "mid-turn valuable edit\n");
    write(&fx.repo, "draft.txt", "new mid-turn file v1\n");
    write(&fx.repo, "debug.log", "keep ignored log\n");
    std::fs::remove_file(fx.repo.join("gone.txt")).unwrap();

    let secret = "sk-live-TOPSECRET-987654321";
    let mut leaked_req = PreProgramCaptureRequest::new(
        format!("bash -c 'export TOKEN={secret}; rm -rf a.txt'"),
        vec![fx.repo.clone()],
    );
    leaked_req.now_ms = Some(1_700_000_001_000);
    let leaked_report = fx.svc.capture_pre_program(leaked_req).await;
    assert_eq!(leaked_report.tool_name, PRE_PROGRAM_FALLBACK_TOOL);
    let leaked_snap = leaked_report
        .captured()
        .next()
        .expect("captured fallback snapshot");

    // Repeated call on an unchanged dirty tree deduplicates without adding a redundant snapshot.
    let mut dup_tree_req = PreProgramCaptureRequest::new("terminal.write", vec![fx.repo.clone()]);
    dup_tree_req.now_ms = Some(1_700_000_001_500);
    let dup_tree = fx.svc.capture_pre_program(dup_tree_req).await;
    assert!(matches!(
        &dup_tree.outcomes[0],
        RepoSnapshotOutcome::SkippedUnchanged { ref_name, .. } if ref_name == &leaked_snap.ref_name
    ));

    // Modify tree before the second capture so a distinct snapshot is published.
    write(&fx.repo, "draft.txt", "new mid-turn file v2\n");
    let mut req = PreProgramCaptureRequest::new("process.run", vec![fx.repo.clone()]);
    req.now_ms = Some(1_700_000_002_000);
    let report = fx.svc.capture_pre_program(req).await;
    let snap = report
        .captured()
        .next()
        .expect("captured process.run snapshot")
        .clone();
    assert!(snap.ref_name.starts_with(PRE_PROGRAM_REF_PREFIX));
    assert_eq!(snap.tool_name, "process.run");

    // Commit messages and reflog entries carry fixed GOAT identity + tool label only.
    for ref_name in [&leaked_snap.ref_name, &snap.ref_name] {
        let msg = git(&fx.repo, &["log", "-1", "--format=%B", ref_name]);
        let reflog = git(&fx.repo, &["reflog", "show", "--format=%gs", ref_name]);
        let log_file = fx.repo.join(".git").join("logs").join(ref_name);
        let raw_log = std::fs::read_to_string(&log_file).expect("reflog file created");
        assert!(
            raw_log.contains("GOAT <checkpoint@goat.invalid>"),
            "reflog must use fixed GOAT identity: {raw_log:?}"
        );
        for surface in [&msg, &reflog, &raw_log] {
            assert!(!surface.contains(secret), "secret leaked in {surface:?}");
            assert!(!surface.contains("rm -rf"), "command leaked in {surface:?}");
            assert!(!surface.contains("TOKEN="), "env var leaked in {surface:?}");
        }
    }
    let msg = git(&fx.repo, &["log", "-1", "--format=%B", &snap.ref_name]);
    assert!(msg.starts_with("goat pre-program snapshot tool=process.run"));
    assert!(msg.contains("GOAT-Pre-Program-Tool: process.run"));

    // Simulate a destructive shell call later in the same turn wiping mid-turn work.
    write(&fx.repo, "a.txt", "corrupted by shell\n");
    std::fs::remove_file(fx.repo.join("draft.txt")).unwrap();
    write(&fx.repo, "gone.txt", "unwanted resurrection\n");
    write(&fx.repo, "boom.tmp", "junk from destructive command\n");

    let listed = fx.svc.list_pre_program_snapshots(&fx.repo).await.unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].ref_name, snap.ref_name);
    assert_eq!(listed[0].tool_name, "process.run");

    let restored = fx
        .svc
        .restore_pre_program_snapshot(&fx.repo, &fx.repo, &snap.ref_name)
        .await
        .expect("restore pre-program snapshot");
    assert_eq!(restored.commit, snap.commit);
    assert!(
        restored
            .rescue_ref
            .as_deref()
            .is_some_and(|r| r.starts_with(restore::RESCUE_REF_PREFIX)),
        "restore must save a revert-rescue snapshot of the pre-restore state"
    );

    assert_eq!(
        std::fs::read_to_string(fx.repo.join("a.txt")).unwrap(),
        "mid-turn valuable edit\n"
    );
    assert_eq!(
        std::fs::read_to_string(fx.repo.join("draft.txt")).unwrap(),
        "new mid-turn file v2\n"
    );
    assert!(!fx.repo.join("gone.txt").exists());
    assert!(!fx.repo.join("boom.tmp").exists());
    assert_eq!(
        std::fs::read_to_string(fx.repo.join("debug.log")).unwrap(),
        "keep ignored log\n"
    );

    // Pre-program snapshots stay isolated from turn-boundary checkpoints and revert markers.
    let rebuilt = rebuild_index(&fx.thread, &fx.repo).await;
    assert_eq!(rebuilt.turns.len(), 1);
    assert_eq!(rebuilt.turns[0].turn, 0);
    assert!(!fx.svc.has_undo(&fx.thread, fx.cwd()).await);

    fx.svc.after_run(&fx.thread, fx.cwd(), &run1);
    fx.settle().await;
    assert!(fx.svc.has_checkpoint(&fx.thread, fx.cwd(), 1).await);
}

#[tokio::test]
async fn restore_fails_closed_and_preserves_files_when_safety_capture_fails() {
    let fx = Fixture::new();
    write(&fx.repo, "a.txt", "before shell\n");
    let mut req = PreProgramCaptureRequest::new("process.run", vec![fx.repo.clone()]);
    req.now_ms = Some(1_700_000_005_000);
    let snap = fx
        .svc
        .capture_pre_program(req)
        .await
        .captured()
        .next()
        .expect("captured")
        .clone();

    // Install a failing required clean filter so pre-restore safety capture fails on `git add -A`.
    write(&fx.repo, "a.txt", "precious current edit\n");
    write(&fx.repo, "untracked_keep.txt", "must not be deleted\n");
    write(&fx.repo, ".gitattributes", "*.txt filter=broken\n");
    git(
        &fx.repo,
        &["config", "filter.broken.clean", "git --invalid-flag"],
    );
    git(&fx.repo, &["config", "filter.broken.required", "true"]);

    let err = fx
        .svc
        .restore_pre_program_snapshot(&fx.repo, &fx.repo, &snap.ref_name)
        .await
        .unwrap_err();
    assert!(
        matches!(err, RestoreCheckpointError::Git(_)),
        "failing safety capture must abort restore, got {err:?}"
    );
    assert_eq!(
        std::fs::read_to_string(fx.repo.join("a.txt")).unwrap(),
        "precious current edit\n",
        "tracked edits must remain intact when rescue capture fails"
    );
    assert_eq!(
        std::fs::read_to_string(fx.repo.join("untracked_keep.txt")).unwrap(),
        "must not be deleted\n",
        "untracked files must remain intact when rescue capture fails"
    );
}

#[tokio::test]
async fn linked_worktrees_isolate_snapshots_pruning_and_restore() {
    let fx = Fixture::new();
    let wt_b = fx.repo.parent().unwrap().join("linked-wt-b");
    git(
        &fx.repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "branch-b",
            wt_b.to_str().unwrap(),
        ],
    );

    write(&fx.repo, "a.txt", "wt-a-v1\n");
    let mut req_a1 = PreProgramCaptureRequest::new("process.run", vec![fx.repo.clone()]);
    req_a1.now_ms = Some(1_700_000_006_000);
    let snap_a1 = fx
        .svc
        .capture_pre_program(req_a1)
        .await
        .captured()
        .next()
        .expect("wt a1")
        .clone();

    write(&wt_b, "a.txt", "wt-b-v1\n");
    let mut req_b = PreProgramCaptureRequest::new("terminal.write", vec![wt_b.clone()]);
    req_b.now_ms = Some(1_700_000_007_000);
    let snap_b = fx
        .svc
        .capture_pre_program(req_b)
        .await
        .captured()
        .next()
        .expect("wt b")
        .clone();

    // Capturing & pruning in worktree A with max_retained=1 must never evict worktree B's snapshot.
    write(&fx.repo, "a.txt", "wt-a-v2\n");
    let mut req_a2 = PreProgramCaptureRequest::new("process.run", vec![fx.repo.clone()]);
    req_a2.now_ms = Some(1_700_000_008_000);
    req_a2.max_retained = 1;
    let snap_a2 = fx
        .svc
        .capture_pre_program(req_a2)
        .await
        .captured()
        .next()
        .expect("wt a2")
        .clone();

    let list_a = fx.svc.list_pre_program_snapshots(&fx.repo).await.unwrap();
    let list_b = fx.svc.list_pre_program_snapshots(&wt_b).await.unwrap();
    assert_eq!(list_a.len(), 1);
    assert_eq!(list_a[0].ref_name, snap_a2.ref_name);
    assert_ne!(list_a[0].ref_name, snap_a1.ref_name);
    assert_eq!(list_b.len(), 1);
    assert_eq!(list_b[0].ref_name, snap_b.ref_name);

    // Worktree A must refuse to restore a snapshot belonging to worktree B.
    let mismatch = fx
        .svc
        .restore_pre_program_snapshot(&fx.repo, &fx.repo, &snap_b.ref_name)
        .await
        .unwrap_err();
    assert!(
        matches!(mismatch, RestoreCheckpointError::MissingCheckpoint(_)),
        "cross-worktree restore must be refused, got {mismatch:?}"
    );
    assert_eq!(
        std::fs::read_to_string(fx.repo.join("a.txt")).unwrap(),
        "wt-a-v2\n"
    );

    // An age-expired snapshot from worktree B is still reaped by TTL during worktree A pruning.
    write(&fx.repo, "a.txt", "wt-a-v3\n");
    let mut req_a3 = PreProgramCaptureRequest::new("process.run", vec![fx.repo.clone()]);
    req_a3.now_ms = Some(1_700_000_007_000 + 10_000);
    req_a3.retention_ms = 5_000;
    assert_eq!(
        fx.svc.capture_pre_program(req_a3).await.captured().count(),
        1
    );
    assert!(
        fx.svc
            .list_pre_program_snapshots(&wt_b)
            .await
            .unwrap()
            .is_empty(),
        "expired refs from other/removed worktrees must be pruned by age TTL"
    );
}

#[tokio::test]
async fn hung_secondary_repo_times_out_independently_without_blocking_primary_repo() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let primary = dir.path().join("primary");
    let secondary = dir.path().join("secondary");
    for repo in [&primary, &secondary] {
        std::fs::create_dir_all(repo).unwrap();
        git(repo, &["init", "-q"]);
        write(repo, "file.txt", "base\n");
        git(repo, &["add", "-A"]);
        git(repo, &["commit", "-q", "-m", "init"]);
        write(repo, "file.txt", "dirty\n");
    }

    let svc = CheckpointService::new(&data);
    let _hold_secondary = git_probe::hold(&secondary, "rev-parse");

    let mut req =
        PreProgramCaptureRequest::new("process.run", vec![primary.clone(), secondary.clone()]);
    req.timeout_per_repo = Duration::from_millis(1500);
    req.now_ms = Some(1_700_000_010_000);
    let report = svc.capture_pre_program(req).await;

    assert_eq!(report.outcomes.len(), 2);
    assert!(
        matches!(&report.outcomes[0], RepoSnapshotOutcome::Captured(s) if s.tool_name == "process.run"),
        "primary repo must succeed even while secondary is hung: {:?}",
        report.outcomes
    );
    assert!(
        matches!(&report.outcomes[1], RepoSnapshotOutcome::TimedOut { .. }),
        "hung secondary repo must time out independently: {:?}",
        report.outcomes
    );
    assert_eq!(report.timed_out_count(), 1);
    assert_eq!(
        svc.list_pre_program_snapshots(&primary)
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn clean_non_git_shadowed_and_duplicate_paths_degrade_gracefully() {
    let fx = Fixture::new();
    let plain_dir = tempfile::tempdir().unwrap();
    write(plain_dir.path(), "notes.txt", "plain folder\n");

    let req = PreProgramCaptureRequest::new(
        "terminal.write",
        vec![fx.repo.clone(), plain_dir.path().to_path_buf()],
    );
    let report = fx.svc.capture_pre_program(req).await;
    assert!(matches!(
        &report.outcomes[0],
        RepoSnapshotOutcome::SkippedClean { .. }
    ));
    assert!(matches!(
        &report.outcomes[1],
        RepoSnapshotOutcome::SkippedNotRepo { .. }
    ));
    assert!(
        fx.svc
            .list_pre_program_snapshots(&fx.repo)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(!shadow::exists(&fx.svc.data_dir, plain_dir.path()));

    assert!(shadow::ensure(&fx.svc.data_dir, plain_dir.path()).await);
    let shadow_report = fx
        .svc
        .capture_pre_program(PreProgramCaptureRequest::new(
            "terminal.write",
            vec![plain_dir.path().to_path_buf()],
        ))
        .await;
    assert!(matches!(
        &shadow_report.outcomes[0],
        RepoSnapshotOutcome::SkippedNotRepo { .. }
    ));
    shadow::detach(plain_dir.path());

    let nested = fx.repo.join("nested");
    std::fs::create_dir_all(&nested).unwrap();
    write(&fx.repo, "a.txt", "edited once\n");
    let mut dup_req =
        PreProgramCaptureRequest::new("workspace.write", vec![fx.repo.clone(), nested]);
    dup_req.now_ms = Some(1_700_000_020_000);
    let dup_report = fx.svc.capture_pre_program(dup_req).await;
    assert_eq!(dup_report.captured().count(), 1);
    assert!(
        dup_report
            .outcomes
            .iter()
            .any(|o| matches!(o, RepoSnapshotOutcome::SkippedDuplicate { .. })),
        "second path inside same repo must deduplicate: {:?}",
        dup_report.outcomes
    );
}

#[tokio::test]
async fn retention_prunes_by_count_and_age_without_touching_turn_or_rescue_refs() {
    let fx = Fixture::new();
    fx.svc
        .before_run(&fx.thread, fx.cwd(), &RunId::new("run-ret"))
        .await;
    let turn0_ref = checkpoint_ref(fx.thread.as_str(), 0);
    let head_oid = git(&fx.repo, &["rev-parse", "HEAD"]).trim().to_owned();
    let rescue_ref = restore::write_rescue_ref(&fx.repo, &head_oid, 1_700_000_000_000)
        .await
        .unwrap();

    for (idx, ts) in [
        (1, 1_000_u64),
        (2, 10_000_u64),
        (3, 10_000_u64),
        (4, 12_000_u64),
    ] {
        write(&fx.repo, "a.txt", &format!("v{idx}\n"));
        let mut req = PreProgramCaptureRequest::new("process.run", vec![fx.repo.clone()]);
        req.now_ms = Some(ts);
        req.max_retained = 2;
        req.retention_ms = 5_000;
        let report = fx.svc.capture_pre_program(req).await;
        assert_eq!(report.captured().count(), 1);
    }

    let remaining = fx.svc.list_pre_program_snapshots(&fx.repo).await.unwrap();
    assert_eq!(
        remaining.len(),
        2,
        "only 2 newest within TTL must remain: {remaining:?}"
    );
    assert!(remaining[0].ref_name.ends_with("/12000"));
    assert!(remaining[1].ref_name.ends_with("/10000-1"));

    assert!(
        capture::resolve_commit(&fx.repo, &turn0_ref)
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        capture::resolve_commit(&fx.repo, &rescue_ref)
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn unborn_repo_captures_and_restores_and_invalid_refs_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("unborn");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    let svc = CheckpointService::new(dir.path().join("data"));

    let clean = svc
        .capture_pre_program(PreProgramCaptureRequest::new(
            "process.run",
            vec![repo.clone()],
        ))
        .await;
    assert!(matches!(
        &clean.outcomes[0],
        RepoSnapshotOutcome::SkippedClean { .. }
    ));

    write(&repo, "note.txt", "before shell\n");
    let mut dirty_req = PreProgramCaptureRequest::new("process.run", vec![repo.clone()]);
    dirty_req.now_ms = Some(1_700_000_030_000);
    let dirty = svc.capture_pre_program(dirty_req).await;
    let snap = dirty
        .captured()
        .next()
        .expect("unborn dirty captured")
        .clone();

    std::fs::remove_file(repo.join("note.txt")).unwrap();
    write(&repo, "extra.tmp", "junk\n");
    svc.restore_pre_program_snapshot(&repo, &repo, &snap.ref_name)
        .await
        .expect("restore unborn snapshot");
    assert_eq!(
        std::fs::read_to_string(repo.join("note.txt")).unwrap(),
        "before shell\n"
    );
    assert!(!repo.join("extra.tmp").exists());

    for bad in [
        "HEAD",
        "refs/heads/main",
        "refs/goat/pre-program/../heads/main",
        "refs/goat/pre-program/not-a-timestamp",
    ] {
        let err = svc
            .restore_pre_program_snapshot(&repo, &repo, bad)
            .await
            .unwrap_err();
        assert!(
            matches!(err, RestoreCheckpointError::MissingCheckpoint(_)),
            "expected MissingCheckpoint for {bad:?}, got {err:?}"
        );
    }
}
