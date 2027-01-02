//! Unit & integration tests for GOAT 2 multi-turn Agentic Dreaming.

use super::*;
use crate::memory::service::MemoryService;
use goat2_contracts::{MemoryDreamModelConfig, MemoryDreamModelMode, ModelSelection};

pub(super) fn cand(id: &str, driver: &str, models: &[&str]) -> DreamProviderCandidate {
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

pub(super) struct StaticCandidates(pub Vec<DreamProviderCandidate>);

impl DreamProviderPool for StaticCandidates {
    fn list_candidates(&self) -> Vec<DreamProviderCandidate> {
        self.0.clone()
    }
}

pub(super) fn open_svc(dev: &str) -> (tempfile::TempDir, Arc<MemoryService>) {
    let dir = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(dir.path().to_path_buf(), dev, true, false).unwrap();
    (dir, svc)
}

pub(super) fn seed_shard(svc: &MemoryService, date: &str, dev: &str, content: &str) {
    let dir = svc.memory_root().join("episodic").join(date);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(format!("{dev}.md")), content).unwrap();
}

pub(super) fn write_legacy_cursor(root: &Path, json: &str) {
    fs::create_dir_all(root.join(".dream")).unwrap();
    fs::write(root.join(".dream/cursor.json"), json).unwrap();
}

pub(super) fn pending_l1(
    run_id: &str,
    path: &str,
    base: &str,
    proposed: &str,
) -> PendingL1Approval {
    PendingL1Approval {
        run_id: run_id.to_owned(),
        at: (Utc::now() - chrono::Duration::hours(1)).to_rfc3339(),
        path: Some(path.to_owned()),
        base_sha256: goat2_memory::io::sha256_hex(base.as_bytes()),
        proposed_content: proposed.to_owned(),
        unified_diff: "+1".to_owned(),
    }
}

pub(super) fn agent_out(
    sandbox: &DreamMemorySandbox,
    turns: u32,
    summary: Option<&str>,
) -> AgenticDreamOutput {
    AgenticDreamOutput {
        staged_edits: sandbox.snapshot_staged_edits(),
        turns,
        tool_calls: sandbox.tool_call_count(),
        duration_ms: 100,
        input_tokens: Some(500),
        output_tokens: Some(120),
        summary: summary.map(str::to_owned),
    }
}

pub(super) async fn write_file(svc: &MemoryService, path: &str, content: &str) {
    svc.write_file(EditRequest {
        path: path.to_owned(),
        content: content.to_owned(),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: false,
        actor: "ui".to_owned(),
        source: None,
    })
    .await
    .unwrap();
}

pub(super) async fn read_file(svc: &MemoryService, path: &str) -> String {
    svc.read_file(path.to_owned(), false).await.unwrap().content
}

#[test]
fn auto_ties_keep_the_pool_order() {
    let pick = |pool: &[DreamProviderCandidate]| match resolve_agentic_dream_model(
        &DreamModelPolicy::Auto,
        &DreamModelConsentConfig {
            authorized_providers: pool
                .iter()
                .map(|c| c.provider_instance_id.clone())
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
    let mut consent = DreamModelConsentConfig {
        authorized_providers: ["codex", "claudeAgent", "antigravity", "grok"]
            .map(str::to_owned)
            .into(),
        ..Default::default()
    };
    let assert_t1 =
        |res: DreamModelResolution, prov: &str, model: &str, prefix: &str| match res.tier {
            DreamExecutionTier::Tier1AutoProvider {
                provider_instance_id,
                model_id,
                selection_reason,
                ..
            } => {
                assert_eq!(
                    (provider_instance_id.as_str(), model_id.as_str()),
                    (prov, model)
                );
                assert!(selection_reason.starts_with(prefix), "{selection_reason}");
            }
            other => panic!("expected Tier 1, got {other:?}"),
        };

    assert_t1(
        resolve_agentic_dream_model(
            &DreamModelPolicy::Auto,
            &consent,
            &[grok.clone(), agy.clone(), claude.clone(), codex.clone()],
        ),
        "codex",
        "gpt-6-luna",
        "priority_1_gpt_6_luna",
    );

    consent.authorized_providers.remove("codex");
    consent.revoked_providers.insert("codex".to_owned());
    assert_t1(
        resolve_agentic_dream_model(
            &DreamModelPolicy::Auto,
            &consent,
            &[grok.clone(), agy.clone(), claude.clone(), codex],
        ),
        "claudeAgent",
        "claude-haiku-5-5",
        "priority_2_claude_haiku_5_5",
    );
    assert_t1(
        resolve_agentic_dream_model(&DreamModelPolicy::Auto, &consent, &[grok.clone(), agy]),
        "antigravity",
        "gemini-4-hydrogen",
        "priority_3_gemini_4_hydrogen",
    );
    assert_t1(
        resolve_agentic_dream_model(&DreamModelPolicy::Auto, &consent, &[grok]),
        "grok",
        "grok-4-fast",
        "t3_submodel_",
    );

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
        Some("pinned_provider_egress_not_authorized")
    );
}

#[test]
fn dream_target_path_and_garbage_filters_block_junk_slugs_and_chatter() {
    for ok in [
        "USER.md",
        "MEMORY.md",
        "entities/korea-university.md",
        "playbooks/cargo-kache.md",
        "projects/goat2/architecture.md",
        "sites/github.com.md",
        "sites/docs.rs.md",
        "sites/docs.example.org.md",
    ] {
        assert!(validate_dream_target_path(ok).is_ok(), "{ok}");
    }
    for bad in [
        "playbooks/할-수-있.md",
        "entities/확인.md",
        "entities/misc.md",
        "episodic/2026-12-12/dev.md",
        ".dream/cursor.json",
        "../secrets.md",
        "forgotten.jsonl",
        "unknown_root/foo.md",
        "sites/158-180-76-7.sslip.io.md",
        "sites/owner-request-kst-tomorrow.md",
        "sites/localhost.md",
        "sites/dev.local.md",
        "sites/box.internal.md",
        "sites/10-0-0-1.nip.io.md",
        "sites/demo.trycloudflare.com.md",
        "concepts/CON.md",
        "concepts/foo:.md",
        "concepts/trailing..md",
    ] {
        assert!(validate_dream_target_path(bad).is_err(), "{bad}");
    }
    assert!(filter_episodic_bullet_for_agent("확인하겠습니다.", false).is_none());
    assert!(filter_episodic_bullet_for_agent("I'll check the files now.", false).is_none());
    assert!(filter_episodic_bullet_for_agent("ok", true).is_none());
    assert!(
        filter_episodic_bullet_for_agent("Prefer pnpm over npm in workspace repos.", true)
            .is_some()
    );
    for url in [
        "https://158-180-76-7.sslip.io/pen",
        "https://demo.trycloudflare.com/app",
        "https://box.local/status",
    ] {
        assert!(first_url_host(url).is_none(), "{url}");
    }
}

#[tokio::test]
async fn agentic_read_file_caps_single_page_and_cumulative_session_budget() {
    let (_dir, svc) = open_svc("dev-read-cap");
    std::fs::create_dir_all(svc.memory_root().join("concepts")).unwrap();
    let big = format!("# Big\n\n## Current\n- {}\n", "x".repeat(45_000));
    std::fs::write(svc.memory_root().join("concepts/big.md"), &big).unwrap();
    let sb = DreamMemorySandbox::new(svc, Vec::new(), &AgenticDreamBounds::default());
    let p = sb.read_file("concepts/big.md".into()).await.unwrap();
    assert!(p["content"].as_str().unwrap().chars().count() <= 25_000 && p["truncated"] == true);
    let rej = sb
        .propose_edit(
            "concepts/big.md".into(),
            "# Big\n\n## Current\n- Short.\n".into(),
            None,
        )
        .await
        .unwrap_err();
    assert!(rej.contains("truncated memory_read"), "{rej}");
    let mut err = String::new();
    for _ in 0..10 {
        if let Err(e) = sb.read_file("concepts/big.md".into()).await {
            err = e;
            break;
        }
    }
    assert!(err.contains("read budget"), "{err}");
}

#[tokio::test]
async fn transactional_dream_skips_ready_provider_after_egress_revocation() {
    let (_dir, svc) = open_svc("home-mac");
    seed_shard(
        &svc,
        "2026-12-12",
        "home-mac",
        "# Episodic Log — 2026-12-12 (device: home-mac)\n\n## 10:00 UTC · thread:thr_demo\n<!-- e:01JAGENTIC0000000000000001 src:user observed:2026-12-12 scope:shared -->\n- GOAT project switched from npm to pnpm.\n",
    );
    struct UncalledRunner;
    #[async_trait]
    impl DreamAgenticRunner for UncalledRunner {
        async fn run_agentic_dream(
            &self,
            _: AgenticDreamRequest,
        ) -> Result<AgenticDreamOutput, DreamSemanticError> {
            panic!("Dreaming must not call a provider after consent is revoked");
        }
    }
    let engine = svc.dream_engine();
    engine.set_provider_pool(Arc::new(StaticCandidates(vec![cand(
        "claudeAgent",
        "claudeAgent",
        &["claude-haiku-5-5"],
    )])));
    engine.set_agentic_runner(Arc::new(UncalledRunner));
    let auto = MemoryDreamModelConfig::default();
    assert_eq!(engine.resolve_effective_model(&auto).1, "agentic");
    svc.sync_dream_authorized_providers(&["!claudeAgent".into()]);
    assert_eq!(engine.resolve_effective_model(&auto).1, "agentic");

    let out = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(out.report.status, MemoryDreamStatus::Failed);
    assert_eq!(out.executed_mode, "agentic");
    assert_eq!(out.entries_consumed, 0);
    assert!(out.file_changes.is_empty());
    assert_eq!(
        out.report.fallback_reason.as_deref(),
        Some("no_authorized_memory_egress_provider")
    );
}

#[tokio::test]
async fn sandbox_enforces_claim_gate_self_correction_and_agentic_run_covers_both_l1_approvals() {
    let (_dir, svc) = open_svc("home-mac");
    write_file(
        &svc,
        "entities/goat-project.md",
        "# GOAT Project\n\n## Current\n- Default build tool is npm.\n\n## History\n- [2026-11-01] Initialized repository.\n",
    )
    .await;
    seed_shard(
        &svc,
        "2026-12-12",
        "home-mac",
        "# Episodic Log — 2026-12-12 (device: home-mac)\n\n## 10:00 UTC · thread:thr_demo\n\
         <!-- e:01JAGENTIC0000000000000001 src:user observed:2026-12-12 scope:shared -->\n\
         - GOAT project switched from npm to pnpm.\n- I prefer concise plain Korean reports.\n- Always verify tests before merging.\n",
    );

    struct MultiTurnFakeAgentRunner;
    #[async_trait]
    impl DreamAgenticRunner for MultiTurnFakeAgentRunner {
        async fn run_agentic_dream(
            &self,
            req: AgenticDreamRequest,
        ) -> Result<AgenticDreamOutput, DreamSemanticError> {
            let list = req.sandbox.list_files(None).await.expect("list_files");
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
                .expect("read_file");
            assert!(
                existing["content"]
                    .as_str()
                    .unwrap()
                    .contains("Default build tool is npm.")
            );

            // Blanking Current and junk slug MUST fail.
            assert!(
                req.sandbox
                    .propose_edit(
                        "entities/goat-project.md".to_owned(),
                        "# GOAT Project\n\n## Current\n\n## History\n- [2026-11-01] Initialized repository.\n".to_owned(),
                        Some("bad blanking".to_owned()),
                    )
                    .await
                    .is_err()
            );
            assert!(
                req.sandbox
                    .propose_edit(
                        "playbooks/할-수-있.md".to_owned(),
                        "# Junk\n\n## Current\n- noise\n".to_owned(),
                        None
                    )
                    .await
                    .is_err()
            );

            req.sandbox
                .propose_edit(
                    "entities/goat-project.md".to_owned(),
                    "# GOAT Project\n\n## Current\n- [2026-12-12] Default build tool is pnpm (thread:thr_demo).\n\n## History\n- [2026-11-01] Initialized repository.\n- [2026-12-12] Superseded: Default build tool is npm. (thread:thr_demo)\n".to_owned(),
                    Some("Reconciled pnpm migration".to_owned()),
                )
                .await
                .unwrap();
            req.sandbox
                .propose_edit(
                    "USER.md".to_owned(),
                    "# User Profile\n\n- [2026-12-12] Prefers concise plain Korean reports.\n"
                        .to_owned(),
                    None,
                )
                .await
                .unwrap();
            req.sandbox
                .propose_edit("MEMORY.md".to_owned(), "# Global Operating Rules\n\n- [2026-12-12] Always verify tests before merging.\n".to_owned(), None)
                .await
                .unwrap();
            Ok(agent_out(
                &req.sandbox,
                3,
                Some("Consolidated goat-project and staged L1 updates."),
            ))
        }
    }

    let engine = svc.dream_engine();
    engine.set_provider_pool(Arc::new(StaticCandidates(vec![cand(
        "codex",
        "codex",
        &["gpt-6-luna"],
    )])));
    engine.set_agentic_runner(Arc::new(MultiTurnFakeAgentRunner));

    let auto = MemoryDreamModelConfig::default();
    assert_eq!(engine.resolve_effective_model(&auto).1, "agentic");
    engine
        .model_consent_store()
        .revoke_provider_egress("codex")
        .unwrap();
    let (resolution, mode) = engine.resolve_effective_model(&auto);
    assert_eq!(mode, "agentic");
    assert_eq!(
        resolution.fallback_reason.as_deref(),
        Some("no_authorized_memory_egress_provider")
    );
    engine
        .model_consent_store()
        .grant_provider_egress("codex")
        .unwrap();

    let out = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            require_l1_approval: true,
            episodic_retention: MemoryEpisodicRetention::Never,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(out.report.status, MemoryDreamStatus::Completed);
    assert_eq!(out.executed_mode, "agentic");
    assert_eq!(out.resolved_model.as_deref(), Some("codex/gpt-6-luna"));
    assert_eq!(out.agent_turns, Some(3));
    assert_eq!(out.report.executed_tier.as_deref(), Some("agentic"));
    assert_eq!(
        out.report.resolved_model.as_deref(),
        Some("codex/gpt-6-luna")
    );

    let entity = read_file(&svc, "entities/goat-project.md").await;
    assert!(entity.contains("Default build tool is pnpm"));
    assert!(entity.contains("Superseded: Default build tool is npm."));
    assert!(svc.read_file("MEMORY.md".to_owned(), false).await.is_err());
    assert!(svc.read_file("USER.md".to_owned(), false).await.is_err());
    assert_eq!(out.pending_l1_approvals.len(), 2);

    assert!(svc.approve_pending_l1_approval(None).await.unwrap().applied);
    assert!(
        read_file(&svc, "MEMORY.md")
            .await
            .contains("Always verify tests before merging.")
    );
    assert!(
        read_file(&svc, "USER.md")
            .await
            .contains("Prefers concise plain Korean reports.")
    );

    let runs = svc
        .list_history_runs(Some(10), Some(MemoryHistoryRunKind::Dreaming))
        .await
        .unwrap();
    assert!(
        runs.iter()
            .any(|r| r.summary.contains("Agentic") && r.summary.contains("codex/gpt-6-luna"))
    );
}

#[tokio::test]
async fn legacy_cleanup_migration_repairs_offline_store_idempotently_and_supports_revert() {
    let (_tmp, svc) = open_svc("dev-legacy");
    let root = svc.memory_root();
    fs::write(
        root.join("USER.md"),
        "# User Profile\n\n- Prefers concise plain Korean.\n<!-- dream:l1 src:user -->\n- [2026-12-10] 2.\n<!-- dream:l1 src:user -->\n- [2026-12-10] 확인하겠습니다. 바로 점검할게요.\n",
    )
    .unwrap();
    fs::create_dir_all(root.join("projects")).unwrap();
    fs::write(
        root.join("projects/goat.md"),
        "# GOAT\n\n## Current\n\
         <!-- fact:--------- src:user observed:2026-12-10 -->\n- [2026-12-10] 기본 모델은 루나를 사용한다.\n\
         <!-- fact:--------- src:user observed:2026-12-10 -->\n- [2026-12-10] 기본 모델은 루나를 사용한다.\n\
         <!-- fact:--------- src:user observed:2026-12-11 -->\n- [2026-12-11] 한국어 설명을 선호한다.\n",
    )
    .unwrap();
    fs::create_dir_all(root.join("playbooks")).unwrap();
    fs::write(
        root.join("playbooks/할-수-있.md"),
        "# 할 수 있\n\n## Current\n- [2026-12-10] 테스트 방법\n",
    )
    .unwrap();
    write_legacy_cursor(
        root,
        r#"{"version":1,"dreamEpoch":2,"lastDreamAt":"2026-12-12T07:00:00Z","completedSessionsSinceDream":0,"consumedEntryIds":["e-old-1"]}"#,
    );

    let opts = TransactionalDreamOptions {
        model_policy: Some(DreamModelPolicy::DeterministicOnly),
        force: false,
        require_l1_approval: true,
        ..Default::default()
    };
    let r1 = svc.run_transactional_dream_now(opts.clone()).await.unwrap();
    assert_eq!(r1.report.status, MemoryDreamStatus::Completed);

    let goat_md = fs::read_to_string(root.join("projects/goat.md")).unwrap();
    assert!(!goat_md.contains("fact:---------"));
    assert_eq!(goat_md.matches("기본 모델은 루나를 사용한다.").count(), 1);
    assert!(goat_md.contains("한국어 설명을 선호한다."));

    let pending = svc.dream_engine().pending_l1_approvals().unwrap();
    let user_pending = pending
        .iter()
        .find(|p| p.path.as_deref() == Some("USER.md"))
        .unwrap();
    assert!(
        user_pending
            .proposed_content
            .contains("Prefers concise plain Korean.")
    );
    assert!(!user_pending.proposed_content.contains("- [2026-12-10] 2."));
    assert!(!user_pending.proposed_content.contains("확인하겠습니다"));
    assert_eq!(
        svc.dream_engine()
            .cursor_store()
            .load()
            .unwrap()
            .cleanup_migration_version,
        DREAM_CLEANUP_MIGRATION_VERSION
    );

    let r2 = svc.run_transactional_dream_now(opts).await.unwrap();
    assert_eq!(r2.report.status, MemoryDreamStatus::Skipped);
    assert_eq!(r2.note.as_deref(), Some("auto_gate_not_met"));

    let runs = svc
        .list_history_runs(Some(10), Some(MemoryHistoryRunKind::Dreaming))
        .await
        .unwrap();
    let cleanup_run = runs.iter().find(|r| r.run_id == r1.report.run_id).unwrap();
    assert!(cleanup_run.revertible);
    svc.revert_run(cleanup_run.run_id.clone(), None)
        .await
        .unwrap();
    assert!(
        fs::read_to_string(root.join("projects/goat.md"))
            .unwrap()
            .contains("fact:---------")
    );
}

#[tokio::test]
async fn agentic_store_audit_runs_on_legacy_migration_allows_relocation_and_blocks_silent_drop() {
    struct CleanupAuditAgent;
    #[async_trait]
    impl DreamAgenticRunner for CleanupAuditAgent {
        fn is_configured(&self) -> bool {
            true
        }
        async fn run_agentic_dream(
            &self,
            req: AgenticDreamRequest,
        ) -> Result<AgenticDreamOutput, DreamSemanticError> {
            assert!(req.cleanup_migration_mode);
            assert!(
                req.cleanup_flagged_pages
                    .iter()
                    .any(|p| p == "tasks/open.md")
            );
            assert!(
                build_agentic_dream_turn_prompt(&req)
                    .contains("ONE-TIME LEGACY STORE AUDIT & CLEANUP MODE")
            );
            assert!(
                req.sandbox
                    .propose_edit(
                        "tasks/open.md".to_owned(),
                        "# Open Tasks\n\n## Current\n".to_owned(),
                        None
                    )
                    .await
                    .is_err()
            );

            req.sandbox
                .propose_edit(
                    "concepts/workflow.md".to_owned(),
                    "# Workflow Rules\n\n## Current\n- [2026-12-10] Always finish PABCD review in 2 rounds.\n".to_owned(),
                    Some("Relocated permanent workflow rule".to_owned()),
                )
                .await
                .unwrap();
            req.sandbox
                .propose_edit(
                    "tasks/open.md".to_owned(),
                    "# Open Tasks\n\n## Current\n- [2026-12-10] Ship release v2.\n".to_owned(),
                    Some("Removed misfiled rule".to_owned()),
                )
                .await
                .unwrap();
            Ok(agent_out(&req.sandbox, 2, Some("Relocated misfiled rule")))
        }
    }

    let (_tmp, svc) = open_svc("dev-audit");
    let root = svc.memory_root();
    fs::create_dir_all(root.join("tasks")).unwrap();
    fs::write(
        root.join("tasks/open.md"),
        "# Open Tasks\n\n## Current\n- [2026-12-10] Always finish PABCD review in 2 rounds.\n- [2026-12-10] Ship release v2.\n",
    )
    .unwrap();
    write_legacy_cursor(
        root,
        r#"{"version":1,"dreamEpoch":1,"lastDreamAt":"2026-12-12T06:00:00Z","completedSessionsSinceDream":0}"#,
    );

    svc.dream_engine()
        .set_provider_pool(Arc::new(StaticCandidates(vec![cand(
            "codex",
            "codex",
            &["gpt-6-luna"],
        )])));
    svc.dream_engine()
        .set_agentic_runner(Arc::new(CleanupAuditAgent));
    svc.sync_dream_authorized_providers(&["codex".into()]);

    let out = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: false,
            require_l1_approval: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(out.report.status, MemoryDreamStatus::Completed);
    assert_eq!(out.report.executed_tier.as_deref(), Some("agentic"));
    assert_eq!(
        out.report.resolved_model.as_deref(),
        Some("codex/gpt-6-luna")
    );
    assert!(root.join("concepts/workflow.md").exists());
    let tasks_md = fs::read_to_string(root.join("tasks/open.md")).unwrap();
    assert!(tasks_md.contains("Ship release v2.") && !tasks_md.contains("PABCD review"));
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
            req.sandbox
                .propose_edit(
                    "MEMORY.md".to_owned(),
                    "# Operating Rules\n\n## Current\n- [2026-12-10] Never force-push main.\n"
                        .to_owned(),
                    None,
                )
                .await
                .unwrap();
            req.sandbox
                .propose_edit(
                    "USER.md".to_owned(),
                    "# User Profile\n\n## Current\n- Name: Jun\n".to_owned(),
                    None,
                )
                .await
                .unwrap();
            assert!(
                req.sandbox
                    .propose_edit(
                        "tasks/open.md".to_owned(),
                        "# Open Tasks\n\n## Current\n".to_owned(),
                        None
                    )
                    .await
                    .is_err()
            );
            Ok(agent_out(&req.sandbox, 2, None))
        }
    }

    let (_tmp, svc) = open_svc("dev-r1-reg");
    let root = svc.memory_root();
    fs::write(
        root.join("USER.md"),
        "# User Profile\n\n## Current\n- Name: Jun\n<!-- dream:l1 fact:stub -->\n- 2.\n",
    )
    .unwrap();
    fs::write(root.join("MEMORY.md"), "# Operating Rules\n\n## Current\n").unwrap();
    fs::create_dir_all(root.join("tasks")).unwrap();
    fs::write(root.join("tasks/open.md"), "# Open Tasks\n\n## Current\n- [2026-12-10] Never force-push main.\n- [2026-12-10] Ship release v2.\n").unwrap();
    write_legacy_cursor(
        root,
        r#"{"version":1,"dreamEpoch":1,"lastDreamAt":"2026-12-12T06:00:00Z","completedSessionsSinceDream":0}"#,
    );

    // Persisted DeterministicOnly policy is honored during hydration, and explicit switch updates it.
    svc.dream_engine()
        .model_consent_store()
        .save(&DreamModelConsentConfig {
            policy: DreamModelPolicy::DeterministicOnly,
            ..Default::default()
        })
        .unwrap();
    svc.hydrate_dream_model_from_settings(MemoryDreamModelConfig::default());
    assert_eq!(
        svc.dream_model_config().mode,
        MemoryDreamModelMode::DeterministicOnly
    );
    svc.update_dream_model(MemoryDreamModelConfig::default());
    assert_eq!(svc.dream_model_config().mode, MemoryDreamModelMode::Auto);

    svc.dream_engine()
        .set_provider_pool(Arc::new(StaticCandidates(vec![cand(
            "codex",
            "codex",
            &["gpt-6-luna"],
        )])));
    svc.dream_engine()
        .set_agentic_runner(Arc::new(UnapprovedL1RelocationAgent));
    svc.sync_dream_authorized_providers(&["codex".into()]);

    let out = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: false,
            require_l1_approval: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(
        fs::read_to_string(root.join("tasks/open.md"))
            .unwrap()
            .contains("Never force-push main.")
    );
    assert_eq!(
        svc.dream_engine()
            .cursor_store()
            .load()
            .unwrap()
            .cleanup_migration_version,
        0
    );

    assert_eq!(svc.dream_engine().pending_l1_approvals().unwrap().len(), 2);
    assert!(
        svc.approve_pending_l1_approval(Some(out.report.run_id))
            .await
            .unwrap()
            .applied
    );
    let user_after = fs::read_to_string(root.join("USER.md")).unwrap();
    assert!(!user_after.contains("- 2.") && user_after.contains("Name: Jun"));
    assert!(
        fs::read_to_string(root.join("MEMORY.md"))
            .unwrap()
            .contains("Never force-push main.")
    );
}
