//! [Host] accessors for the `goat2-host` facade (PART_HOT W4 lane A0). The facade and its tests read
//! host state only through these and the other public [Host] methods, so every [Inner] field stays
//! `pub(crate)` or private and the compiler keeps the facade off `Inner`. Each method returns or sets the
//! field it names, nothing more.

use std::sync::Weak;

use super::*;

/// Weak handle to a running [Host], for background tasks in L6 runtime crates.
#[derive(Clone)]
pub struct WeakHost(Weak<Inner>);

impl WeakHost {
    pub fn upgrade(&self) -> Option<Host> {
        self.0.upgrade().map(|inner| Host { inner })
    }
}

impl Host {
    /// Downgrade this host handle for a background task that must stop once the host drops.
    pub fn downgrade(&self) -> WeakHost {
        WeakHost(Arc::downgrade(&self.inner))
    }

    /// The host's per-key command lock.
    pub fn command_lock(&self) -> &goat2_host_ports::core::command_lock::CommandLock {
        &self.inner.command_lock
    }

    /// Whether any keyed command is currently in flight on this host.
    pub fn has_in_flight_commands(&self) -> bool {
        !self
            .inner
            .in_flight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
    }

    /// Whether a keyed command with `key` is currently in flight on this host.
    pub fn has_in_flight_command_key(&self, key: &str) -> bool {
        self.inner
            .in_flight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(key)
    }

    /// Per-key fork cleanup claims held while background orphan cleanup runs.
    pub fn fork_cleanup_claims(
        &self,
    ) -> &Mutex<HashMap<String, tokio::sync::watch::Receiver<bool>>> {
        &self.inner.fork_cleanup_claims
    }

    /// Threads whose agent may still use a workspace folder (busy, active run, live subagents, or open session).
    pub fn live_thread_ids_for_cleanup(&self) -> Vec<String> {
        self.inner
            .runtime
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|(_, rt)| {
                rt.busy || rt.active_run.is_some() || rt.live_subagents > 0 || rt.session_alive
            })
            .map(|(id, _)| id.as_str().to_string())
            .collect()
    }

    /// Threads whose engine session is currently open.
    pub fn session_alive_thread_ids(&self) -> Vec<String> {
        self.inner
            .runtime
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|(_, rt)| rt.session_alive)
            .map(|(id, _)| id.as_str().to_string())
            .collect()
    }

    /// Whether `thread_id` is fenced after a log write failure.
    pub fn is_thread_fenced(&self, thread_id: &ThreadId) -> bool {
        self.inner
            .runtime
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(thread_id)
            .is_some_and(|rt| rt.fenced.is_some())
    }
    /// Install this host's remote card links once (`OnceLock::set`: a second call returns the links back).
    pub fn set_remote_links(
        &self,
        links: Arc<crate::remote_links::RemoteLinks>,
    ) -> Result<(), Arc<crate::remote_links::RemoteLinks>> {
        self.inner.mesh.remote_links().set(links)
    }

    /// This host's remote card links, once installed.
    pub fn remote_links(&self) -> Option<&Arc<crate::remote_links::RemoteLinks>> {
        self.inner.mesh.remote_links().get()
    }

    /// Install this host's embedded control plane once (`OnceLock::set`).
    pub fn set_control_plane(
        &self,
        control_plane: Arc<crate::control_plane::ControlPlaneHandle>,
    ) -> Result<(), Arc<crate::control_plane::ControlPlaneHandle>> {
        self.inner.mesh.control_plane().set(control_plane)
    }

    /// The test-only overflow trigger, created on first use.
    pub fn overflow_trigger_or_init(&self) -> Arc<crate::ws::OverflowTrigger> {
        self.inner
            .mesh
            .overflow_trigger()
            .get_or_init(|| Arc::new(crate::ws::OverflowTrigger::default()))
            .clone()
    }

    /// This machine's paired phones, loaded by `init` on first use.
    pub fn phones_or_init(
        &self,
        init: impl FnOnce() -> Arc<crate::phones::Phones>,
    ) -> Arc<crate::phones::Phones> {
        self.inner.mesh.phones().get_or_init(init).clone()
    }

    /// Install the task running this host's Pen service once (`OnceLock::set`).
    pub fn set_pen_service(
        &self,
        service: super::PenServiceTask,
    ) -> Result<(), super::PenServiceTask> {
        self.inner.mesh.pen_service().set(service)
    }

    /// The scheduler background work is touched through.
    pub fn scheduler(&self) -> &Arc<Scheduler> {
        &self.inner.sched
    }

    /// The Pen identity alerts this host raises and clears.
    pub fn identity_alerts(&self) -> &Arc<crate::pen_links::IdentityAlerts> {
        self.inner.mesh.identity_alerts()
    }

    /// The shared slot holding this host's current Pen links.
    pub fn pen_links_slot(&self) -> &Arc<Mutex<Option<Arc<crate::pen_links::PenLinks>>>> {
        self.inner.mesh.pen_links_slot()
    }

    /// The LAN switch of this host's Pen service.
    pub fn lan_switch(&self) -> &Arc<goat2_host_kit::lan_switch::LanSwitch> {
        self.inner.mesh.lan()
    }

    /// The host settings store.
    pub fn settings_store(&self) -> &Arc<crate::settings::SettingsStore> {
        &self.inner.settings
    }

    /// The MCP OAuth broker and gateway (W4-5), when its sealed store opened.
    pub fn mcp_oauth(&self) -> Option<&Arc<goat2_host_mcp::oauth::McpOAuthBroker>> {
        self.inner.mcp.oauth()
    }

    /// The engines' `/mcp/gateway/{server}` router (W4-5); empty when the broker did not open.
    pub fn mcp_oauth_gateway_router(&self) -> axum::Router {
        match self.inner.mcp.oauth() {
            Some(broker) => goat2_host_mcp::oauth::gateway_router(broker.clone()),
            None => axum::Router::new(),
        }
    }

    /// The asset service behind the asset routes.
    pub fn asset_service(&self) -> &Arc<crate::assets::AssetService> {
        self.inner.files.assets()
    }

    /// The ephemeral code-cell scripts served to the screen runner.
    pub fn ephemeral_script_store(&self) -> &Arc<crate::screen::journal::EphemeralScriptStore> {
        self.inner.screen.ephemeral_scripts()
    }

    /// The provider instances registry.
    pub fn provider_registry(&self) -> &Arc<crate::providers::Providers> {
        &self.inner.providers
    }

    /// A raw subscription to every card update this host broadcasts.
    pub fn subscribe_card_updates(&self) -> broadcast::Receiver<CardUpdate> {
        self.inner.cards_tx.subscribe()
    }

    /// The card forwarder (its `pause` lock holds card relays while it is written).
    pub fn card_forward(&self) -> &card_forward::CardForward {
        &self.inner.card_forward
    }

    /// The browser tab relay.
    pub fn tab_relay(&self) -> &Arc<crate::screen::relay::TabRelay> {
        self.inner.screen.screen_relay()
    }

    /// The current computer-use control state.
    pub fn computer_use_control_state(&self) -> goat2_contracts::ComputerUseControlState {
        self.inner.screen.computer_use_state().borrow().clone()
    }

    /// The appearance store (environment theme, machine color).
    pub fn appearance_store(&self) -> &Arc<crate::appearance::AppearanceStore> {
        &self.inner.appearance
    }

    /// Per-thread gate log cache (used by `scheduled_tasks::gate` in `goat2-host-mcp-dispatch`).
    pub fn gate_logs(&self) -> &crate::gate_log::GateLogs {
        &self.inner.gate_logs
    }

    /// MCP grants, Code Mode probes, reply inboxes and mailboxes, cell recovery, MCP servers,
    /// telemetry and keyed records ([host_mcp]).
    pub fn mcp_state(&self) -> &host_mcp::McpState {
        &self.inner.mcp
    }

    /// Bot profiles and runtime state, the inbox feed, the Slack runtime and scheduled tasks ([host_bot]).
    pub fn bot_state(&self) -> &host_bot::BotState {
        &self.inner.bot
    }

    /// Screen cells, browser tabs, devices, the agent cursor and the computer-use stop ([host_screen]).
    pub fn screen_state(&self) -> &host_screen::ScreenState {
        &self.inner.screen
    }

    /// Repository keys, worktree and workspace state, checkpoints, pull requests and projects ([host_forge]).
    pub fn forge_state(&self) -> &host_forge::ForgeState {
        &self.inner.forge
    }

    /// Secrets, client tokens, approval values and memory ([host_secrets]).
    pub fn secrets_state(&self) -> &host_secrets::SecretsState {
        &self.inner.secrets
    }

    /// Pen links, remote card links, remote dispatch, the control plane and the other mesh state ([host_mesh]).
    pub fn mesh_state(&self) -> &host_mesh::MeshState {
        &self.inner.mesh
    }

    /// Artifacts, terminals, thread files, attachment uploads and html.render pages ([host_files]).
    pub fn files_state(&self) -> &host_files::FilesState {
        &self.inner.files
    }

    /// The host-managed global skills directory.
    pub fn global_skills(&self) -> &crate::skills::GlobalSkills {
        &self.inner.skills
    }

    /// The stall recorder.
    pub fn stall_recorder(&self) -> &StallRecorder {
        &self.inner.stall
    }

    /// The lock that serializes a follow-up child.started read-check-append across MCP and person sends.
    pub fn child_registrations(&self) -> &Mutex<()> {
        &self.inner.child_waits.child_registrations
    }

    /// The parent runs blocked on each thread, for tests that take a wait's sender out from under it.
    #[cfg(any(test, feature = "test-support"))]
    pub fn waiters(&self) -> &Mutex<HashMap<ThreadId, Vec<Waiter>>> {
        &self.inner.child_waits.waiters
    }

    /// Each thread's runtime state, for tests that set it up directly.
    #[cfg(any(test, feature = "test-support"))]
    pub fn runtime_table(&self) -> &Mutex<HashMap<ThreadId, Runtime>> {
        &self.inner.runtime
    }

    /// The live engine sessions: `thread.force_stop` tears one down past a busy actor; tests check them.
    pub fn sessions_table(&self) -> &Mutex<HashMap<ThreadId, LiveSession>> {
        &self.inner.sessions
    }

    /// The engine starts in flight, for tests that wait for them to settle.
    #[cfg(any(test, feature = "test-support"))]
    pub fn starting_table(&self) -> &Mutex<HashMap<u64, StartInFlight>> {
        &self.inner.engine_lifecycle.starting
    }

    pub(crate) fn child_reservations(&self) -> &Mutex<HashMap<ThreadId, usize>> {
        &self.inner.child_waits.child_reservations
    }

    /// The child slots reserved by in-flight starts, per parent.
    #[cfg(any(test, feature = "test-support"))]
    pub fn child_reservations_table(&self) -> &Mutex<HashMap<ThreadId, usize>> {
        self.child_reservations()
    }

    /// The card broadcast, for tests that send a card update themselves.
    #[cfg(any(test, feature = "test-support"))]
    pub fn card_sender(&self) -> &broadcast::Sender<CardUpdate> {
        &self.inner.cards_tx
    }

    /// The host's per-key command lock in tests (interleaving tests in `goat2-host-ws`).
    #[cfg(any(test, feature = "test-support"))]
    pub fn command_lock_for_test(&self) -> &goat2_host_ports::core::command_lock::CommandLock {
        &self.inner.command_lock
    }

    /// Clears the in-memory command dedupe cache in tests (durable-receipt replay tests).
    #[cfg(any(test, feature = "test-support"))]
    pub fn clear_dedupe_for_test(&self) {
        let mut dedupe = self.inner.dedupe.lock().expect("dedupe");
        *dedupe = commands::DedupeCache::new();
    }

    /// Whether the in-memory command dedupe cache currently holds `key` (tests in `goat2-host-slack`).
    #[cfg(any(test, feature = "test-support"))]
    pub fn has_dedupe_entry_for_test(&self, key: &str) -> bool {
        self.inner
            .dedupe
            .lock()
            .expect("dedupe")
            .entries
            .contains_key(key)
    }
}
