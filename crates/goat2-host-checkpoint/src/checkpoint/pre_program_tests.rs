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

    // Mid-turn edits made before a later destructive shell call in the same turn.
    write(&fx.repo, "a.txt", "mid-turn valuable edit\n");
    write(&fx.repo, "draft.txt", "new mid-turn file\n");
    write(&fx.repo, "debug.log", "keep ignored log\n");
    std::fs::remove_file(fx.repo.join("gone.txt")).unwrap();

    // Capture with a normal tool name and verify secret-bearing raw input collapses to fallback.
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
    assert_eq!(leaked_snap.tool_name, PRE_PROGRAM_FALLBACK_TOOL);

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

    // Inspect commit messages and reflog entries for both refs: zero secrets or command text.
    for ref_name in [&leaked_snap.ref_name, &snap.ref_name] {
        let msg = git(&fx.repo, &["log", "-1", "--format=%B", ref_name]);
        let reflog = git(&fx.repo, &["reflog", "show", "--format=%gs", ref_name]);
        let log_file = fx.repo.join(".git").join("logs").join(ref_name);
        let raw_log = std::fs::read_to_string(&log_file).expect("reflog file created");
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
        "new mid-turn file\n"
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
    req.timeout_per_repo = Duration::from_millis(250);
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

    // Clean git repo + plain non-git folder -> both no-op, zero shadow repo created.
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

    // Even if a shadow git dir is attached to the plain folder, pre-program stays a real-only no-op.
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

    // Duplicate candidate paths resolving to the same repo root capture only once.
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

    // Capture three snapshots (including a same-ms collision) with max_retained = 2, ttl = 5_000.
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
    assert_eq!(
        remaining[0].ref_name,
        format!("{PRE_PROGRAM_REF_PREFIX}12000")
    );
    assert_eq!(
        remaining[1].ref_name,
        format!("{PRE_PROGRAM_REF_PREFIX}10000-1")
    );

    // Turn checkpoint and revert-rescue refs must be completely untouched.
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

    // Clean unborn repo is a no-op.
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

    // Dirty unborn repo captures and restores cleanly.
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

    // Arbitrary or traversal ref names must be rejected.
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
