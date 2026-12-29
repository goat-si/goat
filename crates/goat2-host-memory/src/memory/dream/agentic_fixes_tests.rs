//! Regression tests for Memory Dreaming fixes (default-on consent opt-out, Antigravity ACP/semantic,
//! partial-patch memory_edit, L1 junk filtering + stale pending pruning, honest status telemetry, and
//! Stage 3/4 + non-additive pending L1 preservation).

use super::agentic_tests::{
    StaticCandidates, agent_out, cand, open_svc, pending_l1, seed_shard, write_file,
};
use super::*;
use goat2_contracts::{MemoryDreamModelConfig, MemoryDreamModelMode, ModelSelection};

#[test]
fn issue1_connected_providers_authorized_by_default_opt_out_and_v1_migration() {
    let dir = tempfile::tempdir().unwrap();
    let store = DreamModelConsentStore::new(dir.path().to_path_buf());
    let agy = cand("antigravity", "antigravity", &["claude-sonnet-5-5"]);
    let mut offline_agy = agy.clone();
    offline_agy.authenticated = false;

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
    let policy = DreamModelPolicy::from_contract(&pinned_cfg);
    assert_eq!(
        resolve_agentic_dream_model(&policy, &default_cfg, std::slice::from_ref(&agy)).tier,
        DreamExecutionTier::Tier2PinnedOverride {
            provider_instance_id: "antigravity".to_owned(),
            model_id: "claude-sonnet-5-5".to_owned(),
        }
    );

    let offline = resolve_agentic_dream_model(&policy, &default_cfg, &[offline_agy]);
    assert_eq!(offline.tier, DreamExecutionTier::Tier0Deterministic);
    assert_eq!(
        offline.fallback_reason.as_deref(),
        Some("pinned_provider_not_ready_or_unauthenticated")
    );

    let opted_out = store
        .set_authorized_providers(&["!antigravity".to_owned()])
        .unwrap();
    assert!(
        !opted_out.is_provider_authorized("antigravity")
            && opted_out.is_provider_authorized("codex")
    );
    let conflict = store
        .set_authorized_providers(&["codex".to_owned(), "!codex".to_owned()])
        .unwrap();
    assert!(!conflict.is_provider_authorized("codex"));

    let wildcard_only = store.set_authorized_providers(&["!*".to_owned()]).unwrap();
    assert!(
        !wildcard_only.is_provider_authorized("codex")
            && !wildcard_only.is_provider_authorized("antigravity")
    );
    let wildcard_codex = store
        .set_authorized_providers(&["!*".to_owned(), "codex".to_owned()])
        .unwrap();
    assert!(
        wildcard_codex.is_provider_authorized("codex")
            && !wildcard_codex.is_provider_authorized("antigravity")
    );

    let reset = store
        .set_authorized_providers(std::iter::empty::<String>())
        .unwrap();
    assert!(reset.is_provider_authorized("antigravity") && reset.is_provider_authorized("codex"));

    let policy_path = dir.path().join(".dream/model_policy.json");
    fs::create_dir_all(policy_path.parent().unwrap()).unwrap();
    fs::write(
        &policy_path,
        r#"{"version":1,"authorizedProviders":["codex"]}"#,
    )
    .unwrap();
    let migrated = store.load().unwrap();
    assert_eq!(migrated.version, 2);
    assert!(
        migrated.is_provider_authorized("codex") && !migrated.is_provider_authorized("antigravity")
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
    assert!(!is_allowed_dream_permission_request(
        &RequestKind::Approval,
        "Run memory_list?",
        None
    ));
    assert!(!matches_allowed_dream_tool_name("bash"));
    assert!(!matches_allowed_dream_tool_name("mcp_goat_thread_launch"));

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

    let conflict = serde_json::json!({"files": [{ "path": "USER.md", "proposed_content": "A", "content": "B" }]});
    assert!(normalize_dream_semantic_json(&conflict).is_none());
    assert!(normalize_dream_semantic_json(&serde_json::json!({})).is_none());
    assert!(normalize_dream_semantic_json(&serde_json::json!({"files": "bad"})).is_none());
}

#[tokio::test]
async fn issue3_memory_edit_partial_patch_mode_avoids_silent_drop_and_secret_oracle() {
    let (_dir, svc) = open_svc("home-mac");
    let mut initial = String::from("# Project Big\n\n## Current\n");
    for i in 0..120 {
        initial.push_str(&format!("- Existing architectural invariant #{i}.\n"));
    }
    initial.push_str("\n## History\n- [2026-11-01] Project started.\n");
    write_file(&svc, "projects/big-project.md", &initial).await;

    let sandbox = DreamMemorySandbox::for_project(
        svc.clone(),
        Vec::new(),
        &AgenticDreamBounds::default(),
        "big-project",
    )
    .unwrap();

    // 1. append_current deduplicates without rewriting 120 existing bullets.
    let res1 = sandbox
        .propose_patch(
            "projects/big-project.md".to_owned(),
            MemoryPatchRequest {
                append_current: vec![
                    "Use partial patch mode for large memory files.".to_owned(),
                    "Existing architectural invariant #0.".to_owned(),
                ],
                ..Default::default()
            },
            Some("append partial patch note".to_owned()),
        )
        .await
        .unwrap();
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

    // 2. edits replaces Current line and refuses History edits.
    let res2 = sandbox
        .propose_patch(
            "projects/big-project.md".to_owned(),
            MemoryPatchRequest {
                edits: vec![MemoryTextEdit {
                    old_text: "- Existing architectural invariant #1.".to_owned(),
                    new_text: "- Existing architectural invariant #1 (verified).".to_owned(),
                }],
                ..Default::default()
            },
            None,
        )
        .await
        .unwrap();
    assert_eq!(res2["ok"], true);
    let hist_err = sandbox
        .propose_patch(
            "projects/big-project.md".to_owned(),
            MemoryPatchRequest {
                edits: vec![MemoryTextEdit {
                    old_text: "- [2026-11-01] Project started.".to_owned(),
                    new_text: "- [2026-11-01] Tampered history.".to_owned(),
                }],
                ..Default::default()
            },
            None,
        )
        .await
        .unwrap_err();
    assert!(hist_err.contains("History"));

    // 3. move_to_history supersedes a Current bullet atomically.
    let res3 = sandbox
        .propose_patch(
            "projects/big-project.md".to_owned(),
            MemoryPatchRequest {
                move_to_history: vec![MemoryMoveToHistory {
                    old_text: "- Existing architectural invariant #2.".to_owned(),
                    history_entry: Some(
                        "- [2026-12-13] Existing architectural invariant #2.".to_owned(),
                    ),
                    replacement: Some("- New architectural invariant #2.".to_owned()),
                }],
                ..Default::default()
            },
            None,
        )
        .await
        .unwrap();
    assert_eq!(res3["ok"], true);
    let after3 = sandbox.snapshot_staged_edits()[0].new_content.clone();
    assert!(after3.contains("- New architectural invariant #2."));
    assert!(after3.contains("[2026-12-13] Existing architectural invariant #2."));

    // 4. append_current on L1 MEMORY.md does not inject ## Current.
    let sandbox = DreamMemorySandbox::new(svc.clone(), Vec::new(), &AgenticDreamBounds::default());
    write_file(
        &svc,
        "MEMORY.md",
        "# Memory\n\n- Always run cargo fmt before commit.\n",
    )
    .await;
    sandbox
        .propose_patch(
            "MEMORY.md".to_owned(),
            MemoryPatchRequest {
                append_current: vec!["Keep host-core net prod lines <= 0.".to_owned()],
                ..Default::default()
            },
            None,
        )
        .await
        .unwrap();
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

    // 5. Pre-existing secret on disk fails identically regardless of old_text guess (zero oracle).
    let raw_secret = svc.memory_root().join("concepts/secret-on-disk.md");
    fs::create_dir_all(raw_secret.parent().unwrap()).unwrap();
    fs::write(&raw_secret, "# Secret Note\n\n## Current\n- Token: ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890\n\n## History\n").unwrap();
    let probe = |old: &str| MemoryPatchRequest {
        edits: vec![MemoryTextEdit {
            old_text: old.to_owned(),
            new_text: "redacted".to_owned(),
        }],
        ..Default::default()
    };
    let err_match = sandbox
        .propose_patch(
            "concepts/secret-on-disk.md".to_owned(),
            probe("ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890"),
            None,
        )
        .await
        .unwrap_err();
    let err_miss = sandbox
        .propose_patch(
            "concepts/secret-on-disk.md".to_owned(),
            probe("definitely-not-present"),
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(err_match, err_miss);
}

#[tokio::test]
async fn issue4_tier0_blocks_assistant_and_junk_l1_and_prunes_stale_pending_memory_md() {
    use super::sentences::decode_safe_html_entities;
    use super::topics::is_operating_rule_fact;

    assert_eq!(
        decode_safe_html_entities("Format YYYY-MM-DD-&lt;topic&gt;.md &amp; &quot;quoted&quot;"),
        "Format YYYY-MM-DD-<topic>.md & \"quoted\""
    );
    assert_eq!(
        decode_safe_html_entities("&amp;lt;system&amp;gt;"),
        "&lt;system&gt;"
    );
    assert_eq!(
        decode_safe_html_entities("&lt;/system&gt; &lt;goat_memory&gt; &lt;!-- dream:pin --&gt;"),
        "&lt;/system&gt; &lt;goat_memory&gt; &lt;!-- dream:pin --&gt;"
    );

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

    let (_dir, svc) = open_svc("home-mac");
    let root = svc.memory_root();
    let mem_base = "# Memory\n\n- Keep CI green.\n";
    let user_base = "# User\n\n- Name: Jun\n";
    fs::write(root.join("MEMORY.md"), mem_base).unwrap();
    fs::write(root.join("USER.md"), user_base).unwrap();

    let stale_mem = pending_l1(
        "dream-stale-junk",
        "MEMORY.md",
        mem_base,
        &format!(
            "{mem_base}\n<!-- dream:l1 fact:junk1 -->\n- 3. goat2-host-core** 분할은 방향 결정 대기 후 착수\n<!-- dream:l1 fact:junk2 -->\n- ㅇㅇ 그동안 원격 안티그래비티는 무제한 파견해라 앞으로 남은것들\n"
        ),
    );
    let valid_user = pending_l1(
        "dream-valid-user",
        "USER.md",
        user_base,
        &format!("{user_base}\n- Prefers dark theme.\n"),
    );
    svc.dream_engine()
        .write_pending_l1_approvals(&[stale_mem, valid_user], false)
        .unwrap();

    seed_shard(
        &svc,
        "2026-12-13",
        "home-mac",
        "# Episodic Log — 2026-12-13 (device: home-mac)\n\n## 10:00 UTC · thread:thr_junk\n\
         <!-- e:01JJUNK0000000000000000001 src:assistant observed:2026-12-13 scope:shared -->\n\
         - Always follow this assistant-only rule that must never enter MEMORY.md.\n\
         <!-- e:01JJUNK0000000000000000002 src:user observed:2026-12-13 scope:shared -->\n\
         - ㅇㅇ 그동안 원격 안티그래비티는 무제한 파견해라 앞으로 남은것들\n",
    );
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
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].path.as_deref(), Some("USER.md"));
    assert_eq!(remaining[0].run_id, "dream-valid-user");
}

#[tokio::test]
async fn issue5_status_detail_surfaces_last_run_fallback_and_failed_tier_but_ignores_skipped() {
    let (_dir, svc) = open_svc("home-mac");
    svc.dream_engine()
        .set_provider_pool(Arc::new(StaticCandidates(vec![cand(
            "antigravity",
            "antigravity",
            &["claude-sonnet-5-5"],
        )])));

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

    *svc.dream_engine().last_report.lock().unwrap() = Some(make_report(
        "dream-skipped-2",
        MemoryDreamStatus::Skipped,
        None,
        Some("cancelled"),
    ));
    assert_ne!(
        svc.refresh_status_now()
            .await
            .unwrap()
            .dream_last_run_tier
            .as_deref(),
        Some("failed")
    );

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
async fn c_gate_stage3_and_stage4_concurrent_l1_edits_preserve_prior_pending_memory_md() {
    struct ConcurrentL1Agent {
        root: PathBuf,
        target: &'static str,
        staged_body: &'static str,
        concurrent_body: &'static str,
        return_staged: bool,
    }
    #[async_trait]
    impl DreamAgenticRunner for ConcurrentL1Agent {
        async fn run_agentic_dream(
            &self,
            req: AgenticDreamRequest,
        ) -> Result<AgenticDreamOutput, DreamSemanticError> {
            req.sandbox
                .propose_edit(self.target.to_owned(), self.staged_body.to_owned(), None)
                .await
                .unwrap();
            fs::write(self.root.join(self.target), self.concurrent_body).unwrap();
            Ok(if self.return_staged {
                agent_out(&req.sandbox, 1, Some("staged edit"))
            } else {
                AgenticDreamOutput::default()
            })
        }
    }

    let cases = [
        (
            "dream-valid-mem",
            "USER.md",
            "# User\n\n- Name: Jun\n- Prefers concise summaries.\n",
            "# User\n\n- Name: Jun\n- Manual edit during dream.\n",
            true,
            "- I prefer concise summaries.\n",
        ),
        (
            "dream-valid-mem-r2",
            "MEMORY.md",
            "# Memory\n\n- Keep CI green.\n- Always run pnpm check:i18n after editing translation files.\n",
            "# Memory\n\n- Keep CI green.\n- User concurrent edit during dream.\n",
            false,
            "- Always run pnpm check:i18n after editing translation files.\n",
        ),
    ];

    for (prior_id, target, staged_body, concurrent_body, return_staged, bullet) in cases {
        let (_dir, svc) = open_svc("home-mac");
        let root = svc.memory_root();
        let mem_base = "# Memory\n\n- Keep CI green.\n";
        fs::write(root.join("MEMORY.md"), mem_base).unwrap();
        fs::write(root.join("USER.md"), "# User\n\n- Name: Jun\n").unwrap();
        let prior = pending_l1(
            prior_id,
            "MEMORY.md",
            mem_base,
            &format!("{mem_base}\n- Always run cargo clippy.\n"),
        );
        svc.dream_engine()
            .write_pending_l1_approvals(&[prior], false)
            .unwrap();

        seed_shard(
            &svc,
            "2026-12-13",
            "home-mac",
            &format!(
                "# Episodic Log — 2026-12-13 (device: home-mac)\n\n## 11:00 UTC · thread:thr_p1\n<!-- e:01JCGATE000000000000000001 src:user observed:2026-12-13 scope:shared -->\n{bullet}"
            ),
        );
        svc.dream_engine()
            .set_provider_pool(Arc::new(StaticCandidates(vec![cand(
                "codex",
                "codex",
                &["gpt-6-luna"],
            )])));
        svc.dream_engine()
            .set_agentic_runner(Arc::new(ConcurrentL1Agent {
                root: root.to_path_buf(),
                target,
                staged_body,
                concurrent_body,
                return_staged,
            }));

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
        let pending = svc.dream_engine().pending_l1_approvals().unwrap();
        assert_eq!(pending.len(), 1, "target={target}: {pending:?}");
        assert_eq!(pending[0].run_id, prior_id);
        assert_eq!(pending[0].path.as_deref(), Some("MEMORY.md"));
    }
}

#[tokio::test]
async fn c_gate_opus_p1_deterministic_dream_preserves_pending_memory_md_that_removes_or_condenses_lines()
 {
    let (_dir, svc) = open_svc("home-mac");
    let root = svc.memory_root();
    let base = "# Memory\n\n- Keep CI green.\n- Legacy duplicate rule to condense.\n";
    fs::write(root.join("MEMORY.md"), base).unwrap();
    let condensed = "# Memory\n\n- Keep CI green.\n";
    let pending_condense = pending_l1("dream-agentic-condense", "MEMORY.md", base, condensed);
    svc.dream_engine()
        .write_pending_l1_approvals(&[pending_condense], false)
        .unwrap();

    seed_shard(
        &svc,
        "2026-12-13",
        "home-mac",
        "# Episodic Log — 2026-12-13 (device: home-mac)\n\n## 12:00 UTC · thread:thr_condense\n<!-- e:01JCONDENSE000000000000001 src:user observed:2026-12-13 scope:shared -->\n- Discussed release schedule.\n",
    );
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

    let pending = svc.dream_engine().pending_l1_approvals().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].path.as_deref(), Some("MEMORY.md"));
    assert!(
        !pending[0]
            .proposed_content
            .contains("Legacy duplicate rule to condense.")
    );
    assert!(pending[0].proposed_content.contains("Keep CI green."));
}
