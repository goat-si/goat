//! Targeted regression tests for C-Gate P1 invariants:
//! - P1 #1: Pending L1 approval preserves >10 `## History` overflow and archives it on approval.
//! - P1 #2: Crash recovery reconstructs complete revertible `Dreaming` run diffs even for files
//!   already written or retired on disk (`AlreadyWritten`) before crash, and compaction sweeps
//!   stage and record their own crash-durable revertible runs.
//! - P1 #3: Agentic part retirement is bound to its receiving page family under one store lock so
//!   a receiver failure/conflict never retires a part page.

use std::collections::BTreeSet;
use std::sync::Arc;

use chrono::Utc;
use goat2_contracts::MemoryHistoryRunKind;
use goat2_memory::EditRequest;

use super::*;

type ScriptedFuture = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<AgenticDreamOutput, DreamSemanticError>> + Send>,
>;
type ScriptedHandler = Arc<dyn Fn(AgenticDreamRequest) -> ScriptedFuture + Send + Sync>;

struct ScriptedRunner {
    handler: ScriptedHandler,
}

#[async_trait]
impl DreamAgenticRunner for ScriptedRunner {
    fn is_configured(&self) -> bool {
        true
    }

    async fn run_agentic_dream(
        &self,
        req: AgenticDreamRequest,
    ) -> Result<AgenticDreamOutput, DreamSemanticError> {
        (self.handler)(req).await
    }
}

struct ReadyPool;

#[async_trait]
impl DreamProviderPool for ReadyPool {
    fn list_candidates(&self) -> Vec<DreamProviderCandidate> {
        vec![DreamProviderCandidate {
            provider_instance_id: "codex".to_owned(),
            driver_kind: "codex".to_owned(),
            ready: true,
            authenticated: true,
            supports_tool_disabled_isolation: true,
            supports_agentic_sandbox: true,
            models: vec![DreamModelDescriptor {
                id: "gpt-6-luna".to_owned(),
                is_lightweight: is_lightweight_model_id("gpt-6-luna"),
                ..DreamModelDescriptor::default()
            }],
        }]
    }
}

fn enable_pool(svc: &MemoryService, runner: ScriptedRunner) {
    let engine = svc.dream_engine();
    engine.set_provider_pool(Arc::new(ReadyPool));
    engine.set_agentic_runner(Arc::new(runner));
    let mut cfg = DreamModelConsentConfig {
        policy: DreamModelPolicy::Auto,
        ..Default::default()
    };
    cfg.authorized_providers.insert("codex".to_owned());
    DreamModelConsentStore::new(svc.memory_root().to_path_buf())
        .save(&cfg)
        .expect("save dream consent");
}

fn seed_episodic(svc: &MemoryService, id: &str, scope: &str, project: Option<&str>, bullet: &str) {
    let shard = svc.memory_root().join("episodic/2026-12-22/home.md");
    fs::create_dir_all(shard.parent().unwrap()).unwrap();
    let proj = project
        .map(|p| format!(" · project:{p}"))
        .unwrap_or_default();
    let block = format!(
        "## 10:00 UTC · thread:t-cgate{proj}\n\
         <!-- e:{id} src:user observed:2026-12-22 scope:{scope} -->\n\
         - {bullet}\n\n"
    );
    let mut existing = fs::read_to_string(&shard).unwrap_or_default();
    existing.push_str(&block);
    fs::write(shard, existing).unwrap();
}

#[tokio::test]
async fn pending_l1_approval_preserves_history_overflow_and_archives_on_approval() {
    let tmp = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(tmp.path().to_path_buf(), "home", true, false).unwrap();

    let mut base = String::from("# Rules\n\n## Current\n- Core rule.\n\n## History\n");
    for i in 1..=9 {
        base.push_str(&format!("- [2026-11-{i:02}] Base history entry #{i}.\n"));
    }
    svc.write_file(EditRequest {
        path: "MEMORY.md".to_owned(),
        content: base.clone(),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: true,
        actor: "user".to_owned(),
        source: None,
    })
    .await
    .unwrap();

    seed_episodic(&svc, "ep-l1-hist", "shared", None, "Added new milestones.");

    // Agent proposes MEMORY.md with 14 History entries (9 existing + 5 newly added -> 4 overflow).
    let mut proposed =
        String::from("# Rules\n\n## Current\n- Core rule.\n- New rule.\n\n## History\n");
    for i in 1..=14 {
        proposed.push_str(&format!("- [2026-11-{i:02}] Base history entry #{i}.\n"));
    }
    let proposed_clone = proposed.clone();
    enable_pool(
        &svc,
        ScriptedRunner {
            handler: Arc::new(move |req| {
                let body = proposed_clone.clone();
                Box::pin(async move {
                    req.sandbox
                        .propose_edit("MEMORY.md".to_owned(), body, Some("update L1".to_owned()))
                        .await
                        .map_err(|reason| DreamSemanticError::ModelFailure { reason })?;
                    Ok(AgenticDreamOutput {
                        staged_edits: req.sandbox.snapshot_staged_edits(),
                        turns: 1,
                        tool_calls: req.sandbox.tool_call_count(),
                        duration_ms: 50,
                        input_tokens: Some(300),
                        output_tokens: Some(100),
                        summary: Some("Staged L1 with 14 history entries".to_owned()),
                    })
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
        .expect("stage pending L1");
    assert_eq!(staged.pending_l1_approvals.len(), 1);
    // Proposal keeps all 14 entries until approved; `.archive/MEMORY.md` does not exist yet.
    assert!(
        staged.pending_l1_approvals[0]
            .proposed_content
            .contains("Base history entry #1.")
    );
    assert!(!svc.memory_root().join(".archive/MEMORY.md").exists());

    let run_id = staged.pending_l1_approvals[0].run_id.clone();
    let approved = svc
        .approve_pending_l1_approval(Some(run_id))
        .await
        .expect("approve L1");
    assert!(approved.applied);

    // Active MEMORY.md keeps the newest 10 (#5..=#14); #1..=#4 were archived to `.archive/MEMORY.md`!
    let live = svc.read_file("MEMORY.md".to_owned(), false).await.unwrap();
    assert!(!live.content.contains("Base history entry #4."));
    assert!(live.content.contains("Base history entry #5."));
    assert!(live.content.contains("Base history entry #14."));

    let archive = fs::read_to_string(svc.memory_root().join(".archive/MEMORY.md")).unwrap();
    assert!(archive.contains("Base history entry #1."));
    assert!(archive.contains("Base history entry #4."));
    assert!(!archive.contains("Base history entry #5."));
}

#[tokio::test]
async fn crash_recovery_reconstructs_already_written_and_retired_files_into_revertible_run() {
    let tmp = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(tmp.path().to_path_buf(), "home", true, false).unwrap();

    let main_base = "---\nkind: concepts\ntitle: Crash\n---\n# Crash\n\n## Current\n\
        - Base fact.\n\nContinued in: [part 2](crash/part-2.md)\n";
    let p2_base = "---\nkind: concepts\ntitle: Crash (part 2)\nparent: concepts/crash.md\n---\n\n\
        Continued from: [Crash](../crash.md)\n\n## Current\n- Stale part 2 note.\n";
    let main_res = svc
        .write_file(EditRequest {
            path: "concepts/crash.md".to_owned(),
            content: main_base.to_owned(),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: true,
            actor: "user".to_owned(),
            source: None,
        })
        .await
        .unwrap();
    let p2_res = svc
        .write_file(EditRequest {
            path: "concepts/crash/part-2.md".to_owned(),
            content: p2_base.to_owned(),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: true,
            actor: "user".to_owned(),
            source: None,
        })
        .await
        .unwrap();

    let main_after = "---\nkind: concepts\ntitle: Crash\n---\n# Crash\n\n## Current\n\
        - Base fact.\n- Consolidated fact.\n";
    let plans = vec![
        CandidateFilePlan {
            path: "concepts/crash.md".to_owned(),
            is_l1: false,
            base_content: main_base.to_owned(),
            base_revision: Some(main_res.revision),
            base_sha256: sha256_str_hex(main_base),
            new_content: main_after.to_owned(),
            facts_added: 1,
            facts_moved_to_history: 0,
            facts_removed: 0,
            family: Some("concepts/crash.md".to_owned()),
            family_order: 1,
            gate: None,
            allow_shrink: true,
            archived_demoted_keys: BTreeSet::new(),
            archive_deps: BTreeSet::new(),
            archive_entries: Vec::new(),
            retire: false,
        },
        CandidateFilePlan {
            path: "concepts/crash/part-2.md".to_owned(),
            is_l1: false,
            base_content: p2_base.to_owned(),
            base_revision: Some(p2_res.revision),
            base_sha256: sha256_str_hex(p2_base),
            new_content: String::new(),
            facts_added: 0,
            facts_moved_to_history: 0,
            facts_removed: 1,
            family: Some("concepts/crash.md".to_owned()),
            family_order: 100,
            gate: None,
            allow_shrink: true,
            archived_demoted_keys: BTreeSet::new(),
            archive_deps: BTreeSet::new(),
            archive_entries: Vec::new(),
            retire: true,
        },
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

    // Simulate BOTH writes landing on disk via `write_family_v2` (with pre-images pinned) and then
    // crashing BEFORE `.history/runs.jsonl` is written and BEFORE manifest cleanup!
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
    drop(sess); // Crash! Manifest remains in `Committing`, runs.jsonl has no entry yet!

    assert!(
        svc.list_history_runs(Some(10), Some(MemoryHistoryRunKind::Dreaming))
            .await
            .unwrap()
            .is_empty()
    );

    // Boot recovery sees `AlreadyWritten` for BOTH files, reconstructs complete diffs from
    // `before_rel` + `base_revision`, and publishes a single revertible `Dreaming` run!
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
        .expect("recovered run must be published even when all entries were AlreadyWritten");
    assert!(run.revertible);
    assert_eq!(run.files.len(), 2);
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

    // 1-click revert restores BOTH the modified main page AND the already-retired part page!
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
    assert_eq!(
        svc.read_file("concepts/crash.md".to_owned(), false)
            .await
            .unwrap()
            .content,
        main_base
    );
    assert_eq!(
        svc.read_file("concepts/crash/part-2.md".to_owned(), false)
            .await
            .unwrap()
            .content,
        p2_base
    );
}

#[tokio::test]
async fn agentic_part_retirement_aborts_when_receiving_main_page_conflicts() {
    let tmp = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(tmp.path().to_path_buf(), "home", true, false).unwrap();

    let main_seed = "---\nkind: projects\ntitle: Beta\n---\n# Beta\n\n## Current\n\
        - Base beta rule.\n\nContinued in: [part 2](beta/part-2.md)\n";
    let p2_seed = "---\nkind: projects\ntitle: Beta (part 2)\nparent: projects/beta.md\n---\n\n\
        Continued from: [Beta](../beta.md)\n\n## Current\n- Important migrated fact.\n";
    svc.write_file(EditRequest {
        path: "projects/beta.md".to_owned(),
        content: main_seed.to_owned(),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: true,
        actor: "user".to_owned(),
        source: None,
    })
    .await
    .unwrap();
    svc.write_file(EditRequest {
        path: "projects/beta/part-2.md".to_owned(),
        content: p2_seed.to_owned(),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: true,
        actor: "user".to_owned(),
        source: None,
    })
    .await
    .unwrap();

    seed_episodic(
        &svc,
        "ep-beta-1",
        "project",
        Some("beta"),
        "Merge beta part-2 into beta main.",
    );

    let svc_for_conflict = Arc::clone(&svc);
    enable_pool(
        &svc,
        ScriptedRunner {
            handler: Arc::new(move |req| {
                let svc_inner = Arc::clone(&svc_for_conflict);
                Box::pin(async move {
                    // Agent stages moving fact into main page + retiring part-2.
                    req.sandbox
                        .propose_edit(
                            "projects/beta.md".to_owned(),
                            "---\nkind: projects\ntitle: Beta\n---\n# Beta\n\n## Current\n\
                             - Base beta rule.\n\
                             - Important migrated fact.\n"
                                .to_owned(),
                            Some("Merge part-2 into main".to_owned()),
                        )
                        .await
                        .map_err(|reason| DreamSemanticError::ModelFailure { reason })?;
                    req.sandbox
                        .propose_edit(
                            "projects/beta/part-2.md".to_owned(),
                            String::new(),
                            Some("Retire emptied part-2".to_owned()),
                        )
                        .await
                        .map_err(|reason| DreamSemanticError::ModelFailure { reason })?;

                    // Simulate concurrent user edit on receiving `projects/beta.md` right before
                    // Gate/Commit!
                    svc_inner
                        .write_file(EditRequest {
                            path: "projects/beta.md".to_owned(),
                            content:
                                "---\nkind: projects\ntitle: Beta\n---\n# Beta\n\n## Current\n\
                                      - Base beta rule.\n\
                                      - User concurrent edit.\n\n\
                                      Continued in: [part 2](beta/part-2.md)\n"
                                    .to_owned(),
                            base_revision: None,
                            require_base_if_exists: false,
                            allow_shrink: true,
                            actor: "user".to_owned(),
                            source: None,
                        })
                        .await
                        .unwrap();

                    Ok(AgenticDreamOutput {
                        staged_edits: req.sandbox.snapshot_staged_edits(),
                        turns: 1,
                        tool_calls: req.sandbox.tool_call_count(),
                        duration_ms: 60,
                        input_tokens: Some(400),
                        output_tokens: Some(120),
                        summary: Some("Attempted beta compaction".to_owned()),
                    })
                })
            }),
        },
    );

    let _outcome = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            ..Default::default()
        })
        .await
        .expect("dream run finishes gracefully on receiver conflict");

    // Because receiving `projects/beta.md` conflicted, `projects/beta/part-2.md` MUST NOT be
    // retired!
    assert!(
        svc.memory_root().join("projects/beta/part-2.md").exists(),
        "retiring part-2 must be aborted when its receiving main page fails/conflicts"
    );
    let p2_live = svc
        .read_file("projects/beta/part-2.md".to_owned(), false)
        .await
        .unwrap();
    assert!(p2_live.content.contains("Important migrated fact."));
}

#[tokio::test]
async fn forget_scrubs_staged_base_preimages_manifests_and_blocks_recovery_resurrection() {
    let tmp = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(tmp.path().to_path_buf(), "home", true, false).unwrap();

    let keep_base = "# Keep\n\n## Current\n- Unrelated retained fact.\n";
    let secret_base =
        "# Sensitive\n\n## Current\n- SECRET_FORGET_STAGED_TOKEN_991.\n- Other fact.\n";
    let keep_res = svc
        .write_file(EditRequest {
            path: "concepts/keep.md".to_owned(),
            content: keep_base.to_owned(),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: true,
            actor: "user".to_owned(),
            source: None,
        })
        .await
        .unwrap();
    let secret_res = svc
        .write_file(EditRequest {
            path: "concepts/sensitive.md".to_owned(),
            content: secret_base.to_owned(),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: true,
            actor: "user".to_owned(),
            source: None,
        })
        .await
        .unwrap();

    let keep_after = "# Keep\n\n## Current\n- Unrelated retained fact.\n- Newly merged fact.\n";
    let secret_after =
        "# Sensitive\n\n## Current\n- SECRET_FORGET_STAGED_TOKEN_991.\n- Other fact.\n- Extra.\n";
    let plans = vec![
        CandidateFilePlan {
            path: "concepts/keep.md".to_owned(),
            is_l1: false,
            base_content: keep_base.to_owned(),
            base_revision: Some(keep_res.revision),
            base_sha256: sha256_str_hex(keep_base),
            new_content: keep_after.to_owned(),
            facts_added: 1,
            facts_moved_to_history: 0,
            facts_removed: 0,
            family: None,
            family_order: 0,
            gate: None,
            allow_shrink: true,
            archived_demoted_keys: BTreeSet::new(),
            archive_deps: BTreeSet::new(),
            archive_entries: Vec::new(),
            retire: false,
        },
        CandidateFilePlan {
            path: "concepts/sensitive.md".to_owned(),
            is_l1: false,
            base_content: secret_base.to_owned(),
            base_revision: Some(secret_res.revision),
            base_sha256: sha256_str_hex(secret_base),
            new_content: secret_after.to_owned(),
            facts_added: 1,
            facts_moved_to_history: 0,
            facts_removed: 0,
            family: None,
            family_order: 0,
            gate: None,
            allow_shrink: true,
            archived_demoted_keys: BTreeSet::new(),
            archive_deps: BTreeSet::new(),
            archive_entries: vec![vec!["- SECRET_FORGET_STAGED_TOKEN_991.".to_owned()]],
            retire: false,
        },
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

    // Read the exact staged & base-preimage relative paths from manifest.json before `forget`.
    let before_manifest: DreamStagingManifest =
        serde_json::from_str(&fs::read_to_string(staging_dir.join("manifest.json")).unwrap())
            .unwrap();
    let sens_staged_rel = before_manifest.entries[1].staged_rel.clone();
    let sens_before_rel = before_manifest.entries[1]
        .before_rel
        .clone()
        .expect("before_rel must be populated");
    assert!(staging_dir.join(&sens_before_rel).exists());
    assert!(staging_dir.join(&sens_staged_rel).exists());

    // Execute permanent `forget` while the `Committing` manifest is on disk.
    svc.forget(goat2_memory::ForgetRequest {
        path: None,
        memory_id: None,
        source_id: None,
        sentence: Some("SECRET_FORGET_STAGED_TOKEN_991".to_owned()),
        actor: "user".to_owned(),
        caller_thread_id: None,
    })
    .await
    .unwrap();

    // Both the staged proposal AND staged base pre-image for the forgotten entry must be gone,
    // and manifest.json must no longer contain the forgotten phrase!
    assert!(!staging_dir.join(&sens_before_rel).exists());
    assert!(!staging_dir.join(&sens_staged_rel).exists());
    let manifest_raw = fs::read_to_string(staging_dir.join("manifest.json")).unwrap();
    assert!(!manifest_raw.contains("SECRET_FORGET_STAGED_TOKEN_991"));

    // Boot recovery rolls forward the unrelated entry cleanly and NEVER resurrects the forgotten
    // phrase!
    svc.recover_incomplete_dreams().await.unwrap();
    let keep_live = svc
        .read_file("concepts/keep.md".to_owned(), false)
        .await
        .unwrap();
    assert!(keep_live.content.contains("Newly merged fact."));
    let sens_live = svc
        .read_file("concepts/sensitive.md".to_owned(), false)
        .await
        .unwrap();
    assert!(!sens_live.content.contains("SECRET_FORGET_STAGED_TOKEN_991"));
}

#[test]
fn cross_session_batch_binds_retiring_family_across_separate_accept_calls() {
    let mut batch = super::transaction::agentic::AgenticBatch::default();
    batch.plans.push(CandidateFilePlan {
        path: "projects/gamma.md".to_owned(),
        is_l1: false,
        base_content: "# Gamma\n".to_owned(),
        base_revision: None,
        base_sha256: sha256_str_hex("# Gamma\n"),
        new_content: "# Gamma\n- Merged.\n".to_owned(),
        facts_added: 1,
        facts_moved_to_history: 0,
        facts_removed: 0,
        family: None,
        family_order: 1,
        gate: None,
        allow_shrink: true,
        archived_demoted_keys: BTreeSet::new(),
        archive_deps: BTreeSet::new(),
        archive_entries: Vec::new(),
        retire: false,
    });
    batch.plans.push(CandidateFilePlan {
        path: "projects/gamma/part-2.md".to_owned(),
        is_l1: false,
        base_content: "## Current\n- Old.\n".to_owned(),
        base_revision: None,
        base_sha256: sha256_str_hex("## Current\n- Old.\n"),
        new_content: String::new(),
        facts_added: 0,
        facts_moved_to_history: 0,
        facts_removed: 1,
        family: None,
        family_order: 100,
        gate: None,
        allow_shrink: true,
        archived_demoted_keys: BTreeSet::new(),
        archive_deps: BTreeSet::new(),
        archive_entries: Vec::new(),
        retire: true,
    });

    batch.bind_retiring_families();
    assert_eq!(batch.plans[0].family.as_deref(), Some("projects/gamma.md"));
    assert_eq!(batch.plans[1].family.as_deref(), Some("projects/gamma.md"));
    assert!(batch.plans[0].family_order < batch.plans[1].family_order);
}
