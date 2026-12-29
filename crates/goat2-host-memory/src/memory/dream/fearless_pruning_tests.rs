//! End-to-end regression suite for Fearless Dreaming Pruning & Compaction.

use std::collections::BTreeSet;
use std::sync::Arc;

use chrono::Utc;
use goat2_contracts::{MemoryHistoryRunKind, MemoryScope};
use goat2_memory::ForgetRequest;

use super::tests::{read_doc, write_doc};
use super::*;

pub(super) type ScriptedFuture = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<AgenticDreamOutput, DreamSemanticError>> + Send>,
>;
pub(super) type ScriptedHandler = Arc<dyn Fn(AgenticDreamRequest) -> ScriptedFuture + Send + Sync>;

pub(super) struct ScriptedAgenticRunner {
    pub(super) handler: ScriptedHandler,
}

#[async_trait]
impl DreamAgenticRunner for ScriptedAgenticRunner {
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

struct ReadyTestPool;

#[async_trait]
impl DreamProviderPool for ReadyTestPool {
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

pub(super) fn open_home() -> (tempfile::TempDir, Arc<MemoryService>) {
    let tmp = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(tmp.path().to_path_buf(), "home", true, false).unwrap();
    (tmp, svc)
}

pub(super) fn enable_agentic_pool(svc: &MemoryService, runner: ScriptedAgenticRunner) {
    let engine = svc.dream_engine();
    engine.set_provider_pool(Arc::new(ReadyTestPool));
    engine.set_agentic_runner(Arc::new(runner));
    let mut cfg = DreamModelConsentConfig {
        policy: DreamModelPolicy::Auto,
        ..Default::default()
    };
    cfg.authorized_providers.insert("codex".to_owned());
    DreamModelConsentStore::new(svc.memory_root().to_path_buf())
        .save(&cfg)
        .unwrap();
}

pub(super) fn seed_episodic_note(
    svc: &MemoryService,
    id: &str,
    scope: &str,
    project: Option<&str>,
    bullet: &str,
) {
    let shard = svc.memory_root().join("episodic/2026-12-22/home.md");
    fs::create_dir_all(shard.parent().unwrap()).unwrap();
    let proj_tag = project
        .map(|p| format!(" · project:{p}"))
        .unwrap_or_default();
    let mut existing = fs::read_to_string(&shard).unwrap_or_default();
    existing.push_str(&format!(
        "## 09:00 UTC · thread:t-fearless{proj_tag}\n<!-- e:{id} src:user observed:2026-12-22 scope:{scope} -->\n- {bullet}\n\n"
    ));
    fs::write(shard, existing).unwrap();
}

pub(super) fn candidate_plan(
    path: &str,
    base: &str,
    base_revision: Option<String>,
    new_content: &str,
    family: Option<&str>,
    family_order: u32,
    retire: bool,
) -> CandidateFilePlan {
    CandidateFilePlan {
        path: path.to_owned(),
        is_l1: false,
        base_content: base.to_owned(),
        base_revision,
        base_sha256: sha256_str_hex(base),
        new_content: new_content.to_owned(),
        facts_added: u32::from(!retire),
        facts_moved_to_history: 0,
        facts_removed: u32::from(retire),
        family: family.map(str::to_owned),
        family_order,
        gate: None,
        allow_shrink: true,
        archived_demoted_keys: BTreeSet::new(),
        archive_deps: BTreeSet::new(),
        archive_entries: Vec::new(),
        retire,
    }
}

pub(super) fn ok_output(sandbox: &DreamMemorySandbox, summary: &str) -> AgenticDreamOutput {
    AgenticDreamOutput {
        staged_edits: sandbox.snapshot_staged_edits(),
        turns: 1,
        tool_calls: sandbox.tool_call_count(),
        duration_ms: 80,
        input_tokens: Some(500),
        output_tokens: Some(150),
        summary: Some(summary.to_owned()),
    }
}

#[tokio::test]
async fn bloated_16kb_topic_page_compresses_over_80_percent_with_facts_removed_and_revert() {
    let (_tmp, svc) = open_home();
    let mut bloated =
        String::from("---\ntitle: Build Pipeline\n---\n# Build Pipeline\n\n## Current\n");
    for i in 0..115 {
        bloated.push_str(&format!(
            "- [2026-11-{day:02}] Completed one-off CI retry #{i}: reran macos shard after transient network blip on runner node-{i} and confirmed green check run #{run}.\n",
            day = (i % 28) + 1,
            run = 50000 + i
        ));
    }
    bloated.push_str(
        "<!-- dream:pin -->\n- Always cap local Rust builds at CARGO_BUILD_JOBS=6 on MacBook Pro.\n\n## History\n- [2026-11-01] Switched from npm to pnpm.\n",
    );
    assert!(bloated.len() > 16 * 1024);
    write_doc(&svc, "concepts/build-pipeline.md", &bloated).await;
    seed_episodic_note(
        &svc,
        "e001",
        "shared",
        None,
        "Build pipeline now uses kache 2.4.0 with debug=false in dev profile.",
    );

    let compressed = "---\ntitle: Build Pipeline\n---\n# Build Pipeline\n\n## Current\n\
        <!-- dream:pin -->\n- Always cap local Rust builds at CARGO_BUILD_JOBS=6 on MacBook Pro.\n\
        - Build pipeline uses kache 2.4.0 with debug=false in dev profile (2026-12-22, thread:t-fearless).\n\
        - Transient CI flake retries are pruned once resolved.\n\n## History\n- [2026-11-01] Switched from npm to pnpm.\n"
        .to_owned();
    assert!(compressed.len() * 5 < bloated.len());

    let compressed_ref = compressed.clone();
    enable_agentic_pool(
        &svc,
        ScriptedAgenticRunner {
            handler: Arc::new(move |req| {
                let body = compressed_ref.clone();
                Box::pin(async move {
                    assert!(
                        req.compaction_targets
                            .bloated_pages
                            .iter()
                            .any(|(p, _)| p == "concepts/build-pipeline.md")
                    );
                    req.sandbox
                        .propose_edit(
                            "concepts/build-pipeline.md".to_owned(),
                            body,
                            Some("Compressed".to_owned()),
                        )
                        .await
                        .map_err(|reason| DreamSemanticError::ModelFailure { reason })?;
                    Ok(ok_output(
                        &req.sandbox,
                        "Compressed build-pipeline.md by >80%",
                    ))
                })
            }),
        },
    );

    let outcome = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(outcome.file_changes.len(), 1);
    assert!(outcome.file_changes[0].facts_removed >= 70);
    let summary = format_dream_history_summary(&outcome);
    assert!(!summary.contains("0 removed") && summary.contains("removed"));

    let on_disk = read_doc(&svc, "concepts/build-pipeline.md").await;
    assert!(on_disk.len() < 1024 && on_disk.contains("<!-- dream:pin -->"));

    let runs = svc
        .list_history_runs(Some(10), Some(MemoryHistoryRunKind::Dreaming))
        .await
        .unwrap();
    assert!(runs[0].revertible && runs[0].files[0].facts_removed >= 70);
    let revert = svc.revert_run(runs[0].run_id.clone(), None).await.unwrap();
    assert!(
        revert
            .restored_files
            .contains(&"concepts/build-pipeline.md".to_owned())
    );
    assert_eq!(read_doc(&svc, "concepts/build-pipeline.md").await, bloated);
}

#[tokio::test]
async fn l1_7900_bytes_diets_to_under_budget_while_enforcing_pins_secrets_tombstones_and_blanking()
{
    let (_tmp, svc) = open_home();
    let mut mem = String::from(
        "# Global Operating Rules\n\n\
         <!-- dream:pin -->\n- Never touch production relay clisu-oracle.\n\
         - [pinned] Always sign commits with JUN <jun@lidgeai.com>.\n\
         <!-- dream:pin -->\nCore pinned prose: keep crates/goat2-host-core net +0L.\n\
         - [pinned] Duplicate pinned invariant.\n\
         - [pinned] Duplicate pinned invariant.\n",
    );
    for i in 0..65 {
        mem.push_str(&format!(
            "- [2026-11-{day:02}] Obsolete hand-written one-off sprint note #{i}: temporary hotfix rollout check for build lane #{i}.\n",
            day = (i % 28) + 1
        ));
    }
    assert!(mem.len() > 7_500);
    write_doc(&svc, "MEMORY.md", &mem).await;

    svc.forget(ForgetRequest {
        sentence: Some("FORBIDDEN_RESURRECTION_PHRASE_XYZ".to_owned()),
        actor: "user".to_owned(),
        ..Default::default()
    })
    .await
    .unwrap();

    let tombstones = read_tombstones(svc.memory_root()).unwrap();
    let sandbox =
        DreamMemorySandbox::new(Arc::clone(&svc), tombstones, &AgenticDreamBounds::default());

    let drop_dream_pin = "# Global Operating Rules\n\n- [pinned] Always sign commits with JUN <jun@lidgeai.com>.\n<!-- dream:pin -->\nCore pinned prose: keep crates/goat2-host-core net +0L.\n- [pinned] Duplicate pinned invariant.\n- [pinned] Duplicate pinned invariant.\n";
    let drop_dup_pin = "# Global Operating Rules\n\n<!-- dream:pin -->\n- Never touch production relay clisu-oracle.\n- [pinned] Always sign commits with JUN <jun@lidgeai.com>.\n<!-- dream:pin -->\nCore pinned prose: keep crates/goat2-host-core net +0L.\n- [pinned] Duplicate pinned invariant.\n";
    let drop_prose_pin = "# Global Operating Rules\n\n<!-- dream:pin -->\n- Never touch production relay clisu-oracle.\n- [pinned] Always sign commits with JUN <jun@lidgeai.com>.\n- [pinned] Duplicate pinned invariant.\n- [pinned] Duplicate pinned invariant.\n";
    for bad in [drop_dream_pin, drop_dup_pin, drop_prose_pin] {
        let err = sandbox
            .propose_edit("MEMORY.md".to_owned(), bad.to_owned(), None)
            .await
            .unwrap_err();
        assert!(err.contains("PinnedContentDeleted"), "got: {err}");
    }

    let with_secret =
        format!("{drop_prose_pin}\n- Key: ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890\n");
    assert!(
        sandbox
            .propose_edit("MEMORY.md".to_owned(), with_secret, None)
            .await
            .unwrap_err()
            .contains("secret or PII")
    );

    let compacted_base = "# Global Operating Rules\n\n\
        <!-- dream:pin -->\n- Never touch production relay clisu-oracle.\n\
        - [pinned] Always sign commits with JUN <jun@lidgeai.com>.\n\
        <!-- dream:pin -->\nCore pinned prose: keep crates/goat2-host-core net +0L.\n\
        - [pinned] Duplicate pinned invariant.\n- [pinned] Duplicate pinned invariant.\n\
        - Keep active memory lean and deduplicated.\n";
    let with_tombstone = format!("{compacted_base}- FORBIDDEN_RESURRECTION_PHRASE_XYZ\n");
    assert!(
        sandbox
            .propose_edit("MEMORY.md".to_owned(), with_tombstone, None)
            .await
            .unwrap_err()
            .contains("forgotten tombstone")
    );

    let err_blank = sandbox
        .propose_edit(
            "MEMORY.md".to_owned(),
            "# Global Operating Rules\n".to_owned(),
            None,
        )
        .await
        .unwrap_err();
    assert!(err_blank.contains("PinnedContentDeleted") || err_blank.contains("anti-wipeout"));

    write_doc(
        &svc,
        "concepts/unpinned-active.md",
        "# Active\n\n## Current\n- Important unpinned rule one.\n- Important unpinned rule two.\n",
    )
    .await;
    let err_main = sandbox
        .propose_edit(
            "concepts/unpinned-active.md".to_owned(),
            "# Active\n\n## Current\n".to_owned(),
            None,
        )
        .await
        .unwrap_err();
    assert!(err_main.contains("EmptyOrHeadingOnlyReplacement"));

    seed_episodic_note(
        &svc,
        "e002",
        "shared",
        None,
        "Keep active memory lean and deduplicated.",
    );
    let compacted_ref = compacted_base.to_owned();
    enable_agentic_pool(
        &svc,
        ScriptedAgenticRunner {
            handler: Arc::new(move |req| {
                let body = compacted_ref.clone();
                Box::pin(async move {
                    assert!(
                        req.compaction_targets
                            .oversized_l1
                            .iter()
                            .any(|(p, _, _)| p == "MEMORY.md")
                    );
                    req.sandbox
                        .propose_edit(
                            "MEMORY.md".to_owned(),
                            body,
                            Some("Dieted MEMORY.md".to_owned()),
                        )
                        .await
                        .map_err(|reason| DreamSemanticError::ModelFailure { reason })?;
                    Ok(ok_output(&req.sandbox, "Compacted MEMORY.md"))
                })
            }),
        },
    );

    let res = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            require_l1_approval: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(res.pending_l1_approvals.len(), 1);
    assert!(
        svc.approve_pending_l1_approval(Some(res.pending_l1_approvals[0].run_id.clone()))
            .await
            .unwrap()
            .applied
    );

    let after = read_doc(&svc, "MEMORY.md").await;
    assert!(after.chars().count() <= MEMORY_RULES_L1_MAX_CHARS);
    assert!(after.contains("Never touch production relay clisu-oracle."));
    assert!(after.contains("Core pinned prose: keep crates/goat2-host-core net +0L."));
    assert!(!after.contains("Obsolete hand-written one-off sprint note"));
}

#[tokio::test]
async fn remove_lines_patch_prunes_metadata_and_continuations_while_refusing_pins_and_duplicates() {
    let (_tmp, svc) = open_home();
    let seed = concat!(
        "# Ops\n\n## Current\n<!-- dream:pin -->\n- Keep relay stable.\n",
        "<!-- fact:old01 observed:2026-11-01 -->\n- Transient deploy note.\n  continued detail line.\n",
        "- Duplicate status line.\n- Duplicate status line.\n- Evergreen rule.\n\n",
        "## History\n- [2026-11-01] Historic decision.\n",
    );
    write_doc(&svc, "concepts/ops.md", seed).await;
    let sandbox =
        DreamMemorySandbox::new(Arc::clone(&svc), Vec::new(), &AgenticDreamBounds::default());
    let rm = |line: &str| MemoryPatchRequest {
        remove_lines: vec![line.to_owned()],
        ..Default::default()
    };

    assert!(
        sandbox
            .propose_patch(
                "concepts/ops.md".to_owned(),
                rm("- Keep relay stable."),
                None
            )
            .await
            .unwrap_err()
            .contains("pinned")
    );
    assert!(
        sandbox
            .propose_patch(
                "concepts/ops.md".to_owned(),
                rm("- Duplicate status line."),
                None
            )
            .await
            .unwrap_err()
            .contains("matched 2 places")
    );
    sandbox
        .propose_patch(
            "concepts/ops.md".to_owned(),
            rm("- Transient deploy note."),
            Some("prune".to_owned()),
        )
        .await
        .unwrap();

    let staged = &sandbox.snapshot_staged_edits()[0].new_content;
    assert!(
        !staged.contains("Transient deploy note")
            && !staged.contains("continued detail line")
            && !staged.contains("<!-- fact:old01")
    );
    assert!(
        staged.contains("<!-- dream:pin -->")
            && staged.contains("- Keep relay stable.")
            && staged.contains("- Evergreen rule.")
    );
}

#[tokio::test]
async fn history_caps_at_newest_10_archives_to_dot_archive_and_forgets_cleanly() {
    let (_tmp, svc) = open_home();
    let mut page = String::from("# X Playbook\n\n## Current\n- Active X rule.\n\n## History\n");
    for i in 1..=16 {
        if i == 2 {
            page.push_str("<!-- dream:pin -->\n");
        }
        if i == 1 {
            page.push_str("- [2026-11-01] UNIQUE_OLD_MILESTONE_ALPHA_ONE.\n");
        } else {
            page.push_str(&format!("- [2026-11-{i:02}] Archived milestone #{i}.\n"));
        }
    }
    write_doc(&svc, "playbooks/x.com.md", &page).await;

    let sweep = run_compaction_and_archive_sweep(&svc, false, 16)
        .await
        .unwrap();
    assert_eq!(sweep.archived_history_entries, 5);
    let runs = svc
        .list_history_runs(Some(10), Some(MemoryHistoryRunKind::Dreaming))
        .await
        .unwrap();
    assert!(
        runs.iter()
            .any(|r| r.run_id.starts_with("dream-sweep-") && r.revertible)
    );

    let active = read_doc(&svc, "playbooks/x.com.md").await;
    assert!(
        active.contains("Archived milestone #2.")
            && active.contains("Archived milestone #7.")
            && active.contains("Archived milestone #16.")
    );
    assert!(
        !active.contains("UNIQUE_OLD_MILESTONE_ALPHA_ONE.")
            && !active.contains("Archived milestone #6.")
    );

    let archive_path = svc.memory_root().join(".archive/playbooks/x.com.md");
    let archive_body = fs::read_to_string(&archive_path).unwrap();
    assert!(
        archive_body.contains("UNIQUE_OLD_MILESTONE_ALPHA_ONE.")
            && archive_body.contains("Archived milestone #6.")
    );

    assert!(
        svc.list_files(None, true)
            .await
            .unwrap()
            .iter()
            .all(|e| !e.path.starts_with(".archive"))
    );
    let found = svc
        .search(goat2_memory::SearchRequest {
            query: "UNIQUE_OLD_MILESTONE_ALPHA_ONE".to_owned(),
            scope: Some(MemoryScope::User),
            project_key: None,
            thread_id: None,
            limit: Some(10),
            time_budget_ms: None,
            byte_budget: None,
        })
        .await
        .unwrap();
    assert!(found.hits.is_empty());

    svc.forget(ForgetRequest {
        path: Some("playbooks/x.com.md".to_owned()),
        sentence: Some("UNIQUE_OLD_MILESTONE_ALPHA_ONE".to_owned()),
        actor: "user".to_owned(),
        ..Default::default()
    })
    .await
    .unwrap();
    let after = fs::read_to_string(&archive_path).unwrap();
    assert!(
        !after.contains("UNIQUE_OLD_MILESTONE_ALPHA_ONE.")
            && after.contains("Archived milestone #6.")
    );
}

#[tokio::test]
async fn part_family_compaction_retires_emptied_parts_updates_parent_and_reverts_atomically() {
    let (_tmp, svc) = open_home();
    let seeds = [
        (
            "projects/alpha.md",
            "---\nkind: projects\ntitle: Alpha\n---\n# Alpha\n\n## Current\n- Core architecture bullet.\n\nContinued in: [part 2](alpha/part-2.md), [part 3](alpha/part-3.md), [part 4](alpha/part-4.md)\n",
        ),
        (
            "projects/alpha/part-2.md",
            "---\nkind: projects\ntitle: Alpha (part 2)\nparent: projects/alpha.md\n---\n\nContinued from: [Alpha](../alpha.md)\n\n## Current\n- Active part 2 fact.\n",
        ),
        (
            "projects/alpha/part-3.md",
            "---\nkind: projects\ntitle: Alpha (part 3)\nparent: projects/alpha.md\n---\n\nContinued from: [Alpha](../alpha.md)\n\n## Current\n- Completed sprint 3 one-off log.\n",
        ),
        (
            "projects/alpha/part-4.md",
            "---\nkind: projects\ntitle: Alpha (part 4)\nparent: projects/alpha.md\n---\n\nContinued from: [Alpha](../alpha.md)\n\n## Current\n- Completed sprint 4 one-off log.\n\n## History\n- [2026-11-15] Old sprint 4 decision.\n",
        ),
    ];
    for (path, body) in seeds {
        write_doc(&svc, path, body).await;
    }
    seed_episodic_note(
        &svc,
        "ep-proj-1",
        "project",
        Some("alpha"),
        "Consolidated alpha sprint 3 and 4; retired old sprint logs.",
    );

    enable_agentic_pool(
        &svc,
        ScriptedAgenticRunner {
            handler: Arc::new(move |req| {
                Box::pin(async move {
                    assert!(
                        req.compaction_targets
                            .sprawling_families
                            .iter()
                            .any(|(m, n)| m == "projects/alpha.md" && *n == 3)
                    );
                    assert!(build_agentic_dream_turn_prompt(&req).contains("<compaction_targets>"));
                    req.sandbox
                        .propose_edit(
                            "projects/alpha.md".to_owned(),
                            "---\nkind: projects\ntitle: Alpha\n---\n# Alpha\n\n## Current\n- Core architecture bullet.\n- Consolidated alpha sprint 3 and 4 (2026-12-22, thread:t-fearless).\n\nContinued in: [part 2](alpha/part-2.md)\n".to_owned(),
                            Some("Consolidated alpha".to_owned()),
                        )
                        .await
                        .map_err(|reason| DreamSemanticError::ModelFailure { reason })?;
                    req.sandbox
                        .propose_edit(
                            "projects/alpha/part-3.md".to_owned(),
                            String::new(),
                            Some("Retire part 3".to_owned()),
                        )
                        .await
                        .map_err(|reason| DreamSemanticError::ModelFailure { reason })?;
                    req.sandbox
                        .propose_edit(
                            "projects/alpha/part-4.md".to_owned(),
                            "---\nkind: projects\ntitle: Alpha (part 4)\nparent: projects/alpha.md\n---\n\nContinued from: [Alpha](../alpha.md)\n\n## Current\n".to_owned(),
                            Some("Retire part 4".to_owned()),
                        )
                        .await
                        .map_err(|reason| DreamSemanticError::ModelFailure { reason })?;
                    Ok(ok_output(&req.sandbox, "Retired part-3 and part-4"))
                })
            }),
        },
    );

    let outcome = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        outcome.report.status,
        goat2_contracts::MemoryDreamStatus::Completed
    );
    assert!(!svc.memory_root().join("projects/alpha/part-3.md").exists());
    assert!(!svc.memory_root().join("projects/alpha/part-4.md").exists());
    assert!(svc.memory_root().join("projects/alpha/part-2.md").exists());
    assert!(
        fs::read_to_string(svc.memory_root().join(".archive/projects/alpha/part-4.md"))
            .unwrap()
            .contains("Old sprint 4 decision")
    );
    assert!(
        outcome
            .file_changes
            .iter()
            .map(|f| f.facts_removed)
            .sum::<u32>()
            >= 2
    );

    let runs = svc
        .list_history_runs(Some(10), Some(MemoryHistoryRunKind::Dreaming))
        .await
        .unwrap();
    let dream_run = runs
        .iter()
        .find(|r| r.run_id == outcome.report.run_id)
        .unwrap();
    assert!(dream_run.revertible);
    assert!(
        dream_run
            .files
            .iter()
            .any(|f| f.path == "projects/alpha/part-3.md" && f.after_revision.is_none())
    );

    let revert = svc
        .revert_run(dream_run.run_id.clone(), None)
        .await
        .unwrap();
    assert!(
        revert
            .restored_files
            .contains(&"projects/alpha/part-3.md".to_owned())
    );
    assert!(
        revert
            .restored_files
            .contains(&"projects/alpha/part-4.md".to_owned())
    );
    assert!(svc.memory_root().join("projects/alpha/part-3.md").exists());
    assert!(svc.memory_root().join("projects/alpha/part-4.md").exists());
}

#[tokio::test]
async fn recovery_validates_whole_group_and_publishes_crash_durable_revertible_run() {
    let (_tmp, svc) = open_home();
    let main_base = "---\nkind: concepts\ntitle: Rec\n---\n# Rec\n\n## Current\n<!-- dream:pin -->\n- Pinned recovery rule.\n\nContinued in: [part 2](rec/part-2.md)\n";
    let p2_base = "---\nkind: concepts\ntitle: Rec (part 2)\nparent: concepts/rec.md\n---\n\nContinued from: [Rec](../rec.md)\n\n## Current\n- Temporary note.\n\n## History\n- [2026-11-01] Part 2 old history.\n";
    write_doc(&svc, "concepts/rec.md", main_base).await;
    write_doc(&svc, "concepts/rec/part-2.md", p2_base).await;

    let main_updated = "---\nkind: concepts\ntitle: Rec\n---\n# Rec\n\n## Current\n<!-- dream:pin -->\n- Pinned recovery rule.\n- Merged note.\n";
    let mut p2_plan = candidate_plan(
        "concepts/rec/part-2.md",
        p2_base,
        None,
        "",
        Some("concepts/rec.md"),
        2,
        true,
    );
    p2_plan.archive_entries = vec![vec!["- [2026-11-01] Part 2 old history.".to_owned()]];
    let plans = vec![
        candidate_plan(
            "concepts/rec.md",
            main_base,
            None,
            main_updated,
            Some("concepts/rec.md"),
            1,
            false,
        ),
        p2_plan,
    ];

    // Case A: Missing member #2 staged file blocks entire family.
    let mut sess_a = DiskStagingSession::materialize_to_disk(
        svc.memory_root(),
        "dream-crash-missing",
        10,
        &format_rfc3339(Utc::now()),
        &plans,
    )
    .unwrap();
    sess_a.mark_committing().unwrap();
    let manifest: DreamStagingManifest = serde_json::from_str(
        &fs::read_to_string(sess_a.staging_dir().join("manifest.json")).unwrap(),
    )
    .unwrap();
    fs::remove_file(sess_a.staging_dir().join(&manifest.entries[1].staged_rel)).unwrap();
    drop(sess_a);

    svc.recover_incomplete_dreams().await.unwrap();
    assert_eq!(read_doc(&svc, "concepts/rec.md").await, main_base);
    assert!(svc.memory_root().join("concepts/rec/part-2.md").exists());

    // Case B: Valid Committing manifest rolls forward archive + write + retire and records revertible run.
    let mut sess_b = DiskStagingSession::materialize_to_disk(
        svc.memory_root(),
        "dream-crash-valid",
        11,
        &format_rfc3339(Utc::now()),
        &plans,
    )
    .unwrap();
    sess_b.mark_committing().unwrap();
    drop(sess_b);

    let summary = svc.recover_incomplete_dreams().await.unwrap();
    assert!(
        summary
            .rolled_forward_runs
            .contains(&"dream-crash-valid".to_owned())
    );
    assert!(!svc.memory_root().join("concepts/rec/part-2.md").exists());
    assert!(
        fs::read_to_string(svc.memory_root().join(".archive/concepts/rec/part-2.md"))
            .unwrap()
            .contains("Part 2 old history")
    );
    let runs = svc
        .list_history_runs(Some(10), Some(MemoryHistoryRunKind::Dreaming))
        .await
        .unwrap();
    let rec_run = runs
        .iter()
        .find(|r| r.run_id == "dream-crash-valid")
        .unwrap();
    assert!(rec_run.revertible && rec_run.files.len() == 2);
}
