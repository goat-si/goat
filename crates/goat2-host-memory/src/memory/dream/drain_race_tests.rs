//! Races around the automatic L1 drain (approval setting, Home leadership, a busy run slot) and the
//! dream session count of remote episodic appends.

use super::*;
use goat2_contracts::{MemoryForgetTarget, MemoryHlc, MemoryOpKind, MemorySyncOp};
use std::sync::Weak;
use std::sync::atomic::AtomicUsize;

const RULE: &str = "Always run cargo fmt before opening a pull request.";

fn open_home() -> (tempfile::TempDir, Arc<MemoryService>) {
    let dir = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, true).unwrap();
    (dir, svc)
}

fn stage_pending_rule(svc: &MemoryService) {
    stage_pending_rule_at(svc, Utc::now());
}

fn stage_pending_rule_at(svc: &MemoryService, at: DateTime<Utc>) {
    svc.dream_engine()
        .write_pending_l1_approvals(
            &[PendingL1Approval {
                run_id: "dream-pending".into(),
                at: at.to_rfc3339(),
                base_sha256: sha256_str_hex(""),
                path: Some("MEMORY.md".into()),
                proposed_content: format!("# Global Operating Rules\n\n- {RULE}\n"),
                unified_diff: "+ rule".into(),
            }],
            false,
        )
        .unwrap();
}

fn leader(is_leader: bool) -> DreamLeaderStatus {
    DreamLeaderStatus {
        is_leader,
        leader_device: Some("home-mac".into()),
        raft_term: None,
        reason: "race_test".into(),
    }
}

#[tokio::test]
async fn a_drain_that_loses_home_before_its_write_keeps_the_proposal() {
    struct LosesHome(AtomicUsize);
    #[async_trait]
    impl DreamLeaderOracle for LosesHome {
        async fn leader_status(&self) -> DreamLeaderStatus {
            leader(self.0.fetch_add(1, Ordering::SeqCst) == 0)
        }
    }

    let (_dir, svc) = open_home();
    stage_pending_rule(&svc);
    svc.dream_engine()
        .set_leader_oracle(Arc::new(LosesHome(AtomicUsize::new(0))));
    let applied = svc
        .dream_engine()
        .drain_pending_l1_for_auto_apply(&svc, Utc::now(), false)
        .await
        .unwrap();
    assert_eq!(applied, 0);
    assert!(svc.read_file("MEMORY.md".into(), false).await.is_err());
    assert_eq!(svc.dream_engine().pending_l1_approvals().unwrap().len(), 1);
}

#[tokio::test]
async fn a_drain_waits_for_the_running_dream_instead_of_giving_up() {
    let (_dir, svc) = open_home();
    stage_pending_rule(&svc);
    let running = svc.dream_engine().try_admit().unwrap();
    let worker = Arc::clone(&svc);
    let drain = tokio::spawn(async move {
        worker
            .dream_engine()
            .drain_pending_l1_for_auto_apply(&worker, Utc::now(), false)
            .await
    });
    // On this current-thread runtime the drain runs until it waits for the slot.
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }
    drop(running);
    assert_eq!(drain.await.unwrap().unwrap(), 1);
    let page = svc.read_file("MEMORY.md".into(), false).await.unwrap();
    assert!(page.content.contains(RULE));
}

#[tokio::test]
async fn a_proposal_that_expires_while_the_drain_waits_is_not_applied() {
    let (_dir, svc) = open_home();
    let toggled_at = Utc::now() - chrono::Duration::days(8);
    stage_pending_rule_at(&svc, toggled_at);
    let applied = svc
        .dream_engine()
        .drain_pending_l1_for_auto_apply(&svc, toggled_at, false)
        .await
        .unwrap();
    assert_eq!(applied, 0);
    assert!(svc.read_file("MEMORY.md".into(), false).await.is_err());
    assert!(
        svc.dream_engine()
            .pending_l1_approvals()
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn a_dream_does_not_commit_l1_once_approval_was_turned_on() {
    struct ApprovalOnAtCommit(Weak<MemoryService>);
    #[async_trait]
    impl DreamLeaderOracle for ApprovalOnAtCommit {
        async fn leader_status(&self) -> DreamLeaderStatus {
            if let Some(svc) = self.0.upgrade()
                && svc.dream_engine().current_stage() == Some(DreamStage::Commit)
            {
                svc.update_settings_v2(
                    true,
                    true,
                    MemoryEpisodicRetention::Days90,
                    true,
                    true,
                    true,
                );
            }
            leader(true)
        }
    }

    let (_dir, svc) = open_home();
    let shards = svc.memory_root().join("episodic/2026-12-26");
    fs::create_dir_all(&shards).unwrap();
    fs::write(
        shards.join("home-mac.md"),
        format!(
            "# Episodic Log — 2026-12-26 (device: home-mac)\n\n## 10:00 UTC · thread:t1\n\
             <!-- e:01JRACE000000000000000001 src:user observed:2026-12-26 scope:shared -->\n- {RULE}\n"
        ),
    )
    .unwrap();
    svc.dream_engine()
        .set_leader_oracle(Arc::new(ApprovalOnAtCommit(Arc::downgrade(&svc))));
    let run = |require_l1_approval| TransactionalDreamOptions {
        force: true,
        require_l1_approval,
        model_policy: Some(DreamModelPolicy::DeterministicOnly),
        ..Default::default()
    };
    let raced = svc.run_transactional_dream_now(run(false)).await.unwrap();
    assert!(svc.dream_require_l1_approval());
    assert!(svc.read_file("MEMORY.md".into(), false).await.is_err());
    assert_eq!(raced.entries_consumed, 0);

    // The next run proposes the same rule for review.
    let next = svc.run_transactional_dream_now(run(true)).await.unwrap();
    assert_eq!(next.pending_l1_approvals.len(), 1);
    assert!(svc.read_file("MEMORY.md".into(), false).await.is_err());
}

#[tokio::test]
async fn remote_appends_count_once_when_applied_also_when_they_arrive_out_of_order() {
    let append = |seq: u64| MemorySyncOp {
        op_id: format!("op-{seq}"),
        origin: "laptop".into(),
        seq,
        hlc: MemoryHlc {
            ms: 1_798_279_200_000 + seq,
            c: 0,
        },
        kind: MemoryOpKind::AppendEpisodic,
        path: "episodic/2026-12-26/laptop.md".into(),
        content_sha256: None,
        base_hlc: None,
        base_origin: None,
        body: Some(format!(
            "## 10:0{seq} UTC · thread:t{seq}\n<!-- e:01JREMOTE000000000000000{seq} src:user observed:2026-12-26 scope:shared -->\n- Remote note {seq}.\n"
        )),
        forget_target: None,
    };
    let (_dir, svc) = open_home();
    let sessions = || {
        let cursor = svc.dream_engine().cursor_store().load().unwrap();
        cursor.completed_sessions_since_dream
    };
    svc.apply_remote_ops(vec![append(2), append(3)])
        .await
        .unwrap();
    assert_eq!(sessions(), 0, "buffered appends are not applied yet");
    svc.apply_remote_ops(vec![append(1)]).await.unwrap();
    assert_eq!(
        sessions(),
        3,
        "the missing append applies the buffered ones"
    );
    svc.apply_remote_ops(vec![append(1), append(2), append(4)])
        .await
        .unwrap();
    assert_eq!(sessions(), 4, "replayed appends do not count again");
    let repeated = MemorySyncOp {
        body: append(1).body,
        ..append(5)
    };
    svc.apply_remote_ops(vec![repeated, append(6)])
        .await
        .unwrap();
    assert_eq!(sessions(), 5, "an append that adds nothing does not count");
    let forget = MemorySyncOp {
        kind: MemoryOpKind::Forget,
        body: None,
        forget_target: Some(MemoryForgetTarget {
            tombstone_id: "forget-1".into(),
            memory_id: None,
            sentence: Some("Remote note 1.".into()),
            source_id: None,
            path: None,
        }),
        ..append(7)
    };
    let (outcome, _) = svc.apply_remote_ops(vec![forget]).await.unwrap();
    assert_eq!(outcome.written_paths, ["episodic/2026-12-26/laptop.md"]);
    assert_eq!(sessions(), 5, "forgetting an entry is not a session");
}
