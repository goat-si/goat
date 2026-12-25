//! [HostOptions] and the platform sandbox probe; moved out of `core/mod.rs` unchanged (R3-SPLIT-HOST-CORE-MCP-MOD).

use super::*;

/// Runs one code-mode sandbox probe for [Host::start] with the host's probe state and helper path,
/// and returns its outcome (the runner records it in the state).
pub type SandboxProbeRunner = Arc<
    dyn Fn(
            Arc<crate::screen::win_sandbox::SandboxProbeState>,
            PathBuf,
        )
            -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send>>
        + Send
        + Sync,
>;

/// Answers the image routes ready on this host ([crate::core::instructions::ImageTools]) when an
/// agent session starts, from the host's assets and data folder.
pub type ImageToolsPort = Arc<
    dyn Fn(
            Arc<crate::assets::AssetService>,
            PathBuf,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Option<crate::core::instructions::ImageTools>>
                    + Send,
            >,
        > + Send
        + Sync,
>;

/// The platform start-time probe: Windows sweeps cell profiles left by a crashed host, then runs
/// the AppContainer first-run probe (once per helper
/// SHA-256 and OS build, bounded by [crate::screen::win_sandbox::FIRST_RUN_PROBE_DEADLINE]);
/// Linux and macOS apply their sandbox inside the helper and start no probe.
pub(super) fn platform_sandbox_probe() -> Option<SandboxProbeRunner> {
    #[cfg(windows)]
    {
        Some(Arc::new(|state, helper| {
            Box::pin(async move {
                crate::screen::win_sandbox::platform::start_time_probe(
                    &state,
                    &helper,
                    crate::screen::win_sandbox::FIRST_RUN_PROBE_DEADLINE,
                )
                .await
            })
        }))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Tunables; [HostOptions::new] uses the Part 1 values, tests shrink the timers.
#[derive(Clone)]
pub struct HostOptions {
    /// This host's MCP tool surface ([crate::core::peer_tools]): goat2-host-mcp-dispatch's, installed by
    /// the facade. Without it a peer's thread reads and task starts here and the Remote MCP tunnel are
    /// refused.
    pub peer_tools: Option<Arc<dyn super::peer_tools::PeerToolSurface>>,
    /// Peer WebSocket frame executors (`goat2-host-ws`, P16-1 C1.3), installed by the facade.
    pub ws_remote: Option<Arc<dyn crate::ws::WsRemoteSurface>>,
    /// Scheduled-task background runner (`goat2-host-scheduler`, P16-1 C1.4), installed by the facade.
    pub scheduler_runner: Option<Arc<dyn crate::scheduled_tasks::SchedulerPort>>,
    /// Slack channel runtime (`goat2-host-slack`, P16-1 C1.5), installed by the facade.
    pub slack_runtime: Option<Arc<dyn crate::channels::slack_runtime::SlackRuntimePort>>,
    /// Control-plane runtime (`goat2-host-control-runtime`, P16-1 C2.1), installed by the facade.
    pub control_runtime: Option<Arc<dyn crate::control::ControlRuntimePort>>,
    /// Worktree runtime (`goat2-host-worktree-runtime`, P16-1 C2.2), installed by the facade.
    pub worktree_runtime: Option<Arc<dyn crate::worktree::WorktreeRuntimePort>>,
    /// Cloud agents (`goat2-host-cloud`), installed by the facade. Without it `cloud_agent` answers `not_available`.
    pub cloud_runtime: Option<Arc<dyn goat2_host_ports::cloud::CloudRuntimePort>>,
    /// Image generation readiness for session instructions, installed by the facade with a real
    /// engine. Without it (tests) sessions start no sign-in check and get no `- Images` rule.
    pub image_tools: Option<ImageToolsPort>,
    /// Bot proposal review (`GOAT2_BOT_PROPOSALS`, read once by [HostOptions::new]): on unless the
    /// variable is 0, false, off or no ([crate::bot::proposals::switch_on]).
    pub bot_proposals_enabled: bool,
    /// Clock used for proposal expiry, injectable by tests.
    pub proposal_clock: Arc<dyn Fn() -> chrono::DateTime<chrono::Utc> + Send + Sync>,
    /// The one host switch for Plan interaction mode. Off by default (owner 2026-12-05: Plan mode is disabled and
    /// every thread runs in default mode): Plan is refused from every client and agent (`interactionMode: plan` on
    /// commands, MCP thread.start/thread.launch/task.create, remote launch/task), `default`/`inherit` are accepted,
    /// a thread saved in Plan is served and run as default, and providers report Plan unsupported. Tests turn it on.
    pub plan_mode_enabled: bool,
    /// The bot watchdog and work ledger switch (`GOAT2_BOT_WATCHDOG`, read once by [HostOptions::new]): on unless
    /// the variable is 0, false, off or no. On, a bot's `task.create` / `thread.start` (here or on another machine)
    /// goes through its work ledger and the supervisor watches the work ([crate::bot::watchdog]).
    pub bot_watchdog: bool,
    /// The host switch for bot tool limits (`GOAT2_BOT_TOOLS=1`; lane goat2_p7_host_events,
    /// coordinator 2026-12-05): off by default. S1b cancels a narrowed bot's remote work, but two
    /// races around a launch in flight are still open (S1b review R2), so it stays off until they
    /// close. Off: `host_status.botTools` is false and `update_bot.tools` is refused.
    pub bot_tools_enabled: bool,
    /// Server-enforced switch for unified multi-platform bot channels (`ClientFrame::BotChannel`).
    /// Enabled by default (`GOAT2_ENABLE_BOT_CHANNELS=0` disables for negative gate tests).
    pub bot_channels_enabled: bool,
    pub data_dir: PathBuf,
    pub clone_allowed_roots: Option<Vec<PathBuf>>,
    pub clone_git_bin: Option<PathBuf>,
    pub host_generation: u64,
    pub ui_token: String,
    /// Working folder for bots and threads started without one.
    pub default_cwd: String,
    /// A fixed cap on runs at once (GOAT2_MAX_RUNS, tests); None = admission by host pressure
    /// alone (owner decision 2026-11-29).
    pub max_runs: Option<usize>,
    pub max_starts: usize,
    pub max_children: usize,
    /// Part 4 P4-D: how long the focused thread keeps its idle, resumable engine
    /// ([goat2_host_kit::idle_reclaim]); other threads keep it for [Self::idle_stop_unfocused].
    pub idle_stop: Duration,
    /// Part 4 P4-D: idle time before an unfocused resumable engine stops (at most [Self::idle_stop]).
    pub idle_stop_unfocused: Duration,
    /// Whether either `GOAT2_ENGINE_IDLE_RECLAIM_*_SECS` env override was explicitly set.
    pub idle_stop_env_overridden: bool,
    /// Part 4 P4-D: how long a thread actor stays after its idle engine stopped; None keeps it.
    pub actor_idle_retention: Option<Duration>,
    /// How long a run waits on a retrying or silent model ([provider_wait::WaitBudgets]: GOAT 1's
    /// 10-minute retry budget and 15 minutes of silence after a connection retry; tests shorten
    /// them).
    pub provider_wait: provider_wait::WaitBudgets,
    /// The first look at a usage limit whose reset the provider did not name: its request
    /// expires this long after it opened, doubling per further limited run up to twelve times as
    /// long (goat-si/goat#5084; five minutes, tests shorten it).
    pub usage_limit_recheck: Duration,
    /// How long a title job may take (v1 OwnedEffectDeadline.generateTitle: 120 s; tests shorten
    /// it).
    pub title_deadline: Duration,
    pub collect_window: Duration,
    pub child_coalesce: Duration,
    pub memory_limit_bytes: u64,
    pub memory_sample: Duration,
    /// Longest `thread.wait` / `thread.start {mode: wait}` block.
    pub max_wait: Duration,
    /// How long a background subagent that reported its end keeps its origin turn and the
    /// engine's idle protection while its finished item is still on the way.
    pub subagent_item_grace: Duration,
    /// How long refresh_providers waits for the probes before it answers with what it has
    /// (a check still running then shows as timed out).
    pub refresh_answer_within: Duration,
    /// How long refresh_providers waits for the providers state when it is busy and no list
    /// was published yet (default the per-provider probe bound); past it, an error.
    pub refresh_busy_within: Duration,
    /// How long `stop_agents` waits for its stopped runs to end before it answers stopping
    /// (C5-12: 10 s per command, all targets at once).
    pub stop_agents_wait: Duration,
    /// G16: a started thread may move to another provider instance through a context handoff
    /// (`change_thread` with another instance's model). Enabled by default together with
    /// `providers.providerHandoff` (H2).
    pub provider_handoff: bool,
    /// Settle a thread after this long without activity (v1 `sidebarAutoSettleAfterDays`,
    /// default 7 days, settingsAppearance.ts:37); `None` turns automatic settlement off.
    pub auto_settle_after: Option<Duration>,
    /// How often the auto-settle sweep reads the card index (PRD part5/thread-actions.md: hourly
    /// and at start).
    pub auto_settle_sweep: Duration,
    /// How often the automatic storage cleanup schedule sweeps worktrees (v1 `Schedule.spaced("1 hour")`,
    /// storageCleanup.ts:1110-1117). `None` turns the periodic timer off (manual runs and coalesced
    /// event wakes still work).
    pub storage_cleanup_sweep: Option<Duration>,
    /// How often the host sweeps projects with `auto_pull == Some(true)` for safe fast-forward
    /// pulls. `None` turns the periodic timer off (projects with `auto_pull != Some(true)` are
    /// always skipped without running git).
    pub auto_pull_sweep: Option<Duration>,
    /// How long an agent's GOAT call waits for a starting run's TurnStarted before it is
    /// refused (engines that report TurnStarted). Calls racing just ahead of the event fit in
    /// it; a call from an older turn early in a long start guard does not.
    pub turn_started_hold: Duration,
    /// Reads this machine for host pressure; None = [crate::pressure::SystemSampler] on the
    /// data folder's volume and the host's stall recorder.
    pub pressure_sampler: Option<Arc<dyn crate::pressure::Sampler>>,
    /// Override the bounded disk probe and enable disk preflight for deterministic tests.
    pub disk_reader: Option<DiskReader>,
    /// Bound once at option creation from the adaptive pressure rollout switch.
    pub adaptive_pressure_sampling: bool,
    pub pressure_settings: crate::pressure::Settings,
    pub pressure_interval: Duration,
    /// How long [Host::restart_stale_sessions] waits for each thread's actor to answer; an actor
    /// still busy in its current message by then counts as not stopped and skips the ask.
    pub restart_stale_deadline: Duration,
    /// Receipt guard timers for a person's messages to a bot (v1 20 s / 55 s).
    pub bot_guards: crate::bot::guards::GuardOptions,
    /// The bot services (goat2-host-bot), built once per host; the facade sets it. Without it a test
    /// host runs with no bot services ([crate::bot::runtime]) and a production host refuses to open.
    pub bot_runtime: Option<crate::bot::runtime::BotRuntimeFactory>,
    /// Optional override for the password-manager reference reader used by external MCP server
    /// `SecretReference` entries and `AnswerSecretRequest` reference answers; `None` wires
    /// [crate::secrets::OnePasswordReader::from_data_dir] at host open.
    pub secret_reader: Option<Arc<dyn crate::secrets::ReferenceReader>>,
    /// Optional override for the OS passkey backend; `None` wires
    /// [crate::secrets::default_passkey_backend] at host open.
    pub passkey_backend: Option<Arc<dyn crate::secrets::PasskeyBackend>>,
    /// Clock used by the host's [crate::secrets::SecretRequests] service and secret-request expiry
    /// checks; `None` uses the system clock. Tests inject one to advance time without waiting.
    pub secret_clock: Option<crate::secrets::Clock>,
    /// Optional platform computer-use engine for screen cells.
    pub app_engine: Option<Arc<dyn crate::screen::app_port::AppEngine>>,
    /// Optional Tier-1 phone automation engine for `screen.phone()` cells.
    pub phone_engine: Option<Arc<dyn crate::screen::phone_port::PhoneEngine>>,
    /// Optional shared supervised `agent-iphone` daemon shared between `DeviceService` and
    /// `phone_engine` so `device.*` and `screen.phone()` never spawn competing daemons.
    pub shared_phone_daemon: Option<Arc<crate::device::physical_ios::NativeDaemon>>,
    /// A device service built by the caller (tests: one over a fake device hub). When set it is
    /// used as is and [Self::shared_phone_daemon] is not read for it.
    pub devices: Option<Arc<crate::device::DeviceService>>,
    /// Optional computer-use approval desk (C5-47: set when this host runs the real computer-use
    /// engine so `list_computer_use_apps`, `revoke_computer_use_app`, and `host_status.computerUseApps`
    /// are active).
    pub cua_desk: Option<Arc<crate::cua::desk::HostDesk>>,
    /// How `computer_use_install_driver` downloads and checks the pinned driver; `None` uses the
    /// system provisioner (HTTPS download, SHA-256 check, `--version`). Tests inject an offline one.
    pub cua_driver_provision_ops: Option<Arc<dyn crate::cua::provision::ProvisionOps>>,
    /// Optional live desktop computer-use preview frames hub (`subscribe_preview_frames`).
    pub preview_frames: Option<Arc<crate::cua::live_frames::LiveFramesHub>>,
    /// Optional live browser preview frames hub (`subscribe_preview_frames` with `surface: "browser"`).
    /// When `None`, the host wires one automatically from its [FallbackTabPort].
    pub browser_preview_frames: Option<Arc<crate::screen::live_frames::BrowserLiveFramesHub>>,
    /// Optional home directory override for user-global skill discovery (`~/.gemini/config/skills`,
    /// `~/.codex/skills`, `~/.claude/skills`, `~/.agents/skills`) and `~/Applications`. Defaults
    /// to [crate::skills::default_home_dir]. Tests may override to isolate from the host user's `$HOME`.
    pub skills_home_dir: Option<PathBuf>,
    /// Runs the code-mode sandbox probe at [Host::start]; `None` uses the platform probe (the
    /// Windows AppContainer first-run probe; other platforms start none). Tests inject one.
    pub sandbox_probe_runner: Option<SandboxProbeRunner>,
    /// Optional pluggable desktop-apps discovery provider for `list_desktop_apps` (tests inject a
    /// deterministic snapshot without touching the live OS desktop or TCC).
    pub desktop_apps_provider: Option<Arc<dyn crate::cua::desktop_apps::DesktopAppsProvider>>,
    /// Optional override for `host_status.desktopApps` / `list_desktop_apps` availability
    /// (`None` uses `crate::cua::desktop_apps::serves() || desktop_apps_provider.is_some()`).
    pub serves_desktop_apps: Option<bool>,
    /// Optional override for 7-day soft-delete receipts on a person's delete and for
    /// `host_status.softDeleteReceipts` (`None` reads `GOAT2_SOFT_DELETE_RECEIPTS`, default on).
    pub soft_delete_receipts: Option<bool>,
    /// Optional override for the bot model policy (S5c-C1b, `host_status.botModelPolicy`);
    /// `None` reads `GOAT2_BOT_OFFLINE_MODEL_POLICY` (on only when it is `1`).
    pub bot_model_policy: Option<bool>,
    /// Optional override for the private local artifact store (GOAT Artifacts P1-A,
    /// [crate::artifacts]); `None` reads `GOAT2_ARTIFACTS_STORE` (on unless it is `0`, `false`, or `off`).
    pub artifacts_store_enabled: Option<bool>,
    /// The clock attachment uploads read (URL expiry, the 24 h sweep); None is the system clock.
    /// Tests set one to move time without waiting.
    pub upload_clock: Option<crate::assets::uploads::Clock>,
    /// Optional forge coordinator overrides (tests inject fake backends/drivers and fast poll
    /// cadences; None uses the host's lazy production defaults).
    pub forge: Option<crate::forge::host::ForgeHostConfig>,
    /// Maximum time a `runAsCheck` project script may run before it is killed and marked `timed_out`
    /// (v1 `OBSERVED_CHECK_TIMEOUT_MS` = 10 min; tests may shorten it).
    pub observed_check_timeout: Duration,
    /// When true (tests with short deadlines), arm `observed_check_timeout` only after the check
    /// script emits its first output line so slow login-shell startup never races the deadline.
    pub observed_check_timeout_after_output: bool,
    /// Optional shell override for `runOnSettle` / `runAsCheck` project scripts (defaults to `$SHELL`,
    /// else `/bin/sh`).
    pub project_script_shell: Option<PathBuf>,
    /// Optional override for the terminal service configuration (tests inject a FakeCore socket).
    pub terminal_config: Option<crate::terminal::TerminalConfig>,
    /// Wait budget for person-only grant approvals (`require_grant`); defaults to
    /// [crate::grants::DEFAULT_GRANT_WAIT]. Tests may shorten it to test `needs_human` timeouts.
    pub grant_wait: Duration,
    /// Optional override for the incremental Usage Ledger configuration (tests inject isolated
    /// temp directories so they never scan the host user's `$HOME`).
    pub usage_ledger_config: Option<crate::providers::usage_ledger::UsageLedgerConfig>,
    /// Optional clock override for the host's [crate::scheduled_tasks::ScheduledTaskService];
    /// `None` uses the system clock. Tests inject one to advance time deterministically.
    pub schedule_clock: Option<crate::scheduled_tasks::ScheduleClock>,
    /// Optional headless browser (Rust DirectCDP, `goat2_host_screen::direct_cdp`) used as fallback
    /// when no Electron desktop screen relay is attached.
    pub headless_browser: Option<Arc<crate::screen::headless_browser::HeadlessBrowser>>,
    pub chrome_bridge: Option<goat2_host_screen::chrome_bridge::broker::ChromeBridgeBrokerHandle>,
    /// Whether `MemoryService::start_background` automatically downloads missing Bekko semantic
    /// model artifacts on startup. Defaults to `false` in `HostOptions::new` so unit/integration
    /// tests and fake-engine runs never hit the network; enabled by `server::start` for real
    /// production hosts unless `GOAT2_MEMORY_AUTO_DOWNLOAD=0` or `GOAT2_OFFLINE=1`.
    pub memory_auto_download: bool,
    /// The usage ledger's cold-start warm-up delay ([crate::providers::usage_ledger::UsageLedgerService::set_cold_warmup]);
    /// None (tests, so they never scan `$HOME`) or set by [production::apply_production_options].
    pub usage_cold_warmup: Option<Duration>,
    /// Automatic runtime and server updates (S2/S3): None (tests and `HostOptions::new`) runs no
    /// loop; Some(service) runs it on a production host, `service` = it runs as the background
    /// service and may replace its own server ([production::apply_production_options]).
    pub auto_update_service: Option<bool>,
    /// Whether this host is owned by the desktop app (`HostOwner::App`) or runs as a headless
    /// background service (`HostOwner::Service`). Controls whether the fleet updater probes an
    /// on-disk desktop `.app` bundle for the local machine row.
    pub host_owner: crate::config::HostOwner,
    /// Optional explicit override for the GOAT 2 (Dev) source data directory (used in tests;
    /// `None` uses `GOAT2_DEV_DATA_DIR` or `~/.goat2-dev`).
    pub dev_data_dir: Option<PathBuf>,
    /// How long an active `run_stop` waits before escalating to `unresponsive_at` (GOAT 1
    /// `EffectWorker.ts` / web 10 s stop grace; tests shorten it).
    pub stop_unresponsive_after: Duration,
    /// Test hook awaited inside `begin_run` after `set_start_hold_pending` and before
    /// `begin_start_dispatch`, letting deterministic barrier tests stop during pre-start prep.
    #[doc(hidden)]
    pub before_start_dispatch_hook: Option<StartDispatchHook>,
    /// Test hook awaited inside `begin_run` right after `begin_start_dispatch` succeeds and
    /// before `session.start_turn` is first polled, letting deterministic barrier tests cover
    /// a Stop racing between the dispatch arm and engine channel submission.
    #[doc(hidden)]
    pub after_start_dispatch_arm_hook: Option<StartDispatchHook>,
    /// Test hook awaited inside `begin_run` right before its start is registered as pending
    /// (`set_start_hold_pending`), letting deterministic tests stop a start that is entering
    /// `begin_run` but not yet visible to an out-of-band stop.
    #[doc(hidden)]
    pub before_start_registration_hook: Option<StartDispatchHook>,
    /// Test hook awaited by the detached out-of-band interrupt of a stopped start, after it
    /// checked that start is still in flight and before it calls the engine, letting
    /// deterministic tests deliver it late.
    #[doc(hidden)]
    pub before_out_of_band_interrupt_hook: Option<StartDispatchHook>,
    /// Test hook awaited by a stop or cancel right after it armed its stop request and before it
    /// sends its message to the actor, letting deterministic tests run other messages in between.
    #[doc(hidden)]
    pub after_stop_request_armed_hook: Option<StopRequestHook>,
    /// Bytes of idle live thread rings the host keeps warm (PERF-P1-03, [live_residency]);
    /// past it the least recently used idle ones are dropped. Watched and running threads are
    /// never dropped. Defaults to [live_residency::LIVE_IDLE_BUDGET_BYTES]; tests shrink it.
    pub live_idle_budget_bytes: u64,
    pub archive_teardown_grace: Duration,
}

#[doc(hidden)]
pub type StartDispatchHook = Arc<
    dyn Fn(&ThreadId, &RunId) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>
        + Send
        + Sync,
>;

#[doc(hidden)]
pub type StopRequestHook = Arc<
    dyn Fn(&ThreadId) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>
        + Send
        + Sync,
>;

impl std::fmt::Debug for HostOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let reader = if self.secret_reader.is_some() {
            "<set>"
        } else {
            "<none>"
        };
        f.debug_struct("HostOptions")
            .field("data_dir", &self.data_dir)
            .field("host_generation", &self.host_generation)
            .field("ui_token", &"<redacted>")
            .field("default_cwd", &self.default_cwd)
            .field("max_runs", &self.max_runs)
            .field("max_starts", &self.max_starts)
            .field("max_children", &self.max_children)
            .field("idle_stop", &self.idle_stop)
            .field("idle_stop_unfocused", &self.idle_stop_unfocused)
            .field("actor_idle_retention", &self.actor_idle_retention)
            .field("title_deadline", &self.title_deadline)
            .field("collect_window", &self.collect_window)
            .field("child_coalesce", &self.child_coalesce)
            .field("memory_limit_bytes", &self.memory_limit_bytes)
            .field("memory_sample", &self.memory_sample)
            .field("max_wait", &self.max_wait)
            .field("subagent_item_grace", &self.subagent_item_grace)
            .field("refresh_answer_within", &self.refresh_answer_within)
            .field("refresh_busy_within", &self.refresh_busy_within)
            .field("stop_agents_wait", &self.stop_agents_wait)
            .field("provider_handoff", &self.provider_handoff)
            .field("auto_settle_after", &self.auto_settle_after)
            .field("auto_settle_sweep", &self.auto_settle_sweep)
            .field("storage_cleanup_sweep", &self.storage_cleanup_sweep)
            .field("turn_started_hold", &self.turn_started_hold)
            .field("pressure_sampler", &self.pressure_sampler)
            .field("pressure_settings", &self.pressure_settings)
            .field("pressure_interval", &self.pressure_interval)
            .field("restart_stale_deadline", &self.restart_stale_deadline)
            .field("bot_guards", &self.bot_guards)
            .field("bot_runtime", &self.bot_runtime.is_some())
            .field("secret_reader", &reader)
            .field(
                "secret_clock",
                &if self.secret_clock.is_some() {
                    "<set>"
                } else {
                    "<none>"
                },
            )
            .finish()
    }
}

impl HostOptions {
    pub fn new(
        data_dir: PathBuf,
        host_generation: u64,
        ui_token: String,
        default_cwd: String,
    ) -> Self {
        let rollout =
            std::env::var_os("GOAT2_ADAPTIVE_PRESSURE_SAMPLING").is_some_and(|v| v == "1");
        Self::new_with_pressure_rollout(data_dir, host_generation, ui_token, default_cwd, rollout)
    }

    pub(super) fn new_with_pressure_rollout(
        data_dir: PathBuf,
        host_generation: u64,
        ui_token: String,
        default_cwd: String,
        rollout: bool,
    ) -> Self {
        Self {
            peer_tools: None,
            ws_remote: None,
            scheduler_runner: None,
            slack_runtime: None,
            control_runtime: None,
            worktree_runtime: None,
            cloud_runtime: None,
            image_tools: None,
            bot_proposals_enabled: crate::bot::proposals::enabled(),
            data_dir,
            clone_allowed_roots: None,
            clone_git_bin: None,
            host_generation,
            ui_token,
            default_cwd,
            max_runs: None,
            max_starts: MAX_CONCURRENT_STARTS,
            max_children: DEFAULT_MAX_CHILDREN_PER_PARENT,
            idle_stop: goat2_host_kit::idle_reclaim::focused_ttl_from_env(),
            idle_stop_unfocused: goat2_host_kit::idle_reclaim::unfocused_ttl_from_env(),
            idle_stop_env_overridden: goat2_host_kit::idle_reclaim::ttl_override_active_in_env(),
            actor_idle_retention: Some(goat2_host_kit::idle_reclaim::ACTOR_IDLE_RETENTION),
            provider_wait: provider_wait::WaitBudgets::default(),
            usage_limit_recheck: Duration::from_secs(5 * 60),
            title_deadline: crate::thread_actions::title::TITLE_DEADLINE,
            collect_window: Duration::from_millis(COLLECT_WINDOW_MS),
            child_coalesce: Duration::from_millis(CHILD_WAKE_COALESCE_MS),
            memory_limit_bytes: ENGINE_GROUP_MEMORY_LIMIT_BYTES,
            memory_sample: Duration::from_secs(ENGINE_MEMORY_SAMPLE_SECS),
            max_wait: Duration::from_secs(60),
            subagent_item_grace: Duration::from_secs(60),
            refresh_answer_within: crate::providers::REFRESH_ANSWER_WITHIN,
            refresh_busy_within: crate::providers::PROBE_DEADLINE,
            stop_agents_wait: Duration::from_secs(10),
            provider_handoff: true,
            plan_mode_enabled: false,
            bot_watchdog: crate::bot::watchdog::enabled(),
            bot_tools_enabled: std::env::var(crate::bot::tools::SWITCH_ENV).as_deref() == Ok("1"),
            bot_channels_enabled: std::env::var("GOAT2_ENABLE_BOT_CHANNELS")
                .ok()
                .is_none_or(|v| {
                    !matches!(
                        v.trim().to_ascii_lowercase().as_str(),
                        "0" | "false" | "off" | "no"
                    )
                }),
            auto_settle_after: Some(Duration::from_millis(
                (crate::thread_actions::rules::DEFAULT_AUTO_SETTLE_AFTER_DAYS
                    * crate::thread_actions::rules::DAY_MS) as u64,
            )),
            auto_settle_sweep: Duration::from_secs(60 * 60),
            storage_cleanup_sweep: Some(Duration::from_secs(60 * 60)),
            auto_pull_sweep: Some(Duration::from_secs(15 * 60)),
            turn_started_hold: Duration::from_secs(2),
            pressure_sampler: None,
            disk_reader: None,
            adaptive_pressure_sampling: rollout,
            pressure_settings: crate::pressure::Settings {
                hard_admission_enabled: rollout,
                ..Default::default()
            },
            pressure_interval: crate::pressure::SAMPLE_INTERVAL,
            restart_stale_deadline: Duration::from_secs(5),
            bot_guards: crate::bot::guards::GuardOptions::default(),
            bot_runtime: None,
            proposal_clock: Arc::new(chrono::Utc::now),
            secret_reader: None,
            passkey_backend: None,
            secret_clock: None,
            app_engine: None,
            phone_engine: None,
            shared_phone_daemon: None,
            devices: None,
            cua_desk: None,
            cua_driver_provision_ops: None,
            preview_frames: None,
            browser_preview_frames: None,
            skills_home_dir: crate::skills::default_home_dir(),
            sandbox_probe_runner: None,
            desktop_apps_provider: None,
            serves_desktop_apps: None,
            soft_delete_receipts: None,
            bot_model_policy: None,
            artifacts_store_enabled: None,
            upload_clock: None,
            forge: None,
            observed_check_timeout: crate::projects::scripts::OBSERVED_CHECK_TIMEOUT,
            observed_check_timeout_after_output: false,
            project_script_shell: None,
            terminal_config: None,
            grant_wait: crate::grants::DEFAULT_GRANT_WAIT,
            usage_ledger_config: None,
            schedule_clock: None,
            headless_browser: None,
            chrome_bridge: None,
            memory_auto_download: false,
            usage_cold_warmup: None,
            auto_update_service: None,
            // The serving binary sets the real owner from its parsed config (server.rs).
            host_owner: crate::config::HostOwner::App,
            dev_data_dir: None,
            stop_unresponsive_after: Duration::from_secs(10),
            before_start_dispatch_hook: None,
            after_start_dispatch_arm_hook: None,
            before_start_registration_hook: None,
            before_out_of_band_interrupt_hook: None,
            after_stop_request_armed_hook: None,
            live_idle_budget_bytes: live_residency::LIVE_IDLE_BUDGET_BYTES,
            archive_teardown_grace: Duration::from_secs(60),
        }
    }

    pub fn child_budget_message(&self) -> String {
        format!(
            "this thread already runs {} children; wait for one to finish",
            self.max_children
        )
    }
}
