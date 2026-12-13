use super::*;

#[tokio::test]
async fn lane_d_project_dream_never_becomes_a_global_rule() {
    for require_l1_approval in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let service = MemoryService::open(dir.path().to_path_buf(), "home", true, false).unwrap();
        let shard = service.memory_root().join("episodic/2026-12-12/home.md");
        fs::create_dir_all(shard.parent().unwrap()).unwrap();
        fs::write(shard, "## 10:00 UTC · thread:t1 · project:alpha\n<!-- e:example01 src:user observed:2026-12-12 scope:project -->\n- Always run cargo fmt before pushing code.\n- I prefer Rust for memory storage.\n").unwrap();
        let outcome = service.run_transactional_dream_now(TransactionalDreamOptions {
            force: true, require_l1_approval, episodic_retention: MemoryEpisodicRetention::Never,
            ..Default::default()
        }).await.unwrap();
        assert!(outcome.pending_l1_approvals.is_empty());
        assert!(service.read_file("projects/alpha.md".into(),false).await.unwrap().content.contains("cargo fmt"));
        for path in ["USER.md", "MEMORY.md"] {
            assert!(matches!(service.read_file(path.into(),false).await,Err(MemoryError::NotFound {..})));
        }
        for cleanup in [true,false] {
            let sandbox = DreamMemorySandbox::new_with_cleanup(service.clone(), vec![], &AgenticDreamBounds::default(), cleanup);
            assert!(sandbox.read_file("projects/alpha.md".into()).await.is_err());
            assert!(!sandbox.search("cargo".into(),None).await.unwrap().to_string().contains("alpha.md"));
        }
    }
}
