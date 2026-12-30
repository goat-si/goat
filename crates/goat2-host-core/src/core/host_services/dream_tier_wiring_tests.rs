use super::*;
use goat2_contracts::MemoryDreamStatus;
use goat2_engine_api::{
    EngineError, EngineFactory, EngineHandle, ProviderTarget, SessionSpec, TextGenerationRequest,
};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

struct FakeDreamTextFactory {
    requests: Mutex<Vec<TextGenerationRequest>>,
    answer: Mutex<serde_json::Value>,
    fail: AtomicBool,
}

#[async_trait::async_trait]
impl EngineFactory for FakeDreamTextFactory {
    async fn start(&self, _: SessionSpec) -> Result<EngineHandle, EngineError> {
        Err(EngineError::Unavailable("unused".into()))
    }
    fn capabilities(&self) -> goat2_contracts::ProviderCapabilities {
        crate::engine::codex::codex_capabilities()
    }
    async fn probe_instance(
        &self,
        _: &ProviderTarget,
    ) -> Result<goat2_contracts::ProviderProbeResult, EngineError> {
        Ok(serde_json::from_value(serde_json::json!({
            "installed": true,
            "version": null,
            "status": "ready",
            "auth": { "status": "authenticated" },
            "models": [
                { "slug": "claude-haiku-4-5", "name": "Claude Haiku", "isCustom": false, "supportsTextGeneration": true },
                { "slug": "claude-sonnet-4-5", "name": "Claude Sonnet", "isCustom": false, "supportsTextGeneration": true }
            ],
            "checkedAt": chrono::Utc::now().to_rfc3339()
        }))
        .unwrap())
    }
    async fn generate_text(
        &self,
        _: &ProviderTarget,
        request: TextGenerationRequest,
    ) -> Result<serde_json::Value, EngineError> {
        self.requests.lock().unwrap().push(request);
        if self.fail.load(Ordering::Relaxed) {
            return Err(EngineError::Unavailable("provider offline".into()));
        }
        Ok(self.answer.lock().unwrap().clone())
    }
}

#[tokio::test]
async fn host_memory_v2_wires_provider_pool_and_tool_disabled_semantic_consolidator() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();

    let factory = Arc::new(FakeDreamTextFactory {
        requests: Mutex::new(Vec::new()),
        answer: Mutex::new(serde_json::json!({ "files": [] })),
        fail: AtomicBool::new(false),
    });
    let codex_factory = Arc::new(FakeDreamTextFactory {
        requests: Mutex::new(Vec::new()),
        answer: Mutex::new(serde_json::json!({ "files": [] })),
        fail: AtomicBool::new(false),
    });
    let factories = [
        (
            "claudeAgent".to_owned(),
            factory.clone() as Arc<dyn EngineFactory>,
        ),
        (
            "codex".to_owned(),
            codex_factory.clone() as Arc<dyn EngineFactory>,
        ),
    ]
    .into_iter()
    .collect();
    let (store, _) = crate::store::LaneAStore::open(&data).unwrap();
    let opts = crate::core::HostOptions::new(
        data.clone(),
        1,
        "test".into(),
        data.to_string_lossy().into_owned(),
    );
    let host = crate::core::Host::open_with_factories(
        opts,
        Arc::new(store),
        factories,
        crate::stall::StallRecorder::open(&data).unwrap(),
    )
    .unwrap();

    // Wire production memory v2 subsystems (called by `Host::start()` in production), then
    // explicitly disable the multi-turn agentic runner so this legacy test isolates the
    // 1-turn tool-disabled `HostDreamSemanticConsolidator` path.
    host.start_memory_v2_subsystems();
    host.inner
        .secrets
        .memory()
        .dream_engine()
        .set_agentic_runner(Arc::new(crate::memory::dream::NoopDreamAgenticRunner));

    // Populate live provider snapshot so `HostDreamProviderPool` sees `codex` with
    // verified tool-disabled text generation support.
    host.inner.providers.refresh(&host, None).await.unwrap();
    assert!(
        host.inner.providers.current().is_some(),
        "provider list must be populated after initial refresh"
    );
    let memory = host.inner.secrets.memory().clone();

    // Seed an episodic entry so Stage 2 produces a candidate plan for semantic consolidation.
    let ep_dir = memory.memory_root().join("episodic/2026-12-09");
    std::fs::create_dir_all(&ep_dir).unwrap();
    std::fs::write(
        ep_dir.join("dev.md"),
        "# Episodic Log — 2026-12-09 (device: dev)\n\n\
         ## 10:00 UTC · thread:t1\n\
         <!-- e:01JHOSTDREAM00000000000001 src:user observed:2026-12-09 scope:shared -->\n\
         - Always run cargo fmt before opening a PR.\n",
    )
    .unwrap();

    // 1. Under fail-closed Auto policy with NoopDreamAgenticRunner (and `*` revoked),
    //    Dreaming fails closed without local consolidation or calling `generate_text`.
    let mut all_revoked = crate::memory::dream::DreamModelConsentConfig::default();
    all_revoked.revoked_providers.insert("*".to_owned());
    memory
        .dream_engine()
        .model_consent_store()
        .save(&all_revoked)
        .unwrap();
    let dream_opts = crate::memory::dream::TransactionalDreamOptions {
        force: true,
        require_l1_approval: false,
        ..Default::default()
    };
    let r0 = memory
        .dream_engine()
        .run_transactional_dream(&memory, chrono::Utc::now(), &dream_opts)
        .await
        .unwrap();
    assert_eq!(r0.report.status, MemoryDreamStatus::Failed);
    assert_eq!(
        r0.executed_tier,
        crate::memory::dream::DreamExecutionTier::Tier0Deterministic
    );
    assert_eq!(
        r0.fallback_reason.as_deref(),
        Some("agentic_runner_unconfigured")
    );
    assert!(factory.requests.lock().unwrap().is_empty());

    // 1a. Explicit DeterministicOnly opt-in completes locally without calling `generate_text`.
    let det_opts = crate::memory::dream::TransactionalDreamOptions {
        force: true,
        require_l1_approval: false,
        model_policy: Some(crate::memory::dream::DreamModelPolicy::DeterministicOnly),
        ..Default::default()
    };
    let r_det = memory
        .dream_engine()
        .run_transactional_dream(&memory, chrono::Utc::now(), &det_opts)
        .await
        .unwrap();
    assert_eq!(r_det.report.status, MemoryDreamStatus::Completed);
    assert_eq!(
        r_det.executed_tier,
        crate::memory::dream::DreamExecutionTier::Tier0Deterministic
    );
    assert!(factory.requests.lock().unwrap().is_empty());
    assert!(codex_factory.requests.lock().unwrap().is_empty());

    // 1b. Authorizing ONLY `codex` (while `*` is revoked) stays fail-closed (Tier 0) in
    //     `HostDreamProviderPool` because codex text_generation is NOT in the tool-disabled allowlist.
    let candidates = memory.dream_engine().provider_pool().list_candidates();
    let mut codex_only = all_revoked;
    codex_only.authorized_providers.insert("codex".to_owned());
    let res_codex = crate::memory::dream::resolve_dream_model(
        &crate::memory::dream::DreamModelPolicy::Auto,
        &codex_only,
        &candidates,
        None,
    );
    assert_eq!(
        res_codex.tier,
        crate::memory::dream::DreamExecutionTier::Tier0Deterministic,
        "codex driver must stay fail-closed until true tool-disabled isolation exists"
    );
    assert!(codex_factory.requests.lock().unwrap().is_empty());

    // 2. Default-ON connected consent (with `claudeAgent` verified tool-disabled) resolves
    //    Tier 1 and invokes `HostDreamSemanticConsolidator` via `generate_text` inside an
    //    empty private temp cwd (never `memory_root`).
    let consent = crate::memory::dream::DreamModelConsentConfig::default();
    let res_claude = crate::memory::dream::resolve_dream_model(
        &crate::memory::dream::DreamModelPolicy::Auto,
        &consent,
        &candidates,
        None,
    );
    assert!(
        matches!(
            res_claude.tier,
            crate::memory::dream::DreamExecutionTier::Tier1AutoProvider {
                ref provider_instance_id,
                ref model_id,
                ..
            } if provider_instance_id == "claudeAgent" && model_id == "claude-haiku-4-5"
        ),
        "expected Tier1AutoProvider with claudeAgent/claude-haiku-4-5, got {:?} (fallback={:?})",
        res_claude.tier,
        res_claude.fallback_reason
    );
    let semantic_req = crate::memory::dream::DreamSemanticRequest {
        tier: res_claude.tier.clone(),
        bounds: crate::memory::dream::DreamConsolidationBounds::default(),
        documents: vec![crate::memory::dream::DreamSanitizedDocument {
            path: "entities/tooling.md".to_owned(),
            is_l1: false,
            sanitized_data_block: crate::memory::dream::build_sanitized_semantic_data_block(
                "- Prefer pnpm over npm for workspace packages.",
                4096,
            ),
        }],
    };
    memory
        .dream_engine()
        .semantic_consolidator()
        .propose(semantic_req.clone())
        .await
        .unwrap();
    {
        let reqs = factory.requests.lock().unwrap();
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].model, "claude-haiku-4-5");
        assert!(reqs[0].prompt.contains("<memory_consolidation_data>"));
        assert_ne!(
            reqs[0].cwd,
            memory.memory_root(),
            "semantic consolidator must NEVER expose memory_root as cwd"
        );
        assert_eq!(
            reqs[0].output_schema,
            crate::memory::dream::dream_semantic_output_schema()
        );
    }

    // 3. When `generate_text` fails, `HostDreamSemanticConsolidator` surfaces ModelFailure.
    factory.fail.store(true, Ordering::Relaxed);
    let err = memory
        .dream_engine()
        .semantic_consolidator()
        .propose(semantic_req)
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            crate::memory::dream::DreamSemanticError::ModelFailure { .. }
        ),
        "expected ModelFailure, got {err:?}"
    );

    host.shutdown().await;
}
