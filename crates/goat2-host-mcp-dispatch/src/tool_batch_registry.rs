use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use goat2_contracts::{RunId, ThreadId};
use serde_json::{Value, json};

use crate::api::SurfaceResult;

use super::{
    ControlRequestKind, EffectDisposition, GenerationRejection, InterruptBatchOutcome,
    MAX_TRACKED_THREADS, PostToolUseNotification, PostToolUseSink, SteerBatchOutcome,
    ToolBatchCallSpec, ToolBatchCoordinator, ToolBatchError,
};

struct RegistryState {
    threads: HashMap<(u64, ThreadId), ToolBatchCoordinator>,
    order: VecDeque<(u64, ThreadId)>,
    /// Monotonic generation floor preserved across thread eviction/removal.
    generation_floor: u64,
    default_sinks: Vec<Arc<dyn PostToolUseSink>>,
}

impl Default for RegistryState {
    fn default() -> Self {
        Self {
            threads: HashMap::new(),
            order: VecDeque::new(),
            generation_floor: 1,
            default_sinks: Vec::new(),
        }
    }
}

impl RegistryState {
    fn entry_mut(&mut self, key: (u64, ThreadId)) -> &mut ToolBatchCoordinator {
        if !self.threads.contains_key(&key) {
            if self.threads.len() >= MAX_TRACKED_THREADS {
                let mut evicted = None;
                for pos in 0..self.order.len() {
                    if let Some(candidate) = self.order.get(pos)
                        && self
                            .threads
                            .get(candidate)
                            .is_some_and(|c| c.active_batch().is_none())
                    {
                        evicted = self.order.remove(pos);
                        break;
                    }
                }
                if let Some(old_key) = evicted
                    && let Some(removed) = self.threads.remove(&old_key)
                {
                    self.generation_floor =
                        self.generation_floor.max(removed.execution_generation());
                }
            }
            self.order.push_back(key.clone());
            self.threads.insert(
                key.clone(),
                ToolBatchCoordinator::with_initial_generation(self.generation_floor),
            );
        }
        self.threads
            .entry(key)
            .or_insert_with(|| ToolBatchCoordinator::with_initial_generation(self.generation_floor))
    }
}

/// Bounded, deadlock-free thread-keyed registry bridging host-level interrupt/stop/steer dispatch
/// paths to active sequential tool-batch coordinators without adding state to `goat2-host-core`.
#[derive(Default)]
pub struct ToolBatchRegistry {
    state: Mutex<RegistryState>,
}

impl ToolBatchRegistry {
    fn lock(&self) -> std::sync::MutexGuard<'_, RegistryState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn dispatch_sinks(sinks: &[Arc<dyn PostToolUseSink>], notes: &[PostToolUseNotification]) {
        for note in notes {
            for sink in sinks {
                sink.on_post_tool_use(note.clone());
            }
        }
    }

    /// Registers a registry-wide `PostToolUseSink` notified outside the registry lock.
    pub fn add_default_sink(&self, sink: Arc<dyn PostToolUseSink>) {
        let mut guard = self.lock();
        if guard.default_sinks.len() < 16 {
            guard.default_sinks.push(sink);
        }
    }

    /// Starts a new sequential tool batch for `(host_generation, thread_id)`.
    pub fn start_batch_for_thread(
        &self,
        host_generation: u64,
        thread_id: &ThreadId,
        batch_id: impl Into<String>,
        run_id: Option<RunId>,
        calls: Vec<ToolBatchCallSpec>,
    ) -> Result<u64, ToolBatchError> {
        let mut guard = self.lock();
        let coord = guard.entry_mut((host_generation, thread_id.clone()));
        coord.start_batch(batch_id, run_id, calls)
    }

    /// Begins the next pending call in `(host_generation, thread_id)` under `expected_generation`.
    pub fn begin_next_call_for_thread(
        &self,
        host_generation: u64,
        thread_id: &ThreadId,
        expected_generation: u64,
    ) -> Result<String, ToolBatchError> {
        let mut guard = self.lock();
        let coord = guard.entry_mut((host_generation, thread_id.clone()));
        coord.begin_next_call(expected_generation)
    }

    /// Completes the in-flight call for `(host_generation, thread_id)` and delivers paired
    /// `PostToolUse` hooks OUTSIDE the registry lock.
    pub fn complete_in_flight_for_thread(
        &self,
        host_generation: u64,
        thread_id: &ThreadId,
        expected_generation: u64,
        tool_call_id: &str,
        reason: impl Into<String>,
    ) -> Result<PostToolUseNotification, ToolBatchError> {
        let (note, sinks) = {
            let mut guard = self.lock();
            let mut sinks = guard.default_sinks.clone();
            let coord = guard.entry_mut((host_generation, thread_id.clone()));
            sinks.extend(coord.sinks.iter().cloned());
            let note = coord.settle_call_inner(
                expected_generation,
                tool_call_id,
                true,
                EffectDisposition::Completed,
                reason.into(),
            )?;
            coord.record_history(&note);
            (note, sinks)
        };
        Self::dispatch_sinks(&sinks, std::slice::from_ref(&note));
        Ok(note)
    }

    /// Interrupts the active sequential tool batch on `(host_generation, thread_id)` ONLY if its
    /// `execution_generation` still matches `expected_generation`, preventing TOCTOU races across
    /// async boundaries. Delivers `PostToolUse` hooks OUTSIDE the registry lock.
    pub fn interrupt_for_thread_if_generation(
        &self,
        host_generation: u64,
        thread_id: &ThreadId,
        expected_generation: u64,
        reason: impl Into<String>,
    ) -> Result<Option<InterruptBatchOutcome>, ToolBatchError> {
        let (outcome, sinks) = {
            let mut guard = self.lock();
            let key = (host_generation, thread_id.clone());
            let floor = guard.generation_floor;
            let Some(coord) = guard.threads.get_mut(&key) else {
                if expected_generation != floor {
                    return Err(ToolBatchError::GenerationMismatch(
                        GenerationRejection::mismatch(
                            ControlRequestKind::Interrupt,
                            expected_generation,
                            floor,
                        ),
                    ));
                }
                return Ok(None);
            };
            coord.check_generation(ControlRequestKind::Interrupt, expected_generation)?;
            if coord.active_batch().is_none() {
                return Ok(None);
            }
            let out =
                coord.interrupt_active_no_sink(ControlRequestKind::Interrupt, reason.into())?;
            let mut sinks = coord.sinks.clone();
            sinks.extend(guard.default_sinks.iter().cloned());
            (out, sinks)
        };
        Self::dispatch_sinks(&sinks, &outcome.notifications);
        Ok(Some(outcome))
    }

    /// Validates and applies a steer against `(host_generation, thread_id)` under
    /// `expected_generation`, delivering any resulting `PostToolUse` hooks OUTSIDE the lock.
    pub fn steer_for_thread(
        &self,
        host_generation: u64,
        thread_id: &ThreadId,
        expected_generation: u64,
        interrupt_active: bool,
        reason: impl Into<String>,
    ) -> Result<SteerBatchOutcome, ToolBatchError> {
        let (outcome, sinks) = {
            let mut guard = self.lock();
            let mut sinks = guard.default_sinks.clone();
            let coord = guard.entry_mut((host_generation, thread_id.clone()));
            sinks.extend(coord.sinks.iter().cloned());
            let out = coord.steer_no_sink(expected_generation, interrupt_active, reason.into())?;
            (out, sinks)
        };
        if let Some(ref interrupted) = outcome.interrupted_batch {
            Self::dispatch_sinks(&sinks, &interrupted.notifications);
        }
        Ok(outcome)
    }

    #[must_use]
    pub fn current_generation(&self, host_generation: u64, thread_id: &ThreadId) -> u64 {
        let guard = self.lock();
        guard
            .threads
            .get(&(host_generation, thread_id.clone()))
            .map_or(
                guard.generation_floor,
                ToolBatchCoordinator::execution_generation,
            )
    }

    /// Removes a thread's coordinator while preserving the monotonic `generation_floor`.
    pub fn remove_thread(&self, host_generation: u64, thread_id: &ThreadId) {
        let mut guard = self.lock();
        let key = (host_generation, thread_id.clone());
        if let Some(removed) = guard.threads.remove(&key) {
            guard.generation_floor = guard.generation_floor.max(removed.execution_generation());
        }
        guard.order.retain(|k| k != &key);
    }
}

struct TracingPostToolUseSink;

impl PostToolUseSink for TracingPostToolUseSink {
    fn on_post_tool_use(&self, notification: PostToolUseNotification) {
        tracing::info!(
            hook_event = %notification.hook_event,
            batch_id = %notification.batch_id,
            tool_call_id = %notification.tool_call_id,
            tool_name = %notification.tool_name,
            execution_generation = notification.execution_generation,
            disposition = ?notification.disposition,
            cancelled_by_mid_batch_stop = notification.cancelled_by_mid_batch_stop,
            "PostToolUse terminal hook notification emitted"
        );
    }
}

/// Process-wide registry keyed by `(host_generation, thread_id)` with default tracing sink.
pub fn global_registry() -> &'static ToolBatchRegistry {
    static REGISTRY: OnceLock<ToolBatchRegistry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let reg = ToolBatchRegistry::default();
        reg.add_default_sink(Arc::new(TracingPostToolUseSink));
        reg
    })
}

/// Stamps an MCP error [`SurfaceResult`] with the monotonic `executionGeneration` fence.
pub(crate) fn stamp_rejection_details(result: &mut SurfaceResult, execution_generation: u64) {
    if let SurfaceResult::Error { error } = result {
        match error.details.as_mut() {
            Some(Value::Object(map)) => {
                map.entry("executionGeneration".to_owned())
                    .or_insert_with(|| json!(execution_generation));
            }
            None => {
                error.details = Some(json!({ "executionGeneration": execution_generation }));
            }
            Some(existing) => {
                let prev = existing.take();
                *existing = json!({
                    "executionGeneration": execution_generation,
                    "detail": prev,
                });
            }
        }
    }
}
