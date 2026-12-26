//! Turn-start parallel memory prewarming ([`TurnMemoryPrewarm`]).
//!
//! Launches per-turn memory recall and non-blocking Bekko embedder prewarming concurrently with
//! pre-run work (git checkpoint, portable fork loading, native skill discovery, provider handoff,
//! and live capability updates) so recall typically adds 0ms of sequential wait before
//! `session.start_turn_gated`:
//! - Never mutates the actor's live `recalled_chunks` set during prewarm: operates on a cloned
//!   dedup snapshot and returns `updated_dedup_set` to commit ONLY on `TurnStartResult::Accepted`.
//! - Pins `(policy_generation, thread_ceiling, exclude_shared_memory, bot_id)` captured at prewarm
//!   launch so any policy or bot-isolation drift before `start_turn` discards the prewarmed output
//!   cleanly (P0-01.8 send-fence safe).
//! - Aborts any in-flight background recall task immediately on `Drop` or Stop cancellation
//!   (lost-wakeup-free `Notify` ordering).
//! - If a fresh bot brief ended up injecting legacy standing notes (`brief_included_bot_notes`)
//!   while prewarm ran without that flag, discards the prewarmed output and reruns bounded recall
//!   with `brief_included_bot_notes: true` against untouched `prior_chunks`.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::Utc;
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use super::{
    MEMORY_RECALL_DEADLINE_MS, TurnRecallBackend, TurnRecallOutput, TurnRecallRequest,
    recall_for_turn_with_backend, should_skip_recall,
};
use crate::memory::access::LaunchMemoryCeiling;
use crate::memory::service::MemoryService;

/// Completed parallel recall result ready to be merged into the turn's input & accepted-turn state.
#[derive(Debug, Clone)]
pub struct PrewarmedRecallResult {
    pub req: TurnRecallRequest,
    pub output: TurnRecallOutput,
    pub updated_dedup_set: HashSet<(String, String)>,
    pub policy_generation: u64,
    pub thread_ceiling: LaunchMemoryCeiling,
}

type PrewarmTaskOutput = Option<(TurnRecallOutput, HashSet<(String, String)>)>;

/// Handle to a cancellable turn-start parallel memory recall + embedder prewarm task.
pub struct TurnMemoryPrewarm {
    service: Arc<MemoryService>,
    req: TurnRecallRequest,
    prior_chunks: HashSet<(String, String)>,
    policy_generation: u64,
    thread_ceiling: LaunchMemoryCeiling,
    pinned_exclude_shared: bool,
    pinned_bot_id: Option<String>,
    handle: Option<JoinHandle<PrewarmTaskOutput>>,
}

impl TurnMemoryPrewarm {
    /// Starts parallel memory prewarming for a turn if the resolved 3-state `SessionMemoryPolicy`
    /// allows reads and `should_skip_recall` does not immediately disqualify the turn.
    pub fn start(
        service: Arc<MemoryService>,
        req: TurnRecallRequest,
        prior_chunks: HashSet<(String, String)>,
        policy_generation: u64,
        thread_ceiling: LaunchMemoryCeiling,
    ) -> Self {
        Self::start_with_embed_prewarm(
            service,
            req,
            prior_chunks,
            policy_generation,
            thread_ceiling,
            true,
        )
    }

    /// Like [`Self::start`], allowing callers under host memory pressure to keep Exact + FTS5 +
    /// Bot-notes turn recall active while skipping Bekko embed-worker prewarming.
    pub fn start_with_embed_prewarm(
        service: Arc<MemoryService>,
        req: TurnRecallRequest,
        prior_chunks: HashSet<(String, String)>,
        policy_generation: u64,
        thread_ceiling: LaunchMemoryCeiling,
        allow_embed_prewarm: bool,
    ) -> Self {
        Self::start_with_deadline_and_embed_prewarm(
            service,
            req,
            prior_chunks,
            policy_generation,
            thread_ceiling,
            Duration::from_millis(MEMORY_RECALL_DEADLINE_MS),
            allow_embed_prewarm,
        )
    }

    pub fn start_with_deadline(
        service: Arc<MemoryService>,
        req: TurnRecallRequest,
        prior_chunks: HashSet<(String, String)>,
        policy_generation: u64,
        thread_ceiling: LaunchMemoryCeiling,
        deadline: Duration,
    ) -> Self {
        Self::start_with_deadline_and_embed_prewarm(
            service,
            req,
            prior_chunks,
            policy_generation,
            thread_ceiling,
            deadline,
            true,
        )
    }

    fn start_with_deadline_and_embed_prewarm(
        service: Arc<MemoryService>,
        req: TurnRecallRequest,
        prior_chunks: HashSet<(String, String)>,
        policy_generation: u64,
        thread_ceiling: LaunchMemoryCeiling,
        deadline: Duration,
        allow_embed_prewarm: bool,
    ) -> Self {
        let pinned_exclude_shared = req.exclude_shared_memory;
        let pinned_bot_id = req.bot_id.clone();

        let handle = if req.resolved_policy().allows_read() && !should_skip_recall(&req) {
            if allow_embed_prewarm {
                service.trigger_turn_prewarm();
            }
            let svc = Arc::clone(&service);
            let req_cloned = req.clone();
            let mut dedup_cloned = prior_chunks.clone();
            Some(tokio::spawn(async move {
                let out = recall_for_turn_with_backend(
                    svc.as_ref(),
                    &req_cloned,
                    &mut dedup_cloned,
                    Utc::now(),
                    deadline,
                )
                .await?;
                Some((out, dedup_cloned))
            }))
        } else {
            None
        };

        Self {
            service,
            req,
            prior_chunks,
            policy_generation,
            thread_ceiling,
            pinned_exclude_shared,
            pinned_bot_id,
            handle,
        }
    }

    /// Starts prewarming against an arbitrary [`TurnRecallBackend`] (primarily for deterministic tests).
    pub fn start_with_backend<B>(
        service: Arc<MemoryService>,
        backend: Arc<B>,
        req: TurnRecallRequest,
        prior_chunks: HashSet<(String, String)>,
        policy_generation: u64,
        thread_ceiling: LaunchMemoryCeiling,
        deadline: Duration,
    ) -> Self
    where
        B: TurnRecallBackend + 'static,
    {
        let pinned_exclude_shared = req.exclude_shared_memory;
        let pinned_bot_id = req.bot_id.clone();

        let handle = if req.resolved_policy().allows_read() && !should_skip_recall(&req) {
            service.trigger_turn_prewarm();
            let req_cloned = req.clone();
            let mut dedup_cloned = prior_chunks.clone();
            Some(tokio::spawn(async move {
                let out = recall_for_turn_with_backend(
                    backend.as_ref(),
                    &req_cloned,
                    &mut dedup_cloned,
                    Utc::now(),
                    deadline,
                )
                .await?;
                Some((out, dedup_cloned))
            }))
        } else {
            None
        };

        Self {
            service,
            req,
            prior_chunks,
            policy_generation,
            thread_ceiling,
            pinned_exclude_shared,
            pinned_bot_id,
            handle,
        }
    }

    /// Policy generation captured when prewarm launched (for P0-01.8 send-fence enforcement).
    pub fn policy_generation(&self) -> u64 {
        self.policy_generation
    }

    /// Thread ceiling captured when prewarm launched (for P0-01.8 send-fence enforcement).
    pub fn thread_ceiling(&self) -> LaunchMemoryCeiling {
        self.thread_ceiling
    }

    /// True if a background recall task was spawned.
    pub fn is_spawned(&self) -> bool {
        self.handle.is_some()
    }

    /// Awaits or cancels the prewarmed recall, re-checking eligibility, isolation drift, Stop
    /// cancellation (lost-wakeup-free), and `brief_included_bot_notes`.
    pub async fn finish(
        mut self,
        eligible: bool,
        brief_included_bot_notes: bool,
        current_exclude_shared: bool,
        current_bot_id: Option<&str>,
        stopped: &AtomicBool,
        stop_notify: &Notify,
    ) -> Option<PrewarmedRecallResult> {
        if !eligible || stopped.load(Ordering::SeqCst) {
            self.abort_handle();
            return None;
        }
        // Discard prewarmed recall if bot isolation or bot ownership drifted during pre-run work.
        if current_exclude_shared != self.pinned_exclude_shared
            || current_bot_id != self.pinned_bot_id.as_deref()
        {
            self.abort_handle();
            return None;
        }

        // If a fresh bot brief ended up injecting legacy standing notes, discard the prewarmed
        // output and rerun bounded recall with `brief_included_bot_notes = true` against the
        // untouched `prior_chunks` so legacy notes are never duplicated and no slots are lost.
        if brief_included_bot_notes
            && self.req.bot_id.is_some()
            && !self.req.brief_included_bot_notes
        {
            self.abort_handle();
            let mut rerun_req = self.req.clone();
            rerun_req.brief_included_bot_notes = true;
            let mut dedup = self.prior_chunks.clone();
            let service = Arc::clone(&self.service);
            let output = await_unless_stopped(
                stopped,
                stop_notify,
                recall_for_turn_with_backend(
                    service.as_ref(),
                    &rerun_req,
                    &mut dedup,
                    Utc::now(),
                    Duration::from_millis(MEMORY_RECALL_DEADLINE_MS),
                ),
            )
            .await??;
            return Some(PrewarmedRecallResult {
                req: rerun_req,
                output,
                updated_dedup_set: dedup,
                policy_generation: self.policy_generation,
                thread_ceiling: self.thread_ceiling,
            });
        }

        let handle = self.handle.take()?;
        let join_res = await_join_unless_stopped(stopped, stop_notify, handle).await?;
        let (output, updated_dedup_set) = join_res.ok()??;
        Some(PrewarmedRecallResult {
            req: self.req.clone(),
            output,
            updated_dedup_set,
            policy_generation: self.policy_generation,
            thread_ceiling: self.thread_ceiling,
        })
    }

    fn abort_handle(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.abort();
        }
    }
}

impl Drop for TurnMemoryPrewarm {
    fn drop(&mut self) {
        self.abort_handle();
    }
}

/// Appends `<recalled_memories>` to the last input text and returns the prior text for P0-01.8
/// rollback if policy changes before `start_turn`.
pub fn append_recalled_block_to_inputs(
    inputs: &mut [goat2_engine_api::EngineInput],
    rendered_block: &str,
) -> Option<String> {
    let last_input = inputs.last_mut()?;
    let before = last_input.text.clone();
    if last_input.text.is_empty() {
        last_input.text = rendered_block.to_owned();
    } else {
        last_input.text.push_str("\n\n");
        last_input.text.push_str(rendered_block);
    }
    Some(before)
}

async fn await_unless_stopped<T>(
    stopped: &AtomicBool,
    stop_notify: &Notify,
    fut: impl std::future::Future<Output = T>,
) -> Option<T> {
    if stopped.load(Ordering::SeqCst) {
        return None;
    }
    let notified = stop_notify.notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    if stopped.load(Ordering::SeqCst) {
        return None;
    }
    tokio::select! {
        biased;
        () = &mut notified => None,
        res = fut => Some(res),
    }
}

async fn await_join_unless_stopped<T>(
    stopped: &AtomicBool,
    stop_notify: &Notify,
    mut handle: JoinHandle<T>,
) -> Option<Result<T, tokio::task::JoinError>> {
    if stopped.load(Ordering::SeqCst) {
        handle.abort();
        return None;
    }
    let notified = stop_notify.notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    if stopped.load(Ordering::SeqCst) {
        handle.abort();
        return None;
    }
    tokio::select! {
        biased;
        () = &mut notified => {
            handle.abort();
            None
        }
        res = &mut handle => Some(res),
    }
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::pin::Pin;
    use std::time::Instant;

    use goat2_contracts::{
        MemoryFileKind, MemoryMatchKind, MemorySearchHit, MemorySearchResult, ThreadId, ThreadKind,
    };
    use goat2_memory::MemoryError;

    use super::*;
    use crate::memory::bot_notes::BotNotesError;
    use crate::memory::recall::RecalledChunk;

    struct DelayedBackend {
        delay: Duration,
        started: Arc<AtomicBool>,
    }

    impl TurnRecallBackend for DelayedBackend {
        fn search_shared<'a>(
            &'a self,
            query: &'a str,
            _project_key: Option<&'a str>,
            _thread_id: &'a ThreadId,
            _limit: usize,
        ) -> Pin<Box<dyn Future<Output = Result<MemorySearchResult, MemoryError>> + Send + 'a>>
        {
            let delay = self.delay;
            let started = Arc::clone(&self.started);
            let q = query.to_owned();
            Box::pin(async move {
                started.store(true, Ordering::SeqCst);
                tokio::time::sleep(delay).await;
                Ok(MemorySearchResult {
                    query: q,
                    hits: vec![MemorySearchHit {
                        path: "entities/kache.md".to_owned(),
                        kind: MemoryFileKind::Entity,
                        line: 4,
                        end_line: 4,
                        excerpt: "kache 2.4.0 caches rustc outputs across worktrees".to_owned(),
                        score: 9_000,
                        revision: "rev-1".to_owned(),
                        updated_at: "2026-12-13T00:00:00Z".to_owned(),
                        match_kind: MemoryMatchKind::Exact,
                        external_source: None,
                    }],
                    incomplete: false,
                    incomplete_reasons: Vec::new(),
                    scanned_files: 1,
                })
            })
        }

        fn search_bot<'a>(
            &'a self,
            _bot_id: &'a str,
            _query: &'a str,
            _limit: usize,
            _include_legacy_notes: bool,
            _search_budget: Duration,
        ) -> Pin<Box<dyn Future<Output = Result<Vec<RecalledChunk>, BotNotesError>> + Send + 'a>>
        {
            Box::pin(async { Ok(Vec::new()) })
        }
    }

    fn sample_req(memory_enabled: bool, thread_kind: ThreadKind) -> TurnRecallRequest {
        TurnRecallRequest {
            thread_id: ThreadId::new("thr_prewarm"),
            turn_id: Some("run_prewarm".to_owned()),
            memory_enabled,
            thread_kind,
            ceiling: LaunchMemoryCeiling::KindDefault,
            incognito: false,
            is_continuation: false,
            is_bare_slash_command: false,
            bot_id: None,
            exclude_shared_memory: false,
            current_user_message: "How does kache cache rustc outputs?".to_owned(),
            previous_user_message: None,
            project_key: None,
            cwd: None,
            prior_recall_turns: 0,
            brief_included_bot_notes: false,
        }
    }

    #[tokio::test]
    async fn prewarm_runs_in_parallel_with_prerun_work_and_returns_immediately() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let svc = MemoryService::open(tmp.path().to_path_buf(), "dev-prewarm", true, false)
            .expect("open");
        let started = Arc::new(AtomicBool::new(false));
        let backend = Arc::new(DelayedBackend {
            delay: Duration::from_millis(60),
            started: Arc::clone(&started),
        });
        let req = sample_req(true, ThreadKind::User);
        let prewarm = TurnMemoryPrewarm::start_with_backend(
            svc,
            backend,
            req,
            HashSet::new(),
            7,
            LaunchMemoryCeiling::KindDefault,
            Duration::from_millis(500),
        );
        assert!(prewarm.is_spawned());

        // Simulate concurrent pre-run checkpoint / handoff work taking 90ms.
        tokio::time::sleep(Duration::from_millis(90)).await;
        assert!(started.load(Ordering::SeqCst));

        let stopped = AtomicBool::new(false);
        let notify = Notify::new();
        let finish_start = Instant::now();
        let res = prewarm
            .finish(true, false, false, None, &stopped, &notify)
            .await
            .expect("prewarm result");
        let finish_elapsed = finish_start.elapsed();
        assert!(
            finish_elapsed < Duration::from_millis(40),
            "finish should be near-instant after parallel pre-run overlap; took {finish_elapsed:?}"
        );
        assert_eq!(res.policy_generation, 7);
        assert_eq!(res.output.chunks.len(), 1);
        assert!(!res.updated_dedup_set.is_empty());
    }

    #[tokio::test]
    async fn prewarm_discards_on_isolation_drift_stop_and_disabled_policy() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let svc = MemoryService::open(tmp.path().to_path_buf(), "dev-prewarm2", true, false)
            .expect("open");
        let backend = Arc::new(DelayedBackend {
            delay: Duration::from_millis(10),
            started: Arc::new(AtomicBool::new(false)),
        });

        // 1. Disabled policy spawns zero tasks.
        let disabled = TurnMemoryPrewarm::start_with_backend(
            Arc::clone(&svc),
            Arc::clone(&backend),
            sample_req(false, ThreadKind::User),
            HashSet::new(),
            1,
            LaunchMemoryCeiling::KindDefault,
            Duration::from_millis(200),
        );
        assert!(!disabled.is_spawned());

        // 2. Isolation drift (`exclude_shared_memory` changed false -> true) discards result.
        let drift = TurnMemoryPrewarm::start_with_backend(
            Arc::clone(&svc),
            Arc::clone(&backend),
            sample_req(true, ThreadKind::User),
            HashSet::new(),
            2,
            LaunchMemoryCeiling::KindDefault,
            Duration::from_millis(200),
        );
        let stopped = AtomicBool::new(false);
        let notify = Notify::new();
        assert!(
            drift
                .finish(true, false, true, None, &stopped, &notify)
                .await
                .is_none()
        );

        // 3. Stop cancellation aborts immediately and returns None.
        let slow = Arc::new(DelayedBackend {
            delay: Duration::from_secs(5),
            started: Arc::new(AtomicBool::new(false)),
        });
        let cancel_prewarm = TurnMemoryPrewarm::start_with_backend(
            svc,
            slow,
            sample_req(true, ThreadKind::User),
            HashSet::new(),
            3,
            LaunchMemoryCeiling::KindDefault,
            Duration::from_secs(10),
        );
        stopped.store(true, Ordering::SeqCst);
        notify.notify_waiters();
        assert!(
            cancel_prewarm
                .finish(true, false, false, None, &stopped, &notify)
                .await
                .is_none()
        );
    }

    #[tokio::test]
    async fn start_with_embed_prewarm_false_preserves_exact_fts_turn_recall() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let svc = MemoryService::open(tmp.path().to_path_buf(), "dev-pressure", true, false)
            .expect("open");
        svc.write_file(goat2_memory::EditRequest {
            path: "projects/alpha.md".to_owned(),
            content: "# Alpha\n\n## Current\n- Build pipeline runs nightly deploy checks.\n"
                .to_owned(),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: false,
            actor: "test".to_owned(),
            source: None,
        })
        .await
        .expect("write");

        let mut req = sample_req(true, ThreadKind::User);
        req.current_user_message = "Check nightly deploy checks status".to_owned();
        let prewarm = TurnMemoryPrewarm::start_with_deadline_and_embed_prewarm(
            Arc::clone(&svc),
            req,
            HashSet::new(),
            1,
            LaunchMemoryCeiling::KindDefault,
            Duration::from_secs(10),
            false,
        );
        assert!(prewarm.is_spawned());
        let stopped = AtomicBool::new(false);
        let notify = Notify::new();
        let res = prewarm
            .finish(true, false, false, None, &stopped, &notify)
            .await
            .expect("Exact+FTS5 turn recall must still run when embed prewarm is disabled");
        assert!(
            !res.output.chunks.is_empty(),
            "expected Exact+FTS5 recalled chunks under pressure"
        );
        assert!(!svc.model_manager().is_vector_ready());
    }
}
