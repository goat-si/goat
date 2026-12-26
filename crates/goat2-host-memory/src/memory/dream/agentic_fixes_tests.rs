//! Regression tests for Memory Dreaming fixes (default-on consent opt-out, Antigravity ACP/semantic,
//! partial-patch memory_edit, L1 junk filtering + stale pending pruning, honest status telemetry, and
//! Stage 3/4 + non-additive pending L1 preservation).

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

    let sandbox = DreamMemorySandbox::for_project(
        svc.clone(),
        Vec::new(),
        &AgenticDreamBounds::default(),
        "big-project",
    )
    .unwrap();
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
                remove_lines: Vec::new(),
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
                remove_lines: Vec::new(),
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
                remove_lines: Vec::new(),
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
                remove_lines: Vec::new(),
            },
            None,
        )
        .await
        .expect("move_to_history succeeds");
    assert_eq!(res3["ok"], true);
    let after3 = sandbox.snapshot_staged_edits()[0].new_content.clone();
    assert!(after3.contains("- New architectural invariant #2."));
    assert!(after3.contains("[2026-12-13] Existing architectural invariant #2."));

    let sandbox = DreamMemorySandbox::new(svc.clone(), Vec::new(), &AgenticDreamBounds::default());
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
                remove_lines: Vec::new(),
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
                remove_lines: Vec::new(),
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
                remove_lines: Vec::new(),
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
    let fresh_at = (Utc::now() - chrono::Duration::hours(1)).to_rfc3339();
    let stale_mem = PendingL1Approval {
        run_id: "dream-stale-junk".to_owned(),
        at: fresh_at.clone(),
        path: Some("MEMORY.md".to_owned()),
        base_sha256: goat2_memory::io::sha256_hex(mem_base.as_bytes()),
        proposed_content: format!(
            "{mem_base}\n<!-- dream:l1 fact:junk1 -->\n- 3. goat2-host-core** 분할은 방향 결정 대기 후 착수\n<!-- dream:l1 fact:junk2 -->\n- ㅇㅇ 그동안 원격 안티그래비티는 무제한 파견해라 앞으로 남은것들\n"
        ),
        unified_diff: "+2".to_owned(),
    };
    let valid_user = PendingL1Approval {
        run_id: "dream-valid-user".to_owned(),
        at: fresh_at,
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
        at: (Utc::now() - chrono::Duration::hours(1)).to_rfc3339(),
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
        at: (Utc::now() - chrono::Duration::hours(1)).to_rfc3339(),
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

    // A concurrent write after staging must not erase the prior pending proposal.
    struct AgentPool;
    impl DreamProviderPool for AgentPool {
        fn list_candidates(&self) -> Vec<DreamProviderCandidate> {
            vec![cand("codex", "codex", &["gpt-6-luna"])]
        }
    }
    struct ConcurrentEditConsolidator {
        root: std::path::PathBuf,
    }
    #[async_trait]
    impl DreamAgenticRunner for ConcurrentEditConsolidator {
        async fn run_agentic_dream(
            &self,
            req: AgenticDreamRequest,
        ) -> Result<AgenticDreamOutput, DreamSemanticError> {
            req.sandbox.propose_edit("MEMORY.md".into(),"# Memory\n\n- Keep CI green.\n- Always run pnpm check:i18n after editing translation files.\n".into(),None).await.unwrap();
            fs::write(
                self.root.join("MEMORY.md"),
                "# Memory\n\n- Keep CI green.\n- User concurrent edit during dream.\n",
            )
            .unwrap();
            Ok(AgenticDreamOutput::default())
        }
    }

    svc.dream_engine().set_provider_pool(Arc::new(AgentPool));
    svc.dream_engine()
        .set_agentic_runner(Arc::new(ConcurrentEditConsolidator {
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

#[tokio::test]
async fn c_gate_opus_p1_deterministic_dream_preserves_pending_memory_md_that_removes_or_condenses_lines()
 {
    let dir = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, false).unwrap();
    let root = svc.memory_root();
    let base = "# Memory\n\n- Keep CI green.\n- Legacy duplicate rule to condense.\n";
    fs::write(root.join("MEMORY.md"), base).unwrap();

    // Seed a valid pending approval (e.g. from an earlier Agentic run) that removes/condenses a line.
    let condensed = "# Memory\n\n- Keep CI green.\n";
    let pending_condense = PendingL1Approval {
        run_id: "dream-agentic-condense".to_owned(),
        at: (Utc::now() - chrono::Duration::hours(1)).to_rfc3339(),
        path: Some("MEMORY.md".to_owned()),
        base_sha256: goat2_memory::io::sha256_hex(base.as_bytes()),
        proposed_content: condensed.to_owned(),
        unified_diff: "-- Legacy duplicate rule to condense.".to_owned(),
    };
    svc.dream_engine()
        .write_pending_l1_approvals(&[pending_condense], false)
        .unwrap();

    // Seed an episodic shard with no new L1 rules and force a Tier 0 deterministic dream.
    let ep = root.join("episodic/2026-12-13/home-mac.md");
    fs::create_dir_all(ep.parent().unwrap()).unwrap();
    fs::write(
        &ep,
        "# Episodic Log — 2026-12-13 (device: home-mac)\n\n\
         ## 12:00 UTC · thread:thr_condense\n\
         <!-- e:01JCONDENSE000000000000001 src:user observed:2026-12-13 scope:shared -->\n\
         - Discussed release schedule.\n",
    )
    .unwrap();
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

    // The non-additive pending MEMORY.md approval MUST survive with its removal intact!
    let pending = svc.dream_engine().pending_l1_approvals().unwrap();
    assert_eq!(
        pending.len(),
        1,
        "deterministic dream must preserve non-additive pending MEMORY.md approval: {pending:?}"
    );
    assert_eq!(pending[0].path.as_deref(), Some("MEMORY.md"));
    assert!(
        !pending[0]
            .proposed_content
            .contains("Legacy duplicate rule to condense."),
        "pending removal must stay intact: {}",
        pending[0].proposed_content
    );
    assert!(pending[0].proposed_content.contains("Keep CI green."));
}
