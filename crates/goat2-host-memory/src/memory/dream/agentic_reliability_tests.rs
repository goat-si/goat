//! RED->GREEN reliability tests for Agentic Dreaming:
//! 1. Claim-level diff gate: date-tagged History moves, provenance enrichment, dedup/synthesis
//!    invariants (polarity/numbers/operators/paths/URLs/backticks), and `<!-- fact:... -->` comments.
//! 2. Mandatory `.history/runs.jsonl` telemetry for 0-edit, rejected, and clean no-op runs.
//! 3. Cursor protection against silent data loss on rejected/failed 0-edit runs.
//! 4. Bounded one-time recovery for recently 0-edit-consumed episodic entries.

use super::*;
use crate::memory::service::MemoryService;
use goat2_contracts::MemoryHistoryRunKind;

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
fn claim_gate_allows_date_tagged_history_move_provenance_enrichment_and_safe_synthesis() {
    // 1. Moving a date-tagged Current bullet to History (with attached fact comment) MUST pass.
    let base_dated = "# Project\n\n## Current\n<!-- fact:build-tool -->\n- [2026-12-10] Default build tool is npm.\n- Uses Rust edition 2024.\n\n## History\n- [2026-11-01] Repo created.\n";
    let moved_dated = "# Project\n\n## Current\n- [2026-12-12] Default build tool is pnpm (thread:t1).\n- [2026-12-12] Uses Rust edition 2024 (thread:t1).\n\n## History\n- [2026-11-01] Repo created.\n- [2026-12-10] Default build tool is npm. (superseded 2026-12-12, thread:t1)\n";
    assert_eq!(
        validate_claim_level_diff_gate("projects/goat.md", base_dated, moved_dated, &[]),
        Ok(()),
        "moving date-tagged Current bullet to History and adding provenance must pass"
    );

    // 2. Synthesizing overlapping bullets into one richer bullet preserving all entities/numbers/paths MUST pass.
    let base_synth = "# Build\n\n## Current\n- Build server listens on port 8080 at `crates/goat2-host/src/main.rs`.\n- Build server uses kache 2.4.0.\n\n## History\n- [2026-11-01] Initial setup.\n";
    let merged_synth = "# Build\n\n## Current\n- [2026-12-12] Build server listens on port 8080 at `crates/goat2-host/src/main.rs` and uses kache 2.4.0 (thread:t2).\n\n## History\n- [2026-11-01] Initial setup.\n";
    assert_eq!(
        validate_claim_level_diff_gate("playbooks/build.md", base_synth, merged_synth, &[]),
        Ok(()),
        "lossless synthesis preserving polarity/numbers/paths/backticks must pass"
    );

    // 3. Lossless topic synthesis helper still rejects polarity inversion or numeric change,
    //    while claim gate allows fearless non-pinned pruning and blocks pinned deletions.
    let inverted = "# Build\n\n## Current\n- Build server never listens on port 8080 at `crates/goat2-host/src/main.rs`.\n- Build server uses kache 2.4.0.\n\n## History\n- [2026-11-01] Initial setup.\n";
    let inverted_claims = parse_topic_sections(inverted).current_claims;
    assert!(
        !is_lossless_topic_synthesis(
            "- Build server listens on port 8080 at `crates/goat2-host/src/main.rs`.",
            &inverted_claims
        ),
        "polarity inversion must not be classified as lossless synthesis"
    );

    let changed_port = "# Build\n\n## Current\n- Build server listens on port 9090 at `crates/goat2-host/src/main.rs`.\n- Build server uses kache 2.4.0.\n\n## History\n- [2026-11-01] Initial setup.\n";
    let changed_claims = parse_topic_sections(changed_port).current_claims;
    assert!(
        !is_lossless_topic_synthesis(
            "- Build server listens on port 8080 at `crates/goat2-host/src/main.rs`.",
            &changed_claims
        ),
        "numeric change must not be classified as lossless synthesis"
    );
    validate_claim_level_diff_gate("playbooks/build.md", base_synth, changed_port, &[])
        .expect("fearless pruning allows direct update of non-pinned facts");
}

#[tokio::test]
async fn zero_edit_agentic_run_with_rejections_logs_history_and_preserves_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, false).unwrap();

    svc.write_file(EditRequest {
        path: "projects/goat.md".to_owned(),
        content: "# GOAT\n\n## Current\n- Uses pnpm.\n\n## History\n- [2026-11-01] Init.\n"
            .to_owned(),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: false,
        actor: "ui".to_owned(),
        source: None,
    })
    .await
    .unwrap();

    let ep_dir = svc.memory_root().join("episodic/2026-12-12");
    fs::create_dir_all(&ep_dir).unwrap();
    fs::write(
        ep_dir.join("home-mac.md"),
        "# Episodic Log — 2026-12-12 (device: home-mac)\n\n\
         ## 10:00 UTC · thread:thr_rej\n\
         <!-- e:01JREJECT00000000000000001 src:user observed:2026-12-12 scope:shared -->\n\
         - Switched release build pipeline to cargo-kache.\n",
    )
    .unwrap();

    struct MockPool;
    impl DreamProviderPool for MockPool {
        fn list_candidates(&self) -> Vec<DreamProviderCandidate> {
            vec![cand("codex", "codex", &["gpt-6-luna"])]
        }
    }
    struct RejectingZeroEditRunner;
    #[async_trait]
    impl DreamAgenticRunner for RejectingZeroEditRunner {
        async fn run_agentic_dream(
            &self,
            req: AgenticDreamRequest,
        ) -> Result<AgenticDreamOutput, DreamSemanticError> {
            let _ = req.sandbox.list_files(None).await;
            // Attempt an edit that gets rejected by claim gate (deletes History line), then stop with 0 edits.
            let _ = req
                .sandbox
                .propose_edit(
                    "projects/goat.md".to_owned(),
                    "# GOAT\n\n## Current\n- Uses pnpm.\n\n## History\n".to_owned(),
                    Some("bad edit".to_owned()),
                )
                .await;
            Ok(AgenticDreamOutput {
                staged_edits: req.sandbox.snapshot_staged_edits(),
                turns: 2,
                tool_calls: req.sandbox.tool_call_count(),
                duration_ms: 420,
                input_tokens: Some(12_000),
                output_tokens: Some(300),
                summary: Some("Edit was rejected by gate.".to_owned()),
            })
        }
    }

    let engine = svc.dream_engine();
    engine.set_provider_pool(Arc::new(MockPool));
    engine.set_agentic_runner(Arc::new(RejectingZeroEditRunner));
    svc.sync_dream_authorized_providers(&["codex".into()]);

    let outcome = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(outcome.file_changes.len(), 0);
    assert_eq!(
        outcome.entries_consumed, 0,
        "0-edit run with tool rejections MUST NOT consume episodic entries"
    );

    let cursor = engine.cursor_store().load().unwrap();
    assert!(
        !cursor
            .consumed_entry_ids
            .contains("01JREJECT00000000000000001"),
        "episodic entry must remain unconsumed in .dream/cursor.json"
    );

    let runs = svc
        .list_history_runs(Some(10), Some(MemoryHistoryRunKind::Dreaming))
        .await
        .unwrap();
    let run = runs
        .iter()
        .find(|r| r.run_id == outcome.report.run_id)
        .expect("0-edit rejected agentic run MUST be recorded in .history/runs.jsonl");
    assert!(!run.revertible);
    assert!(
        run.summary.contains("memory_list") || run.summary.contains("memory_edit"),
        "run summary must include tool telemetry: {}",
        run.summary
    );
}

#[tokio::test]
async fn clean_verified_noop_agentic_run_logs_history_and_marks_consumed() {
    let dir = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, false).unwrap();

    let ep_dir = svc.memory_root().join("episodic/2026-12-12");
    fs::create_dir_all(&ep_dir).unwrap();
    fs::write(
        ep_dir.join("home-mac.md"),
        "# Episodic Log — 2026-12-12 (device: home-mac)\n\n\
         ## 10:00 UTC · thread:thr_noop\n\
         <!-- e:01JNOOP0000000000000000001 src:user observed:2026-12-12 scope:shared -->\n\
         - Already captured fact about workspace.\n",
    )
    .unwrap();

    struct MockPool;
    impl DreamProviderPool for MockPool {
        fn list_candidates(&self) -> Vec<DreamProviderCandidate> {
            vec![cand("codex", "codex", &["gpt-6-luna"])]
        }
    }
    struct CleanNoopRunner;
    #[async_trait]
    impl DreamAgenticRunner for CleanNoopRunner {
        async fn run_agentic_dream(
            &self,
            req: AgenticDreamRequest,
        ) -> Result<AgenticDreamOutput, DreamSemanticError> {
            let _ = req.sandbox.list_files(None).await;
            Ok(AgenticDreamOutput {
                staged_edits: Vec::new(),
                turns: 1,
                tool_calls: req.sandbox.tool_call_count(),
                duration_ms: 210,
                input_tokens: Some(4_000),
                output_tokens: Some(80),
                summary: Some("All entries already captured.".to_owned()),
            })
        }
    }

    let engine = svc.dream_engine();
    engine.set_provider_pool(Arc::new(MockPool));
    engine.set_agentic_runner(Arc::new(CleanNoopRunner));
    svc.sync_dream_authorized_providers(&["codex".into()]);

    let outcome = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(outcome.entries_consumed, 1);

    let cursor = engine.cursor_store().load().unwrap();
    assert!(
        cursor
            .consumed_entry_ids
            .contains("01JNOOP0000000000000000001")
    );

    let runs = svc
        .list_history_runs(Some(10), Some(MemoryHistoryRunKind::Dreaming))
        .await
        .unwrap();
    let run = runs
        .iter()
        .find(|r| r.run_id == outcome.report.run_id)
        .expect("clean no-op agentic run MUST be recorded in .history/runs.jsonl");
    assert!(!run.revertible);
    assert!(
        run.summary.contains("All entries already captured"),
        "clean no-op summary must be recorded: {}",
        run.summary
    );
}

#[tokio::test]
async fn one_time_zero_edit_recovery_requeues_recent_entries_idempotently() {
    let dir = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, false).unwrap();

    // Seed an episodic entry from 2026-12-12 that was previously consumed by a 0-edit run.
    let ep_dir = svc.memory_root().join("episodic/2026-12-12");
    fs::create_dir_all(&ep_dir).unwrap();
    fs::write(
        ep_dir.join("home-mac.md"),
        "# Episodic Log — 2026-12-12 (device: home-mac)\n\n\
         ## 10:00 UTC · thread:thr_rec\n\
         <!-- e:01JRECOVER0000000000000001 src:user observed:2026-12-12 scope:shared -->\n\
         - Always run pnpm check:ratchets before opening a PR.\n",
    )
    .unwrap();

    // Write a legacy cursor JSON (no zeroEditRecoveryVersion field -> defaults to 0) with entry consumed.
    let cursor_path = svc.memory_root().join(".dream/cursor.json");
    fs::create_dir_all(cursor_path.parent().unwrap()).unwrap();
    fs::write(
        &cursor_path,
        serde_json::to_vec_pretty(&serde_json::json!({
            "version": 1,
            "dreamEpoch": 2,
            "lastDreamAt": "2026-12-12T12:00:00Z",
            "completedSessionsSinceDream": 0,
            "consumedEntryIds": ["01JRECOVER0000000000000001"],
            "cleanupMigrationVersion": 1
        }))
        .unwrap(),
    )
    .unwrap();

    let now = chrono::DateTime::parse_from_rfc3339("2026-12-13T10:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let outcome1 = svc
        .run_transactional_dream_at(
            TransactionalDreamOptions {
                force: true,
                model_policy: Some(DreamModelPolicy::DeterministicOnly),
                require_l1_approval: false,
                ..Default::default()
            },
            now,
        )
        .await
        .unwrap();
    assert_eq!(
        outcome1.entries_consumed, 1,
        "one-time recovery must requeue and process the recently 0-edit-consumed entry"
    );

    // Second run must be idempotent: zero entries requeued again.
    let outcome2 = svc
        .run_transactional_dream_at(
            TransactionalDreamOptions {
                force: true,
                model_policy: Some(DreamModelPolicy::DeterministicOnly),
                require_l1_approval: false,
                ..Default::default()
            },
            now + chrono::Duration::minutes(10),
        )
        .await
        .unwrap();
    assert_eq!(
        outcome2.entries_consumed, 0,
        "recovery must be strictly one-time and idempotent"
    );
}

struct LivePool;
impl DreamProviderPool for LivePool {
    fn list_candidates(&self) -> Vec<DreamProviderCandidate> {
        vec![
            cand("codex", "codex", &["gpt-6-luna", "other-chat"]),
            cand("claudeAgent", "claudeAgent", &["claude-haiku-5-5"]),
            cand("antigravity", "antigravity", &["gemini-4-hydrogen"]),
        ]
    }
}

struct RetryRunner {
    calls: Mutex<Vec<String>>,
    failure: &'static str,
}

#[async_trait]
impl DreamAgenticRunner for RetryRunner {
    async fn run_agentic_dream(
        &self,
        req: AgenticDreamRequest,
    ) -> Result<AgenticDreamOutput, DreamSemanticError> {
        let label = resolved_model_for_tier(&req.tier).unwrap();
        self.calls.lock().unwrap().push(label.clone());
        if self.failure == "l1" {
            for path in ["MEMORY.md", "USER.md"] {
                req.sandbox.propose_edit(path.into(), format!("# Rules\n\n## Current\n- Always run cargo test before deployment on {}.\n",req.today), None).await.unwrap();
            }
        } else if label.starts_with("codex/") || self.failure == "all" {
            match self.failure {
                "empty" => return Ok(AgenticDreamOutput::default()),
                "timeout" => return std::future::pending().await,
                _ => {
                    return Err(DreamSemanticError::ModelFailure {
                        reason: format!("{}:private detail", self.failure),
                    });
                }
            }
        } else {
            assert!(req.pinned_options.is_none());
            req.sandbox
                .propose_edit(
                    "entities/runner.md".into(),
                    "# Runner\n\n## Current\n- Always run cargo test before deployment.\n".into(),
                    None,
                )
                .await
                .unwrap();
        }
        Ok(AgenticDreamOutput {
            staged_edits: req.sandbox.snapshot_staged_edits(),
            turns: 1,
            ..Default::default()
        })
    }
}

fn seed_live(svc: &MemoryService, id: u8) {
    let dir = svc.memory_root().join("episodic/2026-12-12");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("dev{id}.md")),format!("# Episodic Log — 2026-12-12 (device: dev{id})\n\n## 10:00 UTC · thread:thr-live\n<!-- e:01JLIVE000000000000000000{id} src:user observed:2026-12-12 scope:shared -->\n- Always run cargo test before deployment.\n")).unwrap();
}

fn live_service(
    failure: &'static str,
) -> (tempfile::TempDir, Arc<MemoryService>, Arc<RetryRunner>) {
    let dir = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(dir.path().to_path_buf(), "local", true, false).unwrap();
    let runner = Arc::new(RetryRunner {
        calls: Mutex::default(),
        failure,
    });
    svc.dream_engine().set_provider_pool(Arc::new(LivePool));
    svc.dream_engine().set_agentic_runner(runner.clone());
    (dir, svc, runner)
}

async fn assert_retry(failure: &'static str) {
    let (_dir, svc, runner) = live_service(failure);
    seed_live(&svc, 1);
    let result = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            model_policy: Some(DreamModelPolicy::Pinned {
                provider_instance_id: "codex".into(),
                model_id: "other-chat".into(),
            }),
            pinned_options: Some(vec![]),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        *runner.calls.lock().unwrap(),
        ["codex/other-chat", "claudeAgent/claude-haiku-5-5"],
        "{failure}"
    );
    assert_eq!(result.entries_consumed, 1);
    assert!(svc.memory_root().join("entities/runner.md").exists());
    assert!(svc.current_dream_stage().is_none());
    let reason = result.fallback_reason.unwrap();
    assert!(!reason.contains("private detail"));
    let skipped = svc
        .run_transactional_dream_now(Default::default())
        .await
        .unwrap();
    assert_eq!(skipped.report.status, MemoryDreamStatus::Skipped);
    let status = svc.refresh_status_now().await.unwrap();
    assert_eq!(
        status.dream_last_run_model.as_deref(),
        Some("claudeAgent/claude-haiku-5-5")
    );
    assert_eq!(status.dream_last_run_tier.as_deref(), Some("agentic"));
    assert_eq!(status.dream_fallback_reason, Some(reason));
}
#[tokio::test(start_paused = true)]
async fn live_fallback_retry_429() {
    assert_retry("429").await;
}
#[tokio::test(start_paused = true)]
async fn live_fallback_retry_agentic_auth_required() {
    assert_retry("agentic_auth_required").await;
}
#[tokio::test(start_paused = true)]
async fn live_fallback_retry_invalid_model() {
    assert_retry("invalid_model").await;
}
#[tokio::test(start_paused = true)]
async fn live_fallback_retry_timeout() {
    assert_retry("timeout").await;
}
#[tokio::test(start_paused = true)]
async fn live_fallback_retry_empty() {
    assert_retry("empty").await;
}

#[tokio::test]
async fn live_fallback_stale_pin_and_exhaustion_are_bounded() {
    let (_dir, svc, runner) = live_service("all");
    seed_live(&svc, 1);
    let out = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            model_policy: Some(DreamModelPolicy::Pinned {
                provider_instance_id: "codex".into(),
                model_id: "gone".into(),
            }),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        *runner.calls.lock().unwrap(),
        ["codex/gpt-6-luna", "claudeAgent/claude-haiku-5-5"]
    );
    assert_eq!(out.report.status, MemoryDreamStatus::Failed);
    assert_eq!(out.executed_mode, "agentic");
    assert!(out.resolved_model.is_none());
    assert!(out.fallback_reason.unwrap().contains("model_failure"));
    assert!(out.file_changes.is_empty());
    assert!(out.pending_l1_approvals.is_empty());
    assert!(
        svc.dream_engine()
            .cursor_store()
            .load()
            .unwrap()
            .consumed_entry_ids
            .is_empty()
    );
    assert_eq!(out.entries_consumed, 0);
    assert!(svc.current_dream_stage().is_none());
}

#[tokio::test]
async fn live_fallback_automatic_l1_preserves_both_prior_proposals() {
    let (_dir, svc, _runner) = live_service("l1");
    let now = chrono::Utc::now();
    let mut original = Vec::new();
    for i in 1..=2 {
        seed_live(&svc, i);
        svc.dream_engine()
            .cursor_store()
            .record_completed_session()
            .unwrap();
        let out = svc
            .run_transactional_dream_at(
                TransactionalDreamOptions {
                    require_l1_approval: true,
                    auto_min_sessions: 1,
                    ..Default::default()
                },
                now + chrono::Duration::days(i64::from(i)),
            )
            .await
            .unwrap();
        assert_eq!(out.report.status, MemoryDreamStatus::Completed);
        let pending = svc.dream_engine().pending_l1_approvals().unwrap();
        assert_eq!(pending.len(), 2);
        if i == 1 {
            original = pending;
        } else {
            assert_eq!(pending, original);
            assert_eq!(out.entries_consumed, 0);
        }
    }
}

#[tokio::test]
async fn live_fallback_idle_tick_does_not_archive_tasks() {
    let (_dir, svc, _runner) = live_service("all");
    let task = svc.memory_root().join("tasks/checks.md");
    std::fs::create_dir_all(task.parent().unwrap()).unwrap();
    let before = "# Checks\n\n## Current\n- [x] Verify completed workspace checks.\n";
    std::fs::write(&task, before).unwrap();
    let skip = svc
        .run_transactional_dream_now(Default::default())
        .await
        .unwrap();
    assert_eq!(skip.report.status, MemoryDreamStatus::Skipped);
    assert_eq!(std::fs::read_to_string(&task).unwrap(), before);
}

#[tokio::test]
async fn live_fallback_empty_batch_preserves_progress() {
    let (_dir, svc, _runner) = live_service("all");
    let store = svc.dream_engine().cursor_store();
    store.record_completed_session().unwrap();
    svc.run_transactional_dream_now(TransactionalDreamOptions {
        force: true,
        ..Default::default()
    })
    .await
    .unwrap();
    let cursor = store.load().unwrap();
    assert_eq!(cursor.completed_sessions_since_dream, 1);
    assert!(cursor.last_dream_at.is_none());
}

#[tokio::test]
async fn live_fallback_first_completed_session_is_due() {
    let (_dir, svc, runner) = live_service("all");
    seed_live(&svc, 1);
    svc.dream_engine()
        .cursor_store()
        .record_completed_session()
        .unwrap();
    let out = svc
        .run_transactional_dream_now(Default::default())
        .await
        .unwrap();
    assert_eq!(out.report.status, MemoryDreamStatus::Failed);
    assert_eq!(out.entries_consumed, 0);
    assert_eq!(runner.calls.lock().unwrap().len(), 2);
    assert_eq!(
        svc.dream_engine()
            .cursor_store()
            .load()
            .unwrap()
            .completed_sessions_since_dream,
        1
    );
}

#[tokio::test]
async fn live_fallback_cleanup_cannot_bypass_poison_backoff() {
    let (_dir, svc, runner) = live_service("all");
    let now = chrono::Utc::now();
    seed_live(&svc, 1);
    svc.dream_engine()
        .cursor_store()
        .update(|cursor| {
            cursor.cleanup_migration_version = 0;
            cursor.last_dream_at = Some((now - chrono::Duration::days(2)).to_rfc3339());
            cursor.completed_sessions_since_dream = 5;
            cursor.record_run_progress(now, 0, true, true, None, None);
        })
        .unwrap();
    let out = svc
        .run_transactional_dream_at(Default::default(), now)
        .await
        .unwrap();
    assert_eq!(out.report.status, MemoryDreamStatus::Skipped);
    assert!(runner.calls.lock().unwrap().is_empty());
}

#[test]
fn live_fallback_poison_halts_after_three_full_sweeps() {
    let mut cursor = DreamCursor {
        completed_sessions_since_dream: 5,
        ..Default::default()
    };
    let now = chrono::Utc::now();
    for _ in 0..3 {
        cursor.record_run_progress(now, 0, true, true, None, None);
    }
    assert!(!cursor.should_auto_dream(now + chrono::Duration::days(2), true, 86400, 5));
}

#[tokio::test]
async fn live_fallback_never_consumes_beyond_prompt_budget() {
    let (_dir, svc, _runner) = live_service("l1");
    let ep = svc.memory_root().join("episodic/2026-12-12");
    std::fs::create_dir_all(&ep).unwrap();
    let mut data = String::from(
        "# Episodic Log — 2026-12-12 (device: dev)\n\n## 10:00 UTC · thread:thr-live\n",
    );
    for i in 0..180 {
        data.push_str(&format!("<!-- e:01JLIVE000000000000000{i:04} src:user observed:2026-12-12 scope:shared -->\n- Always run cargo test before deployment for release {i} and keep the build artifacts in the shared workspace for verification.\n"));
    }
    std::fs::write(ep.join("dev.md"), data).unwrap();
    let out = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let cursor = svc.dream_engine().cursor_store().load().unwrap();
    assert!(
        out.entries_consumed > 0 && out.entries_consumed < 180,
        "consumed {}",
        out.entries_consumed
    );
    assert!(cursor.backlog_remaining);
    assert!(
        !cursor
            .consumed_entry_ids
            .contains("01JLIVE0000000000000000179")
    );
}

#[tokio::test]
async fn live_fallback_rechecks_revocation_and_discards_failed_edits() {
    struct RevokeRunner {
        store: DreamModelConsentStore,
        calls: Mutex<Vec<String>>,
    }
    #[async_trait]
    impl DreamAgenticRunner for RevokeRunner {
        async fn run_agentic_dream(
            &self,
            req: AgenticDreamRequest,
        ) -> Result<AgenticDreamOutput, DreamSemanticError> {
            let label = resolved_model_for_tier(&req.tier).unwrap();
            self.calls.lock().unwrap().push(label.clone());
            if label == "codex/gpt-6-luna" {
                req.sandbox.propose_edit("entities/uncommitted.md".into(),"# Failed attempt\n\n## Current\n- Always run cargo test before deployment.\n".into(),None).await.unwrap();
                self.store
                    .set_authorized_providers(["!*", "codex"])
                    .unwrap();
                return Err(DreamSemanticError::ModelFailure {
                    reason: "429".into(),
                });
            }
            assert!(req.sandbox.snapshot_staged_edits().is_empty());
            req.sandbox
                .propose_edit(
                    "entities/sibling.md".into(),
                    "# Sibling\n\n## Current\n- Always run cargo test before deployment.\n".into(),
                    None,
                )
                .await
                .unwrap();
            Ok(AgenticDreamOutput::default())
        }
    }
    let (_dir, svc, _) = live_service("all");
    let runner = Arc::new(RevokeRunner {
        store: svc.dream_engine().model_consent_store(),
        calls: Mutex::default(),
    });
    svc.dream_engine().set_agentic_runner(runner.clone());
    seed_live(&svc, 1);
    let out = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        *runner.calls.lock().unwrap(),
        ["codex/gpt-6-luna", "codex/other-chat"]
    );
    assert_eq!(out.resolved_model.as_deref(), Some("codex/other-chat"));
    assert!(!svc.memory_root().join("entities/uncommitted.md").exists());
    assert!(svc.memory_root().join("entities/sibling.md").exists());
}

#[tokio::test]
async fn live_fallback_stale_auto_cannot_override_current_deterministic_mode() {
    let (_dir, svc, runner) = live_service("429");
    seed_live(&svc, 1);
    svc.update_dream_model(goat2_contracts::MemoryDreamModelConfig {
        mode: goat2_contracts::MemoryDreamModelMode::DeterministicOnly,
        selection: None,
    });
    let out = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            model_policy: Some(DreamModelPolicy::Auto),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(runner.calls.lock().unwrap().is_empty());
    assert_eq!(out.executed_mode, "deterministic");
    assert_eq!(out.entries_consumed, 1);
}

#[tokio::test]
async fn live_fallback_disable_on_refresh_aborts_before_commit() {
    struct SwitchingPool(std::sync::Weak<MemoryService>);
    #[async_trait]
    impl DreamProviderPool for SwitchingPool {
        fn list_candidates(&self) -> Vec<DreamProviderCandidate> {
            LivePool.list_candidates()
        }
        async fn refresh_for_memory(&self) {
            self.0.upgrade().unwrap().update_settings(false, false);
        }
    }
    let (_dir, svc, runner) = live_service("429");
    seed_live(&svc, 1);
    svc.dream_engine()
        .set_provider_pool(Arc::new(SwitchingPool(Arc::downgrade(&svc))));
    assert_withdrawal(&svc).await;
    assert!(runner.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn live_fallback_disable_on_leader_recheck_aborts_before_commit() {
    struct SwitchOnCommit(std::sync::Weak<MemoryService>);
    #[async_trait]
    impl DreamLeaderOracle for SwitchOnCommit {
        async fn leader_status(&self) -> DreamLeaderStatus {
            let svc = self.0.upgrade().unwrap();
            if svc.current_dream_stage() == Some(DreamStage::Commit) {
                svc.update_settings(false, false);
            }
            LocalStandaloneLeaderOracle::new("hub")
                .leader_status()
                .await
        }
    }
    let (_dir, svc, _) = live_service("429");
    seed_live(&svc, 1);
    svc.dream_engine()
        .set_leader_oracle(Arc::new(SwitchOnCommit(Arc::downgrade(&svc))));
    assert_withdrawal(&svc).await;
}

async fn assert_withdrawal(svc: &MemoryService) {
    let out = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(!svc.is_enabled());
    assert!(out.cancelled);
    assert!(out.file_changes.is_empty());
    assert!(
        svc.dream_engine()
            .pending_l1_approvals()
            .unwrap()
            .is_empty()
    );
    let cursor = svc.dream_engine().cursor_store().load().unwrap();
    assert!(cursor.consumed_entry_ids.is_empty());
    assert!(cursor.last_dream_at.is_none());
    assert!(!svc.memory_root().join("entities/runner.md").exists());
}

#[tokio::test]
async fn live_denial_survives_failed_policy_save_and_stale_file() {
    let (_dir, svc, runner) = live_service("429");
    seed_live(&svc, 1);
    let store = svc.dream_engine().model_consent_store();
    std::fs::create_dir_all(store.path()).unwrap();
    svc.sync_dream_authorized_providers(&["!*".into()]);
    std::fs::remove_dir(store.path()).unwrap();
    store.save(&DreamModelConsentConfig::default()).unwrap();
    let out = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(runner.calls.lock().unwrap().is_empty());
    assert_eq!(out.report.status, MemoryDreamStatus::Failed);
    assert_eq!(out.entries_consumed, 0);
    assert_eq!(out.executed_mode, "agentic");
    assert_eq!(
        svc.refresh_status_now()
            .await
            .unwrap()
            .dream_resolved_mode
            .as_deref(),
        Some("agentic")
    );
}

#[tokio::test]
async fn live_denial_blank_policy_is_not_a_fresh_install() {
    let (_dir, svc, runner) = live_service("all");
    let store = svc.dream_engine().model_consent_store();
    std::fs::create_dir_all(store.path().parent().unwrap()).unwrap();
    std::fs::write(store.path(), "  ").unwrap();
    assert!(store.load().is_err());
    seed_live(&svc, 1);
    let out = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        out.fallback_reason.as_deref(),
        Some("memory_policy_unavailable")
    );
    assert!(runner.calls.lock().unwrap().is_empty());
    assert_eq!(out.report.status, MemoryDreamStatus::Failed);
    assert_eq!(out.entries_consumed, 0);
}

#[tokio::test]
async fn p0_1_stale_pending_l1_older_than_7_days_expires_on_agentic_run() {
    let (_dir, svc, _runner) = live_service("l1");
    let now = chrono::Utc::now();
    let old_at = (now - chrono::Duration::days(8)).to_rfc3339();
    svc.dream_engine()
        .write_pending_l1_approvals(
            &[PendingL1Approval {
                run_id: "dream-stuck-8d".into(),
                at: old_at,
                base_sha256: sha256_str_hex(""),
                path: Some("MEMORY.md".into()),
                proposed_content: "# Memory\n- Ancient stuck rule.\n".into(),
                unified_diff: "+ ancient".into(),
            }],
            false,
        )
        .unwrap();
    seed_live(&svc, 1);
    let out = svc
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
    assert_eq!(out.report.status, MemoryDreamStatus::Completed);
    let pending = svc.dream_engine().pending_l1_approvals().unwrap();
    assert!(
        pending.iter().all(|p| p.run_id != "dream-stuck-8d"),
        "pending L1 older than 7 days must expire on agentic runs: {pending:?}"
    );
    assert_eq!(
        out.entries_consumed, 1,
        "after expiring >7d stuck pending L1, new agentic run must advance cursor"
    );
}

#[tokio::test]
async fn p0_1_mixed_agentic_dream_commits_l2_and_project_despite_existing_pending_l1() {
    struct MixedL1AndL2Runner;
    #[async_trait]
    impl DreamAgenticRunner for MixedL1AndL2Runner {
        async fn run_agentic_dream(
            &self,
            req: AgenticDreamRequest,
        ) -> Result<AgenticDreamOutput, DreamSemanticError> {
            if let Some(key) = req.sandbox.project_key() {
                req.sandbox
                    .propose_edit(
                        format!("projects/{key}.md"),
                        "# Alpha\n\n## Current\n- Use cargo fmt for alpha.\n".into(),
                        None,
                    )
                    .await
                    .unwrap();
            } else {
                req.sandbox
                    .propose_edit(
                        "concepts/tools.md".into(),
                        "# Tools\n\n## Current\n- Use signed tags for releases.\n".into(),
                        None,
                    )
                    .await
                    .unwrap();
                req.sandbox
                    .propose_edit(
                        "USER.md".into(),
                        "# User\n\n- Prefers signed release tags.\n".into(),
                        None,
                    )
                    .await
                    .unwrap();
            }
            Ok(AgenticDreamOutput {
                staged_edits: req.sandbox.snapshot_staged_edits(),
                turns: 1,
                tool_calls: 2,
                duration_ms: 10,
                input_tokens: Some(100),
                output_tokens: Some(50),
                summary: Some("consolidated project and shared".into()),
            })
        }
    }

    let (_dir, svc, _) = live_service("l1");
    svc.dream_engine()
        .set_agentic_runner(Arc::new(MixedL1AndL2Runner));
    let root = svc.memory_root();
    let now = chrono::Utc::now();
    fs::create_dir_all(root.join("episodic/2026-12-26")).unwrap();
    fs::write(
        root.join("episodic/2026-12-26/home.md"),
        "## 10:00 UTC · thread:t1 · project:alpha\n<!-- e:01JMIX01 src:user observed:2026-12-26 scope:project -->\n- Use cargo fmt for alpha.\n## 11:00 UTC · thread:t2\n<!-- e:01JMIX02 src:user observed:2026-12-26 scope:shared -->\n- Use signed tags for releases.\n",
    )
    .unwrap();
    // Seed a fresh (<7d) pending USER.md approval.
    svc.dream_engine()
        .write_pending_l1_approvals(
            &[PendingL1Approval {
                run_id: "prior-fresh-user".into(),
                at: (now - chrono::Duration::hours(2)).to_rfc3339(),
                base_sha256: sha256_str_hex(""),
                path: Some("USER.md".into()),
                proposed_content: "# User\n- Prior user profile.\n".into(),
                unified_diff: "+ prior".into(),
            }],
            false,
        )
        .unwrap();

    let out = svc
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
    assert_eq!(
        out.report.status,
        MemoryDreamStatus::Completed,
        "mixed dream must NOT abort when an existing L1 approval is pending: {:?}",
        out.note
    );
    assert!(
        root.join("projects/alpha.md").exists(),
        "project page must commit despite pending L1"
    );
    assert!(
        root.join("concepts/tools.md").exists(),
        "L2 topic page must commit despite pending L1"
    );
    let pending = svc.dream_engine().pending_l1_approvals().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].run_id, "prior-fresh-user");
    let cursor = svc.dream_engine().cursor_store().load().unwrap();
    assert!(
        cursor.consumed_entry_ids.contains("01JMIX01"),
        "project entry must advance cursor"
    );
}

#[tokio::test]
async fn p0_1_deterministic_dream_stages_user_md_when_approval_required() {
    let dir = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(dir.path().to_path_buf(), "hub-mac", true, false).unwrap();
    let shard_dir = svc.memory_root().join("episodic/2026-12-26");
    fs::create_dir_all(&shard_dir).unwrap();
    fs::write(
        shard_dir.join("hub-mac.md"),
        "# Episodic Log — 2026-12-26 (device: hub-mac)\n\n## 10:00 UTC · thread:t-user\n<!-- e:01JUSERSTG00000000000001 src:user observed:2026-12-26 scope:shared -->\n- I prefer concise objective reports with exact command proofs.\n",
    )
    .unwrap();

    let out = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            require_l1_approval: true,
            model_policy: Some(DreamModelPolicy::DeterministicOnly),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(out.report.status, MemoryDreamStatus::Completed);
    assert!(
        svc.read_file("USER.md".into(), false).await.is_err(),
        "USER.md must not be silently written on disk when require_l1_approval=true"
    );
    let pending = svc.dream_engine().pending_l1_approvals().unwrap();
    assert!(
        pending.iter().any(|p| p.path.as_deref() == Some("USER.md")
            && p.proposed_content
                .contains("I prefer concise objective reports with exact command proofs.")),
        "deterministic dream must stage USER.md into pending_l1_approvals instead of dropping it: {pending:?}"
    );
}
