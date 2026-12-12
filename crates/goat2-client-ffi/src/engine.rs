//! `ClientCoreEngine`: one `ClientCore` behind a lock, with listeners and the transport heartbeat.
//!
//! Locking contract:
//! - Three locks (core, listeners, activity), never two held at once, and none held while a listener runs: the
//!   engine decides what to signal under a lock, releases it, copies the listeners out of their own lock, then calls
//!   them. A listener may therefore call back into the engine from any thread.
//! - One change listener drains the queue; heartbeat listeners are separate and may be many.
//! - Every input is bounded: frames per `ingest_batch`, bytes per `drain_changes` and `snapshot_window`, listeners.
//! - A Rust panic inside an exported call is caught by UniFFI and reaches Swift or Kotlin as an error. If it
//!   happened while the core lock was held, the core state is unknown, and every later call returns
//!   `ClientCoreError::Poisoned` instead of reading it.

use crate::activity::{ActivityState, MonotonicClock, SystemClock};
use crate::error::ClientCoreError;
use crate::listener::{ActivityListener, ChangeListener, ListenerError};
use crate::records::{
    ChangeSignal, EngineConfig, EngineStats, IngestFrame, IngestReport, ScopeWindow, SourceWindow,
    TransportActivity, WindowCursor, WindowEntry, WindowRequest,
};
use goat2_client_core::{
    AppendOutcome, CHANGE_OVERHEAD_BYTES, ChangeBatch, ClientCore, CursorOutcome, StreamScope,
    TextAppendInput, ThreadCursor,
};
use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

struct CoreState {
    core: ClientCore,
    /// True until a wake-up is sent; every `drain_changes` arms it again (under this lock, so a change queued
    /// right after a drain always finds it armed).
    wake_armed: bool,
}

impl CoreState {
    /// The wake-up this state change owes listeners, if any.
    fn take_wake(&mut self) -> Option<ChangeSignal> {
        let pending_changes = self.core.pending_changes();
        if pending_changes == 0 || !self.wake_armed {
            return None;
        }
        self.wake_armed = false;
        Some(ChangeSignal {
            revision: self.core.revision(),
            pending_changes,
        })
    }
}

/// The one change listener (the drainer) and the heartbeat listeners. Ids come from one counter.
#[derive(Default)]
struct Listeners {
    next_id: u64,
    change: Option<(u64, Arc<dyn ChangeListener>)>,
    activity: BTreeMap<u64, Arc<dyn ActivityListener>>,
}

/// The mobile client core. Build one per signed-in host connection; it is safe to share across threads.
#[derive(uniffi::Object)]
pub struct ClientCoreEngine {
    config: EngineConfig,
    state: Mutex<CoreState>,
    listeners: Mutex<Listeners>,
    activity: Mutex<ActivityState>,
    listener_failures: AtomicU64,
    clock: Box<dyn MonotonicClock>,
}

impl std::fmt::Debug for ClientCoreEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientCoreEngine")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

/// The core lock: after a panic under it the core may be half-updated, so it stays refused.
fn locked<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>, ClientCoreError> {
    mutex.lock().map_err(|_| ClientCoreError::Poisoned)
}

/// The listener and heartbeat locks guard plain counters and maps that every update leaves whole, so a poisoned
/// guard is still consistent.
fn plain<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ClientCoreEngine {
    /// An engine reading time from `clock` (tests drive the heartbeat with a manual clock).
    pub fn with_clock(
        config: EngineConfig,
        clock: Box<dyn MonotonicClock>,
    ) -> Result<Self, ClientCoreError> {
        config
            .validate()
            .map_err(|reason| ClientCoreError::InvalidConfig { reason })?;
        Ok(Self {
            state: Mutex::new(CoreState {
                core: ClientCore::with_line_window(config.line_window),
                wake_armed: true,
            }),
            config,
            listeners: Mutex::new(Listeners::default()),
            activity: Mutex::new(ActivityState::default()),
            listener_failures: AtomicU64::new(0),
            clock,
        })
    }

    /// Run `read` on the core under its lock.
    fn read<R>(&self, read: impl FnOnce(&ClientCore) -> R) -> Result<R, ClientCoreError> {
        Ok(read(&locked(&self.state)?.core))
    }

    /// Run `change` on the core under its lock, then send the wake-up it owes with no lock held.
    fn mutate<R>(&self, change: impl FnOnce(&mut ClientCore) -> R) -> Result<R, ClientCoreError> {
        let (out, wake) = {
            let mut state = locked(&self.state)?;
            let out = change(&mut state.core);
            (out, state.take_wake())
        };
        if let Some(signal) = wake {
            self.wake(signal)?;
        }
        Ok(out)
    }

    /// Wake the change listener with no engine lock held. A wake that reached no listener, or that the listener
    /// refused (it threw, or it is closing), re-arms: otherwise nothing would wake anyone until some code drains.
    fn wake(&self, signal: ChangeSignal) -> Result<(), ClientCoreError> {
        let listener = plain(&self.listeners)
            .change
            .as_ref()
            .map(|(_, listener)| listener.clone());
        let delivered = listener.is_some_and(|listener| {
            self.call(|| listener.on_changes_available(signal))
            // The copy drops here, unlocked: the last drop of a foreign listener runs Swift or Kotlin code.
        });
        if !delivered {
            self.rearm()?;
        }
        Ok(())
    }

    fn rearm(&self) -> Result<(), ClientCoreError> {
        locked(&self.state)?.wake_armed = true;
        Ok(())
    }

    /// One listener call; false (and counted) when it threw or panicked.
    fn call(&self, call: impl FnOnce() -> Result<(), ListenerError>) -> bool {
        // A thrown Swift/Kotlin error arrives as Err; a panic in a Rust listener stops here.
        let ok = matches!(catch_unwind(AssertUnwindSafe(call)), Ok(Ok(())));
        if !ok {
            self.listener_failures.fetch_add(1, Ordering::Relaxed);
        }
        ok
    }

    fn record_activity(&self, frames: u64, bytes: u64) -> Result<(), ClientCoreError> {
        let now_ms = self.clock.now_ms();
        let signal =
            plain(&self.activity).record(frames, bytes, now_ms, self.config.activity_interval_ms);
        if let Some(activity) = signal {
            // Copied out of the lock; the copies drop after the loop, also unlocked.
            let listeners: Vec<Arc<dyn ActivityListener>> =
                plain(&self.listeners).activity.values().cloned().collect();
            for listener in &listeners {
                self.call(|| listener.on_transport_activity(activity.clone()));
            }
        }
        Ok(())
    }
}

fn apply_frames(
    core: &mut ClientCore,
    scope: &StreamScope,
    frames: Vec<IngestFrame>,
) -> IngestReport {
    let mut report = IngestReport {
        frames: frames.len() as u64,
        ..IngestReport::default()
    };
    for frame in frames {
        let applied = match frame {
            IngestFrame::Cursor {
                source_thread,
                cursor,
            } => match core.observe_cursor(scope, &source_thread, cursor) {
                CursorOutcome::Ignored => false,
                CursorOutcome::EpochChanged => {
                    report.epoch_changes += 1;
                    true
                }
                CursorOutcome::First | CursorOutcome::Same | CursorOutcome::Advanced => true,
            },
            IngestFrame::Log {
                source_thread,
                event,
            } => core.apply_log_event(scope, &source_thread, &event),
            IngestFrame::TextAppend { frame } => match core.apply_text_append(scope, &frame) {
                AppendOutcome::Ignored => false,
                AppendOutcome::Resync => {
                    report.resyncs += 1;
                    true
                }
                AppendOutcome::Noop
                | AppendOutcome::ToolOutput { .. }
                | AppendOutcome::Streaming { .. } => true,
            },
            IngestFrame::FinishToolOutputs {
                source_thread,
                run_id,
                item_id,
            } => core.finish_tool_outputs(scope, &source_thread, &run_id, item_id.as_deref()),
            IngestFrame::ResetSource { source_thread } => core.reset_source(scope, &source_thread),
        };
        if applied {
            report.applied += 1;
        } else {
            report.ignored += 1;
        }
    }
    report.revision = core.revision();
    report.pending_changes = core.pending_changes();
    report
}

fn window(
    core: &ClientCore,
    scope: &StreamScope,
    request: &WindowRequest,
    budget: u64,
) -> ScopeWindow {
    let source_threads = match &request.source_thread {
        Some(source) => vec![source.clone()],
        None => core.source_threads(scope),
    };
    let mut sources = Vec::with_capacity(source_threads.len());
    let mut all = Vec::new();
    for source_thread in source_threads {
        all.extend(
            core.texts(scope, &source_thread)
                .into_iter()
                .map(|snapshot| WindowEntry::Text { snapshot }),
        );
        all.extend(
            core.tool_outputs(scope, &source_thread)
                .into_iter()
                .map(|snapshot| WindowEntry::ToolOutput { snapshot }),
        );
        sources.push(SourceWindow {
            newest_run_id: core.newest_run_id(scope, &source_thread),
            source_thread,
        });
    }
    let mut all: Vec<(WindowCursor, WindowEntry)> = all
        .into_iter()
        .map(|entry| (entry.cursor(), entry))
        .filter(|(key, _)| request.after.as_ref().is_none_or(|after| key > after))
        .collect();
    all.sort_by(|a, b| a.0.cmp(&b.0));
    let mut entries = Vec::new();
    let mut used = 0u64;
    let mut rest = all.into_iter();
    let mut last = None;
    for (key, entry) in rest.by_ref() {
        let cost = entry.cost();
        if !entries.is_empty() && used.saturating_add(cost) > budget {
            // Not taken: the next page starts at this entry.
            return ScopeWindow {
                revision: core.revision(),
                sources,
                entries,
                next: last,
            };
        }
        used = used.saturating_add(cost);
        entries.push(entry);
        last = Some(key);
    }
    ScopeWindow {
        revision: core.revision(),
        sources,
        entries,
        next: None,
    }
}

#[uniffi::export]
impl ClientCoreEngine {
    /// A new engine (see `default_engine_config`).
    #[uniffi::constructor]
    pub fn new(config: EngineConfig) -> Result<Arc<Self>, ClientCoreError> {
        Self::with_clock(config, Box::new(SystemClock::new())).map(Arc::new)
    }

    /// The limits this engine was built with.
    pub fn config(&self) -> EngineConfig {
        self.config.clone()
    }

    /// Start holding `scope`; frames for scopes not held are ignored. False when already held.
    pub fn open_scope(&self, scope: StreamScope) -> Result<bool, ClientCoreError> {
        self.mutate(|core| core.open_scope(&scope))
    }

    /// Stop holding `scope` and forget its state (queues `ScopeRemoved`). False when not held.
    pub fn remove_scope(&self, scope: StreamScope) -> Result<bool, ClientCoreError> {
        self.mutate(|core| core.remove_scope(&scope))
    }

    /// Remove every scope opened under another account generation; returns how many.
    pub fn retain_account_generation(
        &self,
        account_generation: u64,
    ) -> Result<u64, ClientCoreError> {
        self.mutate(|core| core.retain_account_generation(account_generation))
    }

    /// The scopes held, in order.
    pub fn scopes(&self) -> Result<Vec<StreamScope>, ClientCoreError> {
        self.read(ClientCore::scopes)
    }

    /// Record a thread's cursor before applying that epoch's frames (a new epoch queues `SourceReset`).
    pub fn observe_cursor(
        &self,
        scope: StreamScope,
        source_thread: String,
        cursor: ThreadCursor,
    ) -> Result<CursorOutcome, ClientCoreError> {
        self.mutate(|core| core.observe_cursor(&scope, &source_thread, cursor))
    }

    /// Log lines held for the thread (the expanded window while a folded turn is open).
    pub fn set_line_window(
        &self,
        scope: StreamScope,
        source_thread: String,
        line_window: u64,
    ) -> Result<bool, ClientCoreError> {
        self.mutate(|core| core.set_line_window(&scope, &source_thread, line_window))
    }

    /// Apply frames of one scope in order under one lock, then wake listeners and count the frames as transport
    /// activity. At most `max_ingest_frames` frames.
    pub fn ingest_batch(
        &self,
        scope: StreamScope,
        frames: Vec<IngestFrame>,
    ) -> Result<IngestReport, ClientCoreError> {
        let max = self.config.max_ingest_frames;
        if frames.len() > max as usize {
            return Err(ClientCoreError::BatchTooLarge {
                frames: frames.len() as u64,
                max: u64::from(max),
            });
        }
        let count = frames.len() as u64;
        let bytes = frames.iter().map(IngestFrame::text_bytes).sum();
        let report = self.mutate(|core| apply_frames(core, &scope, frames))?;
        self.record_activity(count, bytes)?;
        Ok(report)
    }

    /// Apply one `text_append` frame and return what it did (for callers that need the item and kind).
    pub fn apply_text_append(
        &self,
        scope: StreamScope,
        frame: TextAppendInput,
    ) -> Result<AppendOutcome, ClientCoreError> {
        let bytes = frame.text.len() as u64;
        let outcome = self.mutate(|core| core.apply_text_append(&scope, &frame))?;
        self.record_activity(1, bytes)?;
        Ok(outcome)
    }

    /// Take queued changes in order within `byte_budget` (clamped to 64..=`max_drain_bytes`), and arm the next
    /// wake-up. Call again while `has_more`.
    pub fn drain_changes(&self, byte_budget: u64) -> Result<ChangeBatch, ClientCoreError> {
        let budget = byte_budget.clamp(CHANGE_OVERHEAD_BYTES, self.config.max_drain_bytes);
        let mut state = locked(&self.state)?;
        let batch = state.core.drain_changes(budget);
        state.wake_armed = true;
        Ok(batch)
    }

    /// One page of what `scope` holds now, taken under one lock (see `ScopeWindow` for how to apply changes queued
    /// before it).
    pub fn snapshot_window(
        &self,
        scope: StreamScope,
        request: WindowRequest,
    ) -> Result<ScopeWindow, ClientCoreError> {
        let budget = request
            .byte_budget
            .clamp(CHANGE_OVERHEAD_BYTES, self.config.max_snapshot_bytes);
        self.read(|core| window(core, &scope, &request, budget))
    }

    /// Set the change listener, the one consumer that drains the change queue (two drainers would each get an
    /// arbitrary share of the changes); returns its id. Refused while one is set. When changes are pending it is woken
    /// right away, before this returns.
    pub fn subscribe(&self, listener: Arc<dyn ChangeListener>) -> Result<u64, ClientCoreError> {
        let id = {
            let mut listeners = plain(&self.listeners);
            if listeners.change.is_some() {
                return Err(ClientCoreError::ChangeListenerTaken);
            }
            listeners.next_id += 1;
            let id = listeners.next_id;
            listeners.change = Some((id, listener.clone()));
            id
        };
        let pending = match self.read(|core| (core.revision(), core.pending_changes())) {
            Ok(pending) => pending,
            Err(error) => {
                let removed = plain(&self.listeners).change.take();
                drop(removed);
                return Err(error);
            }
        };
        if let (revision, pending_changes @ 1..) = pending {
            let signal = ChangeSignal {
                revision,
                pending_changes,
            };
            if !self.call(|| listener.on_changes_available(signal)) {
                self.rearm()?;
            }
        }
        Ok(id)
    }

    /// Add a heartbeat listener (at most `max_listeners`); returns its id.
    pub fn subscribe_activity(
        &self,
        listener: Arc<dyn ActivityListener>,
    ) -> Result<u64, ClientCoreError> {
        let mut listeners = plain(&self.listeners);
        let max = self.config.max_listeners;
        if listeners.activity.len() >= max as usize {
            return Err(ClientCoreError::TooManyListeners {
                max: u64::from(max),
            });
        }
        listeners.next_id += 1;
        let id = listeners.next_id;
        listeners.activity.insert(id, listener);
        Ok(id)
    }

    /// Remove the change listener or a heartbeat listener by id. False when the id is not held. The engine's
    /// reference drops after the lock is released; removing the change listener re-arms the wake, so the next one
    /// is woken even if a wake was still out to this one.
    pub fn unsubscribe(&self, id: u64) -> Result<bool, ClientCoreError> {
        let (change, activity) = {
            let mut listeners = plain(&self.listeners);
            if listeners
                .change
                .as_ref()
                .is_some_and(|(held, _)| *held == id)
            {
                (listeners.change.take(), None)
            } else {
                (None, listeners.activity.remove(&id))
            }
        };
        let was_change = change.is_some();
        let found = was_change || activity.is_some();
        drop((change, activity));
        if was_change {
            self.rearm()?;
        }
        Ok(found)
    }

    /// Count socket frames the native side consumed without passing them to the engine (other frame types), so the
    /// heartbeat covers them too.
    pub fn record_transport_activity(
        &self,
        frames: u64,
        bytes: u64,
    ) -> Result<(), ClientCoreError> {
        self.record_activity(frames, bytes)
    }

    /// Activity counted since the last heartbeat and not signalled yet (poll it on a timer to flush the tail of a
    /// burst). Calls no listener.
    pub fn take_transport_activity(&self) -> Result<Option<TransportActivity>, ClientCoreError> {
        let now_ms = self.clock.now_ms();
        Ok(plain(&self.activity).take(now_ms))
    }

    /// Counters for diagnostics.
    pub fn stats(&self) -> Result<EngineStats, ClientCoreError> {
        let (revision, pending_changes, scopes) = self.read(|core| {
            (
                core.revision(),
                core.pending_changes(),
                core.scopes().len() as u64,
            )
        })?;
        let listeners = plain(&self.listeners);
        Ok(EngineStats {
            revision,
            pending_changes,
            scopes,
            change_listener: listeners.change.is_some(),
            activity_listeners: listeners.activity.len() as u64,
            listener_failures: self.listener_failures.load(Ordering::Relaxed),
        })
    }
}
