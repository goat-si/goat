//! The inherent [`Supervisor`] methods: builders, admission, cancellation and running cells.
use super::*;
use goat2_host_kit::locked::Locked as _;

const SUPERVISOR_SHUTDOWN_WAIT: Duration = Duration::from_millis(1500);

impl Supervisor {
    pub fn new(path: PathBuf) -> Self {
        Self::with_idle(path, IDLE)
    }
    /// The `goat2-screen-cell` helper this supervisor spawns.
    pub fn helper_path(&self) -> &std::path::Path {
        &self.path
    }
    pub fn with_app_engine(
        path: PathBuf,
        app_engine: Option<Arc<dyn super::super::app_port::AppEngine>>,
    ) -> Self {
        let mut supervisor = Self::new(path);
        supervisor.app_engine = app_engine;
        supervisor
    }
    /// This machine's own desktop engine (never the routed one): the owner side of a remote app
    /// call runs here so a command from another machine is never routed again.
    pub fn app_engine(&self) -> Option<&Arc<dyn super::super::app_port::AppEngine>> {
        self.app_engine.as_ref()
    }
    /// Lets screen cells reach other machines' desktops with `screen.app({ host })` through
    /// `transport`. The first transport wins; without a local engine there is nothing to route.
    pub fn set_remote_app_transport(
        &self,
        transport: Arc<dyn super::super::remote_app::RemoteAppTransport>,
    ) {
        if let Some(local) = &self.app_engine {
            let _ = self.routed_app_engine.get_or_init(|| {
                Arc::new(super::super::remote_app::RoutingAppEngine::new(
                    local.clone(),
                    transport,
                ))
            });
        }
    }
    /// The engine screen cells call: the routed one when a transport is attached, else the local one.
    pub fn cell_app_engine(&self) -> Option<Arc<dyn super::super::app_port::AppEngine>> {
        self.routed_app_engine
            .get()
            .cloned()
            .or_else(|| self.app_engine.clone())
    }
    /// The Tier-1 phone automation engine behind `screen.phone()`.
    pub fn with_phone_engine(
        mut self,
        phone_engine: Option<Arc<dyn super::super::phone_port::PhoneEngine>>,
    ) -> Self {
        self.phone_engine = phone_engine;
        self
    }
    /// Returns the Tier-1 phone automation engine attached to this supervisor, when configured.
    pub fn phone_engine(&self) -> Option<&Arc<dyn super::super::phone_port::PhoneEngine>> {
        self.phone_engine.as_ref()
    }
    /// Emergency-stops all devices managed by the configured phone engine, when attached.
    pub async fn emergency_stop_phone(&self) -> Option<Value> {
        match self.phone_engine.as_ref() {
            Some(engine) => Some(engine.emergency_stop_all().await),
            None => None,
        }
    }
    /// Resumes all devices managed by the configured phone engine after an emergency stop.
    pub async fn resume_phone(&self) -> Option<Value> {
        match self.phone_engine.as_ref() {
            Some(engine) => Some(engine.resume_all().await),
            None => None,
        }
    }
    /// Resumes a single device managed by the configured phone engine.
    pub async fn resume_phone_device(&self, device_id: &str) {
        if let Some(engine) = self.phone_engine.as_ref() {
            engine.resume_device(device_id).await;
        }
    }
    /// The desktop tab relay screen cells reach tabs through.
    pub fn with_tab_port(
        mut self,
        tab_port: Option<Arc<dyn super::super::relay::TabPort>>,
    ) -> Self {
        self.tab_port = tab_port;
        self
    }
    /// Returns the Chrome MV3 Native Messaging broker handle attached to the active tab port.
    pub fn chrome_bridge_broker(
        &self,
    ) -> Option<crate::chrome_bridge::broker::ChromeBridgeBrokerHandle> {
        self.tab_port
            .as_ref()
            .and_then(|port| port.chrome_bridge_broker())
    }
    /// Registers an explicit human-approved origin-scoped browser state handoff consent.
    #[allow(clippy::too_many_arguments)] // -- mirrors StateHandoffConsent fields directly
    pub fn register_state_handoff_consent(
        &self,
        thread: &goat2_contracts::ThreadId,
        op: crate::direct_cdp::state_handoff::StateHandoffOp,
        origins: &[String],
        include_cookies: bool,
        include_storage: bool,
        ttl_ms: u64,
        consent_id: Option<&str>,
    ) -> Result<
        crate::direct_cdp::state_handoff::StateHandoffConsent,
        crate::screen::state_handoff::BrowserStateHandoffError,
    > {
        let Some(port) = self.tab_port.as_ref() else {
            return Err(
                crate::screen::state_handoff::BrowserStateHandoffError::Unavailable(
                    "Browser tab port is not configured on this host.".into(),
                ),
            );
        };
        port.register_state_handoff_consent(
            thread,
            op,
            origins,
            include_cookies,
            include_storage,
            ttl_ms,
            consent_id,
        )
    }
    /// Revokes a registered browser state handoff consent immediately.
    pub fn revoke_state_handoff_consent(&self, consent_id: &str) -> bool {
        self.tab_port
            .as_ref()
            .is_some_and(|port| port.revoke_state_handoff_consent(consent_id))
    }
    /// Consent-gated AEAD state export returning only an opaque handle & non-secret counts.
    pub async fn export_browser_state_handle(
        &self,
        thread: &goat2_contracts::ThreadId,
        tab_id: &str,
        consent_id: &str,
        deadline: tokio::time::Instant,
    ) -> Result<
        crate::screen::state_handoff::OpaqueStateExportReceipt,
        crate::screen::state_handoff::BrowserStateHandoffError,
    > {
        let Some(port) = self.tab_port.as_ref() else {
            return Err(
                crate::screen::state_handoff::BrowserStateHandoffError::Unavailable(
                    "Browser tab port is not configured on this host.".into(),
                ),
            );
        };
        port.export_browser_state_handle(thread, tab_id, consent_id, deadline)
            .await
    }
    /// Consent-gated AEAD state import from an opaque handle or sealed envelope.
    pub async fn import_browser_state_handle(
        &self,
        thread: &goat2_contracts::ThreadId,
        tab_id: &str,
        consent_id: &str,
        source: crate::screen::state_handoff::BrowserStateImportSource,
        navigate_url: Option<&str>,
        deadline: tokio::time::Instant,
    ) -> Result<
        crate::direct_cdp::state_handoff::StateHandoffReceipt,
        crate::screen::state_handoff::BrowserStateHandoffError,
    > {
        let Some(port) = self.tab_port.as_ref() else {
            return Err(
                crate::screen::state_handoff::BrowserStateHandoffError::Unavailable(
                    "Browser tab port is not configured on this host.".into(),
                ),
            );
        };
        port.import_browser_state_handle(thread, tab_id, consent_id, source, navigate_url, deadline)
            .await
    }
    /// The host-owned agent cursor phase tracker for live cursor snapshot emissions.
    pub fn with_cursor_phases(
        mut self,
        cursor_phases: Option<crate::cursor::ScreenCursorPhases>,
    ) -> Self {
        self.cursor_phases = cursor_phases;
        self
    }
    /// The host-owned per-origin site notes store delivered once per `(thread, origin)` to `tab.note`.
    pub fn with_site_notes(
        mut self,
        site_notes: Option<Arc<super::super::site_notes::SiteNotesStore>>,
    ) -> Self {
        self.site_notes = site_notes;
        self
    }
    /// The live agent browser policy every tab call checks first (Part 6A-4). Without it the
    /// supervisor keeps its deny-all default and agents cannot use tabs.
    pub fn with_browser_policy(
        mut self,
        policy: Arc<dyn super::super::browser_policy::BrowserPolicySource>,
    ) -> Self {
        self.browser_policy = policy;
        self
    }
    /// Live host-wide computer-use emergency stop signal observed on cell admission and tab calls.
    pub fn with_emergency_stop(
        mut self,
        rx: Option<watch::Receiver<goat2_contracts::ComputerUseControlState>>,
    ) -> Self {
        self.emergency_stop = rx;
        self
    }
    /// Whether a host-wide computer-use emergency stop is currently active.
    pub fn is_emergency_stopped(&self) -> bool {
        self.emergency_stop
            .as_ref()
            .is_some_and(|rx| rx.borrow().emergency_stopped)
    }
    /// The host-owned secret request service for tab credential fills (`tab.fillSecret`, etc.).
    pub fn with_secret_requests(
        self,
        secret_requests: Option<Arc<crate::secrets::SecretRequests>>,
    ) -> Self {
        *self.secret_requests.locked() = secret_requests;
        self
    }
    /// Attaches the host-owned secret request service after construction (once initialized).
    pub fn set_secret_requests(&self, secret_requests: Arc<crate::secrets::SecretRequests>) {
        *self.secret_requests.locked() = Some(secret_requests);
    }
    /// Installs the host's per-thread vault authorization check.
    pub fn set_vault_policy(&self, policy: VaultPolicy) {
        *self.vault_policy.locked() = Some(policy);
    }
    /// Installs the host's per-call check of which screen surfaces are turned off.
    pub fn set_surface_policy(&self, policy: SurfacePolicy) {
        *self.surface_policy.locked() = Some(policy);
    }
    /// Returns the cursor phase tracker used by screen cells in this supervisor, when attached.
    pub fn cursor_phases(&self) -> Option<&crate::cursor::ScreenCursorPhases> {
        self.cursor_phases.as_ref()
    }
    /// Returns the per-origin site notes store attached to this supervisor, when configured.
    pub fn site_notes(&self) -> Option<&Arc<super::super::site_notes::SiteNotesStore>> {
        self.site_notes.as_ref()
    }
    pub fn with_idle(path: PathBuf, idle: Duration) -> Self {
        Self {
            app_engine: None,
            routed_app_engine: std::sync::OnceLock::new(),
            phone_engine: None,
            tab_port: None,
            cursor_phases: None,
            site_notes: None,
            emergency_stop: None,
            stop_generation: watch::channel(0u64).0,
            browser_policy: Arc::new(super::super::browser_policy::DenyAllBrowserPolicy),
            secret_requests: Mutex::new(None),
            vault_policy: Mutex::new(None),
            surface_policy: Mutex::new(None),
            threads: Arc::new(Mutex::new(HashMap::new())),
            shutting_down: AtomicBool::new(false),
            slots: Arc::new(Semaphore::new(CAPACITY)),
            live_slots: Arc::new(Semaphore::new(CAPACITY)),
            concurrency_gate: goat2_host_kit::exec_concurrency::ExecutionConcurrencyGate::new(),
            lanes: Some(Default::default()),
            screen_wait: super::super::lanes::SCREEN_WAIT,
            idle_ready: Arc::new(Notify::new()),
            path,
            idle,
        }
    }

    /// Whether a cell keeps a surface (desktop, browser tab, phone) to itself from its first input there.
    pub fn with_single_screen_exclusion(mut self, enabled: bool) -> Self {
        self.lanes = enabled.then(Default::default);
        self
    }

    #[cfg(test)]
    pub(super) fn with_screen_wait(mut self, wait: Duration) -> Self {
        self.screen_wait = wait;
        self
    }

    /// Shared execution concurrency gate backing non-screen parallelism and single-screen exclusion.
    pub fn concurrency_gate(&self) -> &goat2_host_kit::exec_concurrency::ExecutionConcurrencyGate {
        &self.concurrency_gate
    }

    /// Whether [`Supervisor::shutdown`] has started.
    pub fn is_shutting_down(&self) -> bool {
        self.shutting_down.load(Ordering::SeqCst)
    }

    /// Stops all active, pending and idle screen-cell children and rejects new admissions.
    pub async fn shutdown(&self) {
        self.stop_generation
            .send_modify(|generation| *generation = generation.wrapping_add(1));
        let entries: Vec<(String, Arc<Thread>)> = {
            let mut threads = self.threads.locked();
            self.shutting_down.store(true, Ordering::SeqCst);
            threads.drain().collect()
        };
        let mut sessions = Vec::new();
        for (thread_id, thread) in &entries {
            let mut state = thread.state.locked();
            thread.cancel.send_modify(|n| *n = n.wrapping_add(1));
            if let Some(timer) = state.timer.take() {
                timer.abort();
            }
            if let Some(child) = state.child.take() {
                state.lost = true;
                sessions.push(child);
            }
            drop(state);
            let cursor_targets: Vec<_> = {
                let mut bindings = thread
                    .bindings
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                std::mem::take(&mut bindings.cursor_targets)
            };
            if let Some(phases) = &self.cursor_phases {
                for target in &cursor_targets {
                    phases.ended(target, crate::cursor::CursorHideReason::Ended);
                }
            }
            if let Some(engine) = &self.app_engine {
                engine.clear_thread_cursors(thread_id);
            }
        }
        self.idle_ready.notify_waiters();
        futures_util::future::join_all(sessions.iter_mut().map(Session::kill)).await;
        drop(sessions);
        // Wait bounded for any in-flight `run_with_secret_policy` or `Startup` task to kill and
        // reap its child and release its `live_slots` permit.
        let _ = tokio::time::timeout(
            SUPERVISOR_SHUTDOWN_WAIT,
            self.live_slots.acquire_many(CAPACITY as u32),
        )
        .await;
        // Final drain pass for any straggler stored concurrently before shutdown completed.
        let mut stragglers = Vec::new();
        for (_, thread) in entries {
            let mut state = thread.state.locked();
            if let Some(timer) = state.timer.take() {
                timer.abort();
            }
            if let Some(child) = state.child.take() {
                state.lost = true;
                stragglers.push(child);
            }
        }
        futures_util::future::join_all(stragglers.iter_mut().map(Session::kill)).await;
    }

    pub fn admit(&self, thread_id: &str) -> Result<Ticket, SupervisorError> {
        let mut threads = self.threads.locked();
        if self.is_shutting_down() {
            return Err(SupervisorError::Stopped);
        }
        prune_dead_threads(&mut threads, Some(thread_id));
        let thread = threads.entry(thread_id.to_owned()).or_default().clone();
        let mut state = thread.state.locked();
        if state.busy {
            return Err(SupervisorError::PendingLimit);
        }
        state.busy = true;
        let cancel = thread.cancel.subscribe();
        // Poll once while serializing admissions: Tokio's semaphore queues on first poll.
        let mut acquire = Box::pin(self.slots.clone().acquire_owned());
        let mut cx = Context::from_waker(futures_util::task::noop_waker_ref());
        let slot = match acquire.as_mut().poll(&mut cx) {
            Poll::Ready(Ok(permit)) => Slot::Ready(Some(permit)),
            Poll::Ready(Err(_)) => unreachable!("supervisor semaphore remains open"),
            Poll::Pending => Slot::Waiting(acquire),
        };
        state.reserved = matches!(&slot, Slot::Ready(_));
        drop(state);
        drop(threads);
        Ok(Ticket {
            thread_id: thread_id.to_owned(),
            landed: Arc::default(),
            images: Arc::default(),
            actions: Arc::default(),
            thread,
            threads: Arc::downgrade(&self.threads),
            cancel,
            owns_child: false,
            finished: false,
            slot,
            idle_ready: self.idle_ready.clone(),
        })
    }

    pub fn cancel(&self, thread_id: &str) {
        if let Some(thread) = self.threads.locked().get(thread_id) {
            let _state = thread.state.locked();
            thread.cancel.send_modify(|n| *n = n.wrapping_add(1));
            if let Some(phases) = &self.cursor_phases {
                let targets: Vec<_> = {
                    let mut bindings = thread
                        .bindings
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    std::mem::take(&mut bindings.cursor_targets)
                };
                for target in &targets {
                    phases.ended(target, crate::cursor::CursorHideReason::Ended);
                }
            }
        }
        if let Some(engine) = &self.app_engine {
            engine.clear_thread_cursors(thread_id);
        }
    }

    /// Cancels every active or pending screen-mode cell across all threads and hides tracked
    /// browser/desktop cursor targets. `CellMode::Code` cells remain alive for non-screen tool
    /// calls while any in-flight or subsequent tab call inside them is aborted immediately via the
    /// live emergency-stop watch channel in `ScreenChild`.
    pub fn cancel_screen_cells(&self) -> Vec<String> {
        self.stop_generation
            .send_modify(|generation| *generation = generation.wrapping_add(1));
        let entries: Vec<(String, Arc<Thread>)> = self
            .threads
            .locked()
            .iter()
            .map(|(id, thread)| (id.clone(), thread.clone()))
            .collect();
        let mut cancelled = Vec::new();
        for (thread_id, thread) in entries {
            let cancel_cell = {
                let state = thread.state.locked();
                let is_screen_cell = state.active_mode
                    == Some(super::super::goat_port::CellMode::Screen)
                    || (state.busy
                        && state.active_mode != Some(super::super::goat_port::CellMode::Code));
                if is_screen_cell {
                    thread.cancel.send_modify(|n| *n = n.wrapping_add(1));
                }
                is_screen_cell
            };
            let cursor_targets: Vec<_> = {
                let mut bindings = thread
                    .bindings
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                std::mem::take(&mut bindings.cursor_targets)
            };
            let had_cursors = !cursor_targets.is_empty();
            if let Some(phases) = &self.cursor_phases {
                for target in &cursor_targets {
                    phases.ended(target, crate::cursor::CursorHideReason::Ended);
                }
            }
            if cancel_cell || had_cursors {
                if let Some(engine) = &self.app_engine {
                    engine.clear_thread_cursors(&thread_id);
                }
                cancelled.push(thread_id);
            }
        }
        cancelled
    }

    /// Updates agent-requested native cursor visibility (`screen.cursor.setEnabled`) on the
    /// configured app engine within the host's `showAgentCursor` setting.
    pub async fn set_agent_cursor_enabled(&self, enabled: bool) -> bool {
        match self.app_engine.as_ref() {
            Some(engine) => engine.set_agent_cursor_enabled(enabled).await,
            None => false,
        }
    }

    /// Cleans up any residual native desktop overlay belonging to a finished run, and the
    /// fingerprints of the window and phone screenshots it took.
    pub fn finish_cursor_run(&self, run_id: &str) {
        if let Some(engine) = &self.app_engine {
            engine.finish_cursor_run(run_id);
        }
        if let Some(engine) = &self.phone_engine {
            engine.finish_run(run_id);
        }
    }

    /// Take the least recently used idle child, retaining its live permit until it is reaped.
    pub(super) fn evict_idle(&self) -> Option<Session> {
        let mut threads = self.threads.locked();
        // Inspect each thread sequentially (at most one `thread.state` lock held at a time) so we
        // never hold O(N) mutexes simultaneously. If the selected victim's child is taken or
        // reserved by its own cell between scan and removal, retry to pick the next evictable one.
        let evicted = loop {
            let mut oldest: Option<(Instant, String)> = None;
            for (id, thread) in threads.iter() {
                let state = thread.state.locked();
                if state.reserved {
                    continue;
                }
                if state.child.is_some()
                    && let Some(at) = state.last_used
                    && oldest.as_ref().is_none_or(|(best_at, _)| at < *best_at)
                {
                    oldest = Some((at, id.clone()));
                }
            }
            let Some((_, victim_id)) = oldest else {
                break None;
            };
            let Some(victim) = threads.get(&victim_id) else {
                continue;
            };
            let mut state = victim.state.locked();
            if state.reserved {
                continue;
            }
            let Some(child) = state.child.take() else {
                continue;
            };
            state.lost = true;
            if let Some(timer) = state.timer.take() {
                timer.abort();
            }
            break Some(child);
        };
        prune_dead_threads(&mut threads, None);
        evicted
    }

    pub async fn run(
        &self,
        ticket: Ticket,
        request: CellRequest<'_>,
    ) -> Result<CellResult, SupervisorError> {
        Box::pin(self.run_with_secret_policy(ticket, request, SecretVaultPolicy::Allowed)).await
    }

    pub async fn run_with_secret_policy(
        &self,
        mut ticket: Ticket,
        request: CellRequest<'_>,
        secret_policy: SecretVaultPolicy,
    ) -> Result<CellResult, SupervisorError> {
        if self.is_shutting_down() {
            return Err(SupervisorError::Stopped);
        }
        let mode = request.mode;
        let cancel_error = || {
            if mode == super::super::goat_port::CellMode::Screen && self.is_emergency_stopped() {
                SupervisorError::EmergencyStopped
            } else {
                SupervisorError::Stopped
            }
        };
        if mode == super::super::goat_port::CellMode::Screen && self.is_emergency_stopped() {
            return Err(SupervisorError::EmergencyStopped);
        }
        ticket.thread.state.locked().active_mode = Some(mode);
        if mode == super::super::goat_port::CellMode::Screen && self.is_emergency_stopped() {
            return Err(SupervisorError::EmergencyStopped);
        }
        let entered = Instant::now();
        // Lock order: a cell slot (cap 4, in admission order), then for code the non-screen gate.
        // A surface comes last, at the cell's first input there, and its wait has a limit, so two
        // cells that want each other's surface both end.
        let (permit, waited) = match &mut ticket.slot {
            Slot::Ready(permit) => (permit.take().expect("ticket used once"), false),
            Slot::Waiting(acquire) => {
                let limit =
                    (mode == super::super::goat_port::CellMode::Screen).then_some(self.screen_wait);
                let permit = tokio::select! { biased;
                    _ = ticket.cancel.changed() => return Err(cancel_error()),
                    permit = acquire => permit.expect("supervisor semaphore remains open"),
                    _ = async {
                        match limit {
                            Some(limit) => tokio::time::sleep(limit).await,
                            None => std::future::pending().await,
                        }
                    } => return Err(SupervisorError::ScreenBusy),
                };
                (permit, true)
            }
        };
        let _lane_permit = if mode == super::super::goat_port::CellMode::Code {
            let ns_permit = self
                .concurrency_gate
                .acquire_cancellable(
                    goat2_host_kit::exec_concurrency::ExecutionLane::NonScreen,
                    &mut ticket.cancel,
                )
                .await
                .map_err(|_| cancel_error())?;
            Some(ns_permit)
        } else {
            None
        };
        let slot_ms = millis(entered.elapsed());
        let starting = Instant::now();
        ticket.thread.state.locked().reserved = true;
        if ticket.cancel.has_changed().unwrap_or(true) {
            return Err(cancel_error());
        }
        if mode == super::super::goat_port::CellMode::Screen && self.is_emergency_stopped() {
            return Err(SupervisorError::EmergencyStopped);
        }
        // A cancelled cell can still be returning a tab to its original state.
        // Do not run the next cell under an inherited script policy.
        let cleanup = ticket
            .thread
            .cleanup
            .clone()
            .try_lock_owned()
            .map_err(|_| SupervisorError::ScreenBusy)?;
        if !ticket.thread.bindings.locked().script_overrides.is_empty() {
            super::super::tabs::reset_cell_emulation(
                self.tab_port.as_deref(),
                &ticket.thread_id,
                &ticket.thread.bindings,
            )
            .await;
            if !ticket.thread.bindings.locked().script_overrides.is_empty() {
                return Err(SupervisorError::ScreenBusy);
            }
        }
        let mut child = {
            let mut state = ticket.thread.state.locked();
            let mut child = state.child.take();
            if let Some(existing) = child.as_mut() {
                match existing.child().is_alive() {
                    Ok(true) => {}
                    Ok(false) => {
                        state.lost = true;
                        child = None;
                    }
                    Err(error) => {
                        state.lost = true;
                        return Err(ChildError::Io(error).into());
                    }
                }
            }
            child
        };
        ticket.owns_child = child.is_some();
        if child.is_none() {
            let live = loop {
                let notified = self.idle_ready.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if let Ok(permit) = self.live_slots.clone().try_acquire_owned() {
                    break permit;
                }
                if let Some(mut idle) = self.evict_idle() {
                    idle.kill().await;
                    drop(idle);
                    continue;
                }
                tokio::select! { biased;
                    _ = ticket.cancel.changed() => return Err(cancel_error()),
                    permit = self.live_slots.clone().acquire_owned() => break permit.expect("live semaphore remains open"),
                    _ = &mut notified => {},
                }
            };
            // A dropped run signals startup too. The task retains the permit until the child
            // exits; a successfully booted result owns the same reaping guard as any session.
            let path = self.path.clone();
            let (cancel, receiver) = watch::channel(false);
            let task = tokio::spawn(async move {
                let child = ScreenChild::spawn_cancellable(&path, receiver).await;
                // The answer to the caller only says that the runtime is unavailable.
                let child = child.inspect_err(|error| {
                    if !matches!(error, ChildError::StartupStopped) {
                        tracing::warn!(%error, "the program of a cell did not start");
                    }
                })?;
                Ok(Session {
                    child: Some(child),
                    live: Some(live),
                    reaped: false,
                })
            });
            let mut startup = Startup { cancel, task };
            let spawned = tokio::select! { biased;
                _ = ticket.cancel.changed() => return Err(cancel_error()),
                result = &mut startup.task => result.map_err(|_| ChildError::Io(std::io::Error::other("screen child startup task failed")))??,
            };
            ticket.owns_child = true;
            child = Some(spawned);
        }
        if ticket.cancel.has_changed().unwrap_or(true) {
            return Err(cancel_error());
        }
        if mode == super::super::goat_port::CellMode::Screen && self.is_emergency_stopped() {
            return Err(SupervisorError::EmergencyStopped);
        }
        let mut child = child.expect("child was spawned");
        child.child().set_site_notes(self.site_notes.clone());
        child
            .child()
            .set_browser_policy(self.browser_policy.clone());
        child.child().set_phone_engine(self.phone_engine.clone());
        child
            .child()
            .set_surface_policy(self.surface_policy.locked().clone());
        let lanes = self.lanes.as_ref().map(|lanes| {
            Arc::new(super::super::lanes::CellLanes::new(
                lanes.clone(),
                self.screen_wait,
            ))
        });
        child.child().set_lanes(lanes.clone());
        let start_ms = millis(starting.elapsed());
        let running = Instant::now();
        let reset = request.reset;
        let cell_id = request.cell_id.to_owned();
        let secret_requests = match secret_policy {
            SecretVaultPolicy::Allowed => self.secret_requests.locked().clone(),
            SecretVaultPolicy::Disabled { .. } => None,
        };
        let vault_policy = self.vault_policy.locked().clone();
        let emergency_stop_watch = super::super::child::EmergencyStopWatch {
            state: self.emergency_stop.clone(),
            generation: self.stop_generation.subscribe(),
        };
        let result = tokio::select! { biased;
            _ = ticket.cancel.changed() => {
                child.kill().await;
                // Emulation is cell-scoped, a stopped cell included; detached so a stop is never delayed.
                let (port, thread, bindings) = (self.tab_port.clone(), ticket.thread_id.clone(), ticket.thread.bindings.clone());
                tokio::spawn(async move {
                    let _cleanup = cleanup;
                    super::super::tabs::reset_cell_routes(port.as_deref(), &thread, &bindings).await;
                    super::super::tabs::reset_cell_emulation(port.as_deref(), &thread, &bindings).await
                });
                return Err(cancel_error());
            },
            result = Box::pin(child.child().run_with_engine_and_secret_policy(request, &ticket.thread_id, self.cell_app_engine(), self.tab_port.clone(), self.cursor_phases.clone(), secret_requests, secret_policy, vault_policy, Some(emergency_stop_watch), ticket.thread.bindings.clone(), ticket.landed.clone(), ticket.images.clone(), ticket.actions.clone())) => result,
        };
        child.child().set_lanes(None);
        if self.is_shutting_down() {
            child.kill().await;
            return Err(SupervisorError::Stopped);
        }
        let lane_ms = lanes.as_ref().map_or(0, |lanes| lanes.waited_ms());
        let run_ms = millis(running.elapsed()).saturating_sub(lane_ms);
        let finishing = Instant::now();
        // Routes and emulation are cell-scoped: clear them on every tab this cell touched, however
        // the cell ended (routes first, so a held request is let go before anything else).
        super::super::tabs::reset_cell_routes(
            self.tab_port.as_deref(),
            &ticket.thread_id,
            &ticket.thread.bindings,
        )
        .await;
        super::super::tabs::reset_cell_emulation(
            self.tab_port.as_deref(),
            &ticket.thread_id,
            &ticket.thread.bindings,
        )
        .await;
        let (frame, needs_human, unknown_outcome, poisoned) = match result {
            Ok(outcome) => {
                let expired = outcome.poisoned
                    || outcome.needs_human.is_some()
                    || outcome.unknown_outcome.is_some()
                    || matches!(
                        outcome.frame["status"].as_str(),
                        Some("deadline" | "stopped" | "aborted")
                    );
                (
                    outcome.frame,
                    outcome.needs_human,
                    outcome.unknown_outcome,
                    expired,
                )
            }
            Err(ChildError::Deadline) => {
                let has_landed = !ticket.landed.locked().is_empty();
                let synthetic = if has_landed {
                    serde_json::json!({
                        "t": "result",
                        "cellId": cell_id,
                        "status": "failed",
                        "error": {
                            "code": "unknown_outcome",
                            "message": "The cell deadline expired after a call may have landed; inspect the target before retrying."
                        },
                        "console": []
                    })
                } else {
                    serde_json::json!({
                        "t": "result",
                        "cellId": cell_id,
                        "status": "deadline",
                        "error": {
                            "code": "deadline",
                            "message": "Cell deadline exceeded."
                        },
                        "console": []
                    })
                };
                (synthetic, None, None, true)
            }
            Err(other) => {
                tracing::warn!(error = %other, "the program of a cell stopped in the middle of it");
                return Err(other.into());
            }
        };
        if poisoned {
            child.kill().await;
        }
        let (context_reset, generation, state_restored_to, shutdown_child) = {
            let mut state = ticket.thread.state.locked();
            let shutting_down = self.is_shutting_down();
            let context_reset = state.lost && !reset;
            let state_restored_to = if poisoned {
                state.last_good_cell_id.clone()
            } else {
                if frame["status"].as_str() == Some("completed") {
                    state.last_good_cell_id = Some(cell_id);
                }
                None
            };
            state.lost = poisoned || shutting_down;
            let shutdown_child = if poisoned {
                state.child = None;
                None
            } else if shutting_down {
                state.child = None;
                Some(child)
            } else {
                state.child = Some(child);
                None
            };
            state.last_used = Some(Instant::now());
            if let Some(timer) = state.timer.take() {
                timer.abort();
            }
            state.idle_generation = state.idle_generation.wrapping_add(1);
            state.busy = false;
            state.reserved = false;
            state.active_mode = None;
            (
                context_reset,
                state.idle_generation,
                state_restored_to,
                shutdown_child,
            )
        };
        let keep_idle = !poisoned && shutdown_child.is_none();
        if let Some(mut child) = shutdown_child {
            child.kill().await;
        }
        ticket.finished = true;
        self.idle_ready.notify_waiters();
        drop(lanes);
        drop(permit);
        let possibly_landed_call_ids: Vec<u64> = ticket.landed.locked().iter().copied().collect();
        let thread_id = ticket.thread_id.clone();
        let thread_arc = ticket.thread.clone();
        drop(ticket);
        if keep_idle {
            let thread = Arc::downgrade(&thread_arc);
            let threads_weak = Arc::downgrade(&self.threads);
            let timer_thread_id = thread_id.clone();
            let idle = self.idle;
            let timer = tokio::spawn(async move {
                tokio::time::sleep(idle).await;
                let Some(thread) = thread.upgrade() else {
                    return;
                };
                let child = {
                    let mut state = thread.state.locked();
                    if state.idle_generation != generation {
                        return;
                    }
                    state.timer = None;
                    let child = state.child.take();
                    if child.is_some() {
                        state.lost = true;
                    }
                    child
                };
                if let Some(mut child) = child {
                    child.kill().await;
                }
                drop(thread);
                if is_ephemeral_repl_key(&timer_thread_id)
                    && let Some(threads) = threads_weak.upgrade()
                {
                    let mut map = threads.locked();
                    prune_thread_if_dead(&mut map, &timer_thread_id);
                }
            });
            let mut state = thread_arc.state.locked();
            if state.idle_generation == generation && !self.is_shutting_down() {
                state.timer = Some(timer);
            } else {
                timer.abort();
            }
            drop(state);
        }
        drop(thread_arc);
        if is_ephemeral_repl_key(&thread_id) {
            let mut map = self.threads.locked();
            prune_thread_if_dead(&mut map, &thread_id);
        }
        Ok(CellResult {
            frame,
            waited,
            context_reset,
            possibly_landed_call_ids,
            poisoned,
            state_restored_to,
            needs_human,
            unknown_outcome,
            timing: super::super::lanes::CellTiming {
                slot_ms,
                start_ms,
                lane_ms,
                run_ms,
                finish_ms: millis(finishing.elapsed()),
            },
        })
    }
}

fn millis(time: Duration) -> u64 {
    time.as_millis().min(u128::from(u64::MAX)) as u64
}
