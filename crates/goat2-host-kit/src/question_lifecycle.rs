//! Restart-safe question lifecycle, coordinator human-wait preservation, immediate-parent
//! nested-worker routing, and independent generation isolation for parallel prompt/approval bursts.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Minimum grace period (2 minutes) guaranteed for open questions after host shutdown -> reattach.
pub const QUESTION_REATTACH_GRACE_MS: i64 = 120_000;

/// Persisted filename under `<dataDir>` for restart-frozen question clocks.
pub const QUESTION_CLOCK_FREEZE_FILE: &str = "question-clock-freeze.json";

/// Maximum ancestor chain depth when inspecting coordinators or nested workers (cycle guard).
pub const MAX_PARENT_CHAIN_DEPTH: usize = 16;

const FREEZE_STATE_VERSION: u32 = 1;

/// Durable shutdown/reattach clock-freeze state for open questions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct QuestionClockFreezeState {
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shutdown_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reattached_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub frozen_deadlines: BTreeMap<String, i64>,
}

impl Default for QuestionClockFreezeState {
    fn default() -> Self {
        Self {
            version: FREEZE_STATE_VERSION,
            shutdown_at_ms: None,
            reattached_at_ms: None,
            frozen_deadlines: BTreeMap::new(),
        }
    }
}

/// Persists host shutdown timestamps and freezes open question timeout clocks across
/// `shutdown -> reattach` with a mandatory 2-minute post-reattach grace floor.
#[derive(Debug)]
pub struct QuestionClockFreeze {
    path: PathBuf,
    state: Mutex<QuestionClockFreezeState>,
}

impl QuestionClockFreeze {
    /// Opens or initializes an isolated clock-freeze handle under `data_dir`.
    pub fn open(data_dir: &Path) -> Self {
        let path = data_dir.join(QUESTION_CLOCK_FREEZE_FILE);
        let state = load_freeze_state(&path);
        Self {
            path,
            state: Mutex::new(state),
        }
    }

    /// Returns the process-shared clock-freeze handle for `data_dir` so expiry sweeps read from
    /// memory instead of hitting disk per request, and shutdown/reattach serialize cleanly.
    pub fn shared(data_dir: &Path) -> Arc<Self> {
        static REGISTRY: OnceLock<Mutex<HashMap<PathBuf, Arc<QuestionClockFreeze>>>> =
            OnceLock::new();
        let key = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
        let mut map = REGISTRY
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        Arc::clone(
            map.entry(key)
                .or_insert_with(|| Arc::new(Self::open(data_dir))),
        )
    }

    /// Records the host shutdown timestamp so open question clocks freeze until reattach.
    pub fn record_shutdown(&self, now_ms: i64) -> std::io::Result<()> {
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        st.shutdown_at_ms = Some(now_ms);
        save_freeze_state(&self.path, &st)
    }

    /// Reattaches after host restart: shifts every open question deadline that was still live at
    /// shutdown (or at `now_ms` after an unclean crash) by the elapsed downtime (`max(0)` on clock
    /// rollback), guarantees at least [QUESTION_REATTACH_GRACE_MS] (2 minutes) from `now_ms`,
    /// clears stale `shutdown_at_ms`, and prunes resolved question ids.
    ///
    /// Returns the number of question deadlines frozen/extended.
    pub fn reattach(
        &self,
        now_ms: i64,
        open_deadlines: &[(String, i64)],
    ) -> std::io::Result<usize> {
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if self.path.exists() {
            *st = load_freeze_state(&self.path);
        }
        let shutdown_at = st.shutdown_at_ms.take();
        let downtime_ms = shutdown_at.map_or(0, |at| now_ms.saturating_sub(at).max(0));
        let grace_floor = now_ms.saturating_add(QUESTION_REATTACH_GRACE_MS);
        let cutoff = shutdown_at.unwrap_or(now_ms);
        let open_ids: HashSet<&str> = open_deadlines.iter().map(|(id, _)| id.as_str()).collect();
        st.frozen_deadlines
            .retain(|id, _| open_ids.contains(id.as_str()));
        let mut extended = 0usize;

        for (item_id, original_expires_ms) in open_deadlines {
            let base = st
                .frozen_deadlines
                .get(item_id)
                .copied()
                .unwrap_or(*original_expires_ms);
            // Questions already expired before shutdown (or before crash recovery) stay expired.
            if base <= cutoff {
                st.frozen_deadlines.remove(item_id);
                continue;
            }
            let shifted = base.saturating_add(downtime_ms).max(grace_floor);
            st.frozen_deadlines.insert(item_id.clone(), shifted);
            extended += 1;
        }
        st.reattached_at_ms = Some(now_ms);
        if shutdown_at.is_some() || !st.frozen_deadlines.is_empty() || self.path.exists() {
            save_freeze_state(&self.path, &st)?;
        }
        Ok(extended)
    }

    /// Returns the effective expiry timestamp (ms) for `item_id`, honoring any frozen extension.
    pub fn effective_expires_at_ms(&self, item_id: &str, original_expires_ms: i64) -> i64 {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .frozen_deadlines
            .get(item_id)
            .copied()
            .map_or(original_expires_ms, |frozen| {
                frozen.max(original_expires_ms)
            })
    }

    /// Returns `true` only once `now_ms` has reached `item_id`'s effective (freeze-adjusted) expiry.
    pub fn is_expired(&self, item_id: &str, original_expires_ms: i64, now_ms: i64) -> bool {
        self.effective_expires_at_ms(item_id, original_expires_ms) <= now_ms
    }

    /// Removes a resolved question from the freeze table.
    pub fn on_resolved(&self, item_id: &str) -> std::io::Result<()> {
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if st.frozen_deadlines.remove(item_id).is_some() {
            save_freeze_state(&self.path, &st)?;
        }
        Ok(())
    }

    /// Fast-path lookup using the process-shared freeze table (no per-request disk reads).
    pub fn effective_deadline_if_present(
        data_dir: &Path,
        item_id: &str,
        original_expires_ms: i64,
    ) -> i64 {
        Self::shared(data_dir).effective_expires_at_ms(item_id, original_expires_ms)
    }
}

/// Returns `true` if any ancestor coordinator of `child_id` is currently waiting on a human
/// decision/question/approval, so `child_id`'s own open questions must stay open (not expire).
pub fn should_keep_child_question_open<F, G>(
    child_id: &str,
    mut parent_of: F,
    mut waits_on_human: G,
) -> bool
where
    F: FnMut(&str) -> Option<String>,
    G: FnMut(&str) -> bool,
{
    let mut visited = HashSet::new();
    visited.insert(child_id.to_owned());
    let mut current = child_id.to_owned();
    for _ in 0..MAX_PARENT_CHAIN_DEPTH {
        let Some(parent) = parent_of(&current) else {
            return false;
        };
        if !visited.insert(parent.clone()) {
            return false;
        }
        if waits_on_human(&parent) {
            return true;
        }
        current = parent;
    }
    false
}

/// Minimal thread topology node for routing an unaddressed nested-worker question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NestedWorkerNode {
    pub id: String,
    pub parent_id: Option<String>,
    pub active: bool,
    pub archived: bool,
    /// Runtime mode rank (higher = more privileged); parent must be >= child to answer.
    pub mode_rank: u8,
}

/// Target chosen for an unaddressed question from a nested worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnaddressedQuestionTarget {
    /// Routed strictly to the asker's immediate parent (never skipping to root).
    ImmediateParent(String),
    /// Immediate parent is absent, archived, inactive, or below the worker's runtime mode ceiling.
    Person,
}

/// Routes an unaddressed question from a nested worker to its **immediate** parent when eligible,
/// never skipping straight to the root coordinator.
pub fn route_unaddressed_nested_question(
    asker_id: &str,
    mut lookup: impl FnMut(&str) -> Option<NestedWorkerNode>,
) -> UnaddressedQuestionTarget {
    let Some(asker) = lookup(asker_id) else {
        return UnaddressedQuestionTarget::Person;
    };
    let Some(parent_id) = asker.parent_id.filter(|p| p != asker_id) else {
        return UnaddressedQuestionTarget::Person;
    };
    let Some(parent) = lookup(&parent_id) else {
        return UnaddressedQuestionTarget::Person;
    };
    if !parent.active || parent.archived || parent.mode_rank < asker.mode_rank {
        return UnaddressedQuestionTarget::Person;
    }
    UnaddressedQuestionTarget::ImmediateParent(parent.id)
}

/// Kind of concurrent interactive item tracked in a parallel burst.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BurstItemKind {
    Prompt,
    Approval,
}

/// One isolated concurrent worker prompt or approval with its own independent generation token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BurstGenerationEntry {
    pub generation: u64,
    pub thread_id: String,
    pub request_id: String,
    pub kind: BurstItemKind,
    pub opened_at_ms: i64,
}

/// Errors returned when resolving a fenced burst prompt/approval.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum BurstGenerationError {
    #[error("no open burst item for thread {thread_id} request {request_id}")]
    NotFound {
        thread_id: String,
        request_id: String,
    },
    #[error(
        "stale burst generation for thread {thread_id} request {request_id}: expected {expected}, actual {actual}"
    )]
    GenerationMismatch {
        thread_id: String,
        request_id: String,
        expected: u64,
        actual: u64,
    },
}

/// Isolated registry assigning an independent monotonic generation to every concurrent worker
/// prompt or approval so parallel bursts never overwrite or cancel siblings.
#[derive(Debug)]
pub struct BurstGenerationRegistry {
    next_generation: AtomicU64,
    entries: Mutex<BTreeMap<(String, String), BurstGenerationEntry>>,
}

impl Default for BurstGenerationRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl BurstGenerationRegistry {
    pub fn new() -> Self {
        Self {
            next_generation: AtomicU64::new(1),
            entries: Mutex::new(BTreeMap::new()),
        }
    }

    /// Registers a concurrent prompt or approval under its own independent generation without
    /// touching any sibling entry.
    pub fn register(
        &self,
        thread_id: impl Into<String>,
        request_id: impl Into<String>,
        kind: BurstItemKind,
        opened_at_ms: i64,
    ) -> BurstGenerationEntry {
        let generation = self.next_generation.fetch_add(1, Ordering::SeqCst);
        let thread_id = thread_id.into();
        let request_id = request_id.into();
        let entry = BurstGenerationEntry {
            generation,
            thread_id: thread_id.clone(),
            request_id: request_id.clone(),
            kind,
            opened_at_ms,
        };
        let mut map = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        map.insert((thread_id, request_id), entry.clone());
        entry
    }

    /// Resolves a single entry fenced by its `expected_generation`, leaving all sibling prompts
    /// and approvals intact.
    pub fn resolve(
        &self,
        thread_id: &str,
        request_id: &str,
        expected_generation: u64,
    ) -> Result<BurstGenerationEntry, BurstGenerationError> {
        let key = (thread_id.to_owned(), request_id.to_owned());
        let mut map = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(existing) = map.get(&key) else {
            return Err(BurstGenerationError::NotFound {
                thread_id: thread_id.to_owned(),
                request_id: request_id.to_owned(),
            });
        };
        if existing.generation != expected_generation {
            return Err(BurstGenerationError::GenerationMismatch {
                thread_id: thread_id.to_owned(),
                request_id: request_id.to_owned(),
                expected: expected_generation,
                actual: existing.generation,
            });
        }
        map.remove(&key)
            .ok_or_else(|| BurstGenerationError::NotFound {
                thread_id: thread_id.to_owned(),
                request_id: request_id.to_owned(),
            })
    }

    /// Lists all currently open entries for `thread_id`, ordered by generation.
    pub fn open_for_thread(&self, thread_id: &str) -> Vec<BurstGenerationEntry> {
        let mut items: Vec<_> = self
            .entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .filter(|e| e.thread_id == thread_id)
            .cloned()
            .collect();
        items.sort_by_key(|e| e.generation);
        items
    }

    /// Lists all currently open entries across all concurrent workers, ordered by generation.
    pub fn all_open(&self) -> Vec<BurstGenerationEntry> {
        let mut items: Vec<_> = self
            .entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .cloned()
            .collect();
        items.sort_by_key(|e| e.generation);
        items
    }

    pub fn len(&self) -> usize {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

fn load_freeze_state(path: &Path) -> QuestionClockFreezeState {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return QuestionClockFreezeState::default();
        }
        Err(_) => return QuestionClockFreezeState::default(),
    };
    match serde_json::from_slice::<QuestionClockFreezeState>(&bytes) {
        Ok(state) if state.version == FREEZE_STATE_VERSION => state,
        Ok(_) | Err(_) => QuestionClockFreezeState::default(),
    }
}

fn save_freeze_state(path: &Path, state: &QuestionClockFreezeState) -> std::io::Result<()> {
    let bytes = serde_json::to_vec_pretty(state).map_err(std::io::Error::other)?;
    crate::durable_fs::write_file_atomic(path, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shutdown_to_reattach_freezes_question_clocks_with_two_minute_grace() {
        let dir = tempfile::tempdir().unwrap();
        let f1 = QuestionClockFreeze::open(dir.path());
        // Question expires at t=1_030_000 (30s after shutdown at t=1_000_000).
        f1.record_shutdown(1_000_000).unwrap();
        drop(f1);

        // Host restarts 10 minutes later (t=1_600_000).
        let f2 = QuestionClockFreeze::open(dir.path());
        let extended = f2
            .reattach(
                1_600_000,
                &[
                    ("q_live".into(), 1_030_000),
                    ("q_already_dead".into(), 900_000),
                ],
            )
            .unwrap();
        assert_eq!(extended, 1);
        // Downtime was 600s -> shifted=1_630_000, but 2-min grace floor raises it to 1_720_000.
        assert_eq!(f2.effective_expires_at_ms("q_live", 1_030_000), 1_720_000);
        assert!(!f2.is_expired("q_live", 1_030_000, 1_719_999));
        assert!(f2.is_expired("q_live", 1_030_000, 1_720_000));
        // Already-expired question before shutdown stays expired.
        assert!(f2.is_expired("q_already_dead", 900_000, 1_600_000));
        // Clean restart with zero open asks must clear stale shutdown_at_ms and prune resolved ids.
        f2.record_shutdown(2_000_000).unwrap();
        let f3 = QuestionClockFreeze::open(dir.path());
        assert_eq!(f3.reattach(3_000_000, &[]).unwrap(), 0);
        // Unclean crash (no shutdown_at_ms) must NOT resurrect an already-expired question.
        let f4 = QuestionClockFreeze::open(dir.path());
        assert_eq!(
            f4.reattach(4_000_000, &[("q_dead_on_crash".into(), 3_500_000)])
                .unwrap(),
            0
        );
        assert!(f4.is_expired("q_dead_on_crash", 3_500_000, 4_000_000));
    }

    #[test]
    fn child_questions_stay_open_while_coordinator_waits_on_human_and_nested_routes_to_parent() {
        // Topology: grandchild -> child -> root_coord (waiting on human).
        let parent_of = |id: &str| match id {
            "grandchild" => Some("child".to_owned()),
            "child" => Some("root_coord".to_owned()),
            _ => None,
        };
        assert!(should_keep_child_question_open(
            "grandchild",
            parent_of,
            |id| id == "root_coord"
        ));
        assert!(!should_keep_child_question_open(
            "grandchild",
            parent_of,
            |_| false
        ));

        // Unaddressed nested-worker question routes strictly to immediate parent ("child"), NOT "root_coord".
        let lookup = |id: &str| match id {
            "grandchild" => Some(NestedWorkerNode {
                id: "grandchild".into(),
                parent_id: Some("child".into()),
                active: true,
                archived: false,
                mode_rank: 1,
            }),
            "child" => Some(NestedWorkerNode {
                id: "child".into(),
                parent_id: Some("root_coord".into()),
                active: true,
                archived: false,
                mode_rank: 2,
            }),
            "root_coord" => Some(NestedWorkerNode {
                id: "root_coord".into(),
                parent_id: None,
                active: true,
                archived: false,
                mode_rank: 3,
            }),
            _ => None,
        };
        assert_eq!(
            route_unaddressed_nested_question("grandchild", lookup),
            UnaddressedQuestionTarget::ImmediateParent("child".into())
        );
    }

    #[test]
    fn parallel_burst_assigns_independent_generations_without_overwriting_siblings() {
        let reg = BurstGenerationRegistry::new();
        let a = reg.register("thr_w1", "req_p1", BurstItemKind::Prompt, 100);
        let b = reg.register("thr_w2", "req_a1", BurstItemKind::Approval, 101);
        let c = reg.register("thr_w1", "req_a2", BurstItemKind::Approval, 102);

        assert_eq!((a.generation, b.generation, c.generation), (1, 2, 3));
        assert_eq!(reg.len(), 3);
        assert_eq!(reg.open_for_thread("thr_w1").len(), 2);

        // Stale generation is refused and leaves all siblings intact.
        assert!(matches!(
            reg.resolve("thr_w1", "req_p1", 999),
            Err(BurstGenerationError::GenerationMismatch { .. })
        ));
        assert_eq!(reg.len(), 3);

        // Resolving one sibling leaves the other concurrent prompts/approvals completely untouched.
        let resolved = reg.resolve("thr_w2", "req_a1", b.generation).unwrap();
        assert_eq!(resolved.request_id, "req_a1");
        assert_eq!(reg.len(), 2);
        assert_eq!(
            reg.open_for_thread("thr_w1")
                .iter()
                .map(|e| e.generation)
                .collect::<Vec<_>>(),
            vec![1, 3]
        );
    }
}
