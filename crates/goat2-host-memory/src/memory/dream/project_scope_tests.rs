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
                model_policy: Some(DreamModelPolicy::DeterministicOnly),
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
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&shard)
            .unwrap();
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

struct ScopedRun;

#[async_trait]
impl DreamAgenticRunner for ScopedRun {
    async fn run_agentic_dream(
        &self,
        req: AgenticDreamRequest,
    ) -> Result<AgenticDreamOutput, DreamSemanticError> {
        assert_eq!(req.entries.len(), 1);
        let entry = &req.entries[0];
        let sandbox = &req.sandbox;
        let (path, fact) = match entry.scope.as_str() {
            "project" => {
                let key = entry.project_key.as_deref().unwrap();
                let other = if key == "alpha" { "beta" } else { "alpha" };
                assert_eq!((req.user_l1_chars, req.rules_l1_chars), (0, 0));
                assert!(!req.cleanup_migration_mode && req.cleanup_flagged_pages.is_empty());
                let main = format!("projects/{key}.md");
                let part = format!("projects/{key}/part-2.md");
                assert!(
                    sandbox.read_file(part.clone()).await.unwrap()["content"]
                        .as_str()
                        .unwrap()
                        .contains(key)
                );
                assert!(sandbox.list_files(Some("concepts/".into())).await.is_err());
                assert!(
                    sandbox
                        .list_files(Some(format!("projects/{other}/")))
                        .await
                        .is_err()
                );
                let prompt = build_agentic_dream_turn_prompt(&req);
                assert!(
                    prompt.contains(&main)
                        && !prompt.contains("USER.md")
                        && !prompt.contains("MEMORY.md")
                );
                let list = sandbox.list_files(None).await.unwrap();
                assert_eq!(list["total"], 1);
                assert_eq!(list["files"][0]["path"], part);
                let results = sandbox.search("marker".into(), None).await.unwrap();
                assert_eq!(results["hits"].as_array().unwrap().len(), 1);
                assert_eq!(results["hits"][0]["path"], part);
                for denied in [
                    "USER.md".into(),
                    "MEMORY.md".into(),
                    "TAXONOMY.md".into(),
                    "concepts/tools.md".into(),
                    format!("projects/{other}.md"),
                    format!("projects/{other}/part-2.md"),
                    format!("projects/{key}/history.md"),
                    format!("projects/{key}/../{other}.md"),
                    format!("projects/{key}/part-02.md"),
                ] {
                    assert!(sandbox.read_file(denied.clone()).await.is_err());
                    assert!(
                        sandbox
                            .propose_edit(denied.clone(), "# Invalid\n".into(), None)
                            .await
                            .is_err()
                    );
                    assert!(
                        sandbox
                            .propose_patch(
                                denied,
                                MemoryPatchRequest {
                                    append_current: vec!["invalid rule".into()],
                                    ..Default::default()
                                },
                                None
                            )
                            .await
                            .is_err()
                    );
                }
                (main, format!("Use cargo fmt for {key} releases."))
            }
            "shared" => {
                assert!(
                    sandbox
                        .read_file("projects/alpha/part-2.md".into())
                        .await
                        .is_err()
                );
                assert!(
                    sandbox
                        .propose_edit("projects/alpha.md".into(), "# Invalid\n".into(), None)
                        .await
                        .is_err()
                );
                assert!(
                    !sandbox
                        .list_files(None)
                        .await
                        .unwrap()
                        .to_string()
                        .contains("projects/")
                );
                (
                    "concepts/releases.md".into(),
                    "Use signed tags for shared releases.".into(),
                )
            }
            _ => panic!("unexpected scope"),
        };
        assert_eq!(entry.bullets, std::slice::from_ref(&fact));
        sandbox
            .propose_edit(
                path.clone(),
                format!("# Releases\n\n## Current\n- {fact} (2026-12-12, thread:t1)\n"),
                None,
            )
            .await
            .unwrap();
        assert!(
            sandbox.read_file(path).await.unwrap()["content"]
                .as_str()
                .unwrap()
                .contains(&fact)
        );
        Ok(AgenticDreamOutput {
            turns: 1,
            ..Default::default()
        })
    }
}

#[tokio::test]
async fn project_and_mixed_batches_use_isolated_agentic_sessions() {
    for mixed in [false, true] {
        for require_l1_approval in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let service =
                MemoryService::open(dir.path().to_path_buf(), "home", true, false).unwrap();
            let engine = service.dream_engine();
            engine.set_provider_pool(Arc::new(AgentPool));
            engine.set_agentic_runner(Arc::new(ScopedRun));
            let root = service.memory_root();
            for path in [
                "USER.md",
                "MEMORY.md",
                "concepts/tools.md",
                "projects/alpha/part-2.md",
                "projects/beta/part-2.md",
            ] {
                fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
                fs::write(root.join(path), format!("# marker {path}\n")).unwrap();
            }
            let shard = root.join("episodic/2026-12-12/home.md");
            fs::create_dir_all(shard.parent().unwrap()).unwrap();
            let mut raw = "## 10:00 UTC · thread:t1 · project:alpha\n<!-- e:example01 src:user observed:2026-12-12 scope:project -->\n- Use cargo fmt for alpha releases.\n".to_owned();
            if mixed {
                raw.push_str("## 11:00 UTC · thread:t2\n<!-- e:example02 src:user observed:2026-12-12 scope:shared -->\n- Use signed tags for shared releases.\n## 12:00 UTC · thread:t3 · project:beta\n<!-- e:example03 src:user observed:2026-12-12 scope:project -->\n- Use cargo fmt for beta releases.\n");
            }
            fs::write(shard, raw).unwrap();
            let outcome = service
                .run_transactional_dream_now(TransactionalDreamOptions {
                    force: true,
                    require_l1_approval,
                    episodic_retention: MemoryEpisodicRetention::Never,
                    ..Default::default()
                })
                .await
                .unwrap();
            assert_eq!(
                outcome.executed_mode, "agentic",
                "{:?}",
                outcome.fallback_reason
            );
            assert_eq!(outcome.fallback_reason, None);
            assert!(outcome.pending_l1_approvals.is_empty());
            assert_eq!(outcome.entries_consumed, if mixed { 3 } else { 1 });
            for path in [
                "USER.md",
                "MEMORY.md",
                "concepts/tools.md",
                "projects/alpha/part-2.md",
                "projects/beta/part-2.md",
            ] {
                assert_eq!(
                    fs::read_to_string(root.join(path)).unwrap(),
                    format!("# marker {path}\n")
                );
            }
            assert!(
                fs::read_to_string(root.join("projects/alpha.md"))
                    .unwrap()
                    .contains("alpha releases")
            );
            assert_eq!(root.join("projects/beta.md").exists(), mixed);
            assert_eq!(root.join("concepts/releases.md").exists(), mixed);
            if mixed {
                assert!(
                    fs::read_to_string(root.join("projects/beta.md"))
                        .unwrap()
                        .contains("beta releases")
                );
                let shared = fs::read_to_string(root.join("concepts/releases.md")).unwrap();
                assert!(shared.contains("signed tags") && !shared.contains("cargo fmt"));
            }
        }
    }
}

#[tokio::test]
async fn wildcard_revocation_keeps_only_explicit_codex_grant() {
    let dir = tempfile::tempdir().unwrap();
    let service = MemoryService::open(dir.path().to_path_buf(), "home", true, false).unwrap();
    let engine = service.dream_engine();
    engine.sync_egress(&["codex".into()]).unwrap();
    let consent = engine.current_consent().unwrap();
    assert_eq!(consent.revoked_providers, BTreeSet::from(["*".into()]));
    assert_eq!(
        consent.authorized_providers,
        BTreeSet::from(["codex".into()])
    );
    assert!(!consent.is_provider_authorized("other"));
    let mut candidates = AgentPool.list_candidates();
    candidates[0].provider_instance_id = "codex".into();
    candidates[0].driver_kind = "codex".into();
    candidates[0].models[0].id = "gpt-6-luna".into();
    let policy = DreamModelPolicy::Pinned {
        provider_instance_id: "codex".into(),
        model_id: "gpt-6-luna".into(),
    };
    assert!(matches!(
        resolve_agentic_dream_model(&policy, &consent, &candidates).tier,
        DreamExecutionTier::Tier2PinnedOverride { .. }
    ));
    engine.sync_egress(&["other".into()]).unwrap();
    assert!(matches!(
        resolve_agentic_dream_model(&policy, &engine.current_consent().unwrap(), &candidates).tier,
        DreamExecutionTier::Tier0Deterministic
    ));
}

#[derive(Clone, Copy)]
enum Interruption {
    ForgedEdit,
    ConcurrentEdit,
    WriteRejected,
    PendingConflict,
}

#[async_trait]
impl DreamAgenticRunner for Interruption {
    async fn run_agentic_dream(
        &self,
        req: AgenticDreamRequest,
    ) -> Result<AgenticDreamOutput, DreamSemanticError> {
        let sandbox = &req.sandbox;
        if req.entries[0].scope == "shared" {
            sandbox
                .propose_edit(
                    "concepts/tools.md".into(),
                    "# Tools\n\n## Current\n- Use signed tags for releases.\n".into(),
                    None,
                )
                .await
                .unwrap();
            sandbox
                .propose_edit(
                    "USER.md".into(),
                    "# User\n- I prefer signed tags for releases.\n".into(),
                    None,
                )
                .await
                .unwrap();
            return Ok(AgenticDreamOutput::default());
        }
        let path = "projects/alpha.md";
        sandbox
            .propose_edit(
                path.into(),
                "# Alpha\n\n## Current\n- Use cargo fmt for alpha.\n".into(),
                None,
            )
            .await
            .unwrap();
        match self {
            Self::ForgedEdit => {
                let mut edits = sandbox.snapshot_staged_edits();
                edits[0].path = "MEMORY.md".into();
                edits[0].is_l1 = true;
                return Ok(AgenticDreamOutput {
                    staged_edits: edits,
                    ..Default::default()
                });
            }
            Self::PendingConflict => (),
            Self::ConcurrentEdit => fs::write(
                sandbox.service.memory_root().join(path),
                "# Concurrent edit\n",
            )
            .unwrap(),
            Self::WriteRejected => fs::write(
                sandbox.service.memory_root().join("projects/Alpha.md"),
                "# Case collision\n",
            )
            .unwrap(),
        }
        Ok(AgenticDreamOutput::default())
    }
}

#[tokio::test]
async fn mixed_batch_rejection_preserves_all_scopes_and_cursor() {
    for interruption in [
        Interruption::ForgedEdit,
        Interruption::ConcurrentEdit,
        Interruption::WriteRejected,
        Interruption::PendingConflict,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let svc = MemoryService::open(dir.path().to_owned(), "home", true, false).unwrap();
        let engine = svc.dream_engine();
        engine.set_provider_pool(Arc::new(AgentPool));
        engine.set_agentic_runner(Arc::new(interruption));
        let root = svc.memory_root();
        let now = Utc::now();
        fs::create_dir_all(root.join("projects")).unwrap();
        fs::create_dir_all(root.join("episodic/2026-12-12")).unwrap();
        fs::write(root.join("episodic/2026-12-12/home.md"),"## 10:00 UTC · thread:t1 · project:alpha\n<!-- e:example01 src:user observed:2026-12-12 scope:project -->\n- Use cargo fmt for alpha.\n## 11:00 UTC · thread:t2\n<!-- e:example02 src:user observed:2026-12-12 scope:shared -->\n- Use signed tags for releases.\n").unwrap();
        if matches!(interruption, Interruption::PendingConflict) {
            engine
                .write_pending_l1_approvals(
                    &[PendingL1Approval {
                        run_id: "prior".into(),
                        at: (now - chrono::Duration::hours(1)).to_rfc3339(),
                        base_sha256: sha256_str_hex(""),
                        path: Some("USER.md".into()),
                        proposed_content: "Keep the prior proposal.".into(),
                        unified_diff: "+ prior".into(),
                    }],
                    false,
                )
                .unwrap();
        }
        let before = svc.sync_hello_state().await.unwrap().1;
        let history_bytes = goat2_memory::history::total_history_bytes(root).unwrap();
        let result = svc
            .run_transactional_dream_at(
                TransactionalDreamOptions {
                    force: true,
                    require_l1_approval: true,
                    ..Default::default()
                },
                now,
            )
            .await
            .unwrap();
        if matches!(interruption, Interruption::PendingConflict) {
            // An existing pending L1 approval must NEVER abort mixed L2/project writes:
            // project + L2 commit cleanly, the prior pending USER.md proposal is preserved,
            // and the project entry advances the cursor.
            assert_eq!(result.report.status, MemoryDreamStatus::Completed);
            assert_eq!(engine.pending_l1_approvals().unwrap()[0].run_id, "prior");
            assert!(root.join("projects/alpha.md").exists());
            assert!(root.join("concepts/tools.md").exists());
            assert!(!root.join("USER.md").exists());
            assert!(
                engine
                    .cursor_store()
                    .load()
                    .unwrap()
                    .consumed_entry_ids
                    .contains("example01")
            );
            continue;
        }
        assert_eq!(result.report.status, MemoryDreamStatus::Failed);
        assert_eq!(result.entries_consumed, 0);
        assert!(
            svc.ops_since(before, 100, 1024 * 1024)
                .await
                .unwrap()
                .0
                .is_empty()
        );
        assert_eq!(
            goat2_memory::history::total_history_bytes(root).unwrap(),
            history_bytes
        );
        assert!(result.file_changes.is_empty());
        assert_eq!(engine.cursor_store().load().unwrap().dream_epoch, 0);
        assert!(engine.pending_l1_approvals().unwrap().is_empty());
        for path in ["concepts/tools.md", "USER.md", "MEMORY.md"] {
            assert!(!root.join(path).exists());
        }
        if matches!(interruption, Interruption::ConcurrentEdit) {
            assert_eq!(
                fs::read_to_string(root.join("projects/alpha.md")).unwrap(),
                "# Concurrent edit\n"
            );
        }
    }
}

#[tokio::test]
async fn unavailable_agentic_dream_leaves_pending_recovery_and_history_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(dir.path().to_owned(), "home", true, false).unwrap();
    let root = svc.memory_root();
    fs::create_dir_all(root.join("episodic/2026-12-12")).unwrap();
    fs::write(root.join("episodic/2026-12-12/home.md"),"## 10:00 UTC · thread:t1 · project:alpha\n<!-- e:example01 src:user observed:2026-12-12 scope:project -->\n- Use cargo fmt for alpha.\n").unwrap();
    let interrupted = root.join(".dream/dream-interrupted");
    fs::create_dir_all(&interrupted).unwrap();
    let pending = root.join(".dream/pending_l1_approval.json");
    let original = r#"{"runId":"stale","at":"2026-12-12T00:00:00Z","baseSha256":"stale","proposedContent":"old","unifiedDiff":"old","path":"USER.md"}"#;
    fs::write(&pending, original).unwrap();
    let history = root.join(".history/runs.jsonl");
    let before = fs::read(&history).ok();
    let started = crate::memory::commands::dream_now(&svc, None)
        .await
        .unwrap()
        .memory_dream
        .unwrap();
    assert_eq!(started.status, MemoryDreamStatus::Running);
    // The run settles in the background; its outcome and report follow in the status.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let outcome = loop {
        if let Some(found) = svc
            .dream_engine()
            .recent_outcomes()
            .into_iter()
            .find(|o| o.run_id == started.run_id)
        {
            break found;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the dream never settled"
        );
        // discipline-allow: test-fixed-sleep bounded 10 s poll of in-process dream outcomes, no child process
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(outcome.status, MemoryDreamStatus::Failed);
    let report = svc.last_dream_report().unwrap();
    assert_eq!(report.run_id, started.run_id);
    assert_eq!(report.executed_tier.as_deref(), Some("agentic"));
    assert_eq!(
        svc.refresh_status_now()
            .await
            .unwrap()
            .dream_last_run_tier
            .as_deref(),
        Some("failed")
    );
    assert!(interrupted.exists());
    assert_eq!(fs::read_to_string(pending).unwrap(), original);
    assert_eq!(fs::read(history).ok(), before);
}

#[tokio::test]
async fn filtered_noise_never_reaches_the_local_planner() {
    let dir = tempfile::tempdir().unwrap();
    let service = MemoryService::open(dir.path().to_owned(), "home", true, false).unwrap();
    let root = service.memory_root();
    let shard = root.join("episodic/2026-12-12/home.md");
    fs::create_dir_all(shard.parent().unwrap()).unwrap();
    fs::write(shard,"## 10:00 UTC · thread:t1 · project:alpha\n<!-- e:noise01 src:assistant observed:2026-12-12 scope:project -->\n- Checking the project now.\n").unwrap();
    let result = service
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(result.note.as_deref(), Some("no_clean_episodic_signal"));
    assert_eq!(result.entries_consumed, 1);
    assert!(result.agent_turns.is_none());
    assert!(result.file_changes.is_empty());
    assert!(!root.join("projects/alpha.md").exists());
}

#[tokio::test]
async fn project_binding_rejects_aliases_and_accepts_canonical_parts() {
    let dir = tempfile::tempdir().unwrap();
    let service = MemoryService::open(dir.path().to_owned(), "home", true, false).unwrap();
    let bounds = AgenticDreamBounds::default();
    for invalid in ["../alpha", "alpha/other", "", ".alpha"] {
        assert!(
            DreamMemorySandbox::for_project(service.clone(), vec![], &bounds, invalid).is_err()
        );
    }
    let projects = service.memory_root().join("projects");
    fs::create_dir_all(projects.join("Alpha")).unwrap();
    fs::write(projects.join("Alpha.md"), "# Private\n").unwrap();
    fs::write(projects.join("Alpha/part-2.md"), "# Private\n").unwrap();
    let sandbox =
        DreamMemorySandbox::for_project(service.clone(), vec![], &bounds, "alpha").unwrap();
    for path in ["projects/alpha.md", "projects/alpha/part-2.md"] {
        assert!(sandbox.read_file(path.into()).await.is_err());
    }
    let sandbox = DreamMemorySandbox::for_project(service, vec![], &bounds, "p").unwrap();
    let part = "projects/p/part-2.md";
    sandbox
        .propose_edit(
            part.into(),
            "# Release\n\n## Current\n- Use signed tags.\n".into(),
            None,
        )
        .await
        .unwrap();
    sandbox
        .propose_patch(
            part.into(),
            MemoryPatchRequest {
                append_current: vec!["Publish release notes after testing.".into()],
                ..Default::default()
            },
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        sandbox.search("release notes".into(), None).await.unwrap()["hits"][0]["path"],
        part
    );
    assert_eq!(
        sandbox.list_files(None).await.unwrap()["files"][0]["path"],
        part
    );
}
