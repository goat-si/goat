use super::*;

struct AgentPool;

impl DreamProviderPool for AgentPool {
    fn list_candidates(&self) -> Vec<DreamProviderCandidate> {
        vec![DreamProviderCandidate {
            provider_instance_id: "claudeAgent".into(),
            driver_kind: "claudeAgent".into(),
            authenticated: true,
            ready: true,
            supports_tool_disabled_isolation: true,
            supports_agentic_sandbox: true,
            models: vec![DreamModelDescriptor {
                id: "claude-haiku-5-5".into(),
                is_lightweight: true,
                ..Default::default()
            }],
        }]
    }
}

struct SharedRun;

#[async_trait]
impl DreamAgenticRunner for SharedRun {
    async fn run_agentic_dream(
        &self,
        req: AgenticDreamRequest,
    ) -> Result<AgenticDreamOutput, DreamSemanticError> {
        assert!(req.entries.iter().all(|entry| entry.scope == "shared"));
        assert!(
            req.sandbox
                .read_file("projects/alpha.md".into())
                .await
                .is_err()
        );
        assert!(
            !req.sandbox
                .list_files(None)
                .await
                .unwrap()
                .to_string()
                .contains("alpha.md")
        );
        assert!(
            !req.sandbox
                .search("cargo".into(), None)
                .await
                .unwrap()
                .to_string()
                .contains("alpha.md")
        );
        Ok(AgenticDreamOutput::default())
    }
}

#[tokio::test]
async fn lane_d_project_dream_never_becomes_a_global_rule() {
    for require_l1_approval in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let service = MemoryService::open(dir.path().to_path_buf(), "home", true, false).unwrap();
        let engine = service.dream_engine();
        engine.set_provider_pool(Arc::new(AgentPool));
        engine.set_agentic_runner(Arc::new(SharedRun));
        let shard = service.memory_root().join("episodic/2026-12-12/home.md");
        fs::create_dir_all(shard.parent().unwrap()).unwrap();
        fs::write(&shard, "## 10:00 UTC · thread:t1 · project:alpha\n<!-- e:example01 src:user observed:2026-12-12 scope:project -->\n- Always run cargo fmt before pushing code.\n- I prefer Rust for memory storage.\n").unwrap();
        let outcome = service
            .run_transactional_dream_now(TransactionalDreamOptions {
                force: true,
                require_l1_approval,
                episodic_retention: MemoryEpisodicRetention::Never,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(outcome.executed_mode, "deterministic");
        assert!(outcome.pending_l1_approvals.is_empty());
        assert!(
            service
                .read_file("projects/alpha.md".into(), false)
                .await
                .unwrap()
                .content
                .contains("cargo fmt")
        );
        for path in ["USER.md", "MEMORY.md"] {
            assert!(matches!(
                service.read_file(path.into(), false).await,
                Err(MemoryError::NotFound { .. })
            ));
        }
        let mut file = OpenOptions::new().append(true).open(&shard).unwrap();
        writeln!(file, "## 11:00 UTC · thread:t2\n<!-- e:example02 src:user observed:2026-12-12 scope:shared -->\n- The project switched from npm to pnpm.").unwrap();
        drop(file);
        let next = service
            .run_transactional_dream_now(TransactionalDreamOptions {
                force: true,
                require_l1_approval,
                episodic_retention: MemoryEpisodicRetention::Never,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(next.executed_mode, "agentic");
        assert!(next.pending_l1_approvals.is_empty());
        for cleanup in [true, false] {
            let sandbox = DreamMemorySandbox::new_with_cleanup(
                service.clone(),
                vec![],
                &AgenticDreamBounds::default(),
                cleanup,
            );
            assert!(sandbox.read_file("projects/alpha.md".into()).await.is_err());
            assert!(
                !sandbox
                    .search("cargo".into(), None)
                    .await
                    .unwrap()
                    .to_string()
                    .contains("alpha.md")
            );
        }
    }
}

#[test]
fn legacy_project_records_require_a_validated_page_binding() {
    let mut entries = Vec::new();
    for path in ["projects/alpha.md", "projects/../beta.md", "MEMORY.md", ""] {
        let record = serde_json::json!({
            "id":"record","at":"2026-12-12T00:00:00Z","deviceId":"home",
            "actor":"user","scope":"project","path":path,"text":"Only alpha uses the blue release."
        });
        parse_legacy_jsonl_episodic_shard(
            &record.to_string(),
            "2026-12-12",
            &BTreeSet::new(),
            &mut entries,
        );
    }
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].project_key.as_deref(), Some("alpha"));
}
