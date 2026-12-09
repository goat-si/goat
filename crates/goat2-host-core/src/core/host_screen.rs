//! Screen cells, browser tabs, devices, the agent cursor and the computer-use emergency stop, held
//! once as `Inner.screen` (PART_HOT W4 A3).

use super::*;

/// Screen, browser, device, cursor and computer-use state, held once as `Inner.screen` (PART_HOT W4
/// A3). The fields and their two locks (`computer_use_control_lock`, `computer_use_stop_clock`) are
/// private to this module: only the emergency stop and resume below and the app engine's control
/// state observer take them. The rest of the crate goes through the accessors.
pub(crate) struct ScreenState {
    /// The screen-cell supervisor (`goat_screen_run`, `screen.*`).
    screen: Arc<crate::screen::supervisor::Supervisor>,
    /// Host-authoritative cell replay journals for Universal Code Mode (`goat_run`).
    cell_journals: Arc<crate::screen::journal::CellJournalStore>,
    /// Persistent per-origin browser site notes (`site_notes.sqlite`) for `tab.note`.
    site_notes: Arc<crate::screen::site_notes::SiteNotesStore>,
    /// Ephemeral redacted code-cell script blobs (never persisted to `goat.jsonl`).
    ephemeral_scripts: Arc<crate::screen::journal::EphemeralScriptStore>,
    /// Machine-level fail-closed OS sandbox probe state (`goat2-screen-cell`).
    sandbox_probe: Arc<crate::screen::win_sandbox::SandboxProbeState>,
    /// The desktop tab relay (P3-S slice 2a): its credential goes only to host.json.
    screen_relay: Arc<crate::screen::relay::TabRelay>,
    /// Unified tab port: desktop relay when attached, headless `@goat2/browser-helper` fallback otherwise.
    tab_port: Arc<crate::screen::browser_helper::FallbackTabPort>,
    /// The port screen cells use: routes each tab to Aside, Ego or GOAT browser (`tab_port`).
    engine_router: Arc<crate::screen::engines::RoutingTabPort>,
    /// Live GOAT browser preview frames hub (`subscribe_preview_frames` with `surface: "browser"`).
    browser_preview_frames: Arc<crate::screen::live_frames::BrowserLiveFramesHub>,
    /// Simulator/emulator device service and serve-sim proxy hub.
    devices: Arc<crate::device::DeviceService>,
    /// The agent cursor (lane P3-K): phases owned by the host, coalesced to the `agent_cursor`
    /// frame of each thread's subscribers.
    cursor: Arc<crate::cursor::CursorHub>,
    cursor_phases: crate::cursor::ScreenCursorPhases,
    /// Live host-wide computer-use emergency stop control state broadcast to UI connections.
    computer_use_state: tokio::sync::watch::Sender<goat2_contracts::ComputerUseControlState>,
    /// Serializes async emergency-stop and resume transitions across app/phone/device/browser layers.
    computer_use_control_lock: tokio::sync::Mutex<()>,
    /// Monotonic transition clock guarding `computer_use_state` publishes.
    computer_use_stop_clock: Arc<Mutex<EmergencyStopClock>>,
    /// Authenticated `(sender_thread_id, sender_run_id)` provenance for MCP-dispatched inputs
    /// (`thread.launch`, `task.create`/`thread.start`, `thread.send`, `continueFrom`), bound
    /// before `write_accepted` so CUA FullAccess auto-admission recursively validates the sender's
    /// exact run. Bounded fail-closed (evicts on overflow -> caller fails closed to prompt).
    dispatched_input_runs: Mutex<DispatchedInputRuns>,
}

const MAX_DISPATCHED_INPUT_RUNS: usize = 4096;

#[derive(Default)]
struct DispatchedInputRuns {
    pending_by_key: HashMap<(ThreadId, String), (ThreadId, RunId)>,
    by_input_id: HashMap<(ThreadId, goat2_contracts::InputId), (ThreadId, RunId)>,
}

/// Monotonic transition clock guarding `computer_use_state` publishes so a concurrent or stale
/// resume/stop snapshot can never erase a newer emergency stop (including physical Esc).
#[derive(Default)]
struct EmergencyStopClock {
    stop_epoch: u64,
    active_stops: usize,
    resume_in_progress: bool,
    latest_stop_state: Option<goat2_contracts::ComputerUseControlState>,
}

impl ScreenState {
    #[expect(
        clippy::too_many_arguments,
        reason = "takes the twelve locals Host::open builds for the screen fields, as Inner did"
    )]
    pub(super) fn new(
        screen: Arc<crate::screen::supervisor::Supervisor>,
        cell_journals: Arc<crate::screen::journal::CellJournalStore>,
        site_notes: Arc<crate::screen::site_notes::SiteNotesStore>,
        sandbox_probe: Arc<crate::screen::win_sandbox::SandboxProbeState>,
        screen_relay: Arc<crate::screen::relay::TabRelay>,
        tab_port: Arc<crate::screen::browser_helper::FallbackTabPort>,
        engine_router: Arc<crate::screen::engines::RoutingTabPort>,
        browser_preview_frames: Arc<crate::screen::live_frames::BrowserLiveFramesHub>,
        devices: Arc<crate::device::DeviceService>,
        cursor: Arc<crate::cursor::CursorHub>,
        cursor_phases: crate::cursor::ScreenCursorPhases,
        computer_use_state: tokio::sync::watch::Sender<goat2_contracts::ComputerUseControlState>,
    ) -> Self {
        Self {
            screen,
            cell_journals,
            site_notes,
            ephemeral_scripts: Arc::new(crate::screen::journal::EphemeralScriptStore::new()),
            sandbox_probe,
            screen_relay,
            tab_port,
            engine_router,
            browser_preview_frames,
            devices,
            cursor,
            cursor_phases,
            computer_use_state,
            computer_use_control_lock: tokio::sync::Mutex::new(()),
            computer_use_stop_clock: Arc::new(Mutex::new(EmergencyStopClock::default())),
            dispatched_input_runs: Mutex::new(DispatchedInputRuns::default()),
        }
    }

    /// The screen-cell supervisor.
    pub(crate) fn supervisor(&self) -> &Arc<crate::screen::supervisor::Supervisor> {
        &self.screen
    }

    /// Cell replay journals for Universal Code Mode.
    pub(crate) fn cell_journals(&self) -> &Arc<crate::screen::journal::CellJournalStore> {
        &self.cell_journals
    }

    /// Per-origin browser site notes.
    pub(super) fn site_notes(&self) -> &Arc<crate::screen::site_notes::SiteNotesStore> {
        &self.site_notes
    }

    /// Ephemeral redacted code-cell script blobs.
    pub(super) fn ephemeral_scripts(&self) -> &Arc<crate::screen::journal::EphemeralScriptStore> {
        &self.ephemeral_scripts
    }

    /// Machine-level OS sandbox probe state.
    pub(super) fn sandbox_probe(&self) -> &Arc<crate::screen::win_sandbox::SandboxProbeState> {
        &self.sandbox_probe
    }

    /// The desktop tab relay.
    pub(crate) fn screen_relay(&self) -> &Arc<crate::screen::relay::TabRelay> {
        &self.screen_relay
    }

    /// The unified tab port.
    pub(crate) fn tab_port(&self) -> &Arc<crate::screen::browser_helper::FallbackTabPort> {
        &self.tab_port
    }

    /// The engine router screen cells use.
    pub(crate) fn engine_router(&self) -> &Arc<crate::screen::engines::RoutingTabPort> {
        &self.engine_router
    }

    /// Live GOAT browser preview frames hub.
    pub(super) fn browser_preview_frames(
        &self,
    ) -> &Arc<crate::screen::live_frames::BrowserLiveFramesHub> {
        &self.browser_preview_frames
    }

    /// Simulator/emulator device service.
    pub(crate) fn devices(&self) -> &Arc<crate::device::DeviceService> {
        &self.devices
    }

    /// The agent cursor hub.
    pub(super) fn cursor(&self) -> &Arc<crate::cursor::CursorHub> {
        &self.cursor
    }

    /// The host-owned cursor phases.
    pub(super) fn cursor_phases(&self) -> &crate::cursor::ScreenCursorPhases {
        &self.cursor_phases
    }

    /// Live host-wide computer-use emergency stop state.
    pub(crate) fn computer_use_state(
        &self,
    ) -> &tokio::sync::watch::Sender<goat2_contracts::ComputerUseControlState> {
        &self.computer_use_state
    }

    /// Record the authenticated `(sender_thread, sender_run)` for a local MCP-dispatched input
    /// right before `deliver()` / `Msg::Input`, keyed by `(target_thread, client_request_id)`.
    pub(crate) fn record_pending_dispatched_input(
        &self,
        target_thread: &ThreadId,
        client_request_id: &str,
        sender_thread: &ThreadId,
        sender_run: &RunId,
    ) {
        if client_request_id.is_empty() {
            return;
        }
        let mut guard = self
            .dispatched_input_runs
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.pending_by_key.len() >= MAX_DISPATCHED_INPUT_RUNS {
            guard.pending_by_key.clear();
        }
        guard.pending_by_key.insert(
            (target_thread.clone(), client_request_id.to_owned()),
            (sender_thread.clone(), sender_run.clone()),
        );
    }

    /// Bind a previously recorded pending MCP-dispatched input to its minted `input_id` right
    /// before durable acceptance in `Actor::accept_with_ceiling`, verifying the sender thread id
    /// matches.
    pub(crate) fn bind_dispatched_input(
        &self,
        target_thread: &ThreadId,
        client_request_id: &str,
        input_id: &goat2_contracts::InputId,
        sender_thread: &ThreadId,
    ) {
        let mut guard = self
            .dispatched_input_runs
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let key = (target_thread.clone(), client_request_id.to_owned());
        if let Some((recorded_sender, sender_run)) = guard.pending_by_key.remove(&key)
            && &recorded_sender == sender_thread
        {
            if guard.by_input_id.len() >= MAX_DISPATCHED_INPUT_RUNS {
                guard.by_input_id.clear();
            }
            guard.by_input_id.insert(
                (target_thread.clone(), input_id.clone()),
                (recorded_sender, sender_run),
            );
        }
    }

    /// Look up the authenticated `(sender_thread, sender_run)` bound to `(target_thread, input_id)`.
    pub(crate) fn lookup_dispatched_input(
        &self,
        target_thread: &ThreadId,
        input_id: &goat2_contracts::InputId,
    ) -> Option<(ThreadId, RunId)> {
        let guard = self
            .dispatched_input_runs
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard
            .by_input_id
            .get(&(target_thread.clone(), input_id.clone()))
            .cloned()
    }
}

/// Mirrors the app engine's control state into `computer_use_state` under the stop clock, and
/// cancels screen cells on an engine-side emergency stop (physical Esc). Called once from
/// [Host::open] after `Inner` is built.
pub(super) fn attach_app_engine_observer(host: &Host) {
    if let Some(engine) = &host.inner.opts.app_engine {
        let tx = host.inner.screen.computer_use_state().clone();
        let clock = host.inner.screen.computer_use_stop_clock.clone();
        let screen = Arc::downgrade(host.inner.screen.supervisor());
        let engine_weak = Arc::downgrade(engine);
        engine.set_control_state_observer(Arc::new(move |state| {
            let emergency_stopped = state.emergency_stopped;
            {
                let mut guard = clock
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if emergency_stopped {
                    guard.stop_epoch = guard.stop_epoch.wrapping_add(1);
                    guard.latest_stop_state = Some(state.clone());
                    let _ = tx.send_replace(state);
                } else if guard.active_stops == 0
                    && !guard.resume_in_progress
                    && engine_weak
                        .upgrade()
                        .is_none_or(|e| !e.control_state().emergency_stopped)
                {
                    let _ = tx.send_replace(state);
                }
            }
            if emergency_stopped && let Some(screen) = screen.upgrade() {
                let _ = screen.cancel_screen_cells();
            }
        }));
    }
}

struct ActiveStopGuard {
    clock: Arc<std::sync::Mutex<EmergencyStopClock>>,
}

impl Drop for ActiveStopGuard {
    fn drop(&mut self) {
        let mut guard = self
            .clock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.active_stops = guard.active_stops.saturating_sub(1);
    }
}

struct ActiveResumeGuard {
    clock: Arc<std::sync::Mutex<EmergencyStopClock>>,
}

impl Drop for ActiveResumeGuard {
    fn drop(&mut self) {
        let mut guard = self
            .clock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.resume_in_progress = false;
    }
}

impl Host {
    /// Immediately halts all active computer-use sessions and leases on this host (e.g., on
    /// physical Esc or Stop all) and requires explicit human resume before automation continues.
    pub async fn emergency_stop_computer_use(&self, reason: &str) -> Vec<ThreadId> {
        let normalized = if reason.trim().is_empty() {
            crate::cua::leases::EMERGENCY_STOP_ESC_REASON.to_owned()
        } else {
            reason.trim().to_owned()
        };
        let stopped_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        let immediate_state = goat2_contracts::ComputerUseControlState {
            emergency_stopped: true,
            reason: Some(normalized.clone()),
            stopped_at: Some(stopped_at),
        };
        // Increment the stop epoch and publish `emergency_stopped == true` synchronously before
        // cancelling in-flight cells or awaiting the control lock so neither concurrent admissions
        // nor an in-flight resume can ever overwrite this stop.
        let stop_epoch = {
            let mut clock = self
                .inner
                .screen
                .computer_use_stop_clock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            clock.stop_epoch = clock.stop_epoch.wrapping_add(1);
            clock.active_stops = clock.active_stops.saturating_add(1);
            clock.latest_stop_state = Some(immediate_state.clone());
            let _ = self
                .inner
                .screen
                .computer_use_state()
                .send_replace(immediate_state.clone());
            clock.stop_epoch
        };
        let _active_stop = ActiveStopGuard {
            clock: self.inner.screen.computer_use_stop_clock.clone(),
        };
        let mut halted_screen_threads = self.inner.screen.supervisor().cancel_screen_cells();

        let _control_guard = self.inner.screen.computer_use_control_lock.lock().await;
        // Re-cancel any screen cells that may have been racing before the control lock settled.
        halted_screen_threads.extend(self.inner.screen.supervisor().cancel_screen_cells());

        let (mut halted, mut state) = match self.inner.opts.app_engine.as_ref() {
            Some(engine) => {
                let halted = engine.emergency_stop_all(&normalized).await;
                (halted, engine.control_state())
            }
            None => (Vec::new(), immediate_state.clone()),
        };
        if !state.emergency_stopped {
            state = immediate_state;
        }
        let halted_phone_threads = self
            .inner
            .screen
            .devices()
            .emergency_stop_physical_sessions()
            .await;
        for tid in halted_phone_threads {
            let tid = ThreadId::new(tid);
            if !halted.contains(&tid) {
                halted.push(tid);
            }
        }
        if let Some(phone_engine) = self.inner.opts.phone_engine.as_ref() {
            let _ = phone_engine.emergency_stop_all().await;
            self.inner.screen.devices().notify_state_changed();
        }
        for tid in halted_screen_threads {
            if tid.starts_with("repl-session:") {
                continue;
            }
            let tid = ThreadId::new(tid);
            if !halted.contains(&tid) {
                halted.push(tid);
            }
        }
        {
            let mut clock = self
                .inner
                .screen
                .computer_use_stop_clock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if clock.stop_epoch == stop_epoch && state.emergency_stopped {
                clock.latest_stop_state = Some(state.clone());
                let _ = self.inner.screen.computer_use_state().send_replace(state);
            }
        }
        halted
    }

    /// Explicitly resumes computer use on this host after an emergency stop.
    pub async fn resume_computer_use_emergency_stop(&self) -> bool {
        let _control_guard = self.inner.screen.computer_use_control_lock.lock().await;
        let (was_stopped, epoch_before) = {
            let mut clock = self
                .inner
                .screen
                .computer_use_stop_clock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if clock.active_stops > 0 {
                return false;
            }
            clock.resume_in_progress = true;
            (
                self.inner
                    .screen
                    .computer_use_state()
                    .borrow()
                    .emergency_stopped,
                clock.stop_epoch,
            )
        };
        let _active_resume = ActiveResumeGuard {
            clock: self.inner.screen.computer_use_stop_clock.clone(),
        };
        let (resumed, state) = match self.inner.opts.app_engine.as_ref() {
            Some(engine) => {
                let resumed = engine.resume_emergency_stop().await;
                (resumed, engine.control_state())
            }
            None => (
                was_stopped,
                goat2_contracts::ComputerUseControlState::default(),
            ),
        };
        let mut phone_was_stopped = false;
        if let Some(phone_engine) = self.inner.opts.phone_engine.as_ref() {
            phone_was_stopped = phone_engine.is_emergency_stopped();
            let _ = phone_engine.resume_all().await;
        }
        self.inner.screen.devices().resume_all_devices().await;
        let superseded = {
            let mut clock = self
                .inner
                .screen
                .computer_use_stop_clock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let engine_state = self
                .inner
                .opts
                .app_engine
                .as_ref()
                .map(|engine| engine.control_state());
            let engine_stopped = engine_state
                .as_ref()
                .is_some_and(|current| current.emergency_stopped);
            let newer_stop =
                clock.stop_epoch != epoch_before || clock.active_stops > 0 || engine_stopped;
            clock.resume_in_progress = false;
            if !newer_stop {
                let _ = self.inner.screen.computer_use_state().send_replace(state);
            } else {
                let restored = engine_state
                    .filter(|current| current.emergency_stopped)
                    .or_else(|| {
                        clock
                            .latest_stop_state
                            .clone()
                            .filter(|saved| saved.emergency_stopped)
                    })
                    .unwrap_or_else(|| {
                        let stopped_at = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map_or(0, |d| d.as_millis() as u64);
                        goat2_contracts::ComputerUseControlState {
                            emergency_stopped: true,
                            reason: Some(crate::cua::leases::EMERGENCY_STOP_ESC_REASON.to_owned()),
                            stopped_at: Some(stopped_at),
                        }
                    });
                clock.latest_stop_state = Some(restored.clone());
                let _ = self
                    .inner
                    .screen
                    .computer_use_state()
                    .send_replace(restored);
            }
            newer_stop
        };
        if superseded {
            // A newer emergency stop arrived while this resume was awaiting phone/device layers;
            // re-enforce the stop across all layers and never publish the stale resumed snapshot.
            let _ = self.inner.screen.supervisor().cancel_screen_cells();
            let _ = self
                .inner
                .screen
                .devices()
                .emergency_stop_physical_sessions()
                .await;
            if let Some(phone_engine) = self.inner.opts.phone_engine.as_ref() {
                let _ = phone_engine.emergency_stop_all().await;
                self.inner.screen.devices().notify_state_changed();
            }
            return false;
        }
        was_stopped || resumed || phone_was_stopped
    }
}
