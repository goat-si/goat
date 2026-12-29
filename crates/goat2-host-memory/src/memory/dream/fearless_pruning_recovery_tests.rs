//! Targeted regression tests for Fearless Pruning C-Gate P1 invariants:
//! pending L1 history overflow archival, AlreadyWritten crash-recovery run reconstruction,
//! receiver-conflict part-retirement abort, forget scrubbing of staged preimages, and cross-session
//! family binding.

use std::sync::Arc;

use chrono::Utc;
use goat2_contracts::MemoryHistoryRunKind;
use goat2_memory::EditRequest;

use super::fearless_pruning_tests::{
    ScriptedAgenticRunner, candidate_plan, enable_agentic_pool, ok_output, open_home,
    seed_episodic_note,
};
use super::tests::{read_doc, write_doc};
use super::*;

#[tokio::test]
async fn pending_l1_approval_preserves_history_overflow_and_archives_on_approval() {
    let (_tmp, svc) = open_home();
    let mut base = String::from("# Rules\n\n## Current\n- Core rule.\n\n## History\n");
    for i in 1..=9 {
        base.push_str(&format!("- [2026-11-{i:02}] Base history entry #{i}.\n"));
    }
    write_doc(&svc, "MEMORY.md", &base).await;
    seed_episodic_note(&svc, "ep-l1-hist", "shared", None, "Added new milestones.");

    let mut proposed =
        String::from("# Rules\n\n## Current\n- Core rule.\n- New rule.\n\n## History\n");
    for i in 1..=14 {
        proposed.push_str(&format!("- [2026-11-{i:02}] Base history entry #{i}.\n"));
    }
    let proposed_ref = proposed.clone();
    enable_agentic_pool(
        &svc,
        ScriptedAgenticRunner {
            handler: Arc::new(move |req| {
                let body = proposed_ref.clone();
                Box::pin(async move {
                    req.sandbox
                        .propose_edit("MEMORY.md".to_owned(), body, Some("update L1".to_owned()))
                        .await
                        .map_err(|reason| DreamSemanticError::ModelFailure { reason })?;
                    Ok(ok_output(&req.sandbox, "Staged L1 with 14 history entries"))
                })
            }),
        },
    );

    let staged = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            require_l1_approval: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(staged.pending_l1_approvals.len(), 1);
    assert!(
        staged.pending_l1_approvals[0]
            .proposed_content
            .contains("Base history entry #1.")
    );
    assert!(!svc.memory_root().join(".archive/MEMORY.md").exists());

    let run_id = staged.pending_l1_approvals[0].run_id.clone();
    assert!(
        svc.approve_pending_l1_approval(Some(run_id))
            .await
            .unwrap()
            .applied
    );

    let live = read_doc(&svc, "MEMORY.md").await;
    assert!(
        !live.contains("Base history entry #4.")
            && live.contains("Base history entry #5.")
            && live.contains("Base history entry #14.")
    );
    let archive = fs::read_to_string(svc.memory_root().join(".archive/MEMORY.md")).unwrap();
    assert!(
        archive.contains("Base history entry #1.")
            && archive.contains("Base history entry #4.")
            && !archive.contains("Base history entry #5.")
    );
}

#[tokio::test]
async fn crash_recovery_reconstructs_already_written_and_retired_files_into_revertible_run() {
    let (_tmp, svc) = open_home();
    let main_base = "---\nkind: concepts\ntitle: Crash\n---\n# Crash\n\n## Current\n- Base fact.\n\nContinued in: [part 2](crash/part-2.md)\n";
    let p2_base = "---\nkind: concepts\ntitle: Crash (part 2)\nparent: concepts/crash.md\n---\n\nContinued from: [Crash](../crash.md)\n\n## Current\n- Stale part 2 note.\n";
    let main_res = write_doc(&svc, "concepts/crash.md", main_base).await;
    let p2_res = write_doc(&svc, "concepts/crash/part-2.md", p2_base).await;

    let main_after = "---\nkind: concepts\ntitle: Crash\n---\n# Crash\n\n## Current\n- Base fact.\n- Consolidated fact.\n";
    let plans = vec![
        candidate_plan(
            "concepts/crash.md",
            main_base,
            Some(main_res.revision),
            main_after,
            Some("concepts/crash.md"),
            1,
            false,
        ),
        candidate_plan(
            "concepts/crash/part-2.md",
            p2_base,
            Some(p2_res.revision),
            "",
            Some("concepts/crash.md"),
            100,
            true,
        ),
    ];

    let mut sess = DiskStagingSession::materialize_to_disk(
        svc.memory_root(),
        "dream-crash-after-write",
        42,
        &format_rfc3339(Utc::now()),
        &plans,
    )
    .unwrap();
    sess.mark_committing().unwrap();

    let writes: Vec<FamilyWrite> = plans
        .iter()
        .map(|p| FamilyWrite {
            req: EditRequest {
                path: p.path.clone(),
                content: p.new_content.clone(),
                base_revision: None,
                require_base_if_exists: false,
                allow_shrink: true,
                actor: DREAM_ACTOR.to_owned(),
                source: Some("dream:dream-crash-after-write".to_owned()),
            },
            base_sha256: p.base_sha256.clone(),
            new_sha256: if p.retire {
                sha256_str_hex("")
            } else {
                sha256_str_hex(&p.new_content)
            },
            archive_entries: Vec::new(),
            retire: p.retire,
        })
        .collect();
    svc.write_family_v2(writes, dream_commit_write_options())
        .await
        .unwrap();
    drop(sess);

    assert!(
        svc.list_history_runs(Some(10), Some(MemoryHistoryRunKind::Dreaming))
            .await
            .unwrap()
            .is_empty()
    );

    let rec = svc.recover_incomplete_dreams().await.unwrap();
    assert!(
        rec.rolled_forward_runs
            .contains(&"dream-crash-after-write".to_owned())
    );
    let runs = svc
        .list_history_runs(Some(10), Some(MemoryHistoryRunKind::Dreaming))
        .await
        .unwrap();
    let run = runs
        .iter()
        .find(|r| r.run_id == "dream-crash-after-write")
        .unwrap();
    assert!(run.revertible && run.files.len() == 2);
    assert!(
        run.files
            .iter()
            .any(|f| f.path == "concepts/crash.md" && f.before_revision.is_some())
    );
    assert!(
        run.files
            .iter()
            .any(|f| f.path == "concepts/crash/part-2.md"
                && f.before_revision.is_some()
                && f.after_revision.is_none())
    );

    let revert = svc.revert_run(run.run_id.clone(), None).await.unwrap();
    assert!(
        revert
            .restored_files
            .contains(&"concepts/crash.md".to_owned())
    );
    assert!(
        revert
            .restored_files
            .contains(&"concepts/crash/part-2.md".to_owned())
    );
    assert_eq!(read_doc(&svc, "concepts/crash.md").await, main_base);
    assert_eq!(read_doc(&svc, "concepts/crash/part-2.md").await, p2_base);
}

#[tokio::test]
async fn agentic_part_retirement_aborts_when_receiving_main_page_conflicts() {
    let (_tmp, svc) = open_home();
    let main_seed = "---\nkind: projects\ntitle: Beta\n---\n# Beta\n\n## Current\n- Base beta rule.\n\nContinued in: [part 2](beta/part-2.md)\n";
    let p2_seed = "---\nkind: projects\ntitle: Beta (part 2)\nparent: projects/beta.md\n---\n\nContinued from: [Beta](../beta.md)\n\n## Current\n- Important migrated fact.\n";
    write_doc(&svc, "projects/beta.md", main_seed).await;
    write_doc(&svc, "projects/beta/part-2.md", p2_seed).await;
    seed_episodic_note(
        &svc,
        "ep-beta-1",
        "project",
        Some("beta"),
        "Merge beta part-2 into beta main.",
    );

    let svc_conflict = Arc::clone(&svc);
    enable_agentic_pool(
        &svc,
        ScriptedAgenticRunner {
            handler: Arc::new(move |req| {
                let svc_inner = Arc::clone(&svc_conflict);
                Box::pin(async move {
                    req.sandbox
                        .propose_edit("projects/beta.md".to_owned(), "---\nkind: projects\ntitle: Beta\n---\n# Beta\n\n## Current\n- Base beta rule.\n- Important migrated fact.\n".to_owned(), None)
                        .await
                        .map_err(|reason| DreamSemanticError::ModelFailure { reason })?;
                    req.sandbox
                        .propose_edit("projects/beta/part-2.md".to_owned(), String::new(), None)
                        .await
                        .map_err(|reason| DreamSemanticError::ModelFailure { reason })?;
                    write_doc(
                        &svc_inner,
                        "projects/beta.md",
                        "---\nkind: projects\ntitle: Beta\n---\n# Beta\n\n## Current\n- Base beta rule.\n- User concurrent edit.\n\nContinued in: [part 2](beta/part-2.md)\n",
                    )
                    .await;
                    Ok(ok_output(&req.sandbox, "Attempted beta compaction"))
                })
            }),
        },
    );

    let _ = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(svc.memory_root().join("projects/beta/part-2.md").exists());
    assert!(
        read_doc(&svc, "projects/beta/part-2.md")
            .await
            .contains("Important migrated fact.")
    );
}

#[tokio::test]
async fn forget_scrubs_staged_base_preimages_manifests_and_blocks_recovery_resurrection() {
    let (_tmp, svc) = open_home();
    let keep_base = "# Keep\n\n## Current\n- Unrelated retained fact.\n";
    let secret_base =
        "# Sensitive\n\n## Current\n- SECRET_FORGET_STAGED_TOKEN_991.\n- Other fact.\n";
    let keep_res = write_doc(&svc, "concepts/keep.md", keep_base).await;
    let secret_res = write_doc(&svc, "concepts/sensitive.md", secret_base).await;

    let mut sens_plan = candidate_plan(
        "concepts/sensitive.md",
        secret_base,
        Some(secret_res.revision),
        "# Sensitive\n\n## Current\n- SECRET_FORGET_STAGED_TOKEN_991.\n- Other fact.\n- Extra.\n",
        None,
        0,
        false,
    );
    sens_plan.archive_entries = vec![vec!["- SECRET_FORGET_STAGED_TOKEN_991.".to_owned()]];
    let plans = vec![
        candidate_plan(
            "concepts/keep.md",
            keep_base,
            Some(keep_res.revision),
            "# Keep\n\n## Current\n- Unrelated retained fact.\n- Newly merged fact.\n",
            None,
            0,
            false,
        ),
        sens_plan,
    ];

    let mut sess = DiskStagingSession::materialize_to_disk(
        svc.memory_root(),
        "dream-forget-race",
        7,
        &format_rfc3339(Utc::now()),
        &plans,
    )
    .unwrap();
    sess.mark_committing().unwrap();
    let staging_dir = sess.staging_dir().to_path_buf();
    drop(sess);

    let before: DreamStagingManifest =
        serde_json::from_str(&fs::read_to_string(staging_dir.join("manifest.json")).unwrap())
            .unwrap();
    let sens_staged_rel = before.entries[1].staged_rel.clone();
    let sens_before_rel = before.entries[1].before_rel.clone().expect("before_rel");
    assert!(
        staging_dir.join(&sens_before_rel).exists() && staging_dir.join(&sens_staged_rel).exists()
    );

    svc.forget(goat2_memory::ForgetRequest {
        sentence: Some("SECRET_FORGET_STAGED_TOKEN_991".to_owned()),
        actor: "user".to_owned(),
        ..Default::default()
    })
    .await
    .unwrap();

    assert!(
        !staging_dir.join(&sens_before_rel).exists()
            && !staging_dir.join(&sens_staged_rel).exists()
    );
    assert!(
        !fs::read_to_string(staging_dir.join("manifest.json"))
            .unwrap()
            .contains("SECRET_FORGET_STAGED_TOKEN_991")
    );

    svc.recover_incomplete_dreams().await.unwrap();
    assert!(
        read_doc(&svc, "concepts/keep.md")
            .await
            .contains("Newly merged fact.")
    );
    assert!(
        !read_doc(&svc, "concepts/sensitive.md")
            .await
            .contains("SECRET_FORGET_STAGED_TOKEN_991")
    );
}

#[test]
fn cross_session_batch_binds_retiring_family_across_separate_accept_calls() {
    let mut batch = super::transaction::agentic::AgenticBatch::default();
    batch.plans.push(candidate_plan(
        "projects/gamma.md",
        "# Gamma\n",
        None,
        "# Gamma\n- Merged.\n",
        None,
        1,
        false,
    ));
    batch.plans.push(candidate_plan(
        "projects/gamma/part-2.md",
        "## Current\n- Old.\n",
        None,
        "",
        None,
        100,
        true,
    ));
    batch.bind_retiring_families();
    assert_eq!(batch.plans[0].family.as_deref(), Some("projects/gamma.md"));
    assert_eq!(batch.plans[1].family.as_deref(), Some("projects/gamma.md"));
    assert!(batch.plans[0].family_order < batch.plans[1].family_order);
}
