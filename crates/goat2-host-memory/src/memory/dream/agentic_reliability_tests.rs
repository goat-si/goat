//! Reliability tests for Agentic Dreaming: claim-level diff gate synthesis, 0-edit telemetry &
//! cursor protection, one-time recovery, retry/fallback, revocation/withdrawal, and pending L1.

use super::agentic_tests::{
    StaticCandidates, agent_out, cand, open_svc, seed_shard, write_file, write_legacy_cursor,
};
use super::*;
use crate::memory::service::MemoryService;
use goat2_contracts::MemoryHistoryRunKind;

#[test]
fn claim_gate_allows_date_tagged_history_move_provenance_enrichment_and_safe_synthesis() {
    let base_dated = "# Project\n\n## Current\n<!-- fact:build-tool -->\n- [2026-12-10] Default build tool is npm.\n- Uses Rust edition 2024.\n\n## History\n- [2026-11-01] Repo created.\n";
    let moved_dated = "# Project\n\n## Current\n- [2026-12-12] Default build tool is pnpm (thread:t1).\n- [2026-12-12] Uses Rust edition 2024 (thread:t1).\n\n## History\n- [2026-11-01] Repo created.\n- [2026-12-10] Default build tool is npm. (superseded 2026-12-12, thread:t1)\n";
    assert_eq!(
        validate_claim_level_diff_gate("projects/goat.md", base_dated, moved_dated, &[]),
        Ok(())
    );

    let base_synth = "# Build\n\n## Current\n- Build server listens on port 8080 at `crates/goat2-host/src/main.rs`.\n- Build server uses kache 2.4.0.\n\n## History\n- [2026-11-01] Initial setup.\n";
    let merged_synth = "# Build\n\n## Current\n- [2026-12-12] Build server listens on port 8080 at `crates/goat2-host/src/main.rs` and uses kache 2.4.0 (thread:t2).\n\n## History\n- [2026-11-01] Initial setup.\n";
    assert_eq!(
        validate_claim_level_diff_gate("playbooks/build.md", base_synth, merged_synth, &[]),
        Ok(())
    );

    let orig = "- Build server listens on port 8080 at `crates/goat2-host/src/main.rs`.";
    let inverted = "# Build\n\n## Current\n- Build server never listens on port 8080 at `crates/goat2-host/src/main.rs`.\n- Build server uses kache 2.4.0.\n\n## History\n- [2026-11-01] Initial setup.\n";
    assert!(!is_lossless_topic_synthesis(
        orig,
        &parse_topic_sections(inverted).current_claims
    ));

    let changed_port = "# Build\n\n## Current\n- Build server listens on port 9090 at `crates/goat2-host/src/main.rs`.\n- Build server uses kache 2.4.0.\n\n## History\n- [2026-11-01] Initial setup.\n";
    assert!(!is_lossless_topic_synthesis(
        orig,
        &parse_topic_sections(changed_port).current_claims
    ));
    validate_claim_level_diff_gate("playbooks/build.md", base_synth, changed_port, &[]).unwrap();
}

#[tokio::test]
async fn zero_edit_agentic_run_with_rejections_logs_history_and_preserves_cursor() {
    let (_dir, svc) = open_svc("home-mac");
    write_file(
        &svc,
        "projects/goat.md",
        "# GOAT\n\n## Current\n- Uses pnpm.\n\n## History\n- [2026-11-01] Init.\n",
    )
    .await;
    seed_shard(
        &svc,
        "2026-12-12",
        "home-mac",
        "# Episodic Log — 2026-12-12 (device: home-mac)\n\n## 10:00 UTC · thread:thr_rej\n<!-- e:01JREJECT00000000000000001 src:user observed:2026-12-12 scope:shared -->\n- Switched release build pipeline to cargo-kache.\n",
    );
    struct RejectingZeroEditRunner;
    #[async_trait]
    impl DreamAgenticRunner for RejectingZeroEditRunner {
        async fn run_agentic_dream(
            &self,
            req: AgenticDreamRequest,
        ) -> Result<AgenticDreamOutput, DreamSemanticError> {
            let _ = req.sandbox.list_files(None).await;
            let _ = req
                .sandbox
                .propose_edit(
                    "projects/goat.md".to_owned(),
                    "# GOAT\n\n## Current\n- Uses pnpm.\n\n## History\n".to_owned(),
                    None,
                )
                .await;
            Ok(agent_out(
                &req.sandbox,
                2,
                Some("Edit was rejected by gate."),
            ))
        }
    }
    let engine = svc.dream_engine();
    engine.set_provider_pool(Arc::new(StaticCandidates(vec![cand(
        "codex",
        "codex",
        &["gpt-6-luna"],
    )])));
    engine.set_agentic_runner(Arc::new(RejectingZeroEditRunner));
    svc.sync_dream_authorized_providers(&["codex".into()]);

    let out = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(out.file_changes.len(), 0);
    assert_eq!(out.entries_consumed, 0);
    assert!(
        !engine
            .cursor_store()
            .load()
            .unwrap()
            .consumed_entry_ids
            .contains("01JREJECT00000000000000001")
    );

    let runs = svc
        .list_history_runs(Some(10), Some(MemoryHistoryRunKind::Dreaming))
        .await
        .unwrap();
    let run = runs.iter().find(|r| r.run_id == out.report.run_id).unwrap();
    assert!(!run.revertible);
    assert!(run.summary.contains("memory_list") || run.summary.contains("memory_edit"));
}

#[tokio::test]
async fn clean_verified_noop_agentic_run_logs_history_and_marks_consumed() {
    let (_dir, svc) = open_svc("home-mac");
    seed_shard(
        &svc,
        "2026-12-12",
        "home-mac",
        "# Episodic Log — 2026-12-12 (device: home-mac)\n\n## 10:00 UTC · thread:thr_noop\n<!-- e:01JNOOP0000000000000000001 src:user observed:2026-12-12 scope:shared -->\n- Already captured fact about workspace.\n",
    );
    struct CleanNoopRunner;
    #[async_trait]
    impl DreamAgenticRunner for CleanNoopRunner {
        async fn run_agentic_dream(
            &self,
            req: AgenticDreamRequest,
        ) -> Result<AgenticDreamOutput, DreamSemanticError> {
            let _ = req.sandbox.list_files(None).await;
            Ok(agent_out(
                &req.sandbox,
                1,
                Some("All entries already captured."),
            ))
        }
    }
    let engine = svc.dream_engine();
    engine.set_provider_pool(Arc::new(StaticCandidates(vec![cand(
        "codex",
        "codex",
        &["gpt-6-luna"],
    )])));
    engine.set_agentic_runner(Arc::new(CleanNoopRunner));
    svc.sync_dream_authorized_providers(&["codex".into()]);

    let out = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(out.entries_consumed, 1);
    assert!(
        engine
            .cursor_store()
            .load()
            .unwrap()
            .consumed_entry_ids
            .contains("01JNOOP0000000000000000001")
    );

    let runs = svc
        .list_history_runs(Some(10), Some(MemoryHistoryRunKind::Dreaming))
        .await
        .unwrap();
    let run = runs.iter().find(|r| r.run_id == out.report.run_id).unwrap();
    assert!(!run.revertible && run.summary.contains("All entries already captured"));
}

#[tokio::test]
async fn one_time_zero_edit_recovery_requeues_recent_entries_idempotently() {
    let (_dir, svc) = open_svc("home-mac");
    seed_shard(
        &svc,
        "2026-12-12",
        "home-mac",
        "# Episodic Log — 2026-12-12 (device: home-mac)\n\n## 10:00 UTC · thread:thr_rec\n<!-- e:01JRECOVER0000000000000001 src:user observed:2026-12-12 scope:shared -->\n- Always run pnpm check:ratchets before opening a PR.\n",
    );
    write_legacy_cursor(
        svc.memory_root(),
        r#"{"version":1,"dreamEpoch":2,"lastDreamAt":"2026-12-12T12:00:00Z","completedSessionsSinceDream":0,"consumedEntryIds":["01JRECOVER0000000000000001"],"cleanupMigrationVersion":1}"#,
    );
    let now = chrono::DateTime::parse_from_rfc3339("2026-12-13T10:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let opts = TransactionalDreamOptions {
        force: true,
        model_policy: Some(DreamModelPolicy::DeterministicOnly),
        require_l1_approval: false,
        ..Default::default()
    };
    assert_eq!(
        svc.run_transactional_dream_at(opts.clone(), now)
            .await
            .unwrap()
            .entries_consumed,
        1
    );
    assert_eq!(
        svc.run_transactional_dream_at(opts, now + chrono::Duration::minutes(10))
            .await
            .unwrap()
            .entries_consumed,
        0
    );
}

fn live_candidates() -> Vec<DreamProviderCandidate> {
    vec![
        cand("codex", "codex", &["gpt-6-luna", "other-chat"]),
        cand("claudeAgent", "claudeAgent", &["claude-haiku-5-5"]),
        cand("antigravity", "antigravity", &["gemini-4-hydrogen"]),
    ]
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
                req.sandbox
                    .propose_edit(
                        path.into(),
                        format!("# Rules\n\n## Current\n- Always run cargo test before deployment on {}.\n", req.today),
                        None,
                    )
                    .await
                    .unwrap();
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
    seed_shard(
        svc,
        "2026-12-12",
        &format!("dev{id}"),
        &format!(
            "# Episodic Log — 2026-12-12 (device: dev{id})\n\n## 10:00 UTC · thread:thr-live\n<!-- e:01JLIVE000000000000000000{id} src:user observed:2026-12-12 scope:shared -->\n- Always run cargo test before deployment.\n"
        ),
    );
}

fn live_service(
    failure: &'static str,
) -> (tempfile::TempDir, Arc<MemoryService>, Arc<RetryRunner>) {
    let (dir, svc) = open_svc("local");
    let runner = Arc::new(RetryRunner {
        calls: Mutex::default(),
        failure,
    });
    svc.dream_engine()
        .set_provider_pool(Arc::new(StaticCandidates(live_candidates())));
    svc.dream_engine().set_agentic_runner(runner.clone());
    (dir, svc, runner)
}

#[tokio::test(start_paused = true)]
async fn live_fallback_retries_transient_and_model_failures() {
    for failure in [
        "429",
        "agentic_auth_required",
        "invalid_model",
        "timeout",
        "empty",
    ] {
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
        assert_eq!(
            svc.run_transactional_dream_now(Default::default())
                .await
                .unwrap()
                .report
                .status,
            MemoryDreamStatus::Skipped
        );
        let status = svc.refresh_status_now().await.unwrap();
        assert_eq!(
            status.dream_last_run_model.as_deref(),
            Some("claudeAgent/claude-haiku-5-5")
        );
        assert_eq!(status.dream_last_run_tier.as_deref(), Some("agentic"));
        assert_eq!(status.dream_fallback_reason, Some(reason));
    }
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
    assert!(out.file_changes.is_empty() && out.pending_l1_approvals.is_empty());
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
    let (_dir, svc, _) = live_service("l1");
    let now = Utc::now();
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
async fn live_fallback_idle_tick_empty_batch_first_session_and_poison_backoff() {
    // 1. Idle tick does not archive tasks.
    let (_d1, svc1, _) = live_service("all");
    let task = svc1.memory_root().join("tasks/checks.md");
    fs::create_dir_all(task.parent().unwrap()).unwrap();
    let before = "# Checks\n\n## Current\n- [x] Verify completed workspace checks.\n";
    fs::write(&task, before).unwrap();
    assert_eq!(
        svc1.run_transactional_dream_now(Default::default())
            .await
            .unwrap()
            .report
            .status,
        MemoryDreamStatus::Skipped
    );
    assert_eq!(fs::read_to_string(&task).unwrap(), before);

    // 2. Empty batch preserves session counter and leaves last_dream_at unset.
    let (_d2, svc2, _) = live_service("all");
    let store2 = svc2.dream_engine().cursor_store();
    store2.record_completed_session().unwrap();
    svc2.run_transactional_dream_now(TransactionalDreamOptions {
        force: true,
        ..Default::default()
    })
    .await
    .unwrap();
    let c2 = store2.load().unwrap();
    assert_eq!(c2.completed_sessions_since_dream, 1);
    assert!(c2.last_dream_at.is_none());

    // 3. First completed session is due immediately on auto tick.
    let (_d3, svc3, r3) = live_service("all");
    seed_live(&svc3, 1);
    svc3.dream_engine()
        .cursor_store()
        .record_completed_session()
        .unwrap();
    let out3 = svc3
        .run_transactional_dream_now(Default::default())
        .await
        .unwrap();
    assert_eq!(out3.report.status, MemoryDreamStatus::Failed);
    assert_eq!(out3.entries_consumed, 0);
    assert_eq!(r3.calls.lock().unwrap().len(), 2);
    assert_eq!(
        svc3.dream_engine()
            .cursor_store()
            .load()
            .unwrap()
            .completed_sessions_since_dream,
        1
    );

    // 4. Cleanup migration cannot bypass poison backoff.
    let (_d4, svc4, r4) = live_service("all");
    let now = Utc::now();
    seed_live(&svc4, 1);
    svc4.dream_engine()
        .cursor_store()
        .update(|cursor| {
            cursor.cleanup_migration_version = 0;
            cursor.last_dream_at = Some((now - chrono::Duration::days(2)).to_rfc3339());
            cursor.completed_sessions_since_dream = 5;
            cursor.record_run_progress(now, 0, true, true, None, None);
        })
        .unwrap();
    let out4 = svc4
        .run_transactional_dream_at(Default::default(), now)
        .await
        .unwrap();
    assert_eq!(out4.report.status, MemoryDreamStatus::Skipped);
    assert!(r4.calls.lock().unwrap().is_empty());

    // 5. Three full stalled sweeps halt auto-dream even after cadence & min_sessions are met.
    let mut poisoned = DreamCursor {
        completed_sessions_since_dream: 5,
        ..Default::default()
    };
    for _ in 0..3 {
        poisoned.record_run_progress(now, 0, true, true, None, None);
    }
    assert!(!poisoned.should_auto_dream(now + chrono::Duration::days(2), true, 86_400, 5));
}

#[tokio::test]
async fn live_fallback_never_consumes_beyond_prompt_budget() {
    let (_dir, svc, _) = live_service("l1");
    let mut data = String::from(
        "# Episodic Log — 2026-12-12 (device: dev)\n\n## 10:00 UTC · thread:thr-live\n",
    );
    for i in 0..180 {
        data.push_str(&format!(
            "<!-- e:01JLIVE000000000000000{i:04} src:user observed:2026-12-12 scope:shared -->\n\
             - Always run cargo test before deployment for release {i} and keep the build artifacts in the shared workspace for verification.\n"
        ));
    }
    seed_shard(&svc, "2026-12-12", "dev", &data);
    let out = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let cursor = svc.dream_engine().cursor_store().load().unwrap();
    assert!(out.entries_consumed > 0 && out.entries_consumed < 180);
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
                req.sandbox.propose_edit("entities/uncommitted.md".into(), "# Failed attempt\n\n## Current\n- Always run cargo test before deployment.\n".into(), None).await.unwrap();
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

async fn assert_withdrawal(svc: &MemoryService) {
    let out = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(!svc.is_enabled() && out.cancelled && out.file_changes.is_empty());
    assert!(
        svc.dream_engine()
            .pending_l1_approvals()
            .unwrap()
            .is_empty()
    );
    let cursor = svc.dream_engine().cursor_store().load().unwrap();
    assert!(cursor.consumed_entry_ids.is_empty() && cursor.last_dream_at.is_none());
    assert!(!svc.memory_root().join("entities/runner.md").exists());
}

#[tokio::test]
async fn live_fallback_disable_on_refresh_and_leader_recheck_abort_before_commit() {
    struct SwitchingPool(std::sync::Weak<MemoryService>);
    #[async_trait]
    impl DreamProviderPool for SwitchingPool {
        fn list_candidates(&self) -> Vec<DreamProviderCandidate> {
            live_candidates()
        }
        async fn refresh_for_memory(&self) {
            self.0.upgrade().unwrap().update_settings(false, false);
        }
    }
    let (_d1, svc1, runner1) = live_service("429");
    seed_live(&svc1, 1);
    svc1.dream_engine()
        .set_provider_pool(Arc::new(SwitchingPool(Arc::downgrade(&svc1))));
    assert_withdrawal(&svc1).await;
    assert!(runner1.calls.lock().unwrap().is_empty());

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
    let (_d2, svc2, _) = live_service("429");
    seed_live(&svc2, 1);
    svc2.dream_engine()
        .set_leader_oracle(Arc::new(SwitchOnCommit(Arc::downgrade(&svc2))));
    assert_withdrawal(&svc2).await;
}

#[tokio::test]
async fn live_denial_survives_failed_policy_save_stale_file_and_blank_policy() {
    // 1. Failed policy save + stale file keeps denial in memory.
    let (_d1, svc1, r1) = live_service("429");
    seed_live(&svc1, 1);
    let store1 = svc1.dream_engine().model_consent_store();
    fs::create_dir_all(store1.path()).unwrap();
    svc1.sync_dream_authorized_providers(&["!*".into()]);
    fs::remove_dir(store1.path()).unwrap();
    store1.save(&DreamModelConsentConfig::default()).unwrap();
    let out1 = svc1
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(r1.calls.lock().unwrap().is_empty());
    assert_eq!(
        (
            out1.report.status,
            out1.entries_consumed,
            out1.executed_mode.as_str()
        ),
        (MemoryDreamStatus::Failed, 0, "agentic")
    );
    assert_eq!(
        svc1.refresh_status_now()
            .await
            .unwrap()
            .dream_resolved_mode
            .as_deref(),
        Some("agentic")
    );

    // 2. Blank policy file fails closed rather than treating it as fresh install.
    let (_d2, svc2, r2) = live_service("all");
    let store2 = svc2.dream_engine().model_consent_store();
    fs::create_dir_all(store2.path().parent().unwrap()).unwrap();
    fs::write(store2.path(), "  ").unwrap();
    assert!(store2.load().is_err());
    seed_live(&svc2, 1);
    let out2 = svc2
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        out2.fallback_reason.as_deref(),
        Some("memory_policy_unavailable")
    );
    assert!(r2.calls.lock().unwrap().is_empty());
    assert_eq!(
        (out2.report.status, out2.entries_consumed),
        (MemoryDreamStatus::Failed, 0)
    );
}

#[tokio::test]
async fn p0_1_stale_pending_l1_older_than_7_days_expires_on_agentic_run() {
    let (_dir, svc, _) = live_service("l1");
    let now = Utc::now();
    svc.dream_engine()
        .write_pending_l1_approvals(
            &[PendingL1Approval {
                run_id: "dream-stuck-8d".into(),
                at: (now - chrono::Duration::days(8)).to_rfc3339(),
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
    assert!(
        svc.dream_engine()
            .pending_l1_approvals()
            .unwrap()
            .iter()
            .all(|p| p.run_id != "dream-stuck-8d")
    );
    assert_eq!(out.entries_consumed, 1);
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
            Ok(agent_out(
                &req.sandbox,
                1,
                Some("consolidated project and shared"),
            ))
        }
    }

    let (_dir, svc, _) = live_service("l1");
    svc.dream_engine()
        .set_agentic_runner(Arc::new(MixedL1AndL2Runner));
    let root = svc.memory_root();
    let now = Utc::now();
    seed_shard(
        &svc,
        "2026-12-26",
        "home",
        "## 10:00 UTC · thread:t1 · project:alpha\n<!-- e:01JMIX01 src:user observed:2026-12-26 scope:project -->\n- Use cargo fmt for alpha.\n\
         ## 11:00 UTC · thread:t2\n<!-- e:01JMIX02 src:user observed:2026-12-26 scope:shared -->\n- Use signed tags for releases.\n",
    );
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
    assert_eq!(out.report.status, MemoryDreamStatus::Completed);
    assert!(root.join("projects/alpha.md").exists() && root.join("concepts/tools.md").exists());
    let pending = svc.dream_engine().pending_l1_approvals().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].run_id, "prior-fresh-user");
    assert!(
        svc.dream_engine()
            .cursor_store()
            .load()
            .unwrap()
            .consumed_entry_ids
            .contains("01JMIX01")
    );
}

#[tokio::test]
async fn p0_1_deterministic_dream_stages_user_md_when_approval_required() {
    let (_dir, svc) = open_svc("hub-mac");
    seed_shard(
        &svc,
        "2026-12-26",
        "hub-mac",
        "# Episodic Log — 2026-12-26 (device: hub-mac)\n\n## 10:00 UTC · thread:t-user\n<!-- e:01JUSERSTG00000000000001 src:user observed:2026-12-26 scope:shared -->\n- I prefer concise objective reports with exact command proofs.\n",
    );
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
    assert!(svc.read_file("USER.md".into(), false).await.is_err());
    let pending = svc.dream_engine().pending_l1_approvals().unwrap();
    assert!(pending.iter().any(|p| {
        p.path.as_deref() == Some("USER.md")
            && p.proposed_content
                .contains("I prefer concise objective reports with exact command proofs.")
    }));
}
