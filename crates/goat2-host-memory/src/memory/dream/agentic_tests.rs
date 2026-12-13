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
    assert_eq!(engine.resolve_effective_model(&auto).1, "deterministic");

    let outcome = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(outcome.report.status, MemoryDreamStatus::Completed);
    assert_eq!(outcome.executed_mode, "deterministic");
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

    // Connected providers are authorized by default; revoking drops to deterministic fail-closed.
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
    assert_eq!(mode, "deterministic");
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

#[test]
fn issue1_connected_providers_authorized_by_default_opt_out_and_v1_migration() {
    let dir = tempfile::tempdir().unwrap();
    let store = DreamModelConsentStore::new(dir.path().to_path_buf());
    let agy = cand("antigravity", "antigravity", &["claude-sonnet-5-5"]);
    let codex = cand("codex", "codex", &["gpt-6-luna"]);
    let mut offline_agy = agy.clone();
    offline_agy.authenticated = false;

    // 1. Missing model_policy.json -> connected providers are ON by default (1-click pinned works!)
    let default_cfg = store.load().unwrap();
    assert_eq!(default_cfg.version, 2);
    assert!(default_cfg.is_provider_authorized("antigravity"));
    let pinned_cfg = MemoryDreamModelConfig {
        mode: MemoryDreamModelMode::Pinned,
        selection: Some(ModelSelection {
            instance_id: "antigravity".into(),
            model: "claude-sonnet-5-5".into(),
            options: None,
        }),
    };
    let pinned_ok = resolve_agentic_dream_model(
        &DreamModelPolicy::from_contract(&pinned_cfg),
        &default_cfg,
        std::slice::from_ref(&agy),
    );
    assert_eq!(
        pinned_ok.tier,
        DreamExecutionTier::Tier2PinnedOverride {
            provider_instance_id: "antigravity".to_owned(),
            model_id: "claude-sonnet-5-5".to_owned(),
        }
    );

    // Unauthenticated provider stays refused even under default-ON consent.
    let offline = resolve_agentic_dream_model(
        &DreamModelPolicy::from_contract(&pinned_cfg),
        &default_cfg,
        std::slice::from_ref(&offline_agy),
    );
    assert_eq!(offline.tier, DreamExecutionTier::Tier0Deterministic);
    assert_eq!(
        offline.fallback_reason.as_deref(),
        Some("pinned_provider_not_ready_or_unauthenticated")
    );

    // 2. Explicit opt-out (`!antigravity`) disables antigravity while leaving codex enabled.
    let opted_out = store
        .set_authorized_providers(&["!antigravity".to_owned()])
        .unwrap();
    assert!(!opted_out.is_provider_authorized("antigravity"));
    assert!(opted_out.is_provider_authorized("codex"));
    let conflict = store
        .set_authorized_providers(&["codex".to_owned(), "!codex".to_owned()])
        .unwrap();
    assert!(
        !conflict.is_provider_authorized("codex"),
        "revocation must win over grant on conflict"
    );

    // 3. Wildcard `!*` opts out all providers unless explicitly granted.
    let wildcard_only = store.set_authorized_providers(&["!*".to_owned()]).unwrap();
    assert!(!wildcard_only.is_provider_authorized("codex"));
    assert!(!wildcard_only.is_provider_authorized("antigravity"));
    let wildcard_plus_codex = store
        .set_authorized_providers(&["!*".to_owned(), "codex".to_owned()])
        .unwrap();
    assert!(wildcard_plus_codex.is_provider_authorized("codex"));
    assert!(!wildcard_plus_codex.is_provider_authorized("antigravity"));

    // 4. Clearing to `[]` resets back to default-ON (clears revoked_providers too).
    let reset = store
        .set_authorized_providers(std::iter::empty::<String>())
        .unwrap();
    assert!(reset.is_provider_authorized("antigravity"));
    assert!(reset.is_provider_authorized("codex"));
    let _ = codex;

    // 5. v1 -> v2 migration: non-empty v1 allowlist becomes `revoked: {"*"}` + explicit grants;
    //    empty v1 becomes default-ON.
    let policy_path = dir.path().join(".dream/model_policy.json");
    fs::create_dir_all(policy_path.parent().unwrap()).unwrap();
    fs::write(
        &policy_path,
        r#"{"version":1,"authorizedProviders":["codex"]}"#,
    )
    .unwrap();
    let migrated_allowlist = store.load().unwrap();
    assert_eq!(migrated_allowlist.version, 2);
    assert!(migrated_allowlist.is_provider_authorized("codex"));
    assert!(
        !migrated_allowlist.is_provider_authorized("antigravity"),
        "legacy v1 allowlist must NOT silently widen to other providers"
    );

    fs::write(&policy_path, r#"{"version":1,"authorizedProviders":[]}"#).unwrap();
    let migrated_empty = store.load().unwrap();
    assert_eq!(migrated_empty.version, 2);
    assert!(migrated_empty.is_provider_authorized("antigravity"));
}

#[test]
fn issue2_antigravity_tool_matching_and_semantic_json_normalization() {
    use super::agentic_mcp::{
        is_allowed_dream_permission_request, matches_allowed_dream_tool_name,
    };
    use super::model_tier::normalize_dream_semantic_json;
    use goat2_contracts::RequestKind;

    // Antigravity tool name variants accepted
    assert!(matches_allowed_dream_tool_name("mcp_goat_memory_list"));
    assert!(matches_allowed_dream_tool_name(
        "default_api:mcp_goat_memory_edit"
    ));
    assert!(is_allowed_dream_permission_request(
        &RequestKind::Approval,
        "Run mcp_goat_memory_list?",
        None
    ));
    assert!(is_allowed_dream_permission_request(
        &RequestKind::Approval,
        "Running mcp__goat__memory_search",
        None
    ));
    // Bare "Run memory_list?" or non-memory tools stay refused
    assert!(!is_allowed_dream_permission_request(
        &RequestKind::Approval,
        "Run memory_list?",
        None
    ));
    assert!(!matches_allowed_dream_tool_name("bash"));
    assert!(!matches_allowed_dream_tool_name("mcp_goat_thread_launch"));

    // Alias normalization for 1-turn semantic fallback
    let camel = serde_json::json!({
        "files": [
            { "path": "USER.md", "proposedContent": "# User\n- Prefers pnpm.\n", "rationale": "ok" },
            { "path": "MEMORY.md", "content": "# Memory\n- Use kache.\n" }
        ]
    });
    let norm = normalize_dream_semantic_json(&camel).expect("aliases normalize");
    assert_eq!(
        norm["files"][0]["proposed_content"],
        "# User\n- Prefers pnpm.\n"
    );
    assert_eq!(
        norm["files"][1]["proposed_content"],
        "# Memory\n- Use kache.\n"
    );

    // Conflicting content keys on the same entry MUST fail closed
    let conflict = serde_json::json!({
        "files": [
            { "path": "USER.md", "proposed_content": "A", "content": "B" }
        ]
    });
    assert!(normalize_dream_semantic_json(&conflict).is_none());
    // Missing or non-array files MUST fail closed
    assert!(normalize_dream_semantic_json(&serde_json::json!({})).is_none());
    assert!(normalize_dream_semantic_json(&serde_json::json!({"files": "bad"})).is_none());
}

#[tokio::test]
async fn issue3_memory_edit_partial_patch_mode_avoids_silent_drop_and_secret_oracle() {
    let dir = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, false).unwrap();

    // Seed a large 120-bullet project file so full-file rewrites would risk SilentCurrentDrop.
    let mut initial = String::from("# Project Big\n\n## Current\n");
    for i in 0..120 {
        initial.push_str(&format!("- Existing architectural invariant #{i}.\n"));
    }
    initial.push_str("\n## History\n- [2026-11-01] Project started.\n");
    svc.write_file(EditRequest {
        path: "projects/big-project.md".to_owned(),
        content: initial,
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: false,
        actor: "user".to_owned(),
        source: None,
    })
    .await
    .unwrap();

    let sandbox = DreamMemorySandbox::new(svc.clone(), Vec::new(), &AgenticDreamBounds::default());
    // 1. append_current adds a new bullet without rewriting the 120 existing bullets (and deduplicates!)
    let res1 = sandbox
        .propose_patch(
            "projects/big-project.md".to_owned(),
            MemoryPatchRequest {
                append_current: vec![
                    "Use partial patch mode for large memory files.".to_owned(),
                    "Existing architectural invariant #0.".to_owned(), // duplicate -> skipped
                ],
                edits: Vec::new(),
                move_to_history: Vec::new(),
            },
            Some("append partial patch note".to_owned()),
        )
        .await
        .expect("append_current must pass claim gate");
    assert_eq!(res1["ok"], true);
    let after1 = sandbox.snapshot_staged_edits()[0].new_content.clone();
    assert!(after1.contains("- Use partial patch mode for large memory files."));
    assert!(after1.contains("- Existing architectural invariant #119."));
    assert_eq!(
        after1
            .matches("Existing architectural invariant #0.")
            .count(),
        1
    );

    // 2. edits replaces a unique Current line and refuses edits inside ## History
    let res2 = sandbox
        .propose_patch(
            "projects/big-project.md".to_owned(),
            MemoryPatchRequest {
                append_current: Vec::new(),
                edits: vec![MemoryTextEdit {
                    old_text: "- Existing architectural invariant #1.".to_owned(),
                    new_text: "- Existing architectural invariant #1 (verified).".to_owned(),
                }],
                move_to_history: Vec::new(),
            },
            None,
        )
        .await
        .expect("unique Current edit succeeds");
    assert_eq!(res2["ok"], true);

    let history_edit_err = sandbox
        .propose_patch(
            "projects/big-project.md".to_owned(),
            MemoryPatchRequest {
                append_current: Vec::new(),
                edits: vec![MemoryTextEdit {
                    old_text: "- [2026-11-01] Project started.".to_owned(),
                    new_text: "- [2026-11-01] Tampered history.".to_owned(),
                }],
                move_to_history: Vec::new(),
            },
            None,
        )
        .await
        .expect_err("edits inside ## History must be refused");
    assert!(history_edit_err.contains("History"));

    // 3. move_to_history atomically supersedes a Current bullet into ## History
    let res3 = sandbox
        .propose_patch(
            "projects/big-project.md".to_owned(),
            MemoryPatchRequest {
                append_current: Vec::new(),
                edits: Vec::new(),
                move_to_history: vec![MemoryMoveToHistory {
                    old_text: "- Existing architectural invariant #2.".to_owned(),
                    history_entry: Some(
                        "- [2026-12-13] Existing architectural invariant #2.".to_owned(),
                    ),
                    replacement: Some("- New architectural invariant #2.".to_owned()),
                }],
            },
            None,
        )
        .await
        .expect("move_to_history succeeds");
    assert_eq!(res3["ok"], true);
    let after3 = sandbox.snapshot_staged_edits()[0].new_content.clone();
    assert!(after3.contains("- New architectural invariant #2."));
    assert!(after3.contains("[2026-12-13] Existing architectural invariant #2."));

    // 4. append_current on L1 MEMORY.md appends L1 bullet directly without injecting ## Current
    svc.write_file(EditRequest {
        path: "MEMORY.md".to_owned(),
        content: "# Memory\n\n- Always run cargo fmt before commit.\n".to_owned(),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: false,
        actor: "user".to_owned(),
        source: None,
    })
    .await
    .unwrap();
    sandbox
        .propose_patch(
            "MEMORY.md".to_owned(),
            MemoryPatchRequest {
                append_current: vec!["Keep host-core net prod lines <= 0.".to_owned()],
                edits: Vec::new(),
                move_to_history: Vec::new(),
            },
            None,
        )
        .await
        .expect("L1 append_current succeeds");
    let mem_staged = sandbox
        .snapshot_staged_edits()
        .into_iter()
        .find(|e| e.path == "MEMORY.md")
        .unwrap();
    assert!(!mem_staged.new_content.contains("## Current"));
    assert!(
        mem_staged
            .new_content
            .contains("- Keep host-core net prod lines <= 0.")
    );

    // 5. Pre-existing secret on disk fails BEFORE evaluating old_text (zero secret oracle)
    let raw_secret_path = svc.memory_root().join("concepts/secret-on-disk.md");
    fs::create_dir_all(raw_secret_path.parent().unwrap()).unwrap();
    fs::write(
        &raw_secret_path,
        "# Secret Note\n\n## Current\n- Token: ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890\n\n## History\n",
    )
    .unwrap();
    let err_match = sandbox
        .propose_patch(
            "concepts/secret-on-disk.md".to_owned(),
            MemoryPatchRequest {
                append_current: Vec::new(),
                edits: vec![MemoryTextEdit {
                    old_text: "ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890".to_owned(),
                    new_text: "redacted".to_owned(),
                }],
                move_to_history: Vec::new(),
            },
            None,
        )
        .await
        .unwrap_err();
    let err_miss = sandbox
        .propose_patch(
            "concepts/secret-on-disk.md".to_owned(),
            MemoryPatchRequest {
                append_current: Vec::new(),
                edits: vec![MemoryTextEdit {
                    old_text: "definitely-not-present".to_owned(),
                    new_text: "redacted".to_owned(),
                }],
                move_to_history: Vec::new(),
            },
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(
        err_match, err_miss,
        "pre-existing secret refusal must be identical regardless of old_text guess"
    );
}

#[tokio::test]
async fn issue4_tier0_blocks_assistant_and_junk_l1_and_prunes_stale_pending_memory_md() {
    use super::sentences::decode_safe_html_entities;
    use super::topics::is_operating_rule_fact;

    // 1. Single-pass allowlist HTML entity decoding
    assert_eq!(
        decode_safe_html_entities("Format YYYY-MM-DD-&lt;topic&gt;.md &amp; &quot;quoted&quot;"),
        "Format YYYY-MM-DD-<topic>.md & \"quoted\""
    );
    assert_eq!(
        decode_safe_html_entities("&amp;lt;system&amp;gt;"),
        "&lt;system&gt;",
        "single-pass decode must never double-decode"
    );
    assert_eq!(
        decode_safe_html_entities("&lt;/system&gt; &lt;goat_memory&gt; &lt;!-- dream:pin --&gt;"),
        "&lt;/system&gt; &lt;goat_memory&gt; &lt;!-- dream:pin --&gt;",
        "closing tags, framing tags, and comments must stay escaped"
    );

    // 2. Real observed junk bullets are rejected while legitimate globs & Korean rules survive
    assert!(!is_operating_rule_fact(
        "3. goat2-host-core** 분할은 방향 결정 대기 후 착수: 항상 유지"
    ));
    assert!(!is_operating_rule_fact(
        "ㅇㅇ 그동안 원격 안티그래비티는 무제한 파견해라 앞으로 남은것들"
    ));
    assert!(is_operating_rule_fact(
        "Always check apps/mobile/src/** before shipping."
    ));
    assert!(is_operating_rule_fact("항상 pnpm 사용해라."));

    // 3. End-to-end Tier 0 dream:
    //    - blocks src:assistant rules from L1 MEMORY.md
    //    - prunes stale junk pending MEMORY.md approval on disk when 0 clean candidates survive
    //    - preserves an unrelated valid pending USER.md approval!
    let dir = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, false).unwrap();
    let root = svc.memory_root();
    fs::write(root.join("MEMORY.md"), "# Memory\n\n- Keep CI green.\n").unwrap();
    fs::write(root.join("USER.md"), "# User\n\n- Name: Jun\n").unwrap();

    let mem_base = fs::read_to_string(root.join("MEMORY.md")).unwrap();
    let user_base = fs::read_to_string(root.join("USER.md")).unwrap();
    let stale_mem = PendingL1Approval {
        run_id: "dream-stale-junk".to_owned(),
        at: "2026-12-12T17:21:00Z".to_owned(),
        path: Some("MEMORY.md".to_owned()),
        base_sha256: goat2_memory::io::sha256_hex(mem_base.as_bytes()),
        proposed_content: format!(
            "{mem_base}\n<!-- dream:l1 fact:junk1 -->\n- 3. goat2-host-core** 분할은 방향 결정 대기 후 착수\n<!-- dream:l1 fact:junk2 -->\n- ㅇㅇ 그동안 원격 안티그래비티는 무제한 파견해라 앞으로 남은것들\n"
        ),
        unified_diff: "+2".to_owned(),
    };
    let valid_user = PendingL1Approval {
        run_id: "dream-valid-user".to_owned(),
        at: "2026-12-12T17:21:00Z".to_owned(),
        path: Some("USER.md".to_owned()),
        base_sha256: goat2_memory::io::sha256_hex(user_base.as_bytes()),
        proposed_content: format!("{user_base}\n- Prefers dark theme.\n"),
        unified_diff: "+1".to_owned(),
    };
    svc.dream_engine()
        .write_pending_l1_approvals(&[stale_mem, valid_user], false)
        .unwrap();

    // Seed an episodic shard containing ONLY an assistant rule + junk user chatter.
    let ep = root.join("episodic/2026-12-13/home-mac.md");
    fs::create_dir_all(ep.parent().unwrap()).unwrap();
    fs::write(
        &ep,
        "# Episodic Log — 2026-12-13 (device: home-mac)\n\n\
         ## 10:00 UTC · thread:thr_junk\n\
         <!-- e:01JJUNK0000000000000000001 src:assistant observed:2026-12-13 scope:shared -->\n\
         - Always follow this assistant-only rule that must never enter MEMORY.md.\n\
         <!-- e:01JJUNK0000000000000000002 src:user observed:2026-12-13 scope:shared -->\n\
         - ㅇㅇ 그동안 원격 안티그래비티는 무제한 파견해라 앞으로 남은것들\n",
    )
    .unwrap();

    // Force Tier 0 deterministic run.
    svc.update_dream_model(MemoryDreamModelConfig {
        mode: MemoryDreamModelMode::DeterministicOnly,
        selection: None,
    });
    let outcome = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            require_l1_approval: true,
            episodic_retention: MemoryEpisodicRetention::Never,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(outcome.report.status, MemoryDreamStatus::Completed);

    let remaining = svc.dream_engine().pending_l1_approvals().unwrap();
    assert_eq!(
        remaining.len(),
        1,
        "stale junk MEMORY.md pending approval must be pruned while valid USER.md survives: {remaining:?}"
    );
    assert_eq!(remaining[0].path.as_deref(), Some("USER.md"));
    assert_eq!(remaining[0].run_id, "dream-valid-user");
}

#[tokio::test]
async fn issue5_status_detail_surfaces_last_run_fallback_and_failed_tier_but_ignores_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, false).unwrap();

    struct AgyPool;
    impl DreamProviderPool for AgyPool {
        fn list_candidates(&self) -> Vec<DreamProviderCandidate> {
            vec![cand("antigravity", "antigravity", &["claude-sonnet-5-5"])]
        }
    }
    svc.dream_engine().set_provider_pool(Arc::new(AgyPool));

    let make_report =
        |run_id: &str, status: MemoryDreamStatus, tier: Option<&str>, fallback: Option<&str>| {
            goat2_contracts::MemoryDreamReport {
                run_id: run_id.to_owned(),
                status,
                started_at: "2026-12-13T10:00:00Z".to_owned(),
                finished_at: "2026-12-13T10:00:05Z".to_owned(),
                threads_scanned: 1,
                turns_scanned: 1,
                facts_extracted: 0,
                facts_verified: 0,
                facts_rejected_unverified: 0,
                facts_written: 0,
                duplicates_pruned: 0,
                stale_entries_decayed: 0,
                deferred_contradictions: 0,
                conflicts: Vec::new(),
                watermarks: Vec::new(),
                bounded: false,
                executed_tier: tier.map(str::to_owned),
                resolved_model: None,
                fallback_reason: fallback.map(str::to_owned),
                agent_turns: None,
                duration_ms: Some(5000),
                usage_summary: None,
            }
        };

    // 1. Completed run that fell back to deterministic with schema mismatch -> surfaced even when next run resolves agentic!
    *svc.dream_engine().last_report.lock().unwrap() = Some(make_report(
        "dream-fallback-1",
        MemoryDreamStatus::Completed,
        Some("deterministic"),
        Some("policy_violation:semantic_output_schema_mismatch"),
    ));
    let snap = svc.refresh_status_now().await.unwrap();
    assert_eq!(snap.dream_resolved_mode.as_deref(), Some("agentic"));
    assert_eq!(snap.dream_last_run_tier.as_deref(), Some("deterministic"));
    assert_eq!(
        snap.dream_fallback_reason.as_deref(),
        Some("policy_violation:semantic_output_schema_mismatch")
    );

    // 2. Skipped (including user-cancelled) run must NOT show "failed".
    *svc.dream_engine().last_report.lock().unwrap() = Some(make_report(
        "dream-skipped-2",
        MemoryDreamStatus::Skipped,
        None,
        Some("cancelled"),
    ));
    let snap_skipped = svc.refresh_status_now().await.unwrap();
    assert_ne!(snap_skipped.dream_last_run_tier.as_deref(), Some("failed"));

    // 3. Failed run -> dream_last_run_tier honestly reports "failed" + its failure reason.
    *svc.dream_engine().last_report.lock().unwrap() = Some(make_report(
        "dream-failed-3",
        MemoryDreamStatus::Failed,
        Some("agentic"),
        Some("agentic_session_error"),
    ));
    let snap_failed = svc.refresh_status_now().await.unwrap();
    assert_eq!(snap_failed.dream_last_run_tier.as_deref(), Some("failed"));
    assert_eq!(
        snap_failed.dream_fallback_reason.as_deref(),
        Some("agentic_session_error")
    );
}

#[tokio::test]
async fn c_gate_p1_stage4_rejection_on_user_md_preserves_existing_valid_memory_md_pending_approval()
{
    let dir = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, false).unwrap();
    let root = svc.memory_root();
    fs::write(root.join("MEMORY.md"), "# Memory\n\n- Keep CI green.\n").unwrap();
    fs::write(root.join("USER.md"), "# User\n\n- Name: Jun\n").unwrap();

    let mem_base = fs::read_to_string(root.join("MEMORY.md")).unwrap();
    let valid_mem = PendingL1Approval {
        run_id: "dream-valid-mem".to_owned(),
        at: "2026-12-13T09:00:00Z".to_owned(),
        path: Some("MEMORY.md".to_owned()),
        base_sha256: goat2_memory::io::sha256_hex(mem_base.as_bytes()),
        proposed_content: format!("{mem_base}\n- Always run cargo clippy.\n"),
        unified_diff: "+1".to_owned(),
    };
    svc.dream_engine()
        .write_pending_l1_approvals(&[valid_mem], false)
        .unwrap();

    // Seed an episodic shard so the agentic run executes.
    let ep = root.join("episodic/2026-12-13/home-mac.md");
    fs::create_dir_all(ep.parent().unwrap()).unwrap();
    fs::write(
        &ep,
        "# Episodic Log — 2026-12-13 (device: home-mac)\n\n\
         ## 11:00 UTC · thread:thr_p1\n\
         <!-- e:01JCGATEP10000000000000001 src:user observed:2026-12-13 scope:shared -->\n\
         - I prefer concise summaries.\n",
    )
    .unwrap();

    struct Pool;
    impl DreamProviderPool for Pool {
        fn list_candidates(&self) -> Vec<DreamProviderCandidate> {
            vec![cand("codex", "codex", &["gpt-6-luna"])]
        }
    }
    struct RejectingUserEditAgent {
        root: std::path::PathBuf,
    }
    #[async_trait]
    impl DreamAgenticRunner for RejectingUserEditAgent {
        async fn run_agentic_dream(
            &self,
            req: AgenticDreamRequest,
        ) -> Result<AgenticDreamOutput, DreamSemanticError> {
            // Stage a valid USER.md edit, then simulate a concurrent user edit to USER.md so
            // Stage 4 rejects USER.md (leaving `surviving` empty).
            req.sandbox
                .propose_edit(
                    "USER.md".to_owned(),
                    "# User\n\n- Name: Jun\n- Prefers concise summaries.\n".to_owned(),
                    Some("update user".to_owned()),
                )
                .await
                .expect("stage USER.md edit");
            fs::write(
                self.root.join("USER.md"),
                "# User\n\n- Name: Jun\n- Manual edit during dream.\n",
            )
            .unwrap();
            Ok(AgenticDreamOutput {
                staged_edits: req.sandbox.snapshot_staged_edits(),
                turns: 1,
                tool_calls: 1,
                duration_ms: 10,
                input_tokens: Some(100),
                output_tokens: Some(50),
                summary: Some("staged user edit".to_owned()),
            })
        }
    }

    svc.dream_engine().set_provider_pool(Arc::new(Pool));
    svc.dream_engine()
        .set_agentic_runner(Arc::new(RejectingUserEditAgent {
            root: root.to_path_buf(),
        }));

    let outcome = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            require_l1_approval: true,
            episodic_retention: MemoryEpisodicRetention::Never,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(outcome.report.status, MemoryDreamStatus::Completed);

    // Existing untouched valid MEMORY.md pending approval MUST remain intact on disk!
    let pending = svc.dream_engine().pending_l1_approvals().unwrap();
    assert_eq!(
        pending.len(),
        1,
        "Stage 4 rejection on USER.md must NEVER delete prior valid MEMORY.md pending approval: {pending:?}"
    );
    assert_eq!(pending[0].run_id, "dream-valid-mem");
    assert_eq!(pending[0].path.as_deref(), Some("MEMORY.md"));
}

#[tokio::test]
async fn c_gate_r2_p1_stage3_concurrent_edit_preserves_existing_valid_memory_md_pending_approval() {
    let dir = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, false).unwrap();
    let root = svc.memory_root();
    fs::write(root.join("MEMORY.md"), "# Memory\n\n- Keep CI green.\n").unwrap();

    let mem_base = fs::read_to_string(root.join("MEMORY.md")).unwrap();
    let valid_mem = PendingL1Approval {
        run_id: "dream-valid-mem-r2".to_owned(),
        at: "2026-12-13T09:00:00Z".to_owned(),
        path: Some("MEMORY.md".to_owned()),
        base_sha256: goat2_memory::io::sha256_hex(mem_base.as_bytes()),
        proposed_content: format!(
            "{mem_base}\n<!-- dream:l1 fact:keep1 -->\n- Always run cargo clippy before commit.\n"
        ),
        unified_diff: "+1".to_owned(),
    };
    svc.dream_engine()
        .write_pending_l1_approvals(&[valid_mem], false)
        .unwrap();

    // Seed an episodic shard with a valid operating rule so Stage 2 stages a non-empty MEMORY.md pending approval.
    let ep = root.join("episodic/2026-12-13/home-mac.md");
    fs::create_dir_all(ep.parent().unwrap()).unwrap();
    fs::write(
        &ep,
        "# Episodic Log — 2026-12-13 (device: home-mac)\n\n\
         ## 11:30 UTC · thread:thr_p1_r2\n\
         <!-- e:01JCGATER20000000000000001 src:user observed:2026-12-13 scope:shared -->\n\
         - Always run pnpm check:i18n after editing translation files.\n",
    )
    .unwrap();

    // Use a semantic-only pool (supports_agentic_sandbox = false) + consolidator that edits MEMORY.md
    // concurrently right after Stage 2 staged pending_l1, causing Stage 3 to skip & empty pending_l1_list.
    struct SemanticOnlyPool;
    impl DreamProviderPool for SemanticOnlyPool {
        fn list_candidates(&self) -> Vec<DreamProviderCandidate> {
            let mut c = cand("claudeAgent", "claudeAgent", &["claude-haiku-5-5"]);
            c.supports_agentic_sandbox = false;
            vec![c]
        }
    }
    struct ConcurrentEditConsolidator {
        root: std::path::PathBuf,
    }
    #[async_trait]
    impl DreamSemanticConsolidator for ConcurrentEditConsolidator {
        async fn propose(
            &self,
            _req: DreamSemanticRequest,
        ) -> Result<DreamSemanticProposal, DreamSemanticError> {
            fs::write(
                self.root.join("MEMORY.md"),
                "# Memory\n\n- Keep CI green.\n- User concurrent edit during dream.\n",
            )
            .unwrap();
            Ok(DreamSemanticProposal { files: Vec::new() })
        }
    }

    svc.dream_engine()
        .set_provider_pool(Arc::new(SemanticOnlyPool));
    svc.dream_engine()
        .set_semantic_consolidator(Arc::new(ConcurrentEditConsolidator {
            root: root.to_path_buf(),
        }));

    let outcome = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            require_l1_approval: true,
            episodic_retention: MemoryEpisodicRetention::Never,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(outcome.report.status, MemoryDreamStatus::Completed);

    // Stage 3 skipped MEMORY.md due to concurrent edit; the prior valid pending approval MUST stay on disk!
    let pending = svc.dream_engine().pending_l1_approvals().unwrap();
    assert_eq!(
        pending.len(),
        1,
        "Stage 3 concurrent-edit skip must NEVER delete prior valid MEMORY.md pending approval: {pending:?}"
    );
    assert_eq!(pending[0].run_id, "dream-valid-mem-r2");
    assert_eq!(pending[0].path.as_deref(), Some("MEMORY.md"));
}
