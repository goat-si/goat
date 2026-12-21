//! Regressions for the Settings > Memory Dreaming bugs of 2026-12-21: a read-only pending-proposal
//! check failing with a false revision conflict while the proposal lock was busy, and "Dream now"
//! answering only after the whole LLM run (past the client's 15 s command timeout).

use super::*;
use crate::memory::commands;
use goat2_contracts::MemoryDreamRunOutcome;

const PENDING_USER_PROPOSAL: &str = r#"{"runId":"run-pending","at":"2026-12-21T00:00:00Z","baseSha256":"base","proposedContent":"proposal","unifiedDiff":"diff","path":"USER.md"}"#;

fn service_with_pending_proposal() -> (tempfile::TempDir, Arc<MemoryService>) {
    let dir = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(dir.path().to_owned(), "home", true, false).unwrap();
    let pending = svc.memory_root().join(".dream/pending_l1_approval.json");
    fs::create_dir_all(pending.parent().unwrap()).unwrap();
    fs::write(&pending, PENDING_USER_PROPOSAL).unwrap();
    (dir, svc)
}

#[tokio::test]
async fn pending_proposal_reads_never_report_a_conflict_while_the_lock_is_busy() {
    let (_dir, svc) = service_with_pending_proposal();
    let engine = svc.dream_engine();
    let busy = engine.pending_l1_lock.lock().await;

    let all = engine
        .pending_l1_approvals()
        .expect("a read-only pending check must not fail because a write holds the lock");
    assert_eq!(all.len(), 1);
    assert_eq!(
        engine.pending_l1_approval().unwrap().map(|p| p.run_id),
        Some("run-pending".to_owned())
    );
    let reply = commands::dream_pending(&svc)
        .await
        .expect("memory_dream_pending must not answer 'revision mismatch' while the lock is busy");
    assert_eq!(
        reply.memory_dream_pending.map(|p| p.run_id),
        Some("run-pending".to_owned())
    );
    drop(busy);
}

#[tokio::test]
async fn dismissing_a_proposal_waits_for_a_busy_lock_instead_of_conflicting() {
    let (_dir, svc) = service_with_pending_proposal();
    let busy = svc.dream_engine().pending_l1_lock.lock().await;
    let worker = Arc::clone(&svc);
    let dismiss = tokio::spawn(async move {
        worker
            .reject_pending_l1_approval(Some("run-pending".to_owned()))
            .await
    });
    // On this current-thread runtime the dismiss runs until it waits on the lock; it must queue
    // behind the holder, not fail.
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }
    assert!(
        !dismiss.is_finished(),
        "dismiss must wait while the lock is held"
    );
    drop(busy);
    let result = dismiss
        .await
        .unwrap()
        .expect("dismiss must wait for the lock, never report a conflict");
    assert!(result.applied);
    assert!(
        !svc.memory_root()
            .join(".dream/pending_l1_approval.json")
            .exists()
    );
}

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

/// An LLM run that reports it started and then waits until the test releases it.
#[derive(Default)]
struct GatedRun {
    started: Notify,
    release: Notify,
    panic_on_release: AtomicBool,
}

#[async_trait]
impl DreamAgenticRunner for Arc<GatedRun> {
    async fn run_agentic_dream(
        &self,
        req: AgenticDreamRequest,
    ) -> Result<AgenticDreamOutput, DreamSemanticError> {
        self.started.notify_one();
        self.release.notified().await;
        assert!(
            !self.panic_on_release.load(Ordering::SeqCst),
            "simulated crash in the LLM run"
        );
        // A finished agent looked at memory and reported that nothing needs to change.
        req.sandbox.list_files(None).await.unwrap();
        Ok(AgenticDreamOutput {
            summary: Some("Nothing to change.".to_owned()),
            ..AgenticDreamOutput::default()
        })
    }
}

fn service_with_slow_llm_run() -> (tempfile::TempDir, Arc<MemoryService>, Arc<GatedRun>) {
    let dir = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(dir.path().to_owned(), "home", true, false).unwrap();
    let gate = Arc::new(GatedRun::default());
    let engine = svc.dream_engine();
    engine.set_provider_pool(Arc::new(AgentPool));
    engine.set_agentic_runner(Arc::new(Arc::clone(&gate)));
    let shard = svc.memory_root().join("episodic/2026-12-21/home.md");
    fs::create_dir_all(shard.parent().unwrap()).unwrap();
    fs::write(&shard, "## 10:00 UTC · thread:t1\n<!-- e:async01 src:user observed:2026-12-21 scope:shared -->\n- I prefer pnpm over npm for web projects.\n").unwrap();
    (dir, svc, gate)
}

/// Bounded wait for the gated LLM run to prove it started (AGENTS.md fake-child rule).
async fn wait_until_started(gate: &GatedRun) {
    tokio::time::timeout(Duration::from_secs(10), gate.started.notified())
        .await
        .expect("the LLM run never started");
}

/// Bounded wait for the outcome a background run publishes under `run_id`.
async fn wait_for_outcome(svc: &MemoryService, run_id: &str) -> MemoryDreamRunOutcome {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(found) = svc
            .dream_engine()
            .recent_outcomes()
            .into_iter()
            .find(|o| o.run_id == run_id)
        {
            return found;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "no outcome for {run_id}"
        );
        // discipline-allow: test-fixed-sleep bounded 10 s poll of in-process dream outcomes, no child process
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn dream_now_report(svc: &MemoryService) -> MemoryDreamReport {
    *tokio::time::timeout(Duration::from_secs(10), commands::dream_now(svc, None))
        .await
        .expect("memory_dream_now must answer while the LLM run is still going")
        .unwrap()
        .memory_dream
        .unwrap()
}

#[tokio::test]
async fn dream_now_answers_running_before_a_slow_llm_run_finishes() {
    let (_dir, svc, gate) = service_with_slow_llm_run();
    let report = dream_now_report(&svc).await;
    assert_eq!(report.status, MemoryDreamStatus::Running);
    assert!(report.run_id.starts_with("dream-"));
    wait_until_started(&gate).await;
    assert!(svc.dream_engine().is_running());
    assert_eq!(
        svc.dream_engine().active_run_id().as_deref(),
        Some(report.run_id.as_str())
    );

    // A second click joins the run in progress instead of starting or skipping one.
    let joined = dream_now_report(&svc).await;
    assert_eq!(joined.status, MemoryDreamStatus::Running);
    assert_eq!(joined.run_id, report.run_id);
    // The scheduler (or any other caller) cannot start a second run meanwhile.
    let other = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(other.note.as_deref(), Some("already_running"));

    gate.release.notify_one();
    let outcome = wait_for_outcome(&svc, &report.run_id).await;
    assert_eq!(outcome.status, MemoryDreamStatus::Completed, "{outcome:?}");
    assert!(outcome.error.is_none());
    assert!(!svc.dream_engine().is_running());
    assert!(svc.dream_engine().active_run_id().is_none());
    let status = svc.refresh_status_now().await.unwrap();
    assert_eq!(status.dream_stage, None);
    assert_eq!(
        status
            .dream_recent_outcomes
            .first()
            .map(|o| o.run_id.as_str()),
        Some(report.run_id.as_str()),
        "the memory status publishes the settled run; the already_running skip is not listed"
    );
    assert_eq!(status.dream_recent_outcomes.len(), 1);
}

#[tokio::test]
async fn cancelling_a_background_dream_settles_it_as_cancelled() {
    let (_dir, svc, gate) = service_with_slow_llm_run();
    let report = dream_now_report(&svc).await;
    wait_until_started(&gate).await;
    assert!(svc.cancel_dream());
    gate.release.notify_one();
    let outcome = wait_for_outcome(&svc, &report.run_id).await;
    assert_eq!(outcome.status, MemoryDreamStatus::Skipped);
    assert_eq!(outcome.note.as_deref(), Some("cancelled"));
    assert!(!svc.dream_engine().is_running());
    // The slot is free again: the next click starts a new run.
    let next = dream_now_report(&svc).await;
    assert_eq!(next.status, MemoryDreamStatus::Running);
    assert_ne!(next.run_id, report.run_id);
    wait_until_started(&gate).await;
    gate.release.notify_one();
    wait_for_outcome(&svc, &next.run_id).await;
}

#[tokio::test]
async fn dream_now_joins_a_scheduler_run_and_settles_on_its_outcome() {
    let (_dir, svc, gate) = service_with_slow_llm_run();
    let scheduler = Arc::clone(&svc);
    let scheduled = tokio::spawn(async move {
        scheduler
            .run_transactional_dream_now(TransactionalDreamOptions {
                force: true,
                ..Default::default()
            })
            .await
    });
    wait_until_started(&gate).await;
    let joined = dream_now_report(&svc).await;
    assert_eq!(joined.status, MemoryDreamStatus::Running);
    assert_eq!(
        svc.dream_engine().active_run_id().as_deref(),
        Some(joined.run_id.as_str())
    );
    gate.release.notify_one();
    let result = scheduled.await.unwrap().unwrap();
    assert_eq!(result.report.run_id, joined.run_id);
    let outcome = wait_for_outcome(&svc, &joined.run_id).await;
    assert_eq!(outcome.status, result.report.status);
}

#[tokio::test]
async fn a_host_error_publishes_one_failed_outcome_with_the_error() {
    let (_dir, svc, _gate) = service_with_slow_llm_run();
    // An unreadable cursor fails the run with an I/O error right after it claims the slot.
    fs::create_dir_all(svc.memory_root().join(".dream/cursor.json")).unwrap();
    let err = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            ..Default::default()
        })
        .await
        .expect_err("a directory in place of the cursor must fail the run");
    let outcomes = svc.dream_engine().recent_outcomes();
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcomes[0].status, MemoryDreamStatus::Failed);
    assert_eq!(outcomes[0].error.as_deref(), Some(err.to_string().as_str()));
    assert_eq!(
        svc.last_dream_report().map(|r| r.run_id),
        Some(outcomes[0].run_id.clone())
    );
    assert!(!svc.dream_engine().is_running());
}

#[tokio::test]
async fn a_cancel_with_nothing_running_never_cancels_the_next_run() {
    let (_dir, svc, gate) = service_with_slow_llm_run();
    assert!(!svc.cancel_dream());
    let report = dream_now_report(&svc).await;
    wait_until_started(&gate).await;
    gate.release.notify_one();
    let outcome = wait_for_outcome(&svc, &report.run_id).await;
    assert_eq!(outcome.status, MemoryDreamStatus::Completed, "{outcome:?}");
}

#[tokio::test]
async fn cancel_right_after_admission_cancels_the_run_before_it_starts() {
    let (_dir, svc, _gate) = service_with_slow_llm_run();
    let admission = svc.dream_engine().try_admit().unwrap();
    let run_id = admission.run_id().to_owned();
    assert!(svc.cancel_dream(), "an admitted run is cancellable at once");
    let result = svc
        .dream_engine()
        .run_transactional_dream_admitted(
            &svc,
            Utc::now(),
            &TransactionalDreamOptions {
                force: true,
                ..Default::default()
            },
            &admission,
        )
        .await
        .unwrap();
    assert!(result.cancelled);
    assert_eq!(result.report.run_id, run_id);
    drop(admission);
    assert!(!svc.dream_engine().is_running());
}

#[tokio::test]
async fn a_panicking_background_run_frees_the_slot_and_reports_failure() {
    let (_dir, svc, gate) = service_with_slow_llm_run();
    gate.panic_on_release.store(true, Ordering::SeqCst);
    let report = dream_now_report(&svc).await;
    wait_until_started(&gate).await;
    gate.release.notify_one();
    let outcome = wait_for_outcome(&svc, &report.run_id).await;
    assert_eq!(outcome.status, MemoryDreamStatus::Failed);
    assert!(!svc.dream_engine().is_running());
    assert!(svc.dream_engine().active_run_id().is_none());
    let status = svc.refresh_status_now().await.unwrap();
    assert_eq!(status.dream_last_run_tier.as_deref(), Some("failed"));
}

#[tokio::test]
async fn a_skipped_background_run_still_reports_its_outcome() {
    let (_dir, svc, _gate) = service_with_slow_llm_run();
    svc.dream_engine().set_leader_oracle(Arc::new(NotLeader));
    let report = dream_now_report(&svc).await;
    assert_eq!(report.status, MemoryDreamStatus::Running);
    let outcome = wait_for_outcome(&svc, &report.run_id).await;
    assert_eq!(outcome.status, MemoryDreamStatus::Skipped);
    assert!(
        outcome
            .note
            .as_deref()
            .is_some_and(|n| n.starts_with("Queued on Home"))
    );
}

struct NotLeader;

#[async_trait]
impl DreamLeaderOracle for NotLeader {
    async fn leader_status(&self) -> DreamLeaderStatus {
        DreamLeaderStatus {
            is_leader: false,
            leader_device: Some("hub".to_owned()),
            raft_term: Some(3),
            reason: "test".to_owned(),
        }
    }
}

#[tokio::test]
async fn dry_run_dream_now_still_answers_with_its_report() {
    let (_dir, svc, _gate) = service_with_slow_llm_run();
    svc.dream_engine().set_leader_oracle(Arc::new(NotLeader));
    let report = commands::dream_now(&svc, Some(true))
        .await
        .unwrap()
        .memory_dream
        .unwrap();
    assert_eq!(report.status, MemoryDreamStatus::Skipped);
    assert!(
        svc.dream_engine()
            .recent_outcomes()
            .iter()
            .any(|o| o.run_id == report.run_id)
    );
}

#[tokio::test]
async fn dream_now_joining_a_dry_run_still_settles() {
    let (_dir, svc, gate) = service_with_slow_llm_run();
    let preview = Arc::clone(&svc);
    let dry = tokio::spawn(async move {
        preview
            .run_transactional_dream_now(TransactionalDreamOptions {
                force: true,
                dry_run: true,
                ..Default::default()
            })
            .await
    });
    wait_until_started(&gate).await;
    let joined = dream_now_report(&svc).await;
    assert_eq!(joined.status, MemoryDreamStatus::Running);
    gate.release.notify_one();
    let result = dry.await.unwrap().unwrap();
    assert_eq!(result.report.run_id, joined.run_id);
    wait_for_outcome(&svc, &joined.run_id).await;
}
