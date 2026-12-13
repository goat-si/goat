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

    // 3. Polarity inversion or numeric change MUST still be rejected.
    let inverted = "# Build\n\n## Current\n- Build server never listens on port 8080 at `crates/goat2-host/src/main.rs`.\n- Build server uses kache 2.4.0.\n\n## History\n- [2026-11-01] Initial setup.\n";
    assert!(
        validate_claim_level_diff_gate("playbooks/build.md", base_synth, inverted, &[]).is_err(),
        "polarity inversion must be rejected by claim gate"
    );

    let changed_port = "# Build\n\n## Current\n- Build server listens on port 9090 at `crates/goat2-host/src/main.rs`.\n- Build server uses kache 2.4.0.\n\n## History\n- [2026-11-01] Initial setup.\n";
    assert!(
        validate_claim_level_diff_gate("playbooks/build.md", base_synth, changed_port, &[])
            .is_err(),
        "numeric change without History move must be rejected by claim gate"
    );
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
