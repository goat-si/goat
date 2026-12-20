//! Unit & integration tests for GOAT 2 multi-turn Agentic Dreaming:
//! 1. Priority Auto chain (`codex/gpt-6-luna` -> `claudeAgent/claude-haiku-5-5` ->
//!    `antigravity/gemini-4-hydrogen` -> T3 lightweight sub-model -> Tier 0 fallback) + Pinned override.
//! 2. `DreamMemorySandbox`: 4 memory-only tools (`list`, `read`, `search`, `propose_edit`),
//!    anti-junk slug refusal (`playbooks/할-수-있.md`), secret refusal, L1 budget enforcement,
//!    and claim-level diff gate self-correction loop.
//! 3. End-to-end transactional Agentic Dreaming run with `require_l1_approval = true` covering
//!    BOTH `MEMORY.md` and `USER.md`, plus clean Tier 0 fallback on agent failure.

use super::*;
use crate::memory::service::MemoryService;
use goat2_contracts::{MemoryDreamModelConfig, MemoryDreamModelMode, ModelSelection};

fn cand(id: &str, driver: &str, models: &[&str]) -> DreamProviderCandidate {
    DreamProviderCandidate {
        provider_instance_id: id.to_owned(),
        driver_kind: driver.to_owned(),
        authenticated: true,
        ready: true,
        supports_tool_disabled_isolation: true,
        supports_agentic_sandbox: true,
        models: models
            .iter()
            .map(|m| DreamModelDescriptor {
                id: (*m).to_owned(),
                is_lightweight: is_lightweight_model_id(m),
                ..DreamModelDescriptor::default()
            })
            .collect(),
    }
}

/// The shared Auto ranker (goat2-host-kit `lightweight_model`) keeps Dreaming's tie-breaks: the same chain step on
/// two providers goes to the earlier one, two spellings of one step on a provider to the first listed, and equal
/// lowest-tier models to the earlier provider.
#[test]
fn auto_ties_keep_the_pool_order() {
    let pick = |pool: &[DreamProviderCandidate]| match resolve_agentic_dream_model(
        &DreamModelPolicy::Auto,
        &DreamModelConsentConfig {
            authorized_providers: pool
                .iter()
                .map(|candidate| candidate.provider_instance_id.clone())
                .collect(),
            ..Default::default()
        },
        pool,
    )
    .tier
    {
        DreamExecutionTier::Tier1AutoProvider {
            provider_instance_id,
            model_id,
            selection_reason,
            ..
        } => (provider_instance_id, model_id, selection_reason),
        other => panic!("expected Tier 1, got {other:?}"),
    };
    let work = cand("codex-work", "codex", &["gpt-6-luna"]);
    let codex = cand("codex", "codex", &["openai.gpt-6-luna"]);
    assert_eq!(
        pick(&[work.clone(), codex.clone()]),
        (
            "codex-work".into(),
            "gpt-6-luna".into(),
            "priority_1_gpt_6_luna".into()
        )
    );
    assert_eq!(
        pick(&[codex, work]),
        (
            "codex".into(),
            "openai.gpt-6-luna".into(),
            "priority_1_gpt_6_luna".into()
        )
    );
    let claude = cand(
        "claudeAgent",
        "claudeAgent",
        &["claude-opus-5-5", "claude-haiku-5.5", "claude-haiku-5-5"],
    );
    assert_eq!(
        pick(&[claude]),
        (
            "claudeAgent".into(),
            "claude-haiku-5.5".into(),
            "priority_2_claude_haiku_5_5".into()
        )
    );
    let a = cand("grok-a", "grok", &["grok-5-pro", "grok-4-fast"]);
    let b = cand("grok-b", "grok", &["grok-4-fast"]);
    assert_eq!(pick(&[b.clone(), a.clone()]).0, "grok-b");
    assert_eq!(pick(&[a, b]).0, "grok-a");
}

#[test]
fn priority_auto_chain_resolves_luna_then_haiku_then_hydrogen_then_t3_submodel() {
    let codex = cand("codex", "codex", &["gpt-6-terra", "gpt-6-luna"]);
    let claude = cand(
        "claudeAgent",
        "claudeAgent",
        &["claude-opus-5-5", "claude-haiku-5-5"],
    );
    let agy = cand(
        "antigravity",
        "antigravity",
        &["gemini-4-neon", "gemini-4-hydrogen"],
    );
    let grok = cand("grok", "grok", &["grok-5-pro", "grok-4-fast"]);
    let consent = DreamModelConsentConfig {
        authorized_providers: ["codex", "claudeAgent", "antigravity", "grok"]
            .map(str::to_owned)
            .into(),
        ..Default::default()
    };

    // 1. All connected -> Priority 1: codex / gpt-6-luna
    let r1 = resolve_agentic_dream_model(
        &DreamModelPolicy::Auto,
        &consent,
        &[grok.clone(), agy.clone(), claude.clone(), codex.clone()],
    );
    assert!(matches!(
        r1.tier,
        DreamExecutionTier::Tier1AutoProvider {
            ref provider_instance_id,
            ref model_id,
            ref selection_reason,
            ..
        } if provider_instance_id == "codex"
            && model_id == "gpt-6-luna"
            && selection_reason == "priority_1_gpt_6_luna"
    ));

    // 2. Revoke Codex while it remains ready -> Priority 2: claudeAgent / claude-haiku-5-5
    let mut consent = consent;
    consent.authorized_providers.remove("codex");
    consent.revoked_providers.insert("codex".to_owned());
    let r2 = resolve_agentic_dream_model(
        &DreamModelPolicy::Auto,
        &consent,
        &[grok.clone(), agy.clone(), claude.clone(), codex.clone()],
    );
    assert!(matches!(
        r2.tier,
        DreamExecutionTier::Tier1AutoProvider {
            ref provider_instance_id,
            ref model_id,
            ref selection_reason,
            ..
        } if provider_instance_id == "claudeAgent"
            && model_id == "claude-haiku-5-5"
            && selection_reason == "priority_2_claude_haiku_5_5"
    ));

    // 3. No codex or claude -> Priority 3: antigravity / gemini-4-hydrogen
    let r3 = resolve_agentic_dream_model(
        &DreamModelPolicy::Auto,
        &consent,
        &[grok.clone(), agy.clone()],
    );
    assert!(matches!(
        r3.tier,
        DreamExecutionTier::Tier1AutoProvider {
            ref provider_instance_id,
            ref model_id,
            ref selection_reason,
            ..
        } if provider_instance_id == "antigravity"
            && model_id == "gemini-4-hydrogen"
            && selection_reason == "priority_3_gemini_4_hydrogen"
    ));

    // 4. Only other provider -> Priority 4: T3-style lightweight sub-model (`grok-4-fast`)
    let r4 = resolve_agentic_dream_model(
        &DreamModelPolicy::Auto,
        &consent,
        std::slice::from_ref(&grok),
    );
    assert!(matches!(
        r4.tier,
        DreamExecutionTier::Tier1AutoProvider {
            ref provider_instance_id,
            ref model_id,
            ref selection_reason,
            ..
        } if provider_instance_id == "grok"
            && model_id == "grok-4-fast"
            && selection_reason.starts_with("t3_submodel_")
    ));

    // 5. Explicit Pinned override picks the exact user choice (e.g., Opus 5.5)
    let pinned_cfg = MemoryDreamModelConfig {
        mode: MemoryDreamModelMode::Pinned,
        selection: Some(ModelSelection {
            instance_id: "claudeAgent".into(),
            model: "claude-opus-5-5".into(),
            options: None,
        }),
    };
    let r5 = resolve_agentic_dream_model(
        &DreamModelPolicy::from_contract(&pinned_cfg),
        &consent,
        std::slice::from_ref(&claude),
    );
    assert_eq!(
        r5.tier,
        DreamExecutionTier::Tier2PinnedOverride {
            provider_instance_id: "claudeAgent".to_owned(),
            model_id: "claude-opus-5-5".to_owned(),
        }
    );

    // 6. Zero providers -> Tier 0 deterministic with honest fallback_reason
    let r6 = resolve_agentic_dream_model(&DreamModelPolicy::Auto, &consent, &[]);
    assert_eq!(r6.tier, DreamExecutionTier::Tier0Deterministic);
    assert_eq!(
        r6.fallback_reason.as_deref(),
        Some("no_authenticated_ready_provider")
    );

    consent.authorized_providers.remove("claudeAgent");
    consent.revoked_providers.insert("claudeAgent".to_owned());
    let pinned = resolve_agentic_dream_model(
        &DreamModelPolicy::from_contract(&pinned_cfg),
        &consent,
        &[claude],
    );
    assert_eq!(pinned.tier, DreamExecutionTier::Tier0Deterministic);
    assert_eq!(
        pinned.fallback_reason.as_deref(),
        Some("pinned_provider_egress_not_authorized"),
    );
}

#[test]
fn dream_target_path_and_garbage_filters_block_junk_slugs_and_chatter() {
    assert!(validate_dream_target_path("USER.md").is_ok());
    assert!(validate_dream_target_path("MEMORY.md").is_ok());
    assert!(validate_dream_target_path("entities/korea-university.md").is_ok());
    assert!(validate_dream_target_path("playbooks/cargo-kache.md").is_ok());
    assert!(validate_dream_target_path("projects/goat2/architecture.md").is_ok());

    // Junk / fragment / traversal / read-only paths MUST fail closed.
    assert!(validate_dream_target_path("playbooks/할-수-있.md").is_err());
    assert!(validate_dream_target_path("entities/확인.md").is_err());
    assert!(validate_dream_target_path("entities/misc.md").is_err());
    assert!(validate_dream_target_path("episodic/2026-12-12/dev.md").is_err());
    assert!(validate_dream_target_path(".dream/cursor.json").is_err());
    assert!(validate_dream_target_path("../secrets.md").is_err());
    assert!(validate_dream_target_path("forgotten.jsonl").is_err());
    assert!(validate_dream_target_path("unknown_root/foo.md").is_err());

    // Assistant narration & ultra-short fragments are filtered out; durable user facts survive.
    assert!(filter_episodic_bullet_for_agent("확인하겠습니다.", false).is_none());
    assert!(filter_episodic_bullet_for_agent("I'll check the files now.", false).is_none());
    assert!(filter_episodic_bullet_for_agent("ok", true).is_none());
    assert!(
        filter_episodic_bullet_for_agent("Prefer pnpm over npm in workspace repos.", true)
            .is_some()
    );
}

#[tokio::test]
async fn transactional_dream_skips_ready_provider_after_egress_revocation() {
    let dir = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, false).unwrap();
    let shard = svc.memory_root().join("episodic/2026-12-12/home-mac.md");
    fs::create_dir_all(shard.parent().unwrap()).unwrap();
    fs::write(
        shard,
        "# Episodic Log — 2026-12-12 (device: home-mac)\n\n\
         ## 10:00 UTC · thread:thr_demo\n\
         <!-- e:01JAGENTIC0000000000000001 src:user observed:2026-12-12 scope:shared -->\n\
         - GOAT project switched from npm to pnpm.\n",
    )
    .unwrap();

    struct ClaudePool;
    impl DreamProviderPool for ClaudePool {
        fn list_candidates(&self) -> Vec<DreamProviderCandidate> {
            vec![cand("claudeAgent", "claudeAgent", &["claude-haiku-5-5"])]
        }
    }
    struct UncalledRunner;
    #[async_trait]
    impl DreamAgenticRunner for UncalledRunner {
        async fn run_agentic_dream(
            &self,
            _req: AgenticDreamRequest,
        ) -> Result<AgenticDreamOutput, DreamSemanticError> {
            panic!("Dreaming must not call a provider after consent is revoked");
        }
    }

    let engine = svc.dream_engine();
    engine.set_provider_pool(Arc::new(ClaudePool));
    engine.set_agentic_runner(Arc::new(UncalledRunner));
    let auto = MemoryDreamModelConfig::default();
    assert_eq!(engine.resolve_effective_model(&auto).1, "agentic");
    svc.sync_dream_authorized_providers(&["!claudeAgent".into()]);
    assert_eq!(engine.resolve_effective_model(&auto).1, "agentic");

    let outcome = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(outcome.report.status, MemoryDreamStatus::Failed);
    assert_eq!(outcome.executed_mode, "agentic");
    assert_eq!(outcome.entries_consumed, 0);
    assert!(outcome.file_changes.is_empty());
    assert_eq!(
        outcome.report.fallback_reason.as_deref(),
        Some("no_authorized_memory_egress_provider"),
    );
}

#[tokio::test]
async fn sandbox_enforces_claim_gate_self_correction_and_agentic_run_covers_both_l1_approvals() {
    let dir = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, false).unwrap();

    // Seed an existing entity page so the multi-turn agent must inspect it, keep History, and
    // move superseded Current facts into History instead of silently dropping them.
    svc.write_file(EditRequest {
        path: "entities/goat-project.md".to_owned(),
        content: "# GOAT Project\n\n## Current\n- Default build tool is npm.\n\n## History\n- [2026-11-01] Initialized repository.\n".to_owned(),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: false,
        actor: "ui".to_owned(),
        source: None,
    })
    .await
    .unwrap();

    // Seed an episodic shard with new facts.
    let ep_dir = svc.memory_root().join("episodic/2026-12-12");
    fs::create_dir_all(&ep_dir).unwrap();
    fs::write(
        ep_dir.join("home-mac.md"),
        "# Episodic Log — 2026-12-12 (device: home-mac)\n\n\
         ## 10:00 UTC · thread:thr_demo\n\
         <!-- e:01JAGENTIC0000000000000001 src:user observed:2026-12-12 scope:shared -->\n\
         - GOAT project switched from npm to pnpm.\n\
         - I prefer concise plain Korean reports.\n\
         - Always verify tests before merging.\n",
    )
    .unwrap();

    struct MockPool;
    impl DreamProviderPool for MockPool {
        fn list_candidates(&self) -> Vec<DreamProviderCandidate> {
            vec![cand("codex", "codex", &["gpt-6-luna"])]
        }
    }

    struct MultiTurnFakeAgentRunner;
    #[async_trait]
    impl DreamAgenticRunner for MultiTurnFakeAgentRunner {
        async fn run_agentic_dream(
            &self,
            req: AgenticDreamRequest,
        ) -> Result<AgenticDreamOutput, DreamSemanticError> {
            // Turn 1: Orient & Read existing file
            let list = req
                .sandbox
                .list_files(None)
                .await
                .expect("list_files succeeds");
            assert!(
                list["files"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|f| f["path"] == "entities/goat-project.md")
            );
            let existing = req
                .sandbox
                .read_file("entities/goat-project.md".to_owned())
                .await
                .expect("read_file succeeds");
            assert!(
                existing["content"]
                    .as_str()
                    .unwrap()
                    .contains("Default build tool is npm.")
            );

            // Turn 2: Attempt a silent drop of a Current claim -> sandbox MUST reject!
            let bad_drop = req
                .sandbox
                .propose_edit(
                    "entities/goat-project.md".to_owned(),
                    "# GOAT Project\n\n## Current\n- Default build tool is pnpm.\n\n## History\n- [2026-11-01] Initialized repository.\n".to_owned(),
                    Some("bad drop".to_owned()),
                )
                .await;
            assert!(
                bad_drop.is_err(),
                "silent drop of Current fact must be rejected by sandbox claim gate"
            );

            // Attempt a junk slug -> sandbox MUST reject!
            let bad_slug = req
                .sandbox
                .propose_edit(
                    "playbooks/할-수-있.md".to_owned(),
                    "# Junk\n\n## Current\n- noise\n".to_owned(),
                    None,
                )
                .await;
            assert!(
                bad_slug.is_err(),
                "junk Korean fragment slug must be rejected"
            );

            // Turn 3: Self-correct by moving old fact into ## History with provenance, and propose
            // updates to BOTH USER.md and MEMORY.md.
            req.sandbox
                .propose_edit(
                    "entities/goat-project.md".to_owned(),
                    "# GOAT Project\n\n## Current\n- [2026-12-12] Default build tool is pnpm (thread:thr_demo).\n\n## History\n- [2026-11-01] Initialized repository.\n- [2026-12-12] Superseded: Default build tool is npm. (thread:thr_demo)\n".to_owned(),
                    Some("Reconciled pnpm migration".to_owned()),
                )
                .await
                .expect("reconciled edit passes claim gate");

            req.sandbox
                .propose_edit(
                    "USER.md".to_owned(),
                    "# User Profile\n\n- [2026-12-12] Prefers concise plain Korean reports.\n"
                        .to_owned(),
                    Some("Added Korean preference".to_owned()),
                )
                .await
                .expect("USER.md edit passes");

            req.sandbox
                .propose_edit(
                    "MEMORY.md".to_owned(),
                    "# Global Operating Rules\n\n- [2026-12-12] Always verify tests before merging.\n"
                        .to_owned(),
                    Some("Added verification rule".to_owned()),
                )
                .await
                .expect("MEMORY.md edit passes");

            Ok(AgenticDreamOutput {
                staged_edits: req.sandbox.snapshot_staged_edits(),
                turns: 3,
                tool_calls: req.sandbox.tool_call_count(),
                duration_ms: 420,
                input_tokens: Some(1_200),
                output_tokens: Some(350),
                summary: Some("Consolidated goat-project and staged L1 updates.".to_owned()),
            })
        }
    }

    svc.dream_engine().set_provider_pool(Arc::new(MockPool));
    svc.dream_engine()
        .set_agentic_runner(Arc::new(MultiTurnFakeAgentRunner));

    // Connected providers are authorized by default; revoking blocks the agentic run.
    let (_resolution_default, mode_default) = svc
        .dream_engine()
        .resolve_effective_model(&MemoryDreamModelConfig::default());
    assert_eq!(mode_default, "agentic");
    svc.dream_engine()
        .model_consent_store()
        .revoke_provider_egress("codex")
        .unwrap();
    let (resolution, mode) = svc
        .dream_engine()
        .resolve_effective_model(&MemoryDreamModelConfig::default());
    assert_eq!(mode, "agentic");
    assert_eq!(
        resolution.fallback_reason.as_deref(),
        Some("no_authorized_memory_egress_provider"),
    );
    svc.dream_engine()
        .model_consent_store()
        .grant_provider_egress("codex")
        .unwrap();

    let outcome = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            require_l1_approval: true,
            episodic_retention: MemoryEpisodicRetention::Never,
            ..TransactionalDreamOptions::default()
        })
        .await
        .unwrap();

    assert_eq!(outcome.report.status, MemoryDreamStatus::Completed);
    assert_eq!(outcome.executed_mode, "agentic");
    assert_eq!(outcome.resolved_model.as_deref(), Some("codex/gpt-6-luna"));
    assert_eq!(outcome.agent_turns, Some(3));
    assert_eq!(outcome.report.executed_tier.as_deref(), Some("agentic"));
    assert_eq!(
        outcome.report.resolved_model.as_deref(),
        Some("codex/gpt-6-luna")
    );

    // Topic page committed immediately with Current + History reconciliation.
    let entity = svc
        .read_file("entities/goat-project.md".to_owned(), false)
        .await
        .unwrap();
    assert!(entity.content.contains("Default build tool is pnpm"));
    assert!(
        entity
            .content
            .contains("Superseded: Default build tool is npm.")
    );

    // BOTH MEMORY.md and USER.md were gated behind pending_l1_approvals (NOT written yet!).
    assert!(svc.read_file("MEMORY.md".to_owned(), false).await.is_err());
    assert!(svc.read_file("USER.md".to_owned(), false).await.is_err());
    assert_eq!(outcome.pending_l1_approvals.len(), 2);

    // Approving pending L1 applies BOTH files atomically!
    let approved = svc.approve_pending_l1_approval(None).await.unwrap();
    assert!(approved.applied);
    assert!(
        svc.read_file("MEMORY.md".to_owned(), false)
            .await
            .unwrap()
            .content
            .contains("Always verify tests before merging.")
    );
    assert!(
        svc.read_file("USER.md".to_owned(), false)
            .await
            .unwrap()
            .content
            .contains("Prefers concise plain Korean reports.")
    );

    // History log recorded the Agentic tier + model and is revertible!
    let runs = svc
        .list_history_runs(Some(10), Some(MemoryHistoryRunKind::Dreaming))
        .await
        .unwrap();
    assert!(
        runs.iter()
            .any(|r| r.summary.contains("Agentic") && r.summary.contains("codex/gpt-6-luna")),
        "expected Agentic + codex/gpt-6-luna in history runs: {runs:?}"
    );
}

#[tokio::test]
async fn legacy_cleanup_migration_repairs_offline_store_idempotently_and_supports_revert() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let svc = MemoryService::open(
        tmp.path().to_path_buf(),
        "dev-legacy".to_owned(),
        true,
        false,
    )
    .expect("open memory service");

    // Seed pre-20261212.2 polluted files on disk.
    let root = svc.memory_root();
    std::fs::write(
        root.join("USER.md"),
        "# User Profile\n\n\
         - Prefers concise plain Korean.\n\
         <!-- dream:l1 src:user -->\n\
         - [2026-12-10] 2.\n\
         <!-- dream:l1 src:user -->\n\
         - [2026-12-10] 확인하겠습니다. 바로 점검할게요.\n",
    )
    .expect("write polluted USER.md");
    std::fs::create_dir_all(root.join("projects")).expect("mkdir projects");
    std::fs::write(
        root.join("projects/goat.md"),
        "# GOAT\n\n## Current\n\
         <!-- fact:--------- src:user observed:2026-12-10 -->\n\
         - [2026-12-10] 기본 모델은 루나를 사용한다.\n\
         <!-- fact:--------- src:user observed:2026-12-10 -->\n\
         - [2026-12-10] 기본 모델은 루나를 사용한다.\n\
         <!-- fact:--------- src:user observed:2026-12-11 -->\n\
         - [2026-12-11] 한국어 설명을 선호한다.\n",
    )
    .expect("write polluted projects/goat.md");
    std::fs::create_dir_all(root.join("playbooks")).expect("mkdir playbooks");
    std::fs::write(
        root.join("playbooks/할-수-있.md"),
        "# 할 수 있\n\n## Current\n- [2026-12-10] 테스트 방법\n",
    )
    .expect("write junk playbook");

    // Seed legacy cursor.json with completedSessionsSinceDream == 0 and NO cleanupMigrationVersion.
    std::fs::create_dir_all(root.join(".dream")).expect("mkdir .dream");
    std::fs::write(
        root.join(".dream/cursor.json"),
        r#"{"version":1,"dreamEpoch":2,"lastDreamAt":"2026-12-12T07:00:00Z","completedSessionsSinceDream":0,"consumedEntryIds":["e-old-1"]}"#,
    )
    .expect("write legacy cursor");

    // 1. Automatic run (force = false, 0 new sessions!) MUST trigger one-time cleanup migration!
    let opts = TransactionalDreamOptions {
        model_policy: Some(DreamModelPolicy::DeterministicOnly),
        force: false,
        require_l1_approval: true,
        ..Default::default()
    };
    let r1 = svc
        .run_transactional_dream_now(opts.clone())
        .await
        .expect("cleanup run 1 succeeds");
    assert_eq!(r1.report.status, MemoryDreamStatus::Completed);

    // Broken `fact:---------` re-keyed and exact duplicate collapsed, while unique Korean fact survives!
    let goat_md = std::fs::read_to_string(root.join("projects/goat.md")).expect("read goat.md");
    assert!(
        !goat_md.contains("fact:---------"),
        "broken dash-only fact marker must be re-keyed: {goat_md}"
    );
    assert_eq!(
        goat_md.matches("기본 모델은 루나를 사용한다.").count(),
        1,
        "exact duplicate must collapse to 1: {goat_md}"
    );
    assert!(
        goat_md.contains("한국어 설명을 선호한다."),
        "unique fact must never be deleted: {goat_md}"
    );

    // USER.md cleanup proposal MUST be staged for L1 approval (not blindly overwritten).
    let pending = svc
        .dream_engine()
        .pending_l1_approvals()
        .expect("list pending");
    let user_pending = pending
        .iter()
        .find(|p| p.path.as_deref() == Some("USER.md"))
        .expect("USER.md cleanup must be queued in pending L1 approvals");
    assert!(
        user_pending
            .proposed_content
            .contains("Prefers concise plain Korean.")
    );
    assert!(!user_pending.proposed_content.contains("- [2026-12-10] 2."));
    assert!(!user_pending.proposed_content.contains("확인하겠습니다"));

    // Cursor MUST now be stamped cleanupMigrationVersion == 1.
    let saved_cursor = svc
        .dream_engine()
        .cursor_store()
        .load()
        .expect("load cursor");
    assert_eq!(
        saved_cursor.cleanup_migration_version,
        DREAM_CLEANUP_MIGRATION_VERSION
    );

    // 2. Second automatic run with 0 new sessions MUST be an idempotent no-op!
    let r2 = svc
        .run_transactional_dream_now(opts)
        .await
        .expect("cleanup run 2 succeeds");
    assert_eq!(r2.report.status, MemoryDreamStatus::Skipped);
    assert_eq!(r2.note.as_deref(), Some("auto_gate_not_met"));

    // 3. History run is recorded and 1-click revert restores pre-cleanup projects/goat.md cleanly!
    let runs = svc
        .list_history_runs(Some(10), Some(MemoryHistoryRunKind::Dreaming))
        .await
        .expect("list history runs");
    let cleanup_run = runs
        .iter()
        .find(|r| r.run_id == r1.report.run_id)
        .expect("cleanup run must be logged in .history/runs.jsonl");
    assert!(cleanup_run.revertible);
    svc.revert_run(cleanup_run.run_id.clone(), None)
        .await
        .expect("1-click revert succeeds");
    let reverted_goat = std::fs::read_to_string(root.join("projects/goat.md")).expect("read");
    assert!(
        reverted_goat.contains("fact:---------"),
        "1-click revert must restore original pre-cleanup file"
    );
}

#[tokio::test]
async fn agentic_store_audit_runs_on_legacy_migration_allows_relocation_and_blocks_silent_drop() {
    struct CleanupAuditAgent;

    #[async_trait::async_trait]
    impl DreamAgenticRunner for CleanupAuditAgent {
        fn is_configured(&self) -> bool {
            true
        }

        async fn run_agentic_dream(
            &self,
            req: AgenticDreamRequest,
        ) -> Result<AgenticDreamOutput, DreamSemanticError> {
            assert!(
                req.cleanup_migration_mode,
                "cleanup_migration_mode must be true"
            );
            assert!(
                req.cleanup_flagged_pages
                    .iter()
                    .any(|p| p == "tasks/open.md"),
                "flagged pages must include tasks/open.md: {:?}",
                req.cleanup_flagged_pages
            );
            let prompt = build_agentic_dream_turn_prompt(&req);
            assert!(prompt.contains("ONE-TIME LEGACY STORE AUDIT & CLEANUP MODE"));

            // Attempting to silently delete a unique genuine fact MUST STILL FAIL even in cleanup mode!
            let bad_drop = req
                .sandbox
                .propose_edit(
                    "tasks/open.md".to_owned(),
                    "# Open Tasks\n\n## Current\n- [2026-12-10] Ship release v2.\n".to_owned(),
                    None,
                )
                .await;
            assert!(
                bad_drop.is_err(),
                "silent drop of unrelocated rule must remain blocked by Claim Gate"
            );

            // Stage destination page FIRST (`concepts/workflow.md`) with relocated rule, then remove
            // it from `tasks/open.md` -> cross-file preservation proves no fact was lost!
            req.sandbox
                .propose_edit(
                    "concepts/workflow.md".to_owned(),
                    "# Workflow Rules\n\n## Current\n- [2026-12-10] Always finish PABCD review in 2 rounds.\n".to_owned(),
                    Some("Relocated permanent workflow rule from tasks/open.md".to_owned()),
                )
                .await
                .expect("destination concept page staged");

            req.sandbox
                .propose_edit(
                    "tasks/open.md".to_owned(),
                    "# Open Tasks\n\n## Current\n- [2026-12-10] Ship release v2.\n".to_owned(),
                    Some("Removed misfiled permanent rule after relocation".to_owned()),
                )
                .await
                .expect("cross-file relocated removal passes Claim Gate");

            Ok(AgenticDreamOutput {
                staged_edits: req.sandbox.snapshot_staged_edits(),
                turns: 2,
                tool_calls: req.sandbox.tool_call_count(),
                duration_ms: 420,
                input_tokens: Some(900),
                output_tokens: Some(250),
                summary: Some("Relocated misfiled rule".to_owned()),
            })
        }
    }

    let tmp = tempfile::tempdir().expect("tempdir");
    let svc = MemoryService::open(
        tmp.path().to_path_buf(),
        "dev-audit".to_owned(),
        true,
        false,
    )
    .expect("open");
    let root = svc.memory_root();
    std::fs::create_dir_all(root.join("tasks")).expect("mkdir tasks");
    std::fs::write(
        root.join("tasks/open.md"),
        "# Open Tasks\n\n## Current\n\
         - [2026-12-10] Always finish PABCD review in 2 rounds.\n\
         - [2026-12-10] Ship release v2.\n",
    )
    .expect("write tasks/open.md");
    std::fs::create_dir_all(root.join(".dream")).expect("mkdir .dream");
    std::fs::write(
        root.join(".dream/cursor.json"),
        r#"{"version":1,"dreamEpoch":1,"lastDreamAt":"2026-12-12T06:00:00Z","completedSessionsSinceDream":0}"#,
    )
    .expect("write legacy cursor");

    struct CleanupPool;
    impl DreamProviderPool for CleanupPool {
        fn list_candidates(&self) -> Vec<DreamProviderCandidate> {
            vec![cand("codex", "codex", &["gpt-6-luna"])]
        }
    }
    svc.dream_engine().set_provider_pool(Arc::new(CleanupPool));
    svc.dream_engine()
        .set_agentic_runner(Arc::new(CleanupAuditAgent));
    svc.sync_dream_authorized_providers(&["codex".into()]);

    let outcome = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: false,
            require_l1_approval: true,
            ..Default::default()
        })
        .await
        .expect("agentic cleanup run succeeds");
    assert_eq!(outcome.report.status, MemoryDreamStatus::Completed);
    assert_eq!(outcome.report.executed_tier.as_deref(), Some("agentic"));
    assert_eq!(
        outcome.report.resolved_model.as_deref(),
        Some("codex/gpt-6-luna")
    );
    assert!(root.join("concepts/workflow.md").exists());
    let tasks_md = std::fs::read_to_string(root.join("tasks/open.md")).expect("read tasks");
    assert!(tasks_md.contains("Ship release v2."));
    assert!(!tasks_md.contains("PABCD review"));
}

#[tokio::test]
async fn cleanup_migration_protects_unapproved_l1_relocations_approves_staged_l1_and_honors_policy()
{
    struct UnapprovedL1RelocationAgent;

    #[async_trait]
    impl DreamAgenticRunner for UnapprovedL1RelocationAgent {
        fn is_configured(&self) -> bool {
            true
        }
        async fn run_agentic_dream(
            &self,
            req: AgenticDreamRequest,
        ) -> Result<AgenticDreamOutput, DreamSemanticError> {
            // Propose moving a rule from tasks/open.md into MEMORY.md (unapproved L1) AND
            // cleaning a broken dream stub from USER.md.
            req.sandbox
                .propose_edit(
                    "MEMORY.md".to_owned(),
                    "# Operating Rules\n\n## Current\n- [2026-12-10] Never force-push main.\n"
                        .to_owned(),
                    Some("Promote rule to MEMORY.md".to_owned()),
                )
                .await
                .expect("stage MEMORY.md");
            req.sandbox
                .propose_edit(
                    "USER.md".to_owned(),
                    "# User Profile\n\n## Current\n- Name: Jun\n".to_owned(),
                    Some("Remove broken dream stub 2.".to_owned()),
                )
                .await
                .expect("stage USER.md");
            let bad_reloc = req
                .sandbox
                .propose_edit(
                    "tasks/open.md".to_owned(),
                    "# Open Tasks\n\n## Current\n- [2026-12-10] Ship release v2.\n".to_owned(),
                    Some("Drop rule moved to unapproved L1".to_owned()),
                )
                .await;
            assert!(
                bad_reloc.is_err(),
                "removing a fact relocated only into unapproved L1 must be rejected in-loop"
            );
            Ok(AgenticDreamOutput {
                staged_edits: req.sandbox.snapshot_staged_edits(),
                turns: 2,
                tool_calls: 3,
                duration_ms: 210,
                input_tokens: Some(500),
                output_tokens: Some(120),
                summary: None,
            })
        }
    }

    let tmp = tempfile::tempdir().expect("tempdir");
    let svc = MemoryService::open(
        tmp.path().to_path_buf(),
        "dev-r1-reg".to_owned(),
        true,
        false,
    )
    .expect("open");
    let root = svc.memory_root();
    std::fs::write(
        root.join("USER.md"),
        "# User Profile\n\n## Current\n- Name: Jun\n<!-- dream:l1 fact:stub -->\n- 2.\n",
    )
    .expect("write USER.md");
    std::fs::write(root.join("MEMORY.md"), "# Operating Rules\n\n## Current\n")
        .expect("write MEMORY.md");
    std::fs::create_dir_all(root.join("tasks")).expect("mkdir tasks");
    std::fs::write(
        root.join("tasks/open.md"),
        "# Open Tasks\n\n## Current\n- [2026-12-10] Never force-push main.\n- [2026-12-10] Ship release v2.\n",
    )
    .expect("write tasks/open.md");
    std::fs::create_dir_all(root.join(".dream")).expect("mkdir .dream");
    std::fs::write(
        root.join(".dream/cursor.json"),
        r#"{"version":1,"dreamEpoch":1,"lastDreamAt":"2026-12-12T06:00:00Z","completedSessionsSinceDream":0}"#,
    )
    .expect("write legacy cursor");

    // P1-6: persisted `.dream/model_policy.json` DeterministicOnly is honored when settings carry default Auto.
    let det_consent = DreamModelConsentConfig {
        policy: DreamModelPolicy::DeterministicOnly,
        ..Default::default()
    };
    svc.dream_engine()
        .model_consent_store()
        .save(&det_consent)
        .expect("save deterministic policy");
    svc.hydrate_dream_model_from_settings(MemoryDreamModelConfig::default());
    assert_eq!(
        svc.dream_model_config().mode,
        MemoryDreamModelMode::DeterministicOnly,
        "boot hydration must preserve persisted DeterministicOnly policy"
    );
    // Explicit user switch to Auto updates both memory and `.dream/model_policy.json`.
    svc.update_dream_model(MemoryDreamModelConfig::default());
    assert_eq!(svc.dream_model_config().mode, MemoryDreamModelMode::Auto);

    struct Pool;
    impl DreamProviderPool for Pool {
        fn list_candidates(&self) -> Vec<DreamProviderCandidate> {
            vec![cand("codex", "codex", &["gpt-6-luna"])]
        }
    }
    svc.dream_engine().set_provider_pool(Arc::new(Pool));
    svc.dream_engine()
        .set_agentic_runner(Arc::new(UnapprovedL1RelocationAgent));
    svc.sync_dream_authorized_providers(&["codex".into()]);

    let outcome = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: false,
            require_l1_approval: true,
            ..Default::default()
        })
        .await
        .expect("run succeeds");

    // P0-3: tasks/open.md MUST keep "Never force-push main." because MEMORY.md is only pending L1 approval!
    let tasks_after = std::fs::read_to_string(root.join("tasks/open.md")).expect("read tasks");
    assert!(
        tasks_after.contains("Never force-push main."),
        "unapproved L1 relocation must NOT delete fact from tasks/open.md: {tasks_after}"
    );
    // P1-6: because tasks/open.md was skipped by claim gate, cleanup_migration_version must NOT advance to 1 yet.
    let cursor_after = svc
        .dream_engine()
        .cursor_store()
        .load()
        .expect("load cursor");
    assert_eq!(cursor_after.cleanup_migration_version, 0);

    // P1-1: both MEMORY.md and USER.md are queued, and approving them SUCCEEDS atomically even
    // though USER.md removes the broken dream stub `2.`.
    let pending = svc
        .dream_engine()
        .pending_l1_approvals()
        .expect("load pending approvals");
    assert_eq!(pending.len(), 2);
    let approve_res = svc
        .approve_pending_l1_approval(Some(outcome.report.run_id.clone()))
        .await
        .expect("approving cleanup-migration L1 proposals must succeed");
    assert!(approve_res.applied);
    let user_after = std::fs::read_to_string(root.join("USER.md")).expect("read USER.md");
    assert!(!user_after.contains("- 2."));
    assert!(user_after.contains("Name: Jun"));
    let mem_after = std::fs::read_to_string(root.join("MEMORY.md")).expect("read MEMORY.md");
    assert!(mem_after.contains("Never force-push main."));
}
