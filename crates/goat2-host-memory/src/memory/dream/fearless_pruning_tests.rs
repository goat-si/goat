//! End-to-end regression suite for Fearless Dreaming Pruning & Compaction ("Aside 이상급"):
//! 1. Heavy compression (16 KB -> ~2.5 KB, 80%+ shrink) + accurate `factsRemoved` & 1-click revert.
//! 2. L1 diet (`MEMORY.md` 7.9 KB -> <= 2,500 chars) on non-pinned lines (approval on & off),
//!    preserving `<!-- dream:pin -->`, `[pinned]`, duplicate pins, non-bullet pins, secrets,
//!    tombstones, and catastrophic blanking guard.
//! 3. `remove_lines` partial patch pruning (cleans attached comments/continuations; refuses pins
//!    and ambiguous matches).
//! 4. Automatic `## History` capping at newest 10 non-pinned entries + lossless `.archive/<path>`
//!    archival + dot-dir isolation + permanent `forget` scrub of `.archive/`.
//! 5. Compaction Radar (`<compaction_targets>`), part-family retirement, parent `Continued in:`
//!    cleanup, and single-run atomic 1-click revert restoring retired parts.
//! 6. Crash-recovery whole-group validation, pin enforcement, and crash-durable revertible run
//!    publication.

use std::collections::BTreeSet;
use std::sync::Arc;

use chrono::Utc;
use goat2_contracts::{MemoryHistoryRunKind, MemoryScope};
use goat2_memory::{EditRequest, ForgetRequest};

use super::*;

struct ScriptedAgenticRunner {
    #[allow(clippy::type_complexity)]
    handler: Arc<
        dyn Fn(
                AgenticDreamRequest,
            ) -> std::pin::Pin<
                Box<
                    dyn std::future::Future<Output = Result<AgenticDreamOutput, DreamSemanticError>>
                        + Send,
                >,
            > + Send
            + Sync,
    >,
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

fn enable_agentic_pool(svc: &MemoryService, runner: ScriptedAgenticRunner) {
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
        .expect("save dream consent");
}

fn seed_episodic_note(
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
    let block = format!(
        "## 09:00 UTC · thread:t-fearless{proj_tag}\n\
         <!-- e:{id} src:user observed:2026-12-22 scope:{scope} -->\n\
         - {bullet}\n\n"
    );
    let mut existing = fs::read_to_string(&shard).unwrap_or_default();
    existing.push_str(&block);
    fs::write(shard, existing).unwrap();
}

#[tokio::test]
async fn bloated_16kb_topic_page_compresses_over_80_percent_with_facts_removed_and_revert() {
    let tmp = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(tmp.path().to_path_buf(), "home", true, false).unwrap();

    // Seed a 16+ KB bloated topic page full of completed one-off logs and rambling bullets.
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
        "<!-- dream:pin -->\n\
         - Always cap local Rust builds at CARGO_BUILD_JOBS=6 on MacBook Pro.\n\n\
         ## History\n\
         - [2026-11-01] Switched from npm to pnpm.\n",
    );
    assert!(
        bloated.len() > 16 * 1024,
        "seed must exceed 16 KB, got {}",
        bloated.len()
    );
    svc.write_file(EditRequest {
        path: "concepts/build-pipeline.md".to_owned(),
        content: bloated.clone(),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: true,
        actor: "user".to_owned(),
        source: None,
    })
    .await
    .unwrap();

    seed_episodic_note(
        &svc,
        "e001",
        "shared",
        None,
        "Build pipeline now uses kache 2.4.0 with debug=false in dev profile.",
    );

    let compressed = "---\ntitle: Build Pipeline\n---\n# Build Pipeline\n\n## Current\n\
        <!-- dream:pin -->\n\
        - Always cap local Rust builds at CARGO_BUILD_JOBS=6 on MacBook Pro.\n\
        - Build pipeline uses kache 2.4.0 with debug=false in dev profile (2026-12-22, thread:t-fearless).\n\
        - Transient CI flake retries are pruned once resolved.\n\n\
        ## History\n\
        - [2026-11-01] Switched from npm to pnpm.\n"
        .to_owned();
    assert!(
        compressed.len() * 5 < bloated.len(),
        "compression must be >80% shrink"
    );

    let compressed_for_runner = compressed.clone();
    enable_agentic_pool(
        &svc,
        ScriptedAgenticRunner {
            handler: Arc::new(move |req| {
                let target_body = compressed_for_runner.clone();
                Box::pin(async move {
                    // Verify compaction radar surfaced the bloated page!
                    assert!(
                        req.compaction_targets
                            .bloated_pages
                            .iter()
                            .any(|(p, _)| p == "concepts/build-pipeline.md"),
                        "compaction radar must flag bloated page: {:?}",
                        req.compaction_targets
                    );
                    req.sandbox
                        .propose_edit(
                            "concepts/build-pipeline.md".to_owned(),
                            target_body,
                            Some(
                                "Compressed 75 one-off CI logs into 2 dense evergreen bullets"
                                    .to_owned(),
                            ),
                        )
                        .await
                        .map_err(|reason| DreamSemanticError::ModelFailure { reason })?;
                    Ok(AgenticDreamOutput {
                        staged_edits: req.sandbox.snapshot_staged_edits(),
                        turns: 2,
                        tool_calls: req.sandbox.tool_call_count(),
                        duration_ms: 150,
                        input_tokens: Some(1200),
                        output_tokens: Some(300),
                        summary: Some("Compressed build-pipeline.md by >80%".to_owned()),
                    })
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
        .expect("fearless compression dream must succeed");

    assert_eq!(outcome.file_changes.len(), 1);
    assert!(
        outcome.file_changes[0].facts_removed >= 70,
        "expected >=70 removed facts, got {}",
        outcome.file_changes[0].facts_removed
    );
    let summary = format_dream_history_summary(&outcome);
    assert!(
        !summary.contains("0 removed"),
        "summary must report non-zero removed count, got: {summary}"
    );
    assert!(
        summary.contains("removed"),
        "summary must mention removed count: {summary}"
    );

    let on_disk = svc
        .read_file("concepts/build-pipeline.md".to_owned(), false)
        .await
        .unwrap();
    assert!(on_disk.content.len() < 1024);
    assert!(on_disk.content.contains("<!-- dream:pin -->"));

    // 1-click revert restores the full 16 KB pre-image cleanly!
    let runs = svc
        .list_history_runs(Some(10), Some(MemoryHistoryRunKind::Dreaming))
        .await
        .unwrap();
    assert!(!runs.is_empty());
    assert!(runs[0].revertible);
    assert!(runs[0].files[0].facts_removed >= 70);
    let revert = svc.revert_run(runs[0].run_id.clone(), None).await.unwrap();
    assert!(
        revert
            .restored_files
            .contains(&"concepts/build-pipeline.md".to_owned())
    );
    let restored = svc
        .read_file("concepts/build-pipeline.md".to_owned(), false)
        .await
        .unwrap();
    assert_eq!(restored.content, bloated);
}

#[tokio::test]
async fn l1_7900_bytes_diets_to_under_budget_while_enforcing_pins_secrets_tombstones_and_blanking()
{
    let tmp = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(tmp.path().to_path_buf(), "home", true, false).unwrap();

    // Seed an oversized ~8 KB MEMORY.md with hand-written bullets, dream:pin, [pinned],
    // non-bullet pin, and duplicate pins.
    let mut mem = String::from(
        "# Global Operating Rules\n\n\
         <!-- dream:pin -->\n\
         - Never touch production relay clisu-oracle.\n\
         - [pinned] Always sign commits with JUN <jun@lidgeai.com>.\n\
         <!-- dream:pin -->\n\
         Core pinned prose: keep crates/goat2-host-core net +0L.\n\
         - [pinned] Duplicate pinned invariant.\n\
         - [pinned] Duplicate pinned invariant.\n",
    );
    for i in 0..65 {
        mem.push_str(&format!(
            "- [2026-11-{day:02}] Obsolete hand-written one-off sprint note #{i}: temporary hotfix rollout check for build lane #{i}.\n",
            day = (i % 28) + 1
        ));
    }
    assert!(mem.len() > 7_500, "seed must mimic 7.9 KB MEMORY.md bloat");
    svc.write_file(EditRequest {
        path: "MEMORY.md".to_owned(),
        content: mem.clone(),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: true,
        actor: "user".to_owned(),
        source: None,
    })
    .await
    .unwrap();

    // Record a forget tombstone to verify anti-resurrection still holds.
    svc.forget(ForgetRequest {
        path: None,
        memory_id: None,
        source_id: None,
        sentence: Some("FORBIDDEN_RESURRECTION_PHRASE_XYZ".to_owned()),
        actor: "user".to_owned(),
        caller_thread_id: None,
    })
    .await
    .unwrap();

    let tombstones = read_tombstones(svc.memory_root()).unwrap();
    let sandbox =
        DreamMemorySandbox::new(Arc::clone(&svc), tombstones, &AgenticDreamBounds::default());

    // 1. Deleting `<!-- dream:pin -->` bullet MUST fail!
    let drop_dream_pin = "# Global Operating Rules\n\n\
        - [pinned] Always sign commits with JUN <jun@lidgeai.com>.\n\
        <!-- dream:pin -->\n\
        Core pinned prose: keep crates/goat2-host-core net +0L.\n\
        - [pinned] Duplicate pinned invariant.\n\
        - [pinned] Duplicate pinned invariant.\n";
    let err = sandbox
        .propose_edit("MEMORY.md".to_owned(), drop_dream_pin.to_owned(), None)
        .await
        .unwrap_err();
    assert!(err.contains("PinnedContentDeleted"), "got: {err}");

    // 2. Dropping one copy of a duplicate pinned bullet MUST fail!
    let drop_dup_pin = "# Global Operating Rules\n\n\
        <!-- dream:pin -->\n\
        - Never touch production relay clisu-oracle.\n\
        - [pinned] Always sign commits with JUN <jun@lidgeai.com>.\n\
        <!-- dream:pin -->\n\
        Core pinned prose: keep crates/goat2-host-core net +0L.\n\
        - [pinned] Duplicate pinned invariant.\n";
    let err_dup = sandbox
        .propose_edit("MEMORY.md".to_owned(), drop_dup_pin.to_owned(), None)
        .await
        .unwrap_err();
    assert!(err_dup.contains("PinnedContentDeleted"), "got: {err_dup}");

    // 3. Dropping non-bullet pinned prose MUST fail!
    let drop_prose_pin = "# Global Operating Rules\n\n\
        <!-- dream:pin -->\n\
        - Never touch production relay clisu-oracle.\n\
        - [pinned] Always sign commits with JUN <jun@lidgeai.com>.\n\
        - [pinned] Duplicate pinned invariant.\n\
        - [pinned] Duplicate pinned invariant.\n";
    let err_prose = sandbox
        .propose_edit("MEMORY.md".to_owned(), drop_prose_pin.to_owned(), None)
        .await
        .unwrap_err();
    assert!(
        err_prose.contains("PinnedContentDeleted"),
        "got: {err_prose}"
    );

    // 4. Secret injection MUST fail!
    let with_secret = format!(
        "{}\n- Key: ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890\n",
        drop_prose_pin
    );
    let err_sec = sandbox
        .propose_edit("MEMORY.md".to_owned(), with_secret, None)
        .await
        .unwrap_err();
    assert!(err_sec.contains("secret or PII"), "got: {err_sec}");

    // 5. Resurrecting tombstoned line MUST fail!
    let compacted_base = "# Global Operating Rules\n\n\
        <!-- dream:pin -->\n\
        - Never touch production relay clisu-oracle.\n\
        - [pinned] Always sign commits with JUN <jun@lidgeai.com>.\n\
        <!-- dream:pin -->\n\
        Core pinned prose: keep crates/goat2-host-core net +0L.\n\
        - [pinned] Duplicate pinned invariant.\n\
        - [pinned] Duplicate pinned invariant.\n\
        - Keep active memory lean and deduplicated.\n";
    let with_tombstone = format!("{compacted_base}- FORBIDDEN_RESURRECTION_PHRASE_XYZ\n");
    let err_ts = sandbox
        .propose_edit("MEMORY.md".to_owned(), with_tombstone, None)
        .await
        .unwrap_err();
    assert!(err_ts.contains("forgotten tombstone"), "got: {err_ts}");

    // 6. Catastrophic empty/heading-only blanking on active L1 & active main pages MUST fail!
    let err_blank_l1 = sandbox
        .propose_edit(
            "MEMORY.md".to_owned(),
            "# Global Operating Rules\n".to_owned(),
            None,
        )
        .await
        .unwrap_err();
    assert!(
        err_blank_l1.contains("PinnedContentDeleted") || err_blank_l1.contains("anti-wipeout"),
        "got: {err_blank_l1}"
    );
    svc.write_file(EditRequest {
        path: "concepts/unpinned-active.md".to_owned(),
        content: "# Active\n\n## Current\n- Important unpinned rule one.\n- Important unpinned rule two.\n".to_owned(),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: true,
        actor: "user".to_owned(),
        source: None,
    })
    .await
    .unwrap();
    let err_blank_main = sandbox
        .propose_edit(
            "concepts/unpinned-active.md".to_owned(),
            "# Active\n\n## Current\n".to_owned(),
            None,
        )
        .await
        .unwrap_err();
    assert!(
        err_blank_main.contains("EmptyOrHeadingOnlyReplacement"),
        "got: {err_blank_main}"
    );

    // 7. Legitimate diet of 7.9 KB -> ~420 chars keeping all pinned items SUCCEEDS!
    //    Test through full transactional dream WITH `require_l1_approval = true` AND approval commit!
    seed_episodic_note(
        &svc,
        "e002",
        "shared",
        None,
        "Keep active memory lean and deduplicated.",
    );
    let compacted_for_runner = compacted_base.to_owned();
    enable_agentic_pool(
        &svc,
        ScriptedAgenticRunner {
            handler: Arc::new(move |req| {
                let body = compacted_for_runner.clone();
                Box::pin(async move {
                    assert!(
                        req.compaction_targets
                            .oversized_l1
                            .iter()
                            .any(|(p, _, _)| p == "MEMORY.md"),
                        "compaction radar must report oversized MEMORY.md"
                    );
                    req.sandbox
                        .propose_edit(
                            "MEMORY.md".to_owned(),
                            body,
                            Some("Dieted MEMORY.md from 8 KB to < 500 chars".to_owned()),
                        )
                        .await
                        .map_err(|reason| DreamSemanticError::ModelFailure { reason })?;
                    Ok(AgenticDreamOutput {
                        staged_edits: req.sandbox.snapshot_staged_edits(),
                        turns: 1,
                        tool_calls: req.sandbox.tool_call_count(),
                        duration_ms: 80,
                        input_tokens: Some(500),
                        output_tokens: Some(150),
                        summary: Some("Compacted MEMORY.md".to_owned()),
                    })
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
        .expect("staged compacted MEMORY.md approval must succeed");
    assert_eq!(res.pending_l1_approvals.len(), 1);
    let run_id = res.pending_l1_approvals[0].run_id.clone();

    // Approving commits with `allow_shrink: true` and shrinks on-disk MEMORY.md cleanly!
    let approved = svc
        .approve_pending_l1_approval(Some(run_id))
        .await
        .expect("approving compacted MEMORY.md must succeed without ShrinkGateRefused");
    assert!(approved.applied);

    let after_l1 = svc.read_file("MEMORY.md".to_owned(), false).await.unwrap();
    assert!(after_l1.content.chars().count() <= MEMORY_RULES_L1_MAX_CHARS);
    assert!(
        after_l1
            .content
            .contains("Never touch production relay clisu-oracle.")
    );
    assert!(
        after_l1
            .content
            .contains("Core pinned prose: keep crates/goat2-host-core net +0L.")
    );
    assert!(
        !after_l1
            .content
            .contains("Obsolete hand-written one-off sprint note")
    );
}

#[tokio::test]
async fn remove_lines_patch_prunes_metadata_and_continuations_while_refusing_pins_and_duplicates() {
    let tmp = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(tmp.path().to_path_buf(), "home", true, false).unwrap();
    let seed = concat!(
        "# Ops\n\n## Current\n",
        "<!-- dream:pin -->\n",
        "- Keep relay stable.\n",
        "<!-- fact:old01 observed:2026-11-01 -->\n",
        "- Transient deploy note.\n",
        "  continued detail line.\n",
        "- Duplicate status line.\n",
        "- Duplicate status line.\n",
        "- Evergreen rule.\n\n",
        "## History\n",
        "- [2026-11-01] Historic decision.\n",
    );
    svc.write_file(EditRequest {
        path: "concepts/ops.md".to_owned(),
        content: seed.to_owned(),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: true,
        actor: "user".to_owned(),
        source: None,
    })
    .await
    .unwrap();

    let sandbox =
        DreamMemorySandbox::new(Arc::clone(&svc), Vec::new(), &AgenticDreamBounds::default());

    // 1. Removing a pinned bullet is refused.
    let pin_err = sandbox
        .propose_patch(
            "concepts/ops.md".to_owned(),
            MemoryPatchRequest {
                remove_lines: vec!["- Keep relay stable.".to_owned()],
                ..Default::default()
            },
            None,
        )
        .await
        .unwrap_err();
    assert!(pin_err.contains("pinned"), "got: {pin_err}");

    // 2. Ambiguous duplicate match is refused.
    let amb_err = sandbox
        .propose_patch(
            "concepts/ops.md".to_owned(),
            MemoryPatchRequest {
                remove_lines: vec!["- Duplicate status line.".to_owned()],
                ..Default::default()
            },
            None,
        )
        .await
        .unwrap_err();
    assert!(amb_err.contains("matched 2 places"), "got: {amb_err}");

    // 3. Unique non-pinned bullet removes its attached `<!-- fact:... -->` and continuation cleanly.
    sandbox
        .propose_patch(
            "concepts/ops.md".to_owned(),
            MemoryPatchRequest {
                remove_lines: vec!["- Transient deploy note.".to_owned()],
                ..Default::default()
            },
            Some("prune transient deploy note".to_owned()),
        )
        .await
        .expect("unique remove_lines must succeed");

    let staged = &sandbox.snapshot_staged_edits()[0].new_content;
    assert!(!staged.contains("Transient deploy note"));
    assert!(!staged.contains("continued detail line"));
    assert!(!staged.contains("<!-- fact:old01"));
    assert!(staged.contains("<!-- dream:pin -->"));
    assert!(staged.contains("- Keep relay stable."));
    assert!(staged.contains("- Evergreen rule."));
}

#[tokio::test]
async fn history_caps_at_newest_10_archives_to_dot_archive_and_forgets_cleanly() {
    let tmp = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(tmp.path().to_path_buf(), "home", true, false).unwrap();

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
    svc.write_file(EditRequest {
        path: "playbooks/x.com.md".to_owned(),
        content: page,
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: true,
        actor: "user".to_owned(),
        source: None,
    })
    .await
    .unwrap();

    let sweep = run_compaction_and_archive_sweep(&svc, false, 16)
        .await
        .expect("compaction sweep must succeed");
    assert_eq!(sweep.archived_history_entries, 5); // 16 total: 1 pinned (#2) + 15 non-pinned -> 5 overflow (#1, #3, #4, #5, #6)
    let sweep_runs = svc
        .list_history_runs(Some(10), Some(MemoryHistoryRunKind::Dreaming))
        .await
        .unwrap();
    assert!(
        sweep_runs
            .iter()
            .any(|r| r.run_id.starts_with("dream-sweep-") && r.revertible),
        "compaction sweep must publish a crash-durable revertible Dreaming run"
    );

    let active = svc
        .read_file("playbooks/x.com.md".to_owned(), false)
        .await
        .unwrap();
    assert!(active.content.contains("Archived milestone #2."));
    assert!(active.content.contains("Archived milestone #7."));
    assert!(active.content.contains("Archived milestone #16."));
    assert!(!active.content.contains("UNIQUE_OLD_MILESTONE_ALPHA_ONE."));
    assert!(!active.content.contains("Archived milestone #6."));

    // Archived entries live in device-local `.archive/playbooks/x.com.md`.
    let archive_path = svc.memory_root().join(".archive/playbooks/x.com.md");
    assert!(archive_path.is_file());
    let archive_body = fs::read_to_string(&archive_path).unwrap();
    assert!(archive_body.contains("UNIQUE_OLD_MILESTONE_ALPHA_ONE."));
    assert!(archive_body.contains("Archived milestone #6."));

    // `.archive/` is excluded from user-visible `list_files` and `search`.
    let listed = svc.list_files(None, true).await.unwrap();
    assert!(listed.iter().all(|e| !e.path.starts_with(".archive")));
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

    // Permanent `forget` scrubs `.archive/playbooks/x.com.md` as well!
    svc.forget(ForgetRequest {
        path: Some("playbooks/x.com.md".to_owned()),
        memory_id: None,
        source_id: None,
        sentence: Some("UNIQUE_OLD_MILESTONE_ALPHA_ONE".to_owned()),
        actor: "user".to_owned(),
        caller_thread_id: None,
    })
    .await
    .unwrap();
    let archive_after_forget = fs::read_to_string(&archive_path).unwrap();
    assert!(!archive_after_forget.contains("UNIQUE_OLD_MILESTONE_ALPHA_ONE."));
    assert!(archive_after_forget.contains("Archived milestone #6."));
}

#[tokio::test]
async fn part_family_compaction_retires_emptied_parts_updates_parent_and_reverts_atomically() {
    let tmp = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(tmp.path().to_path_buf(), "home", true, false).unwrap();

    let main_seed = "---\nkind: projects\ntitle: Alpha\n---\n# Alpha\n\n## Current\n\
        - Core architecture bullet.\n\n\
        Continued in: [part 2](alpha/part-2.md), [part 3](alpha/part-3.md), [part 4](alpha/part-4.md)\n";
    let p2_seed = "---\nkind: projects\ntitle: Alpha (part 2)\nparent: projects/alpha.md\n---\n\n\
        Continued from: [Alpha](../alpha.md)\n\n## Current\n- Active part 2 fact.\n";
    let p3_seed = "---\nkind: projects\ntitle: Alpha (part 3)\nparent: projects/alpha.md\n---\n\n\
        Continued from: [Alpha](../alpha.md)\n\n## Current\n- Completed sprint 3 one-off log.\n";
    let p4_seed = "---\nkind: projects\ntitle: Alpha (part 4)\nparent: projects/alpha.md\n---\n\n\
        Continued from: [Alpha](../alpha.md)\n\n## Current\n- Completed sprint 4 one-off log.\n\n\
        ## History\n- [2026-11-15] Old sprint 4 decision.\n";

    for (path, body) in [
        ("projects/alpha.md", main_seed),
        ("projects/alpha/part-2.md", p2_seed),
        ("projects/alpha/part-3.md", p3_seed),
        ("projects/alpha/part-4.md", p4_seed),
    ] {
        svc.write_file(EditRequest {
            path: path.to_owned(),
            content: body.to_owned(),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: true,
            actor: "user".to_owned(),
            source: None,
        })
        .await
        .unwrap();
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
                    // Compaction radar must detect sprawling 3-part project family.
                    assert!(
                        req.compaction_targets
                            .sprawling_families
                            .iter()
                            .any(|(m, n)| m == "projects/alpha.md" && *n == 3),
                        "expected sprawling_families radar for projects/alpha.md, got {:?}",
                        req.compaction_targets
                    );
                    let turn_prompt = build_agentic_dream_turn_prompt(&req);
                    assert!(turn_prompt.contains("<compaction_targets>"));

                    // Update main page + empty part-3 and part-4 so they retire cleanly.
                    req.sandbox
                        .propose_edit(
                            "projects/alpha.md".to_owned(),
                            "---\nkind: projects\ntitle: Alpha\n---\n# Alpha\n\n## Current\n\
                             - Core architecture bullet.\n\
                             - Consolidated alpha sprint 3 and 4 (2026-12-22, thread:t-fearless).\n\n\
                             Continued in: [part 2](alpha/part-2.md)\n"
                                .to_owned(),
                            Some("Consolidated alpha main page".to_owned()),
                        )
                        .await
                        .map_err(|reason| DreamSemanticError::ModelFailure { reason })?;
                    req.sandbox
                        .propose_edit(
                            "projects/alpha/part-3.md".to_owned(),
                            String::new(),
                            Some("Retire emptied part 3".to_owned()),
                        )
                        .await
                        .map_err(|reason| DreamSemanticError::ModelFailure { reason })?;
                    req.sandbox
                        .propose_edit(
                            "projects/alpha/part-4.md".to_owned(),
                            "---\nkind: projects\ntitle: Alpha (part 4)\nparent: projects/alpha.md\n---\n\n\
                             Continued from: [Alpha](../alpha.md)\n\n## Current\n"
                                .to_owned(),
                            Some("Retire emptied part 4".to_owned()),
                        )
                        .await
                        .map_err(|reason| DreamSemanticError::ModelFailure { reason })?;

                    Ok(AgenticDreamOutput {
                        staged_edits: req.sandbox.snapshot_staged_edits(),
                        turns: 2,
                        tool_calls: req.sandbox.tool_call_count(),
                        duration_ms: 120,
                        input_tokens: Some(800),
                        output_tokens: Some(200),
                        summary: Some("Retired part-3 and part-4 after compaction".to_owned()),
                    })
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
        .expect("part-family compaction dream must succeed");

    assert_eq!(
        outcome.report.status,
        goat2_contracts::MemoryDreamStatus::Completed,
        "outcome={:?}",
        outcome.note
    );
    // part-3 and part-4 were retired atomically; part-2 remains intact.
    assert!(
        !svc.memory_root().join("projects/alpha/part-3.md").exists(),
        "part-3 not retired! file_changes={:?} conflicts={:?} note={:?}",
        outcome.file_changes.len(),
        outcome.report.conflicts,
        outcome.note
    );
    assert!(!svc.memory_root().join("projects/alpha/part-4.md").exists());
    assert!(svc.memory_root().join("projects/alpha/part-2.md").exists());

    // part-4's old History entry was durably archived before retirement.
    let p4_arch = svc.memory_root().join(".archive/projects/alpha/part-4.md");
    assert!(p4_arch.is_file());
    assert!(
        fs::read_to_string(p4_arch)
            .unwrap()
            .contains("Old sprint 4 decision")
    );

    let total_removed: u32 = outcome.file_changes.iter().map(|f| f.facts_removed).sum();
    assert!(
        total_removed >= 2,
        "expected removed facts from retired parts"
    );

    // Single 1-click revert restores BOTH retired parts AND previous main page!
    let runs = svc
        .list_history_runs(Some(10), Some(MemoryHistoryRunKind::Dreaming))
        .await
        .unwrap();
    let dream_run = runs
        .iter()
        .find(|r| r.run_id == outcome.report.run_id)
        .expect("dream run recorded in runs.jsonl");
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
        .expect("atomic 1-click revert must restore retired parts");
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
    let tmp = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(tmp.path().to_path_buf(), "home", true, false).unwrap();

    let main_base = "---\nkind: concepts\ntitle: Rec\n---\n# Rec\n\n## Current\n\
        <!-- dream:pin -->\n\
        - Pinned recovery rule.\n\n\
        Continued in: [part 2](rec/part-2.md)\n";
    let p2_base = "---\nkind: concepts\ntitle: Rec (part 2)\nparent: concepts/rec.md\n---\n\n\
        Continued from: [Rec](../rec.md)\n\n## Current\n- Temporary note.\n\n\
        ## History\n- [2026-11-01] Part 2 old history.\n";
    svc.write_file(EditRequest {
        path: "concepts/rec.md".to_owned(),
        content: main_base.to_owned(),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: true,
        actor: "user".to_owned(),
        source: None,
    })
    .await
    .unwrap();
    svc.write_file(EditRequest {
        path: "concepts/rec/part-2.md".to_owned(),
        content: p2_base.to_owned(),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: true,
        actor: "user".to_owned(),
        source: None,
    })
    .await
    .unwrap();

    // Case A: A family manifest where member #2's staged file is missing MUST NOT apply member #1!
    let main_updated = "---\nkind: concepts\ntitle: Rec\n---\n# Rec\n\n## Current\n\
        <!-- dream:pin -->\n\
        - Pinned recovery rule.\n\
        - Merged note.\n";
    let plans_a = vec![
        CandidateFilePlan {
            path: "concepts/rec.md".to_owned(),
            is_l1: false,
            base_content: main_base.to_owned(),
            base_revision: None,
            base_sha256: sha256_str_hex(main_base),
            new_content: main_updated.to_owned(),
            facts_added: 1,
            facts_moved_to_history: 0,
            facts_removed: 0,
            family: Some("concepts/rec.md".to_owned()),
            family_order: 1,
            gate: None,
            allow_shrink: true,
            archived_demoted_keys: BTreeSet::new(),
            archive_deps: BTreeSet::new(),
            archive_entries: Vec::new(),
            retire: false,
        },
        CandidateFilePlan {
            path: "concepts/rec/part-2.md".to_owned(),
            is_l1: false,
            base_content: p2_base.to_owned(),
            base_revision: None,
            base_sha256: sha256_str_hex(p2_base),
            new_content: String::new(),
            facts_added: 0,
            facts_moved_to_history: 0,
            facts_removed: 1,
            family: Some("concepts/rec.md".to_owned()),
            family_order: 2,
            gate: None,
            allow_shrink: true,
            archived_demoted_keys: BTreeSet::new(),
            archive_deps: BTreeSet::new(),
            archive_entries: vec![vec!["- [2026-11-01] Part 2 old history.".to_owned()]],
            retire: true,
        },
    ];
    let mut sess_a = DiskStagingSession::materialize_to_disk(
        svc.memory_root(),
        "dream-crash-missing",
        10,
        &format_rfc3339(Utc::now()),
        &plans_a,
    )
    .unwrap();
    sess_a.mark_committing().unwrap();
    // Corrupt member #2 staged file before recovery runs.
    let manifest_raw = fs::read_to_string(sess_a.staging_dir().join("manifest.json")).unwrap();
    let manifest_parsed: DreamStagingManifest = serde_json::from_str(&manifest_raw).unwrap();
    fs::remove_file(
        sess_a
            .staging_dir()
            .join(&manifest_parsed.entries[1].staged_rel),
    )
    .unwrap();
    drop(sess_a);

    svc.recover_incomplete_dreams().await.unwrap();
    // Neither member #1 nor member #2 should have mutated!
    assert_eq!(
        svc.read_file("concepts/rec.md".to_owned(), false)
            .await
            .unwrap()
            .content,
        main_base
    );
    assert!(svc.memory_root().join("concepts/rec/part-2.md").exists());

    // Case B: Valid Committing manifest rolls forward archive + write + retire AND publishes a
    // crash-durable revertible run into `.history/runs.jsonl`!
    let mut sess_b = DiskStagingSession::materialize_to_disk(
        svc.memory_root(),
        "dream-crash-valid",
        11,
        &format_rfc3339(Utc::now()),
        &plans_a,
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
        .expect("crash recovery must publish revertible run in runs.jsonl");
    assert!(rec_run.revertible);
    assert_eq!(rec_run.files.len(), 2);
}
