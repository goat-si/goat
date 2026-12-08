//! Host core: shared state, the write path (append + broadcast), and startup settlement.
//!
//! Every thread has an actor (`actor.rs`) that owns its mailbox and lane: one run at a time,
//! follow-up modes, engine process, timers. Shared state here is what crosses threads: the
//! store, the scheduler, MCP tokens, the per-thread runtime snapshot MCP callers read, child
//! waiters, live broadcast channels and bots.

pub mod actor;
pub mod card_forward;
pub(crate) mod child_preparation;
pub(crate) mod command_lock;
pub mod presence;
pub(crate) use goat2_host_ports::core::command_receipts;
#[cfg(test)]
pub(crate) mod bot_work_kind_tests;
pub mod commands;
#[cfg(test)]
mod context_screen_tests;
mod disk_reader;
pub use disk_reader::DiskReader;
mod disk_schedule;
pub mod external_mailbox;
#[cfg(test)]
mod external_mailbox_tests;
pub(crate) mod fork;
pub(crate) mod handoff;
mod host_background;
mod host_pressure;
mod host_publish;
mod host_runs;
pub mod inbox_feed;
pub mod instructions;
pub mod live_residency;
#[cfg(test)]
mod live_residency_tests;
pub(crate) mod mcp_lazy;
pub mod mcp_ops;
#[cfg(all(test, unix))]
mod mcp_telemetry_tests;
mod mcp_terminal;
#[cfg(all(test, unix))]
mod mcp_terminal_tests;
pub mod memory_withdraw;
#[cfg(test)]
mod memory_withdraw_tests;
pub mod phone_policy;
pub(crate) mod pr_sync;
pub(crate) mod pr_watch;
mod pressure_schedule;
pub mod production;
pub mod provider_wait;
mod providers_host;
pub(crate) mod queue_policy;
pub mod remote_mcp_tunnel;
#[cfg(test)]
mod remote_mcp_tunnel_tests;
pub mod repository_keys;
mod restart_recovery_helpers;
pub mod sched;
pub(crate) mod secret_ledger;
pub mod settle;
pub(crate) mod side_chat;
mod stop_agents;
pub(crate) mod tool_images;
pub(crate) mod wait_promotion;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Default concurrent busy-child cap per parent thread (GOAT 1 owner profile `maxLanes: 32`,
/// `packages/contracts/src/permissionProfiles.ts:67 @ 916b5ccc1b2`).
pub const DEFAULT_MAX_CHILDREN_PER_PARENT: usize = 32;

#[cfg(test)]
static FAIL_PUBLISHED_DELETE: OnceLock<Mutex<HashSet<ThreadId>>> = OnceLock::new();

// The Plan-mode helpers live in goat2-host-ports (PART_HOT Wave 2 W2-ports): the MCP router, the WebSocket
// router and core all refuse writes with them.
pub use goat2_host_ports::core::{
    interaction_mode_escalation_denied_error, is_plan_mode_card, is_plan_mode_selection,
    options_drop_plan_mode, plan_mode_options_of, plan_mode_read_only_error,
};

/// GOAT 1 resolveInteractionMode, OrchestratorMcpService.ts:443-455.
/// Folders whose disk checks do not answer in time (fs_gate), as host_status shows them: oldest
/// first, at most 32, each with the hint for this platform.
pub(crate) fn folders_not_responding() -> Vec<goat2_contracts::HostFolderNotResponding> {
    let macos = cfg!(target_os = "macos");
    goat2_host_worktree::fs_gate::not_responding_folders()
        .into_iter()
        .take(32)
        .map(|folder| goat2_contracts::HostFolderNotResponding {
            path: folder.path.to_string_lossy().into_owned(),
            since: chrono::DateTime::<chrono::Utc>::from(folder.since)
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            likely_macos_permission: macos,
            hint: folder_hint(macos).to_owned(),
        })
        .collect()
}

/// What a person can do about a folder that does not answer. On macOS the usual cause is a privacy
/// (TCC) prompt nobody answered, for example after an update moved this binary so its grant no
/// longer applies (macmini 2026-12-05). For a folder on an external disk macOS asks for Removable
/// Volumes; Full Disk Access also covers it (docs/design/macos-tcc-external-volumes.md R7).
fn folder_hint(macos: bool) -> &'static str {
    static HINT: OnceLock<String> = OnceLock::new();
    HINT.get_or_init(|| {
        if macos {
            // The running binary's path (no disk access: the loader's own record of it).
            let exe = std::env::current_exe()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|_| "goat2-host".to_owned());
            format!(
                "macOS is probably waiting for permission to open this folder. Answer the prompt on this Mac, or allow {exe} in System Settings > Privacy & Security > Files & Folders (Removable Volumes, or Network Volumes, for a folder on another disk) or Full Disk Access, then try again."
            )
        } else {
            "The disk or network share this folder is on is not answering. Requests for it fail until it answers again."
                .to_owned()
        }
    })
}

pub(crate) fn child_interaction_mode(
    parent_plan: bool,
    requested: Option<goat2_contracts::ChildInteractionMode>,
    action: &str,
) -> Result<goat2_contracts::ProviderInteractionMode, Box<crate::api::SurfaceResult>> {
    use goat2_contracts::{ChildInteractionMode as Requested, ProviderInteractionMode as Mode};
    match requested {
        Some(Requested::Default) if parent_plan => {
            Err(Box::new(interaction_mode_escalation_denied_error(action)))
        }
        Some(Requested::Plan) => Ok(Mode::Plan),
        Some(Requested::Default) => Ok(Mode::Default),
        None | Some(Requested::Inherit) if parent_plan => Ok(Mode::Plan),
        None | Some(Requested::Inherit) => Ok(Mode::Default),
    }
}

pub(crate) async fn check_child_plan_support(
    host: &Host,
    selection: &goat2_contracts::ModelSelection,
    mode: &goat2_contracts::ProviderInteractionMode,
) -> Result<(), Box<crate::api::SurfaceResult>> {
    if matches!(mode, goat2_contracts::ProviderInteractionMode::Plan) {
        let waited = host
            .inner
            .providers
            .instance_plan_mode(
                host,
                &selection.instance_id,
                host.inner.opts.plan_mode_enabled,
            )
            .await;
        // A bounded wait that already refuses says why (a timed-out or failed status check).
        if !waited.supported {
            return Err(plan_unsupported(selection, waited.reason));
        }
    }
    check_child_plan_support_now(host, selection, mode)
}

fn plan_unsupported(
    selection: &goat2_contracts::ModelSelection,
    reason: Option<String>,
) -> Box<crate::api::SurfaceResult> {
    Box::new(crate::api::SurfaceResult::err(
        crate::api::ErrorCode::PermissionDenied,
        "not_allowed",
        format!(
            "Provider {} cannot run Plan mode: {}",
            selection.instance_id,
            reason.unwrap_or_else(|| "Plan mode is unsupported".into())
        ),
        false,
    ))
}

pub(crate) fn check_child_plan_support_now(
    host: &Host,
    selection: &goat2_contracts::ModelSelection,
    mode: &goat2_contracts::ProviderInteractionMode,
) -> Result<(), Box<crate::api::SurfaceResult>> {
    if matches!(mode, goat2_contracts::ProviderInteractionMode::Plan) {
        let support = host
            .inner
            .providers
            .instance_plan_mode_now(&selection.instance_id, host.inner.opts.plan_mode_enabled);
        if !support.supported {
            return Err(plan_unsupported(selection, support.reason));
        }
    }
    Ok(())
}

/// How long the host waits for all engine sessions together at shutdown before it kills the
/// process groups of those that did not stop (the desktop's and `goat2-host stop`'s waits cover it).
pub const ENGINE_SHUTDOWN_BUDGET: Duration = Duration::from_secs(3);
const MERGE_SHUTDOWN_WAIT: Duration = Duration::from_secs(2);

/// Updates `cards_tx` keeps for a slow subscriber. A card relay the store dropped hands on the
/// store's whole channel (1024 cards, lane A `SUB_CAPACITY`) and its catch-up at once
/// ([card_forward]); twice that leaves subscribers room to read the burst without lagging.
const CARDS_TX_CAPACITY: usize = 2048;

/// An engine start admitted before shutdown (see `Inner::starting`).
struct StartInFlight {
    /// The engine's process group once the factory produced it.
    group: Option<i32>,
    task: Option<tokio::task::AbortHandle>,
}

use goat2_contracts::limits::{
    CHILD_WAKE_COALESCE_MS, COLLECT_WINDOW_MS, ENGINE_GROUP_MEMORY_LIMIT_BYTES,
    ENGINE_IDLE_STOP_SECS, ENGINE_MEMORY_SAMPLE_SECS, ENGINE_MEMORY_WARN_PERCENT,
    MAX_CONCURRENT_STARTS,
};
use goat2_contracts::{
    BotId, BotProfile, ChildResultStatus, ContentStreamKind, ItemId, LogEvent, NotifyKind,
    RequestId, RunId, ThreadCursor, ThreadId, ThreadKind, text::utf16_len,
};
use tokio::sync::{broadcast, mpsc, oneshot};

use crate::api::{CardUpdate, McpGrant, ReportOutcome, StreamingItem, ThreadLive};
use crate::engine::{EngineFactory, EngineSession};
use crate::stall::StallRecorder;
use crate::store::{Appended, StoreResult, ThreadStore};
use actor::Msg;
use sched::Scheduler;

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

/// The platform start-time probe: Windows sweeps cell profiles left by a crashed host, then runs
/// the AppContainer first-run probe (once per helper
/// SHA-256 and OS build, bounded by [crate::screen::win_sandbox::FIRST_RUN_PROBE_DEADLINE]);
/// Linux and macOS apply their sandbox inside the helper and start no probe.
fn platform_sandbox_probe() -> Option<SandboxProbeRunner> {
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
    pub idle_stop: Duration,
    /// How long a run waits on a retrying or silent model ([provider_wait::WaitBudgets]: GOAT 1's
    /// 10-minute retry budget and 15 minutes of silence after a connection retry; tests shorten
    /// them).
    pub provider_wait: provider_wait::WaitBudgets,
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
    /// Optional computer-use approval desk (C5-47: set when this host runs the real computer-use
    /// engine so `list_computer_use_apps`, `revoke_computer_use_app`, and `host_status.computerUseApps`
    /// are active).
    pub cua_desk: Option<Arc<crate::cua::desk::HostDesk>>,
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
    /// Optional headless server browser helper (`apps/browser-helper`) used as fallback when no
    /// Electron desktop screen relay is attached.
    pub browser_helper: Option<Arc<crate::screen::browser_helper::BrowserHelperClient>>,
    /// Whether `MemoryService::start_background` automatically downloads missing Bekko semantic
    /// model artifacts on startup. Defaults to `false` in `HostOptions::new` so unit/integration
    /// tests and fake-engine runs never hit the network; enabled by `server::start` for real
    /// production hosts unless `GOAT2_MEMORY_AUTO_DOWNLOAD=0` or `GOAT2_OFFLINE=1`.
    pub memory_auto_download: bool,
    /// Automatic runtime and server updates (S2/S3): None (tests and `HostOptions::new`) runs no
    /// loop; Some(service) runs it on a production host, `service` = it runs as the background
    /// service and may replace its own server ([production::apply_production_options]).
    pub auto_update_service: Option<bool>,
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
    /// Bytes of idle live thread rings the host keeps warm (PERF-P1-03, [live_residency]);
    /// past it the least recently used idle ones are dropped. Watched and running threads are
    /// never dropped. Defaults to [live_residency::LIVE_IDLE_BUDGET_BYTES]; tests shrink it.
    pub live_idle_budget_bytes: u64,
}

#[doc(hidden)]
pub type StartDispatchHook = Arc<
    dyn Fn(&ThreadId, &RunId) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>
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

    fn new_with_pressure_rollout(
        data_dir: PathBuf,
        host_generation: u64,
        ui_token: String,
        default_cwd: String,
        rollout: bool,
    ) -> Self {
        Self {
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
            idle_stop: Duration::from_secs(ENGINE_IDLE_STOP_SECS),
            provider_wait: provider_wait::WaitBudgets::default(),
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
            proposal_clock: Arc::new(chrono::Utc::now),
            secret_reader: None,
            passkey_backend: None,
            secret_clock: None,
            app_engine: None,
            phone_engine: None,
            shared_phone_daemon: None,
            cua_desk: None,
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
            browser_helper: None,
            memory_auto_download: false,
            auto_update_service: None,
            dev_data_dir: None,
            stop_unresponsive_after: Duration::from_secs(10),
            before_start_dispatch_hook: None,
            after_start_dispatch_arm_hook: None,
            live_idle_budget_bytes: live_residency::LIVE_IDLE_BUDGET_BYTES,
        }
    }

    pub(crate) fn child_budget_message(&self) -> String {
        format!(
            "this thread already runs {} children; wait for one to finish",
            self.max_children
        )
    }
}

/// What MCP callers and other threads may read about a thread without asking its actor.
#[derive(Debug, Clone, Default)]
pub struct Runtime {
    pub can_promote_to_steer: Option<bool>,
    pub kind: Option<ThreadKind>,
    pub parent: Option<ThreadId>,
    /// Bumped on every engine start or resume.
    pub process_generation: u64,
    pub session_alive: bool,
    pub active_run: Option<RunId>,
    /// Native turn when the engine has acknowledged it; MCP can also run during start.
    pub screen_turn_id: Option<String>,
    /// A stop or interrupt has reached the run. Cleared when the run ends or a new run is
    /// published; never cleared for the same run while it is stopping.
    pub stopping: bool,
    /// Engine-native subagents of this session still working (they outlive their turn and keep
    /// the engine; stopping the host ends them too).
    pub live_subagents: usize,
    /// A run is active or inputs are queued.
    pub busy: bool,
    /// `thread.report_result` for the active run.
    pub report: Option<(ReportOutcome, String)>,
    /// `user.send` kinds already sent in the active run.
    pub notified: HashSet<NotifyKind>,
    /// Final answer text of the active run so far.
    pub last_answer: String,
    /// The active run's scheduler slot, parked while the run waits on a child.
    pub run_slot: Option<Arc<sched::RunSlot>>,
    /// A write to the thread's log failed: no further write or run until the host restarts.
    /// In memory only (a restart clears it); served on the thread's card as `fenced`.
    pub fenced: Option<goat2_contracts::ThreadFence>,
    /// The active run waits on its model ([provider_wait]): in memory only, served on the
    /// thread's card as `providerWait`.
    pub provider_wait: Option<goat2_contracts::ProviderWait>,
    /// True when the latest run started solely from a non-terminal PR watch progress wake with no
    /// human steer (v1 `latestRunBackgroundWake`, `threadShellProjection.ts:528-543`). Served as
    /// wire-only `ThreadCard.backgroundWake`.
    pub latest_run_background_wake: bool,
    /// A queued start waits behind an active native turn (`startHold`): in memory only, served
    /// on the thread's card as `startHold`.
    pub start_hold: Option<goat2_contracts::RunStartHold>,
    /// Run currently awaiting `start_turn` / `start_continuation`, used to ignore lagging
    /// `StartHoldChanged(Some)` events after the start settles.
    pub start_hold_pending_run: Option<RunId>,
    /// Live engine session while `begin_run` awaits `start_turn` / `start_continuation`, so
    /// `stop_held_turn` and `stop_thread` reach the engine immediately without queueing behind
    /// the actor's inline start await.
    pub(crate) pending_start: Option<PendingStart>,
    /// An interrupt/stop was requested for an active run (`runStop`): in memory only, served on
    /// the thread's card as `runStop`.
    pub run_stop: Option<goat2_contracts::RunStopState>,
    /// A start in flight on an engine that reports TurnStarted: its run is published for the
    /// agent's GOAT calls only once the engine says the turn GOAT started is running.
    pub start_gate: Option<StartGate>,
    /// Server-provided screen binding hints derived from trusted `context_records` in the active
    /// run (and merged from trusted steered inputs). Never populated from untrusted display text.
    pub screen_binding_hints: crate::screen::ScreenBindingHints,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StartDispatchPhase {
    /// Registered before pre-start awaits (e.g. memory recall); `session.start_turn` has not
    /// been called yet.
    Preparing,
    /// Actor has armed dispatch and is calling / awaiting `session.start_turn` or
    /// `session.start_continuation`.
    Dispatching,
    /// Stop arrived while still `Preparing`; actor must skip `session.start_turn` completely.
    CancelledBeforeStart,
    /// Stop arrived while `Dispatching`.
    StopRequested,
}

#[derive(Clone)]
pub(crate) struct PendingStart {
    pub(crate) run_id: RunId,
    pub(crate) session: Arc<dyn goat2_engine_api::EngineSession>,
    pub(crate) stopped_by_person: Arc<std::sync::atomic::AtomicBool>,
    pub(crate) stop_notify: Arc<tokio::sync::Notify>,
    pub(crate) phase: StartDispatchPhase,
}

impl std::fmt::Debug for PendingStart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingStart")
            .field("run_id", &self.run_id)
            .field("phase", &self.phase)
            .field(
                "stopped_by_person",
                &self
                    .stopped_by_person
                    .load(std::sync::atomic::Ordering::SeqCst),
            )
            .finish()
    }
}

/// The binding of a starting run to the agent's GOAT calls, for engines whose
/// EngineSession::reports_turn_started is true (E-RACE, owner waiver 2026-11-29). Until the
/// engine's TurnStarted names this run, a call is held (bounded) instead of being counted for
/// it: during Codex's start guard an older turn GOAT stopped can still call GOAT with the same
/// engine-process token.
#[derive(Debug, Clone)]
pub struct StartGate {
    pub run_id: RunId,
    pub process_generation: u64,
    pub slot: Arc<sched::RunSlot>,
    pub state: Arc<tokio::sync::watch::Sender<GateState>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateState {
    /// The start is in flight and the engine has not said the turn runs.
    Waiting,
    /// TurnStarted named this run: it is the active run.
    Bound,
    /// The start ended without the turn running (declined, refused, unknown, finished first).
    Refused,
}

impl StartGate {
    pub fn current(&self) -> GateState {
        *self.state.borrow()
    }
}

/// Waiting becomes Refused; a bound gate stays bound. True when it changed.
fn refuse(state: &mut GateState) -> bool {
    if *state == GateState::Waiting {
        *state = GateState::Refused;
        true
    } else {
        false
    }
}

pub use goat2_host_engines::SigninLink;

/// Last sequence number given out, and each open link with the number it was set with.
type SigninLinks = (u64, HashMap<RequestId, (u64, SigninLink)>);

/// A finished child run, as delivered to waiters and the parent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildOutcome {
    pub child_thread_id: ThreadId,
    pub child_run_id: Option<RunId>,
    pub status: ChildResultStatus,
    pub summary: String,
    pub cursor: ThreadCursor,
}

/// A parent run blocked on a child (`thread.start {mode: wait}` or `thread.wait`).
pub struct Waiter {
    caller_thread: ThreadId,
    pub parent_run: RunId,
    pub tx: oneshot::Sender<ChildOutcome>,
    detached: Arc<std::sync::atomic::AtomicBool>,
    deliver_if_detached: bool,
}

/// A running engine process: (process generation, session).
pub type LiveSession = (u64, Arc<dyn EngineSession>);

struct LiveThread {
    tx: broadcast::Sender<ThreadLive>,
    streaming: Vec<StreamingText>,
    running_items: HashMap<ItemId, Arc<goat2_contracts::TurnItem>>,
    /// Items of the current run whose stream ended ([Host::stream_done]): a late delta for one
    /// (a driver's trailing delta after the item completed) is dropped, never starting a new
    /// stream after the item.completed. Cleared with the streams at the run's end
    /// ([Host::stream_clear]); deltas of an ended run are dropped by the actor (turn check).
    ended: std::collections::HashSet<ItemId>,
    /// Its latest watch or creation ([live_residency::next_use]): idle entries over the budget
    /// go least recently used first.
    last_use: u64,
}

/// Text of an unfinished item, with where its item began: the log head and the time of its first
/// delta (a side chat places it among the parent's messages, side_chat.rs).
///
/// A stream is live while it is in its thread's [LiveThread::streaming]. It leaves that list
/// BEFORE the line that ends it is appended (stream_done before the item's item.completed,
/// stream_clear before the run's cut items and run.finished, actor.rs), so a subscriber that
/// finds it live ([Host::live_streams]) and sends its text sends it before that line. Command and
/// file-change output streams are never persisted (no item.completed is written for them); they
/// only leave the live list at the run's end.
#[derive(Clone)]
struct StreamingText {
    item_id: ItemId,
    /// Host-unique ([STREAM_IDS]): what a subscriber asks [Host::live_streams] about.
    stream: u64,
    kind: ContentStreamKind,
    /// The stream from `base` on: all of it, except a `command_output` item keeps its last
    /// [goat2_contracts::limits::COMMAND_OUTPUT_TAIL_UTF16] units (v1 CommandOutputHub.ts).
    text: String,
    /// UTF-16 units of the whole stream so far: the next append's offset.
    units: u64,
    /// UTF-16 units dropped before `text`.
    base: u64,
    /// When it was last written, for the live command limit (least recently written loses its
    /// tail).
    written: u64,
    after_seq: u64,
    at: String,
}

/// Orders streaming writes host-wide ([StreamingText::written]).
static STREAM_WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Stream ids, host-wide and never reused while the host runs ([StreamingText::stream]).
static STREAM_IDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl StreamingText {
    /// Append `text` and keep a `command_output` item to its tail; returns the offset it went at.
    fn push(&mut self, text: &str) -> u64 {
        let offset = self.units;
        self.text.push_str(text);
        self.units += utf16_len(text);
        self.written = STREAM_WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if self.kind == ContentStreamKind::CommandOutput {
            let max = goat2_contracts::limits::COMMAND_OUTPUT_TAIL_UTF16 as u64;
            if self.units - self.base > max + crate::util::command_tail_slack() {
                self.base +=
                    crate::util::keep_utf16_tail(&mut self.text, self.units - self.base, max);
            }
        }
        offset
    }

    /// What a snapshot sends: at most the limit's tail, with its base.
    fn sendable(&self) -> (u64, &str) {
        if self.kind != ContentStreamKind::CommandOutput {
            return (self.base, &self.text);
        }
        let max = goat2_contracts::limits::COMMAND_OUTPUT_TAIL_UTF16 as u64;
        let (cut, dropped) = crate::util::utf16_tail(&self.text, self.units - self.base, max);
        (self.base + dropped, &self.text[cut..])
    }

    fn holds_command_tail(&self) -> bool {
        self.kind == ContentStreamKind::CommandOutput && !self.text.is_empty()
    }
}

/// At most [goat2_contracts::limits::COMMAND_OUTPUT_LIVE_MAX] streaming `command_output` items
/// keep a tail host-wide: past it the least recently written one drops its text (its length and
/// base stay, so later appends keep their offsets and a snapshot starts at its end).
fn bound_command_tails(live: &mut HashMap<ThreadId, LiveThread>) {
    loop {
        let tails = live
            .values()
            .flat_map(|t| t.streaming.iter())
            .filter(|s| s.holds_command_tail())
            .count();
        if tails <= goat2_contracts::limits::COMMAND_OUTPUT_LIVE_MAX {
            return;
        }
        let Some(oldest) = live
            .values_mut()
            .flat_map(|t| t.streaming.iter_mut())
            .filter(|s| s.holds_command_tail())
            .min_by_key(|s| s.written)
        else {
            return;
        };
        oldest.text.clear();
        oldest.base = oldest.units;
    }
}

fn disk_rank(
    value: (u64, u64),
    settings: &crate::pressure::Settings,
) -> (crate::pressure::Level, u64) {
    let sample = crate::pressure::Sample {
        disk_available_bytes: Some(value.0),
        disk_total_bytes: Some(value.1),
        ..Default::default()
    };
    (
        crate::pressure::classify(&sample, settings, 1.0).0,
        u64::MAX
            - ((value.0 as u128 * u64::MAX as u128 / value.1 as u128).min(u64::MAX as u128) as u64),
    )
}

struct DiskOverflow {
    key: goat2_fleet::probe::DiskVolumeKey,
    path: PathBuf,
    aliases: Vec<PathBuf>,
    since: std::time::SystemTime,
    sequence: Option<u64>,
    _hold: Option<sched::AdmissionHold>,
}

pub struct Inner {
    doorbell: OnceLock<crate::push::doorbell::Doorbell>,
    pub opts: HostOptions,
    /// Read-state re-sends (mark_read) of this process, one entry per thread with the newest cardSeq
    /// at its latest mark ([Host::read_refreshed_since]). Never evicted, so a subscriber away for any
    /// number of marks gets them all when it resumes; it holds at most one entry per thread.
    read_refreshes: Mutex<HashMap<ThreadId, u64>>,
    /// The repository key of each card folder, served on every card ([repository_keys]).
    pub(crate) repository_keys: repository_keys::RepositoryKeys,
    /// The latest storage cleanup report (P5-W, C5-37; worktree/storage.rs).
    pub storage_cleanup: crate::worktree::storage::StorageCleanup,
    /// The worktree snapshot ledger (worktree/snapshot.rs): one per host, so its lock covers every
    /// writer of `<data dir>/worktree-snapshots.json`.
    pub worktree_snapshots: crate::worktree::snapshot::SnapshotStore,
    pub store: Arc<dyn ThreadStore>,
    /// The private local artifact store when `artifacts_store_enabled` is on and it opened
    /// ([crate::artifacts]).
    pub(crate) artifacts: Option<goat2_host_store::artifacts::ArtifactStore>,
    /// Rendered artifact frames and their storage bridge (GOAT Artifacts P1-C), while the store is
    /// open.
    pub(crate) artifact_render:
        Option<Arc<goat2_host_assets::artifact_render::ArtifactRenderService>>,
    /// Committed artifact changes for `subscribe_artifacts` (GOAT Artifacts P1-B).
    pub(crate) artifact_updates: tokio::sync::broadcast::Sender<crate::api::ArtifactUpdate>,
    /// Serializes each artifact write with its publication, so subscribers see changes in commit
    /// order ([crate::mcp::artifacts]).
    pub(crate) artifact_write_order: std::sync::Mutex<()>,
    /// The approval gates' per-thread view of the log (gate_log.rs): a gated call reads only the
    /// lines written since the previous one.
    pub gate_logs: crate::gate_log::GateLogs,
    /// Title generations at once (thread_actions/title.rs): one, apart from the run start slots
    /// so a slow title never holds up a thread's start.
    pub title_jobs: Arc<tokio::sync::Semaphore>,
    /// Threads with a title job running (thread_actions/title.rs): a pending request whose job is
    /// gone (its completion could not be saved) is settled by the next request.
    pub title_running: Mutex<std::collections::HashSet<ThreadId>>,
    pub sched: Arc<Scheduler>,
    pub pressure: Arc<crate::pressure::Monitor>,
    pressure_now: tokio::sync::watch::Sender<crate::pressure::Snapshot>,
    /// The last machine reading and this machine's name and id, for the fleet feed (lane R-E).
    fleet_reading: Mutex<Option<goat2_fleet::Reading>>,
    disk_reader: disk_reader::DiskService,
    disk_volumes: Mutex<HashMap<goat2_fleet::probe::DiskVolumeKey, (PathBuf, u64, u64)>>,
    disk_aliases: Mutex<HashMap<PathBuf, goat2_fleet::probe::DiskVolumeKey>>,
    disk_versions: Mutex<HashMap<goat2_fleet::probe::DiskVolumeKey, u64>>,
    disk_retired: Mutex<HashMap<goat2_fleet::probe::DiskVolumeKey, u64>>,
    disk_overflow: Mutex<Option<DiskOverflow>>,
    disk_refresh: tokio::sync::Notify,
    pressure_refresh: Arc<tokio::sync::Notify>,
    disk_sequence_floor: std::sync::atomic::AtomicU64,
    resource_sampled: std::sync::atomic::AtomicBool,
    pressure_feed: Mutex<()>,
    /// This machine's work counters for the fleet feed (lane C's FleetMachineWork, R-C3): kept from card changes,
    /// one thread at a time. None until seeded from the stored cards (the feed then sends no counts).
    fleet_work: Mutex<Option<goat2_fleet::work::WorkCounter>>,
    /// This machine for the fleet feed: its MachineRef, or why the feed is off (device id unreadable).
    machine: OnceLock<Result<goat2_contracts::MachineRef, String>>,
    /// Remote machines' card links (R-D); unset = this host holds no remote cards.
    pub remote_links: OnceLock<Arc<crate::remote_links::RemoteLinks>>,
    /// This host's Pen service goat2 (R-D S14): stopped on shutdown.
    pub pen_service: OnceLock<tokio::task::JoinHandle<()>>,
    /// This host's embedded Raft control plane (`goat2-control`): stopped on shutdown.
    pub control_plane: OnceLock<Arc<crate::control_plane::ControlPlaneHandle>>,
    /// The test-only overflow trigger (set only under the mesh test switch).
    pub overflow_trigger: OnceLock<Arc<crate::ws::OverflowTrigger>>,
    /// The current Pen service run's member links (R-D S16): set while a run is in a mesh.
    pub pen_links: Arc<std::sync::Mutex<Option<Arc<crate::pen_links::PenLinks>>>>,
    /// Active UI/phone `subscribe_fleet*` observer count for Client-Gated Star.
    pub fleet_observers: Arc<std::sync::atomic::AtomicUsize>,
    /// Remote thread dispatch over Pen 2 (`/mesh/rpc`), scope bindings, and origin report routing.
    pub remote_dispatch: Arc<crate::mcp::remote_dispatch::RemoteDispatchService>,
    /// Remote update coordinator (canonical deduplication, auth checks, atomic rollback).
    pub remote_update: Arc<crate::remote_update::RemoteUpdateCoordinator>,
    /// Pluggable transport executor for remote update mutations (defaults to fail-closed unconfigured).
    pub remote_update_executor: Mutex<Arc<dyn crate::remote_update_dispatch::RemoteUpdateExecutor>>,
    /// Pluggable SSH transport for `ssh_host_prepare` / `ssh.host_prepare`.
    pub ssh_transport: Mutex<Arc<dyn crate::ssh::host_prepare::SshTransport>>,
    /// Add a machine over SSH (\`ssh_hosts_list\`, \`ssh_connect\`, \`ssh_forget\`): made on first use; holds the
    /// pending host-key reviews.
    pub ssh_connector: OnceLock<Arc<crate::ssh::connect::SshConnector>>,
    /// Tailscale and OS reads behind `identity_read` (tests install fakes; first call wins).
    pub identity_probes: OnceLock<Arc<dyn crate::identity::IdentityProbes>>,
    /// Whether GOAT 2 answers at a tailnet address, behind `tailnet_peers_list` (tests install fakes; first call wins).
    pub goat_probe: OnceLock<Arc<dyn crate::tailnet::GoatProbe>>,
    /// Code joins on both sides (code_join_start / finish / answer, host_status.codeJoins).
    pub code_joins: Arc<crate::code_join::CodeJoins>,
    /// Fleet-wide auto-updater coordinator (`fleet_update_check`, `fleet_update_apply`, `opencodex_sync`).
    pub fleet_updater: Mutex<Arc<crate::service::fleet_updater::FleetUpdater>>,
    /// This machine's paired phones (R-D phones slice 3b): set by the server from the data folder.
    pub phones: OnceLock<Arc<crate::phones::Phones>>,
    /// Automatic runtime and server updates for this machine (S2/S3); set when the production
    /// server starts its loop, or on first read of its state.
    pub auto_update: OnceLock<Arc<crate::service::auto_update::AutoUpdateRunner>>,
    /// The automatic-update loop, aborted at shutdown.
    pub auto_update_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// Identity alerts (refused mesh hellos), host memory only (R-D S16).
    pub identity_alerts: Arc<crate::pen_links::IdentityAlerts>,
    pub stall: StallRecorder,
    pub mcp_url: OnceLock<String>,
    pub cards_tx: broadcast::Sender<CardUpdate>,
    /// Relays the store's cards to `cards_tx` in cardSeq order ([card_forward]).
    pub card_forward: card_forward::CardForward,
    live: Mutex<HashMap<ThreadId, LiveThread>>,
    actors: Mutex<HashMap<ThreadId, mpsc::UnboundedSender<Msg>>>,
    pub runtime: Mutex<HashMap<ThreadId, Runtime>>,
    /// The workspace strategy each thread was started with (P5-W), for its preparation task.
    /// Memory only: a card left `preparing` without an entry was interrupted by a host stop.
    pub workspace_strategies: Mutex<HashMap<ThreadId, goat2_contracts::WorkspaceStrategy>>,
    /// What a start adds to its strategy that the contract does not carry (a fork's pinned
    /// snapshot of uncommitted changes). Memory only, like [Self::workspace_strategies].
    pub workspace_extras: Mutex<HashMap<ThreadId, crate::worktree::prepare::PrepareExtras>>,
    /// Running workspace preparation tasks (P5-W); shutdown aborts and awaits them, so no git
    /// or setup process outlives the host. An aborted preparation is settled at the next start.
    pub preparations: Mutex<HashMap<ThreadId, tokio::task::JoinHandle<()>>>,
    pub tokens: Mutex<HashMap<String, McpGrant>>,
    pub client_tokens: crate::auth::ClientTokenStore,
    /// Opt-in Remote MCP Connect (`mcp.trygoat.ai`) controller and outbound WS bridge.
    pub remote_mcp: Arc<remote_mcp_tunnel::RemoteMcpController>,
    pub screen: Arc<crate::screen::supervisor::Supervisor>,
    /// Host-authoritative cell replay journals for Universal Code Mode (`goat_run`).
    pub cell_journals: Arc<crate::screen::journal::CellJournalStore>,
    /// Persistent per-origin browser site notes (`site_notes.sqlite`) for `tab.note`.
    pub site_notes: Arc<crate::screen::site_notes::SiteNotesStore>,
    /// Ephemeral redacted code-cell script blobs (never persisted to `goat.jsonl`).
    pub ephemeral_scripts: Arc<crate::screen::journal::EphemeralScriptStore>,
    /// 2-layer capability probe & frozen `tools/list` decisions per `(thread_id, process_generation)`.
    pub code_mode_probes: Arc<crate::mcp::code_mode::CodeModeProbeStore>,
    /// Machine-level fail-closed OS sandbox probe state (`goat2-screen-cell`).
    pub sandbox_probe: Arc<crate::screen::win_sandbox::SandboxProbeState>,
    /// Per-turn shared `goat.task` counters enforcing `CODE_TASKS_PER_TURN_MAX` (8).
    pub turn_code_task_counts: Mutex<HashMap<ThreadId, Arc<std::sync::atomic::AtomicU32>>>,
    /// The desktop tab relay (P3-S slice 2a): its credential goes only to host.json.
    pub screen_relay: Arc<crate::screen::relay::TabRelay>,
    /// Unified tab port: desktop relay when attached, headless `@goat2/browser-helper` fallback otherwise.
    pub tab_port: Arc<crate::screen::browser_helper::FallbackTabPort>,
    /// Live GOAT browser preview frames hub (`subscribe_preview_frames` with `surface: "browser"`).
    pub browser_preview_frames: Arc<crate::screen::live_frames::BrowserLiveFramesHub>,
    pub approval_values: Arc<crate::secrets::approval_values::ApprovalValues>,
    pub waiters: Mutex<HashMap<ThreadId, Vec<Waiter>>>,
    /// Children started with `mode: wait` by a run, kept until the run ends: Stop or interrupt
    /// of that run stops them even after the wait call timed out (v1 task mode).
    pub wait_mode: Mutex<HashMap<RunId, HashSet<ThreadId>>>,
    /// The caller's own children whose wait a person's follow-up promoted to the background, per
    /// parent run. The wait call returned, but the child is still that run's work (the person
    /// never chose to keep it running): Stop of the run (the Stop button, a parent's thread.stop)
    /// or a failed run stops it like a wait-mode child (owner 2026-12-06). A person's interrupting
    /// message and a normal run end forget it, and the child runs on in the background.
    pub(crate) promoted_waits: Mutex<HashMap<RunId, HashSet<ThreadId>>>,
    pub(crate) inflight_waits: Mutex<wait_promotion::WaitPromotionHub>,
    /// Child slots reserved by in-flight starts, per parent (atomic cap check).
    pub child_reservations: Mutex<HashMap<ThreadId, usize>>,
    /// Serializes follow-up child.started read-check-append across MCP and direct human sends.
    pub child_registrations: Mutex<()>,
    /// Per-thread run fence: a run ends and MCP writes for that run commit under this lock, so
    /// a write either lands inside its run or is refused.
    fences: Mutex<HashMap<ThreadId, Arc<tokio::sync::Mutex<()>>>>,
    pub sessions: Mutex<HashMap<ThreadId, LiveSession>>,
    /// P0-01.8: live sessions whose memory withdrawal is pending or failed ([memory_withdraw]).
    pub memory_withdrawals: memory_withdraw::MemoryWithdrawals,
    /// Set (under the `sessions` lock) when the host shuts down: an engine that finishes starting
    /// after that is shut down instead of registered.
    pub shutting_down: std::sync::atomic::AtomicBool,
    worktree_adoption_started: std::sync::atomic::AtomicBool,
    /// Engine starts admitted before shutdown that are not registered or discarded yet (also
    /// those still waiting for a start slot), by start id. Changed under the `sessions` lock
    /// together with `shutting_down`: shutdown waits for them within its budget and kills the
    /// process group of any that did not end.
    starting: Mutex<HashMap<u64, StartInFlight>>,
    start_seq: std::sync::atomic::AtomicU64,
    starts_settled: tokio::sync::Notify,
    pub bots: Mutex<Vec<BotProfile>>,
    pub bot: crate::bot::BotState,
    /// The open decision items every `subscribe_inbox` reads ([inbox_feed]).
    pub inbox_feed: inbox_feed::InboxFeed,
    pub dedupe: Mutex<commands::DedupeCache>,
    /// Threads whose queued messages are held by a Stop (persisted to `<dataDir>/held-queues.json`
    /// so queued work does not auto-execute across a host restart).
    held_queues: Mutex<HashSet<ThreadId>>,
    /// Commands that run without the command lock and have not answered yet, by
    /// clientRequestId: a repeat waits for the running one's reply.
    pub(crate) in_flight: Mutex<HashMap<String, commands::InFlight>>,
    pub(crate) fork_cleanup_claims: Mutex<HashMap<String, tokio::sync::watch::Receiver<bool>>>,
    pub(crate) command_lock: command_lock::CommandLock,
    /// One bot reconciliation pass at a time (see [crate::bot::models]).
    pub(crate) bot_reconcile_lock: tokio::sync::Mutex<()>,
    pub(crate) change_fences: Mutex<HashMap<ThreadId, std::sync::Weak<tokio::sync::Mutex<()>>>>,
    pub memory_warned: Mutex<HashSet<(ThreadId, u64)>>,
    /// Terminals in herdr-core (lane P3-T); connects on first use.
    pub terminals: Arc<crate::terminal::TerminalService>,
    /// Simulator/emulator device service and serve-sim proxy hub.
    pub devices: Arc<crate::device::DeviceService>,
    /// Process-local HMAC-SHA256 secret signing MCP `terminal.*` handles and cursors (v1
    /// `AgentTerminalTokens.ts`); never persisted or logged.
    pub(crate) terminal_token_secret: [u8; 32],
    /// The agent cursor (lane P3-K): phases owned by the host, coalesced to the `agent_cursor`
    /// frame of each thread's subscribers.
    pub cursor: Arc<crate::cursor::CursorHub>,
    pub cursor_phases: crate::cursor::ScreenCursorPhases,
    /// Turn checkpoints and the Changes tab's diffs (lane P3-D).
    pub checkpoints: Arc<crate::checkpoint::CheckpointService>,
    /// Forge, PR, and local Git actions coordinator (lane P3-G).
    pub forge: Arc<crate::forge::host::ForgeHost>,
    pub(crate) pr_watch_lock: tokio::sync::Mutex<()>,
    pub(crate) pr_watch_cache: Mutex<HashMap<ThreadId, Vec<pr_watch::WatchCardState>>>,
    /// What the pull request watch sweeps last read, kept in memory (pr_watch/reads.rs).
    pub(crate) pr_watch_reads: Mutex<pr_watch::ReadState>,
    /// Threads whose pending pull request watch updates are being sent (one send at a time), and
    /// whether another send was asked for meanwhile (the running one then goes again).
    pub(crate) pr_watch_flushing: Mutex<HashMap<ThreadId, bool>>,
    /// Files a thread keeps for its frames and the URLs that serve them (P3-R).
    pub assets: Arc<crate::assets::AssetService>,
    /// Attachment uploads (C5-36): upload records, the PUT and send_input's resolution.
    pub uploads: Arc<crate::assets::uploads::AttachmentUploads>,
    /// Outside MCP clients' reply inboxes (lane goat2_mcp_reply_delivery S3), on the clock started at
    /// [Inner::reply_inbox_clock]; its delivery ids carry an epoch chosen at each start.
    pub(crate) reply_inbox: Mutex<crate::api::ReplyInbox>,
    pub(crate) reply_inbox_clock: Instant,
    /// Durable per-session external MCP bidirectional mailboxes (`<data_dir>/external_mailboxes.sqlite`).
    pub(crate) external_mailboxes: Arc<external_mailbox::ExternalMailboxStore>,
    /// html.render references kept per thread so a row whose engine lost the result still gets
    /// its page (html_render/recover.rs; v1 recordHtmlRender / takeHtmlRender).
    pub html_renders: crate::html_render::recover::Recorded,
    /// Live hydration and FIFO recovery for `goat_run` and `goat_screen_run` timeline rows.
    pub cell_recovery: crate::mcp::cell_recover::CellRecovery,
    /// Sign-in links of open `signin` requests, by request. Memory only (see [SigninLink]).
    /// With the order each link was set in (a refreshed link counts as new).
    signin_links: Mutex<SigninLinks>,
    /// Provider instances, probes and the `providers` list (docs/part2/provider-wire.md).
    pub providers: Arc<crate::providers::Providers>,
    /// Projects in `<dataDir>/projects.json` (lane P5-P), or why the file could not be opened (it is
    /// then never written; the `projects` feed answers with the reason).
    pub projects: Result<Arc<crate::projects::Projects>, String>,
    pub(crate) project_clones: Arc<crate::projects::ProjectCloneTracker>,
    /// Project lifecycle scripts (`runOnSettle` dedupe + `runAsCheck` observed check ledger, lane P5-P).
    pub project_scripts: Arc<crate::projects::ProjectScripts>,
    /// <dataDir>/settings.json (subscribe_settings / update_settings).
    pub settings: Arc<crate::settings::SettingsStore>,
    /// Connections on this network (docs/design/pen-lan-off.md): the Pen service applies it, host_status shows it.
    pub lan: Arc<goat2_host_kit::lan_switch::LanSwitch>,
    /// Live host-wide computer-use emergency stop control state broadcast to UI connections.
    pub computer_use_state: tokio::sync::watch::Sender<goat2_contracts::ComputerUseControlState>,
    /// <dataDir>/settings/{client,keybindings}.json (appearance theme, machine color, keybindings).
    pub appearance: Arc<crate::appearance::AppearanceStore>,
    /// Host-managed global skills directory (`<dataDir>/skills`, W4-3).
    pub skills: crate::skills::GlobalSkills,
    /// External MCP server secret store (`<dataDir>/secrets`, W4-3), or why opening it failed.
    pub mcp_servers: Result<Arc<crate::mcp_servers::McpServerStore>, String>,
    /// Password-manager reference reader for external MCP server `SecretReference` slots and
    /// `AnswerSecretRequest` reference answers (`OnePasswordReader` by default, or test override).
    pub secret_reader: Arc<dyn crate::secrets::ReferenceReader>,
    /// Host-owned OS passkey backend (`default_passkey_backend()` by default, or test override).
    pub passkey_backend: Arc<dyn crate::secrets::PasskeyBackend>,
    /// Clock used by [Self::secret_requests] and secret request expiry checks.
    pub secret_clock: crate::secrets::Clock,
    /// Host-owned secure-input service (`<dataDir>/secrets`, Blocker S6 / docs/structure/71 I-3),
    /// initialized right after `Inner` is wrapped in `Arc` so its ledger holds only `Weak<Inner>`.
    pub secret_requests: OnceLock<Result<Arc<crate::secrets::SecretRequests>, String>>,
    /// Broadcast wakeup for waiting `handoff.create` callers (`Some(thread_id)` on resolution or
    /// run end; `None` on host shutdown).
    pub secret_events: broadcast::Sender<Option<ThreadId>>,
    /// Slack channel runtime (S4a, `crate::channels::slack_runtime`), opened at host start; None
    /// before start or when its state could not open.
    pub(crate) slack: Mutex<Option<Arc<crate::channels::slack_runtime::SlackRuntime>>>,
    /// In-flight `AnswerSecretRequest` counts by `(thread_id, request_id)` so a waiting
    /// `handoff.create` never reads `saved_ref` before `SecretRequests::answer` clears
    /// `unconfirmed`.
    secret_answers_in_flight: Mutex<HashMap<(ThreadId, RequestId), usize>>,
    /// ACP registry agents: catalog, URL sign-ins waiting for consent, per-agent factories.
    pub acp_registry: OnceLock<crate::engine::acp::RegistrySource>,
    /// The thread search index (`search.sqlite`, lane P5-S); set once at start.
    pub search: OnceLock<Arc<crate::search::SearchIndex>>,
    /// Markdown-first memory store & Pen 2 memory sync service (Lane MS-H).
    pub memory: Arc<crate::memory::MemoryService>,
    /// Non-blocking incremental Usage Ledger service.
    pub usage_ledger: Arc<crate::providers::usage_ledger::UsageLedgerService>,
    /// Persistent scheduled tasks (interval, fixed_time, webhook) and background ticker.
    pub scheduled_tasks: Arc<crate::scheduled_tasks::ScheduledTaskService>,
    /// Host health, structured `host.jsonl` diagnostics ring, stray process monitor, and storage
    /// consent guard (CORE-P6-H1).
    pub diagnostics: Option<crate::diagnostics::HostDiagnostics>,
    /// Per-server MCP telemetry (PERF-P0-09): sessions' servers, tool calls, and on request the
    /// servers' processes. Read-only; shown in the diagnostics snapshot.
    pub mcp_telemetry: Arc<crate::diagnostics::McpTelemetry>,
    engine_groups_hook: Mutex<EngineGroupsNotifier>,
    /// Actor and background tasks, aborted on shutdown so the host (and the store lock) drops.
    tasks: Mutex<Vec<tokio::task::AbortHandle>>,
    /// Merge commands must finish their blocking receipt operations before shutdown returns.
    merge_tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    shutdown_lock: tokio::sync::Mutex<()>,
    #[cfg(test)]
    merge_shutdown: tokio::sync::Notify,
    #[cfg(test)]
    pub(crate) adoption_done: Arc<tokio::sync::Notify>,
    /// Per-thread lock held from a log write until its lines and card are broadcast, so live
    /// subscribers (whose cursor skips anything at or below the last seq they sent) see one
    /// thread's lines in seq order whichever task wrote them (actor, commands, auto-settle).
    publish_order: Mutex<HashMap<ThreadId, Arc<Mutex<()>>>>,
    /// The keyed-record store (`<dataDir>/mcp-keys/`), opened on first use and shared by the
    /// MCP router and the host's commands.
    keys: Mutex<Option<crate::mcp::keys::KeysHandle>>,
    /// The last reason the keys store was refused, so the host reports each reason once.
    keys_refusal: Mutex<Option<String>>,
    /// Serializes person-only Dev-to-Nightly/Release import and offer-dismiss writes.
    pub(crate) dev_import_lock: Mutex<()>,
}

fn project_card_pull_requests(
    linked: &[crate::forge::host::LinkedPullRequest],
    watches: &[pr_watch::WatchCardState],
    limit: Option<usize>,
) -> Vec<goat2_contracts::ThreadCardPullRequest> {
    let iter = linked.iter().take(limit.unwrap_or(usize::MAX));
    iter.map(|entry| {
        let s = &entry.summary;
        let watch = watches.iter().find(|w| {
            w.number == s.number
                && w.host.eq_ignore_ascii_case(&s.host)
                && w.repository.eq_ignore_ascii_case(&s.repository)
        });
        goat2_contracts::ThreadCardPullRequest {
            host: s.host.clone(),
            repository: s.repository.clone(),
            number: s.number,
            url: s.url.clone(),
            state: s.state.clone(),
            title: goat2_contracts::text::clamp_chars(
                &s.title,
                goat2_contracts::limits::CARD_TITLE_MAX_CHARS,
            ),
            head_branch: s.head_branch.clone(),
            base_branch: s.base_branch.clone(),
            is_draft: s.is_draft,
            updated_at: s.updated_at.clone(),
            merged_at: s.merged_at.clone(),
            closed_at: s.closed_at.clone(),
            linked_at: entry.linked_at.clone(),
            review_decision: s.review_decision.clone(),
            checks_state: s.checks_state.clone(),
            mergeability: s.mergeability.clone(),
            watching: watch.is_some(),
            watch_holding: watch.is_some_and(|w| w.holding),
            watch_started_at: watch.and_then(|w| w.started_at.clone()),
        }
    })
    .collect()
}

impl Inner {
    /// [Host::with_fence]: the stored card with the thread's in-memory fence, provider wait,
    /// background wake flag, and compact linked pull request / watch state overlaid.
    pub(crate) fn with_fence(
        &self,
        mut card: goat2_contracts::ThreadCard,
    ) -> goat2_contracts::ThreadCard {
        let (fenced, provider_wait, start_hold, run_stop, background_wake, can_promote_to_steer) = {
            let runtime = self.runtime.lock().expect("runtime");
            let rt = runtime.get(&card.id);
            (
                rt.and_then(|rt| rt.fenced.clone()),
                rt.and_then(|rt| rt.provider_wait.clone()),
                rt.and_then(|rt| rt.start_hold.clone()),
                rt.and_then(|rt| rt.run_stop.clone()),
                rt.is_some_and(|rt| rt.latest_run_background_wake),
                rt.and_then(|rt| rt.can_promote_to_steer),
            )
        };
        card.fenced = fenced;
        card.provider_wait = provider_wait;
        card.start_hold = start_hold;
        card.run_stop = run_stop;
        card.background_wake = background_wake;
        if card.machine.is_none() {
            card.can_promote_to_steer = can_promote_to_steer;
        }
        if card.machine.is_none() {
            let linked = self.forge.linked_thread_prs(&card.id);
            if linked.is_empty() {
                card.pull_requests = None;
            } else {
                let watches = self
                    .pr_watch_cache
                    .lock()
                    .expect("pr watch cache")
                    .get(&card.id)
                    .cloned()
                    .unwrap_or_default();
                let projected = project_card_pull_requests(
                    &linked,
                    &watches,
                    Some(goat2_contracts::limits::CARD_PULL_REQUESTS_MAX),
                );
                card.pull_requests = Some(projected);
            }
        }
        // The repository key of the card's folder ([repository_keys]), never stored. A card relayed from
        // another machine keeps the key its owner served: its folder is on that machine.
        if card.machine.is_none() {
            card.repository_key = self.repository_keys.key_for(&card);
            card.checkout = self.repository_keys.checkout_for(&card);
        }
        // A launch from another machine recorded before the device-id fix names its launcher by the Pen 2 node id;
        // served, it names it by the device id this host bound to that node, the id every client holds the
        // launcher's cards by (never stored; routing reads the stored card and the origin binding).
        if card.machine.is_none()
            && let Some(by) = card.launched_by.as_mut()
            && let Some(env) = by.environment_id.as_ref()
            && let Some(device) = crate::mcp::remote_dispatch::bound_origin_environment_id(
                &self.pen_links,
                env.as_str(),
            )
        {
            by.environment_id = Some(device);
        }
        card
    }

    /// Every stored card with its fence overlaid.
    fn cards_with_fence(&self) -> Vec<goat2_contracts::ThreadCard> {
        self.store
            .cards()
            .into_iter()
            .map(|card| self.with_fence(card))
            .collect()
    }
}

/// Called with (snapshot seq, live engine process groups). The seq is assigned under the same
/// lock the groups are read under, so a higher seq is always a later snapshot.
type EngineGroupsHook = Box<dyn Fn(u64, Vec<i32>) + Send + Sync>;

struct EngineGroupsNotifier {
    hook: Option<EngineGroupsHook>,
    seq: u64,
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.project_clones.shutdown();
    }
}

/// Names memory files after the host's projects, threads and bots (MEM-V25-P1). Holds the host
/// weakly: the memory service it is installed on lives inside it.
struct HostMemoryLabels(std::sync::Weak<Inner>);

impl crate::memory::MemoryLabelResolver for HostMemoryLabels {
    fn project_names(&self) -> Vec<(String, String)> {
        let Some(inner) = self.0.upgrade() else {
            return Vec::new();
        };
        let Ok(projects) = &inner.projects else {
            return Vec::new();
        };
        projects
            .list(false)
            .into_iter()
            .map(|p| (p.id.as_str().to_owned(), p.title.as_str().to_owned()))
            .collect()
    }

    fn thread_title(&self, thread_id: &str) -> Option<String> {
        let inner = self.0.upgrade()?;
        inner
            .store
            .card(&ThreadId::new(thread_id))
            .map(|card| card.title)
    }

    fn bot_name(&self, bot_id: &str) -> Option<String> {
        let inner = self.0.upgrade()?;
        let bots = inner.bots.lock().unwrap_or_else(|p| p.into_inner());
        bots.iter()
            .find(|bot| bot.bot_id.as_str() == bot_id)
            .map(|bot| bot.name.clone())
    }
}

/// The host. Cheap to clone.
#[derive(Clone)]
pub struct Host {
    pub inner: Arc<Inner>,
}

/// Tracks an in-flight `AnswerSecretRequest` execution and wakes waiting `handoff.create` callers
/// once the answer has finished confirming (or failed/dropped).
pub(crate) struct SecretAnswerGuard {
    host: Host,
    key: (ThreadId, RequestId),
}

impl Drop for SecretAnswerGuard {
    fn drop(&mut self) {
        let mut in_flight = self
            .host
            .inner
            .secret_answers_in_flight
            .lock()
            .expect("secret answers in flight");
        if let Some(count) = in_flight.get_mut(&self.key) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                in_flight.remove(&self.key);
            }
        }
        drop(in_flight);
        self.host.notify_secret_request(&self.key.0);
    }
}

/// The providers' secrets file as the ACP registry's sign-in values store.
struct SignInValues(std::sync::Weak<Inner>);

impl SignInValues {
    fn host(&self) -> Result<Host, String> {
        let inner = self
            .0
            .upgrade()
            .ok_or_else(|| "GOAT 2 is stopping.".to_owned())?;
        Ok(Host { inner })
    }
}

impl crate::engine::acp::SignInEnvironment for SignInValues {
    fn store(
        &self,
        instance_id: &str,
        values: std::collections::BTreeMap<String, String>,
    ) -> Result<(), String> {
        let host = self.host()?;
        host.inner
            .providers
            .store_sign_in_environment(&host, instance_id, values)
    }
    fn forget(&self, instance_id: &str) -> Result<Vec<String>, String> {
        let host = self.host()?;
        host.inner
            .providers
            .forget_sign_in_environment(&host, instance_id)
    }
}

struct RegistryUsage(std::sync::Weak<Inner>);

impl crate::engine::acp::RegistryUsageSink for RegistryUsage {
    fn usage_epoch(&self, instance_id: &str) -> u64 {
        self.0
            .upgrade()
            .map_or(0, |inner| inner.providers.usage_epoch(instance_id))
    }
    fn record(&self, epoch: u64, usage: goat2_contracts::ProviderUsageSnapshot) {
        if let Some(inner) = self.0.upgrade() {
            let host = Host { inner };
            host.inner.providers.record_probe_usage(&host, epoch, usage);
        }
    }
    fn clear(&self, instance_id: &str, epoch: u64) {
        if let Some(inner) = self.0.upgrade() {
            let host = Host { inner };
            host.inner
                .providers
                .clear_probe_usage(&host, instance_id, epoch);
        }
    }
}

impl Host {
    /// Build the host with one engine factory, registered as the `codex` driver (tests, and the
    /// host until more drivers are built in). See [Host::open_with_factories].
    pub fn open(
        opts: HostOptions,
        store: Arc<dyn ThreadStore>,
        engine: Arc<dyn EngineFactory>,
        stall: StallRecorder,
    ) -> StoreResult<Self> {
        Self::open_with_factories(
            opts,
            store,
            std::collections::BTreeMap::from([("codex".to_owned(), engine)]),
            stall,
        )
    }

    pub fn watch_project_clones(
        &self,
    ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
        self.inner.project_clones.subscribe()
    }

    pub fn start_project_clone(
        &self,
        req: crate::projects::StartProjectCloneRequest,
    ) -> Result<goat2_contracts::ProjectCloneStarted, Box<goat2_contracts::CommandError>> {
        self.inner.project_clones.start(req)
    }

    pub async fn cancel_project_clone(
        &self,
        id: &str,
    ) -> goat2_contracts::ProjectCloneActionResult {
        self.inner.project_clones.cancel(id).await
    }

    /// Build the host and settle the previous generation's runs (PRD runtime.md "재시작").
    /// `factories`: driver kind (v1 `ProviderDriverKind` slug) -> its factory; a thread's
    /// engine starts through the factory of its provider instance's driver.
    /// Call [Host::set_mcp_url] before any engine starts, then [Host::start_background].
    pub fn open_with_factories(
        opts: HostOptions,
        store: Arc<dyn ThreadStore>,
        factories: std::collections::BTreeMap<String, Arc<dyn EngineFactory>>,
        stall: StallRecorder,
    ) -> StoreResult<Self> {
        let (cards_tx, _) = broadcast::channel(CARDS_TX_CAPACITY);
        // Bounded folder probes (fs_gate, layer 0) report a folder that stopped answering here.
        goat2_host_worktree::fs_gate::on_not_responding(|path| {
            tracing::warn!(
                path = %path.display(),
                timeout_secs = goat2_host_worktree::fs_gate::PROBE_TIMEOUT.as_secs(),
                "workspace folder is not responding; its requests fail fast until it answers"
            );
        });
        let bot_model_policy = opts
            .bot_model_policy
            .unwrap_or_else(crate::bot::model_policy::enabled_from_env);
        let providers = Arc::new(crate::providers::Providers::open(&opts.data_dir, factories));
        let projects = crate::projects::Projects::open(
            crate::projects::ProjectsOptions::for_data_dir(&opts.data_dir),
        )
        .map(Arc::new)
        .map_err(|e| {
            tracing::warn!(error = %e, "projects.json is not available");
            e.to_string()
        });
        let project_clones = crate::projects::ProjectCloneTracker::new(
            projects.clone(),
            opts.data_dir.clone(),
            opts.clone_allowed_roots.clone(),
            opts.clone_git_bin.clone(),
        );
        let project_scripts = Arc::new(crate::projects::ProjectScripts::open(&opts.data_dir));
        let settings = Arc::new(crate::settings::SettingsStore::open(&opts.data_dir));
        let appearance = Arc::new(crate::appearance::AppearanceStore::open(&opts.data_dir));
        let initial_settings = settings.get();
        let _ = std::fs::create_dir_all(&opts.data_dir);
        let persistent_environment_id =
            goat2_fleet::identity::device_id(&opts.data_dir, || uuid::Uuid::new_v4().to_string())
                .unwrap_or_else(|_| format!("host-{}", opts.host_generation));
        let artifacts = crate::artifacts::open_store(
            opts.artifacts_store_enabled
                .unwrap_or_else(crate::artifacts::enabled_from_env),
            &opts.data_dir,
            &persistent_environment_id,
        );
        let memory = crate::memory::MemoryService::open(
            opts.data_dir.clone(),
            persistent_environment_id.clone(),
            initial_settings.memory_enabled,
            initial_settings.memory_sync_enabled,
        )
        .map_err(|e| crate::store::StoreError::Io(std::io::Error::other(e.to_string())))?;
        memory.set_auto_download_on_startup(opts.memory_auto_download);
        memory.update_settings_v2(
            initial_settings.memory_enabled,
            initial_settings.memory_sync_enabled,
            initial_settings.memory_episodic_retention,
            initial_settings.memory_dream_enabled,
            initial_settings.memory_dream_require_l1_approval,
            initial_settings.memory_semantic_enabled,
        );
        let scheduled_tasks = crate::scheduled_tasks::ScheduledTaskService::open(
            &opts.data_dir,
            opts.schedule_clock.clone(),
        )
        .map_err(|e| crate::store::StoreError::Io(std::io::Error::other(e.to_string())))?;
        let skills = crate::skills::GlobalSkills::for_data_dir(&opts.data_dir);
        let secret_reader: Arc<dyn crate::secrets::ReferenceReader> =
            opts.secret_reader.clone().unwrap_or_else(|| {
                Arc::new(crate::secrets::OnePasswordReader::from_data_dir(
                    &opts.data_dir,
                ))
            });
        let passkey_backend: Arc<dyn crate::secrets::PasskeyBackend> = opts
            .passkey_backend
            .clone()
            .unwrap_or_else(crate::secrets::default_passkey_backend);
        let secret_clock = opts
            .secret_clock
            .clone()
            .unwrap_or_else(crate::secrets::system_clock);
        let (secret_events, _) = broadcast::channel(256);
        let app_engine = opts.app_engine.clone();
        let phone_engine = opts.phone_engine.clone();
        let initial_cua_state = app_engine
            .as_ref()
            .map_or_else(Default::default, |e| e.control_state());
        let (computer_use_state, _) = tokio::sync::watch::channel(initial_cua_state);
        if let Some(engine) = &app_engine {
            let tx = computer_use_state.clone();
            engine.set_control_state_observer(Arc::new(move |state| {
                let _ = tx.send_replace(state);
            }));
        }
        let screen_relay = Arc::new(crate::screen::relay::TabRelay::new());
        screen_relay.set_environment(crate::screen::relay::LOCAL_SCREEN_ENVIRONMENT_ID.into());
        let tab_port = Arc::new(crate::screen::browser_helper::FallbackTabPort::new(
            screen_relay.clone(),
            opts.browser_helper.clone(),
        ));
        let browser_preview_frames = opts.browser_preview_frames.clone().unwrap_or_else(|| {
            crate::screen::live_frames::BrowserLiveFramesHub::from_tabs(tab_port.clone())
        });
        let mcp_servers = crate::mcp_servers::McpServerStore::open(&opts.data_dir)
            .map(Arc::new)
            .map_err(|e| {
                tracing::warn!(
                    kind = e.kind(),
                    "secrets store for external MCP servers is not available"
                );
                e.to_string()
            });
        let terminals = Arc::new(crate::terminal::TerminalService::new(
            opts.terminal_config.clone().unwrap_or_else(|| {
                crate::terminal::TerminalConfig::from_env(opts.data_dir.clone())
            }),
        ));
        // GOAT 1 #3690: a terminal open holds its folder shared (the worktree lease), so it never
        // starts in a folder a restore or removal holds, and neither starts while it opens.
        terminals.set_open_guard(Arc::new(|folder: &std::path::Path| {
            crate::worktree::lease::try_share(folder)
                .map(|hold| Box::new(hold) as Box<dyn std::any::Any + Send>)
                .map_err(|reason| format!("A terminal cannot open in this folder now: {reason}."))
        }));
        // goat2_win_store_write_gate decision 2: the TUI marker in a thread folder is written
        // under the thread store's write gate. The gate holds the store weakly: the terminal
        // service can outlive the host, and the store (and its store.lock) must not; once the
        // store is gone the gate refuses.
        {
            let store = Arc::downgrade(&store);
            terminals.set_thread_write_gate(Arc::new(
                move |thread: &str, write: &mut dyn FnMut()| {
                    store.upgrade().is_some_and(|store| {
                        store
                            .with_thread_write_gate(&ThreadId::from(thread), &mut |_| write())
                            .is_ok()
                    })
                },
            ));
        }
        let devices = match opts.shared_phone_daemon.clone() {
            Some(daemon) => crate::device::DeviceService::new_with_shared_phone_daemon(
                opts.data_dir.clone(),
                opts.ui_token.clone(),
                daemon,
            ),
            None => crate::device::DeviceService::new(opts.data_dir.clone(), opts.ui_token.clone()),
        };
        let mut terminal_token_secret = [0u8; 32];
        rand::RngCore::fill_bytes(&mut rand::rng(), &mut terminal_token_secret);
        let cursor = crate::cursor::CursorHub::new();
        // `screen/child.rs`, `Host::set_agent_cursor_enabled`, and `Host::finish_cursor_run`
        // sync `cursor_phases.native_overlay_enabled()` to `app_engine` directly; avoid spawning
        // a duplicate/racy async `set_agent_cursor_enabled` task from the `overlay_only` sink.
        let cursor_phases = cursor.phases();
        if let Some(engine) = &app_engine {
            engine
                .clone()
                .attach_cursor_hub(&cursor, cursor_phases.clone());
        }
        let checkpoints = crate::checkpoint::CheckpointService::new(opts.data_dir.clone());
        // GOAT 1 #3703: a file restore holds the workspace lease's restore hold.
        checkpoints.set_folder_claim(Arc::new(|folder: &std::path::Path| {
            crate::worktree::lease::try_restore(folder)
                .map(|hold| Box::new(hold) as Box<dyn std::any::Any + Send>)
                .map_err(str::to_owned)
        }));
        // goat2_win_store_write_gate decision 2: checkpoints/ in a thread folder is written under
        // the thread store's write gate. Weakly held, like the terminals' gate: Host::shutdown
        // waits for and stops the checkpoint service's end-of-run seals before the store goes
        // (CheckpointService::shutdown), and a seal that still ran after its host lost the store
        // would stop at its next side effect (the host-alive probe) and write nothing.
        {
            let store = Arc::downgrade(&store);
            let alive = store.clone();
            checkpoints.set_host_alive(Arc::new(move || alive.strong_count() > 0));
            checkpoints.set_thread_write_gate(Arc::new(
                move |thread: &ThreadId, write: &mut dyn FnMut()| {
                    store.upgrade().is_some_and(|store| {
                        store
                            .with_thread_write_gate(thread, &mut |_| write())
                            .is_ok()
                    })
                },
            ));
        }
        let pr_watch_cache = pr_watch::load_card_states(&opts.data_dir);
        let forge = crate::forge::host::ForgeHost::open_with_text_generator(
            opts.data_dir.clone(),
            opts.forge.clone(),
            Some(secret_reader.clone()),
            Some(Arc::new(crate::git_text::EngineGitTextGenerator::new(
                providers.clone(),
                settings.clone(),
            ))),
        );
        let forge_settings = settings.clone();
        forge.set_github_account_choices_getter(Arc::new(move || {
            forge_settings
                .get()
                .github_account_choices
                .into_iter()
                .collect()
        }));
        forge.set_automatic_git_fetch_interval(initial_settings.automatic_git_fetch_interval);
        let usage_ledger_config = opts.usage_ledger_config.clone().unwrap_or_else(|| {
            let home = opts
                .skills_home_dir
                .clone()
                .or_else(crate::skills::default_home_dir)
                .unwrap_or_else(|| opts.data_dir.clone());
            crate::providers::usage_ledger::UsageLedgerConfig::new(
                home,
                Some(opts.data_dir.clone()),
            )
            .with_process_env()
        });
        let usage_ledger = Arc::new(crate::providers::usage_ledger::UsageLedgerService::new(
            usage_ledger_config,
        ));
        let diagnostics = crate::diagnostics::HostDiagnostics::open(
            opts.data_dir.clone(),
            persistent_environment_id,
        )
        .ok();
        if let Some(ref diag) = diagnostics {
            diag.host_log().record(
                crate::diagnostics::HostLogLevel::Info,
                "host",
                "host initialized",
                Some(serde_json::json!({
                    "generation": opts.host_generation,
                    "pid": std::process::id(),
                })),
            );
            // PERF-P1-07: check once now whether agent sessions can get memory-limited scopes.
            diag.check_agent_memory_limit();
            // Windows: the thread store trusts file ids only on a local NTFS or ReFS drive and
            // refuses thread writes elsewhere; say so once at start (host.diagnostics
            // dataDirVolume, one host log error) instead of only failing each write.
            if let Some(problem) = goat2_thread_store::data_dir_volume_problem(&opts.data_dir) {
                diag.report_data_dir_volume(crate::diagnostics::DataDirVolumeProblem {
                    kind: problem.kind,
                    message: problem.message,
                });
            }
        }
        let assets = Arc::new(crate::assets::AssetService::new(
            opts.data_dir.join("threads"),
            store.clone(),
            Some(opts.data_dir.clone()),
        ));
        let uploads = Arc::new(crate::assets::uploads::AttachmentUploads::new(
            opts.data_dir.join("threads"),
            assets.clone(),
            opts.upload_clock
                .clone()
                .unwrap_or_else(crate::assets::uploads::system_clock),
        ));
        let cell_journals = Arc::new(
            crate::screen::journal::CellJournalStore::open(
                &opts.data_dir.join("code_cell_journals.sqlite"),
            )
            .map_err(|e| crate::store::StoreError::Io(std::io::Error::other(e.to_string())))?,
        );
        cell_journals
            .reconcile_fences(|thread| store.card(&ThreadId::new(thread)).is_some())
            .map_err(|e| crate::store::StoreError::Io(std::io::Error::other(e)))?;
        crate::thread_actions::reconcile_delete_receipts_on_startup(
            &opts.data_dir,
            store.as_ref(),
            &cell_journals,
        );
        let site_notes = match crate::screen::site_notes::SiteNotesStore::open(
            &opts.data_dir.join("site_notes.sqlite"),
        ) {
            Ok(store) => Arc::new(store),
            Err(err) => {
                tracing::warn!(error = %err, "site_notes.sqlite failed to open; site notes running in read-only seed mode");
                Arc::new(crate::screen::site_notes::SiteNotesStore::unavailable(
                    err.to_string(),
                ))
            }
        };
        // The sandbox probe outcome lives in memory only; a file an earlier build wrote to
        // remember a pass is deleted and never read.
        let legacy_probe_file = opts
            .data_dir
            .join(crate::screen::win_sandbox::LEGACY_PROBE_CACHE_FILE);
        match std::fs::remove_file(&legacy_probe_file) {
            Ok(()) => tracing::info!("deleted the old sandbox probe cache file"),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                tracing::warn!(error = %err, "could not delete the old sandbox probe cache file")
            }
        }
        let sandbox_probe = Arc::new(crate::screen::win_sandbox::SandboxProbeState::new());
        let held_queues = load_held_queues(&opts.data_dir);
        let pen_links: Arc<std::sync::Mutex<Option<Arc<crate::pen_links::PenLinks>>>> =
            Arc::default();
        let fleet_pen_links = pen_links.clone();
        let fleet_pen_proto = crate::pen_service::pen_channel(&opts.data_dir).proto();
        let fleet_peers: crate::service::fleet_updater::RemotePeersFn = Arc::new(move || {
            let links = fleet_pen_links
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            let Some(links) = links else {
                return Vec::new();
            };
            links
                .bound_members()
                .into_iter()
                .map(|(pen_node_id, device_id, name)| {
                    crate::service::fleet_updater::pen_member_target(
                        fleet_pen_proto,
                        &pen_node_id,
                        &device_id,
                        &name,
                    )
                })
                .collect()
        });
        // GOAT2_RELEASE_BASE_URL, else this build's channel default (nightly host feed or the
        // stable releases/latest base), as `goat2 update` resolves it.
        let release_base_url = goat2_host_service::update::release_source::release_base_here(None);
        let fleet_backend = crate::service::fleet_updater::LiveFleetBackend::new(
            "This machine",
            goat2_host_kit::build_info::version(),
            release_base_url,
            fleet_peers,
        )
        .with_desktop_app_path(goat2_fleet::desktop_app::installed_path(&opts.data_dir));
        let fleet_backend = fleet_backend.with_data_dir(Some(opts.data_dir.clone()));
        let default_fleet_updater = Arc::new(crate::service::fleet_updater::FleetUpdater::new(
            Arc::new(fleet_backend),
        ));
        let client_tokens = crate::auth::ClientTokenStore::new(&opts.data_dir);
        let data_dir_for_remote_mcp = opts.data_dir.clone();
        let external_mailboxes = Arc::new(
            external_mailbox::ExternalMailboxStore::open(
                &opts.data_dir.join(external_mailbox::MAILBOX_DB_FILENAME),
            )
            .unwrap_or_else(|e| {
                tracing::warn!(error = ?e, "failed to open external_mailboxes.sqlite; falling back to in-memory store");
                external_mailbox::ExternalMailboxStore::open_in_memory()
                    .expect("in-memory external mailbox sqlite")
            }),
        );
        let host = Self {
            inner: Arc::new(Inner {
                doorbell: OnceLock::new(),
                storage_cleanup: Default::default(),
                worktree_snapshots: crate::worktree::snapshot::SnapshotStore::new(&opts.data_dir),
                title_jobs: Arc::new(tokio::sync::Semaphore::new(1)),
                title_running: Mutex::new(Default::default()),
                sched: Scheduler::new(opts.max_runs, opts.max_starts),
                pressure: Arc::new(crate::pressure::Monitor::new(
                    opts.pressure_settings.clone(),
                    std::time::SystemTime::now(),
                )),
                pressure_now: tokio::sync::watch::channel(crate::pressure::Snapshot::quiet(
                    std::time::SystemTime::now(),
                ))
                .0,
                fleet_reading: Mutex::new(None),
                disk_volumes: Mutex::new(HashMap::new()),
                disk_aliases: Mutex::new(HashMap::new()),
                disk_versions: Mutex::new(HashMap::new()),
                disk_retired: Mutex::new(HashMap::new()),
                disk_overflow: Mutex::new(None),
                disk_refresh: tokio::sync::Notify::new(),
                pressure_refresh: Arc::new(tokio::sync::Notify::new()),
                disk_sequence_floor: std::sync::atomic::AtomicU64::new(0),
                resource_sampled: std::sync::atomic::AtomicBool::new(false),
                pressure_feed: Mutex::new(()),
                disk_reader: disk_reader::DiskService::new(opts.disk_reader.clone()),
                fleet_work: Mutex::new(None),
                remote_links: OnceLock::new(),
                pen_service: OnceLock::new(),
                control_plane: OnceLock::new(),
                overflow_trigger: OnceLock::new(),
                pen_links: pen_links.clone(),
                fleet_observers: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                remote_dispatch: crate::mcp::remote_dispatch::RemoteDispatchService::open(
                    Some(&opts.data_dir),
                    Some(Arc::new(crate::mcp::remote_dispatch::PenPeerDialer::new(
                        pen_links,
                    ))),
                ),
                remote_update: Arc::new(crate::remote_update::RemoteUpdateCoordinator::open(
                    opts.data_dir.join("remote-update-state.json"),
                    std::num::NonZeroUsize::new(
                        crate::remote_update::DEFAULT_HOST_PUSH_CONCURRENCY,
                    )
                    .expect("default host push concurrency is > 0"),
                )),
                remote_update_executor: Mutex::new(Arc::new(
                    crate::remote_update_dispatch::DefaultRemoteUpdateExecutor,
                )),
                ssh_transport: Mutex::new(Arc::new(
                    crate::ssh::host_prepare::ProcessSshTransport::default(),
                )),
                ssh_connector: OnceLock::new(),
                identity_probes: OnceLock::new(),
                goat_probe: OnceLock::new(),
                code_joins: Arc::default(),
                fleet_updater: Mutex::new(default_fleet_updater),
                phones: OnceLock::new(),
                auto_update: OnceLock::new(),
                auto_update_task: Mutex::new(None),
                identity_alerts: Arc::default(),
                machine: OnceLock::new(),
                opts,
                store,
                gate_logs: Default::default(),
                stall,
                mcp_url: OnceLock::new(),
                cards_tx,
                card_forward: Default::default(),
                live: Mutex::new(HashMap::new()),
                actors: Mutex::new(HashMap::new()),
                workspace_strategies: Mutex::new(HashMap::new()),
                workspace_extras: Mutex::new(HashMap::new()),
                preparations: Mutex::new(HashMap::new()),
                runtime: Mutex::new(HashMap::new()),
                read_refreshes: Mutex::new(HashMap::new()),
                repository_keys: repository_keys::RepositoryKeys::default(),
                tokens: Mutex::new(HashMap::new()),
                client_tokens,
                remote_mcp: Arc::new(remote_mcp_tunnel::RemoteMcpController::new(
                    data_dir_for_remote_mcp,
                )),
                screen: Arc::new(
                    crate::screen::supervisor::Supervisor::with_app_engine(
                        {
                            let mut path =
                                crate::screen::child::helper_path().expect("host executable path");
                            // Integration-test executables live in target/debug/deps; packaged hosts
                            // and their helper are siblings.
                            if path
                                .parent()
                                .and_then(|p| p.file_name())
                                .is_some_and(|n| n == "deps")
                            {
                                path = path
                                    .parent()
                                    .and_then(|p| p.parent())
                                    .unwrap()
                                    .join(path.file_name().unwrap());
                            }
                            path
                        },
                        app_engine,
                    )
                    .with_phone_engine(phone_engine)
                    .with_tab_port(Some(
                        tab_port.clone() as Arc<dyn crate::screen::relay::TabPort>
                    ))
                    .with_cursor_phases(Some(cursor_phases.clone()))
                    .with_site_notes(Some(site_notes.clone())),
                ),
                cell_journals,
                site_notes,
                ephemeral_scripts: Arc::new(crate::screen::journal::EphemeralScriptStore::new()),
                code_mode_probes: Arc::new(crate::mcp::code_mode::CodeModeProbeStore::new()),
                sandbox_probe,
                turn_code_task_counts: Mutex::new(HashMap::new()),
                screen_relay,
                browser_preview_frames,
                tab_port,
                approval_values: Arc::new(
                    crate::secrets::approval_values::ApprovalValues::default(),
                ),
                waiters: Mutex::new(HashMap::new()),
                wait_mode: Mutex::new(HashMap::new()),
                promoted_waits: Mutex::new(HashMap::new()),
                inflight_waits: Mutex::new(wait_promotion::WaitPromotionHub::default()),
                child_reservations: Mutex::new(HashMap::new()),
                child_registrations: Mutex::new(()),
                fences: Mutex::new(HashMap::new()),
                sessions: Mutex::new(HashMap::new()),
                memory_withdrawals: Default::default(),
                shutting_down: std::sync::atomic::AtomicBool::new(false),
                worktree_adoption_started: std::sync::atomic::AtomicBool::new(false),
                starting: Mutex::new(HashMap::new()),
                start_seq: std::sync::atomic::AtomicU64::new(0),
                starts_settled: tokio::sync::Notify::new(),
                bots: Mutex::new(Vec::new()),
                bot: crate::bot::BotState::with_model_policy(bot_model_policy),
                artifact_render: artifacts.as_ref().map(|store| {
                    Arc::new(
                        goat2_host_assets::artifact_render::ArtifactRenderService::new(
                            store.clone(),
                            // The same rule as the HTTP guard's default dev origins.
                            cfg!(debug_assertions),
                        ),
                    )
                }),
                artifacts,
                artifact_updates: tokio::sync::broadcast::channel(
                    crate::artifacts::UPDATES_CAPACITY,
                )
                .0,
                artifact_write_order: std::sync::Mutex::new(()),
                inbox_feed: inbox_feed::InboxFeed::default(),
                dedupe: Mutex::new(commands::DedupeCache::new()),
                held_queues: Mutex::new(held_queues),
                in_flight: Mutex::new(HashMap::new()),
                fork_cleanup_claims: Mutex::new(HashMap::new()),
                command_lock: command_lock::CommandLock::default(),
                bot_reconcile_lock: tokio::sync::Mutex::new(()),
                change_fences: Mutex::new(HashMap::new()),
                memory_warned: Mutex::new(HashSet::new()),
                terminals,
                devices,
                terminal_token_secret,
                cursor,
                cursor_phases,
                checkpoints,
                forge,
                pr_watch_lock: tokio::sync::Mutex::new(()),
                pr_watch_cache: Mutex::new(pr_watch_cache),
                pr_watch_reads: Mutex::new(pr_watch::ReadState::default()),
                pr_watch_flushing: Mutex::new(HashMap::new()),
                assets,
                uploads,
                reply_inbox: Mutex::new(crate::api::ReplyInbox::new(
                    uuid::Uuid::new_v4().simple().to_string()[..16].to_owned(),
                )),
                reply_inbox_clock: Instant::now(),
                external_mailboxes,
                html_renders: Default::default(),
                cell_recovery: Default::default(),
                signin_links: Mutex::new((0, HashMap::new())),
                providers,
                projects,
                project_clones,
                project_scripts,
                settings,
                lan: Default::default(),
                computer_use_state,
                appearance,
                skills,
                mcp_servers,
                secret_reader,
                passkey_backend,
                secret_clock,
                secret_requests: OnceLock::new(),
                secret_events,
                slack: Mutex::new(None),
                secret_answers_in_flight: Mutex::new(HashMap::new()),
                acp_registry: OnceLock::new(),
                search: OnceLock::new(),
                memory,
                usage_ledger,
                scheduled_tasks,
                diagnostics,
                mcp_telemetry: Arc::new(crate::diagnostics::McpTelemetry::new()),
                engine_groups_hook: Mutex::new(EngineGroupsNotifier { hook: None, seq: 0 }),
                tasks: Mutex::new(Vec::new()),
                merge_tasks: Mutex::new(Vec::new()),
                shutdown_lock: tokio::sync::Mutex::new(()),
                #[cfg(test)]
                merge_shutdown: tokio::sync::Notify::new(),
                #[cfg(test)]
                adoption_done: Arc::new(tokio::sync::Notify::new()),
                publish_order: Mutex::new(HashMap::new()),
                keys: Mutex::new(None),
                keys_refusal: Mutex::new(None),
                dev_import_lock: Mutex::new(()),
            }),
        };
        if let Some(desk) = &host.inner.opts.cua_desk {
            desk.attach(&host);
        }
        if let Some(phone_engine) = &host.inner.opts.phone_engine {
            let weak_store = Arc::downgrade(&host.inner.store);
            let policy = Arc::new(phone_policy::HostPhoneAccessPolicy::new(
                host.inner.devices.clone(),
                host.inner.computer_use_state.subscribe(),
                Arc::new(move |thread: &ThreadId| {
                    let store = weak_store.upgrade()?;
                    let card = store.card(thread)?;
                    card.project_id.as_ref().map(|pid| pid.as_str().to_owned())
                }),
            ));
            phone_engine.attach_access_policy(policy);
            phone_policy::spawn_device_event_watcher(&host.inner.devices, phone_engine);
        }
        card_forward::spawn(&host.inner);
        host.start_worktree_adoption();
        // Files of a thread on another machine are read from it over the peer link (H3).
        host.inner.assets.set_remote_reader(Arc::new(
            crate::mcp::remote_dispatch::PeerAssetReader {
                svc: host.inner.remote_dispatch.clone(),
            },
        ));
        // host_status.screenRelayReady follows the desktop's attachment (P3-S). The hook holds the
        // scheduler only, never the host (tests take the host's inner with Arc::get_mut).
        let sched = host.inner.sched.clone();
        host.inner
            .screen_relay
            .set_on_change(Box::new(move || sched.touch()));
        Ok(host)
    }

    fn start_worktree_adoption(&self) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        if self
            .inner
            .worktree_adoption_started
            .swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            return;
        }
        let data = self.inner.opts.data_dir.clone();
        // Weak: this blocking worker is not tracked by shutdown and may run for up to 30 s; it
        // holds the store only while it reads the cards (adoption writes worktree records, never
        // the thread store), so the store and its lock never outlive the host through it.
        let store = Arc::downgrade(&self.inner.store);
        #[cfg(test)]
        let adoption_done = self.inner.adoption_done.clone();
        runtime.spawn(async move {
            let timeout = std::time::Duration::from_secs(30);
            let deadline = std::time::Instant::now() + timeout;
            let task = tokio::task::spawn_blocking(move || {
                let Some(cards) = store.upgrade().map(|store| store.cards()) else {
                    return Ok(());
                };
                crate::worktree::managed_record::adopt_once(&data, cards, deadline)
            });
            match tokio::time::timeout(timeout, task).await {
                Ok(Ok(Ok(()))) => {}
                Ok(Ok(Err(error))) => {
                    tracing::debug!(%error, "managed worktree adoption failed")
                }
                Ok(Err(error)) => {
                    tracing::debug!(%error, "managed worktree adoption worker failed")
                }
                Err(_) => tracing::debug!("managed worktree adoption timed out"),
            }
            #[cfg(test)]
            adoption_done.notify_one();
        });
    }

    /// The computer-use approval desk, when this host runs the real computer-use engine (C5-47).
    pub fn cua_desk(&self) -> Option<&Arc<crate::cua::desk::HostDesk>> {
        self.inner.opts.cua_desk.as_ref()
    }

    /// Host-managed simulator/emulator device service and streaming hub.
    pub fn devices(&self) -> &Arc<crate::device::DeviceService> {
        &self.inner.devices
    }

    /// True when this host answers zero-prompt `list_desktop_apps` (`host_status.desktopApps`).
    pub fn serves_desktop_apps(&self) -> bool {
        self.inner.opts.serves_desktop_apps.unwrap_or_else(|| {
            crate::cua::desktop_apps::serves() || self.inner.opts.desktop_apps_provider.is_some()
        })
    }

    /// True when a person's delete keeps a 7-day recovery receipt (`host_status.softDeleteReceipts`);
    /// false when this host deletes permanently.
    pub fn soft_delete_receipts_enabled(&self) -> bool {
        self.inner
            .opts
            .soft_delete_receipts
            .unwrap_or_else(crate::thread_actions::is_soft_delete_receipts_enabled)
    }

    /// True when this host serves metadata-only managed secrets WS commands (`list_secrets`,
    /// `create_secret`, `rotate_secret`, `revoke_secret`) via `ManagedSecretsVault` under
    /// `<data_dir>/secrets` (`host_status.secrets`).
    pub fn serves_secrets(&self) -> bool {
        true
    }

    /// Optional pluggable desktop-apps discovery provider (tests inject a deterministic snapshot).
    pub fn desktop_apps_provider(
        &self,
    ) -> Option<&Arc<dyn crate::cua::desktop_apps::DesktopAppsProvider>> {
        self.inner.opts.desktop_apps_provider.as_ref()
    }

    /// Called with the live engine process groups whenever they change (`host.json`).
    pub fn on_engine_groups(&self, hook: impl Fn(u64, Vec<i32>) + Send + Sync + 'static) {
        self.inner.engine_groups_hook.lock().expect("hook").hook = Some(Box::new(hook));
    }

    pub(crate) fn engine_groups_changed(&self) {
        // Capture and number the snapshot under one lock (hook lock, then sessions lock).
        let mut notifier = self.inner.engine_groups_hook.lock().expect("hook");
        let groups: Vec<i32> = self
            .inner
            .sessions
            .lock()
            .expect("sessions")
            .values()
            .filter_map(|(_, s)| s.process_group_id())
            .collect();
        notifier.seq += 1;
        let seq = notifier.seq;
        if let Some(hook) = notifier.hook.as_ref() {
            hook(seq, groups);
        }
    }

    pub fn set_mcp_url(&self, url: String) {
        let trimmed = url.trim().trim_end_matches('/');
        let base_url = trimmed.strip_suffix("/mcp").unwrap_or(trimmed);
        if base_url.starts_with("http://") || base_url.starts_with("https://") {
            self.inner.devices.set_local_host_base_url(base_url);
        }
        let _ = self.inner.mcp_url.set(url);
    }

    pub fn forge(&self) -> Arc<crate::forge::host::ForgeHost> {
        self.inner.forge.clone()
    }

    /// Remote update coordinator for fleet staging, restart, and atomic rollback.
    pub fn remote_update(&self) -> Arc<crate::remote_update::RemoteUpdateCoordinator> {
        self.inner.remote_update.clone()
    }

    /// Configured remote update transport executor (defaults to fail-closed unconfigured).
    pub fn remote_update_executor(
        &self,
    ) -> Arc<dyn crate::remote_update_dispatch::RemoteUpdateExecutor> {
        self.inner
            .remote_update_executor
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Installs a live remote update transport executor on this host.
    pub fn set_remote_update_executor(
        &self,
        executor: Arc<dyn crate::remote_update_dispatch::RemoteUpdateExecutor>,
    ) {
        *self
            .inner
            .remote_update_executor
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = executor;
    }

    /// Configured SSH transport used by `ssh_host_prepare` / `ssh.host_prepare`.
    pub fn ssh_transport(&self) -> Arc<dyn crate::ssh::host_prepare::SshTransport> {
        self.inner
            .ssh_transport
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Overrides the SSH transport used by `ssh_host_prepare` / `ssh.host_prepare`.
    pub fn set_ssh_transport(&self, transport: Arc<dyn crate::ssh::host_prepare::SshTransport>) {
        *self
            .inner
            .ssh_transport
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = transport;
    }

    /// This host's Add a machine connector.
    pub fn ssh_connector(&self) -> Arc<crate::ssh::connect::SshConnector> {
        self.inner
            .ssh_connector
            .get_or_init(|| crate::ssh_connect::default_connector(&self.inner.opts.data_dir))
            .clone()
    }

    /// Installs the Add a machine connector (tests: a scripted ssh and home). First call wins.
    pub fn set_ssh_connector(&self, connector: Arc<crate::ssh::connect::SshConnector>) {
        let _ = self.inner.ssh_connector.set(connector);
    }

    /// What `identity_read` reads besides Pen: the real computer unless a test installed fakes.
    pub fn identity_probes(&self) -> Arc<dyn crate::identity::IdentityProbes> {
        self.inner
            .identity_probes
            .get_or_init(|| Arc::new(crate::identity::SystemProbes))
            .clone()
    }

    /// Installs the identity probes (tests: a fixed Tailscale answer). First call wins.
    pub fn set_identity_probes(&self, probes: Arc<dyn crate::identity::IdentityProbes>) {
        let _ = self.inner.identity_probes.set(probes);
    }

    /// What `tailnet_peers_list` asks each device: Pen's direct listener unless a test installed a fake.
    pub fn goat_probe(&self) -> Arc<dyn crate::tailnet::GoatProbe> {
        self.inner
            .goat_probe
            .get_or_init(|| Arc::new(crate::tailnet::HealthzProbe))
            .clone()
    }

    /// This host's code joins (both sides).
    pub fn code_join_state(&self) -> Arc<crate::code_join::CodeJoins> {
        self.inner.code_joins.clone()
    }

    /// Installs the probe behind `tailnet_peers_list` (tests: fixed answers). First call wins.
    pub fn set_goat_probe(&self, probe: Arc<dyn crate::tailnet::GoatProbe>) {
        let _ = self.inner.goat_probe.set(probe);
    }

    /// Configured fleet auto-updater coordinator.
    pub fn fleet_updater(&self) -> Arc<crate::service::fleet_updater::FleetUpdater> {
        self.inner
            .fleet_updater
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Overrides the fleet auto-updater coordinator (useful for deterministic tests). It asks OpenCodex Children
    /// for their fenced sync over this host's Pen links (P1-03.1).
    pub fn set_fleet_updater(&self, updater: Arc<crate::service::fleet_updater::FleetUpdater>) {
        updater.set_child_syncer(crate::opencodex_child_sync::PeerChildSyncer::new(self));
        updater.set_member_reader(crate::opencodex_child_sync::PeerMemberReader::new(self));
        *self
            .inner
            .fleet_updater
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = updater;
    }

    /// Serve ACP registry agents from `registry`: the registry commands, `acpRegistry`
    /// instances, and their sign-ins on the providers list (republished when one changes). Set
    /// once, before [Host::start].
    pub fn set_acp_registry(&self, registry: crate::engine::acp::RegistrySource) {
        self.set_acp_registry_inner(registry);
    }

    /// Install provider CLIs whose driver does not install itself with their vendor's official
    /// installer (`crate::providers::install_recipes`). Real engines only: a host with stand-in
    /// engines (tests) never runs a real installer.
    pub fn enable_provider_install_recipes(&self) {
        self.inner.providers.enable_install_recipes();
    }

    fn set_acp_registry_inner(&self, registry: crate::engine::acp::RegistrySource) {
        if self.inner.acp_registry.set(registry.clone()).is_err() {
            return;
        }
        self.inner
            .providers
            .set_registry(Arc::new(registry.clone()));
        // An env_var sign-in keeps its values as the instance's environment variables; a
        // sign-out removes them.
        registry.set_environment_store(Arc::new(SignInValues(Arc::downgrade(&self.inner))));
        registry.set_usage_sink(Arc::new(RegistryUsage(Arc::downgrade(&self.inner))));
        let host = Arc::downgrade(&self.inner);
        // A probe that waited for consent ended: show its result.
        let finished = registry.probe_changes();
        let refreshing = host.clone();
        let task = tokio::spawn(async move {
            use futures_util::StreamExt;
            let mut finished = std::pin::pin!(finished);
            while let Some(id) = finished.next().await {
                let Some(inner) = refreshing.upgrade() else {
                    return;
                };
                let host = Host { inner };
                let _ = host.inner.providers.refresh(&host, Some(&id)).await;
            }
        });
        self.track(&task);
        let task = tokio::spawn(async move {
            use futures_util::StreamExt;
            let mut changes = std::pin::pin!(registry.url_auth_changes());
            while changes.next().await.is_some() {
                let Some(inner) = host.upgrade() else { return };
                let host = Host { inner };
                host.inner.providers.publish(&host);
            }
        });
        self.track(&task);
    }

    /// The newest rate limits an engine reported for this provider instance, account id cleared
    /// (what the providers list carries once the wire field lands; memory only).
    pub fn provider_usage(
        &self,
        instance_id: &str,
    ) -> Option<goat2_contracts::ProviderUsageSnapshot> {
        self.inner.providers.latest_usage(instance_id)
    }

    pub fn store(&self) -> &Arc<dyn ThreadStore> {
        &self.inner.store
    }

    pub fn site_notes(&self) -> &Arc<crate::screen::site_notes::SiteNotesStore> {
        &self.inner.site_notes
    }

    /// Threads with a run active or inputs queued: the work that stops when this host stops.
    pub fn busy_threads(&self) -> usize {
        self.inner
            .runtime
            .lock()
            .expect("runtime")
            .values()
            .filter(|rt| rt.busy || rt.active_run.is_some() || rt.live_subagents > 0)
            .count()
    }

    pub fn options(&self) -> &HostOptions {
        &self.inner.opts
    }

    /// Host-owned secure-input service (`<dataDir>/secrets`), initialized on `Host::start` or
    /// first access (keeping `Arc::get_mut(&mut host.inner)` valid right after `Host::open`).
    pub fn secret_requests(&self) -> Option<&Arc<crate::secrets::SecretRequests>> {
        self.inner
            .secret_requests
            .get_or_init(|| {
                let secrets_dir = self.inner.opts.data_dir.join("secrets");
                let ledger = Arc::new(secret_ledger::HostSecretLedger::new(
                    Arc::downgrade(&self.inner),
                    self.inner.secret_clock.clone(),
                ));
                crate::secrets::FileSecretStore::open(secrets_dir)
                    .and_then(|store| {
                        crate::secrets::SecretRequests::new(
                            Arc::new(store),
                            ledger,
                            Some(self.inner.secret_reader.clone()),
                            self.inner.secret_clock.clone(),
                        )
                    })
                    .map(Arc::new)
                    .map_err(|e| {
                        tracing::warn!(kind = e.kind(), "secret requests store is not available");
                        e.to_string()
                    })
            })
            .as_ref()
            .ok()
    }

    /// Password-manager reference reader wired into this host.
    pub fn secret_reader(&self) -> &Arc<dyn crate::secrets::ReferenceReader> {
        &self.inner.secret_reader
    }

    /// OS passkey backend wired into this host (`default_passkey_backend()` by default).
    pub fn passkey_backend(&self) -> &Arc<dyn crate::secrets::PasskeyBackend> {
        &self.inner.passkey_backend
    }

    /// Scope that secret refs minted for `thread_id` are bound to (v1 `thread.projectId`).
    pub fn secret_scope(&self, thread_id: &ThreadId) -> Option<String> {
        secret_ledger::secret_scope(self, thread_id).ok()
    }

    pub(crate) fn secret_now_ms(&self) -> i64 {
        (self.inner.secret_clock)()
    }

    pub(crate) fn notify_secret_request(&self, thread_id: &ThreadId) {
        let _ = self.inner.secret_events.send(Some(thread_id.clone()));
    }

    pub(crate) fn subscribe_secret_events(&self) -> broadcast::Receiver<Option<ThreadId>> {
        self.inner.secret_events.subscribe()
    }

    pub(crate) fn begin_secret_answer(
        &self,
        thread_id: &ThreadId,
        request_id: &RequestId,
    ) -> SecretAnswerGuard {
        let key = (thread_id.clone(), request_id.clone());
        *self
            .inner
            .secret_answers_in_flight
            .lock()
            .expect("secret answers in flight")
            .entry(key.clone())
            .or_insert(0) += 1;
        SecretAnswerGuard {
            host: self.clone(),
            key,
        }
    }

    pub(crate) fn has_in_flight_secret_answer(
        &self,
        thread_id: &ThreadId,
        request_id: &RequestId,
    ) -> bool {
        self.inner
            .secret_answers_in_flight
            .lock()
            .expect("secret answers in flight")
            .get(&(thread_id.clone(), request_id.clone()))
            .is_some_and(|count| *count > 0)
    }

    /// How many times the inbox feed computed the inbox (tests count recomputes with it).
    #[doc(hidden)]
    pub fn inbox_recomputes(&self) -> u64 {
        self.inner.inbox_feed.recomputes()
    }

    /// Tests: the inbox feed has taken in every card the store has announced, every poke and
    /// route change, and has no recompute owed, waiting or running (a milestone in place of a
    /// wall-clock wait).
    #[doc(hidden)]
    pub fn inbox_feed_settled(&self) -> bool {
        // The store's newest cardSeq, deletions included.
        let newest = self.inner.store.cards_after(None).cursor.card_seq;
        let route_gen = *self.inner.bot.inbox_gen.borrow();
        self.inner.inbox_feed.settled(newest, route_gen)
    }

    /// Tests: the inbox feed's probes and hold ([inbox_feed::InboxFeed]).
    #[doc(hidden)]
    pub fn inbox_feed(&self) -> &inbox_feed::InboxFeed {
        &self.inner.inbox_feed
    }

    /// Settle runs, wake parents, load bots (creating GOAT on first start), resume queues, start
    /// the memory sampler. Must run inside a tokio runtime.
    /// `settled`: threads whose runs the store settled when it opened (`StartupReport.settled`).
    pub async fn start(&self, settled: &[ThreadId]) -> StoreResult<()> {
        // MEM-V25-P1: Settings > Memory shows project names, thread titles and bot names for
        // `projects/<id>.md`, `threads/<id>.md` and `bots/<id>/...` (display only). Here, not in
        // open: its weak reference to the host would end Arc::get_mut(&mut host.inner) right after Host::open.
        self.inner
            .memory
            .set_label_resolver(Arc::new(HostMemoryLabels(Arc::downgrade(&self.inner))));
        self.start_worktree_adoption();
        let started = Instant::now();
        // Capture whether this data dir already held persisted threads BEFORE `load_bots` creates
        // the built-in bot thread on a brand-new host, so a fresh host never performs unnecessary
        // terminal-daemon IPC while every restarted host runs startup orphan terminal reaping.
        let had_prior_threads = self.inner.store.card_count() != 0;
        // opencodex_sync reaches each OpenCodex Child's own host over Pen for its fenced sync (P1-03.1). Here, not in
        // open: its weak reference to the host would end Arc::get_mut(&mut host.inner) right after Host::open.
        self.fleet_updater()
            .set_child_syncer(crate::opencodex_child_sync::PeerChildSyncer::new(self));
        // The fleet check asks Pen members for their own update report (#4264), set here for the same reason.
        self.fleet_updater()
            .set_member_reader(crate::opencodex_child_sync::PeerMemberReader::new(self));
        // Restore completion watchers BEFORE settle_and_resume resumes queued runs (P1-NEW-2).
        self.inner.remote_dispatch.restore_watchers(self);
        crate::mcp::remote_dispatch::start_cancel_retries(self);
        settle::settle_and_resume(self, settled).await?;
        self.spawn_flusher();
        self.spawn_cursor_flusher();
        self.spawn_external_mailbox_sweeper();
        crate::bot::registry::load_bots(self)?;
        crate::bot::start(self);
        crate::channels::slack_runtime::start(self);
        inbox_feed::start(self).await;
        commands::rebuild_dedupe(self).await;
        if let Err(err) = fork::merge_receipt::reconcile_startup(
            &self.keys(),
            self.inner.store.clone(),
            crate::thread_actions::now_ms(),
        )
        .await
        {
            tracing::warn!(?err, "merge-back receipt reconciliation failed");
        }
        self.spawn_memory_sampler();
        crate::thread_actions::timers::start(self);
        crate::artifacts::start_maintenance(self);
        self.spawn_pressure_monitor();
        self.spawn_route_monitor();
        self.spawn_fleet_work();
        self.spawn_sandbox_probe();
        self.spawn_upload_sweep();
        crate::bot::capabilities::install_vault_policy(self);
        if let Some(secrets) = self.secret_requests() {
            self.inner.screen.set_secret_requests(secrets.clone());
        }
        self.spawn_secret_sweep();
        self.spawn_live_sweep();
        if let Ok(projects) = &self.inner.projects {
            let live = projects.list(false);
            if let Err(err) = crate::worktree::setup_script::seed_existing_project_approvals_once(
                &self.inner.opts.data_dir,
                &live,
            ) {
                tracing::warn!(
                    %err,
                    "could not seed initial setup-script SHA-256 approvals for existing projects"
                );
            }
        }
        self.spawn_auto_pull_sweep();
        self.spawn_repository_identity_sync();
        self.spawn_repository_keys();
        crate::worktree::cleanup_run::start_schedule(self);
        self.inner.memory.start_background();
        self.inner
            .remote_mcp
            .start_if_enabled(Arc::new(self.clone()));
        self.start_memory_v2_subsystems();
        self.inner.usage_ledger.start_background();
        self.inner.scheduled_tasks.start_background(self);
        if let Some(service) = self.inner.opts.auto_update_service {
            crate::auto_update::start(self, service);
            crate::runtime_locations::start(self);
        }
        pr_watch::start(self);
        pr_sync::start(self);
        self.spawn_memory_sync_trigger_loop();
        self.spawn_stray_scan_loop();
        self.spawn_folder_status_watch();
        let host = self.clone();
        let cleanup = tokio::spawn(async move {
            crate::worktree::wiring::cleanup_orphan_forks(&host).await;
        });
        self.track(&cleanup);
        let should_reap_terminals = had_prior_threads
            || !settled.is_empty()
            || self.inner.terminals.has_persisted_sessions();
        if should_reap_terminals {
            let host = self.clone();
            let reap_terminals = tokio::spawn(async move {
                let store = host.inner.store.clone();
                let threads_dir = host.inner.opts.data_dir.join("threads");
                let index_complete = store.index_complete();
                if let Err(err) = host
                    .inner
                    .terminals
                    .reap_orphan_terminals(|tid| match store.card(&ThreadId::from(tid)) {
                        Some(card) => card.archived_at.is_none(),
                        None => {
                            // Fail safe: never treat an unindexed/corrupt thread folder as deleted.
                            !index_complete || {
                                let safe_component = !tid.is_empty()
                                    && tid != "."
                                    && tid != ".."
                                    && !tid.contains('/')
                                    && !tid.contains('\\');
                                safe_component && threads_dir.join(tid).exists()
                            }
                        }
                    })
                    .await
                {
                    tracing::warn!(error = %err, "startup orphan terminal sweep failed");
                }
            });
            self.track(&reap_terminals);
        }
        // Providers are probed on demand (first subscription or an explicit refresh), never at
        // startup: a probe runs the provider's CLI, which a host that nobody shows providers to
        // (tests, parity replays) must not do.
        self.inner.stall.note(
            "startup",
            serde_json::json!({ "ms": started.elapsed().as_millis() as u64, "threads": self.inner.store.card_count() }),
        );
        Ok(())
    }

    /// Admits an engine start, or None once shutdown began (nothing new starts after that).
    pub fn memory(&self) -> &Arc<crate::memory::MemoryService> {
        &self.inner.memory
    }

    /// What only a real server starts (fake-engine test hosts do not): the pricing refresh, and this
    /// server's place in the machine's workspace lease registry (GOAT 1 #3703: every worktree lease,
    /// run hold and checkpoint restore is claimed there too, so a server of another data dir, Dev
    /// beside Nightly, stays out of the same folder). As v1 `holdWorkspaceLeaseRegistry`, a server
    /// never runs without it: no home or no registry refuses the start. Called before `start`.
    pub fn start_real_server_services(&self) -> Result<(), String> {
        let home = crate::config::home_dir().ok_or_else(|| {
            "no HOME (or USERPROFILE) for the workspace lease registry (~/.goat2/workspace-leases)"
                .to_owned()
        })?;
        crate::worktree::lease::join_registry(&crate::worktree::lease_registry::default_dir(
            &home,
        ))?;
        self.usage_ledger().start_pricing_refresh();
        Ok(())
    }

    pub fn usage_ledger(&self) -> &Arc<crate::providers::usage_ledger::UsageLedgerService> {
        &self.inner.usage_ledger
    }

    /// Access this host's persistent scheduled task service.
    pub fn scheduled_tasks(&self) -> &Arc<crate::scheduled_tasks::ScheduledTaskService> {
        &self.inner.scheduled_tasks
    }

    pub fn diagnostics(&self) -> Option<&crate::diagnostics::HostDiagnostics> {
        self.inner.diagnostics.as_ref()
    }

    /// Per-server MCP telemetry for the live engine sessions and one process-table read (shared by
    /// concurrent callers for 2 s). Read-only.
    pub async fn mcp_telemetry_snapshot(&self) -> crate::diagnostics::McpTelemetrySnapshot {
        use crate::diagnostics::mcp_telemetry::{ProcessTable, system_exe_kind};
        // Copy the live sessions and release their lock before the telemetry lock or the scan.
        let live: Vec<crate::diagnostics::LiveEngine> = {
            let sessions = self.inner.sessions.lock().expect("sessions");
            sessions
                .iter()
                .map(|(id, (pgen, session))| crate::diagnostics::LiveEngine {
                    thread_id: id.as_str().to_owned(),
                    pgen: *pgen,
                    pgid: session
                        .process_group_id()
                        .and_then(|g| u32::try_from(g).ok())
                        .filter(|&g| g > 0),
                })
                .collect()
        };
        let telemetry = self.inner.mcp_telemetry.clone();
        let scan = {
            let (telemetry, live) = (telemetry.clone(), live.clone());
            tokio::task::spawn_blocking(move || {
                let table = telemetry.process_table();
                let now = chrono::Utc::now().timestamp_millis();
                telemetry.snapshot(&live, &table, &system_exe_kind, now)
            })
        };
        match scan.await {
            Ok(snapshot) => snapshot,
            Err(_) => telemetry.snapshot(
                &live,
                &ProcessTable::failed("process table read failed"),
                &system_exe_kind,
                chrono::Utc::now().timestamp_millis(),
            ),
        }
    }

    fn spawn_stray_scan_loop(&self) {
        let Some(diag) = self.inner.diagnostics.clone() else {
            return;
        };
        let task = tokio::spawn(async move {
            const STRAY_SCAN_INTERVAL: Duration = Duration::from_secs(5 * 60);
            let mut interval = tokio::time::interval(STRAY_SCAN_INTERVAL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                interval.tick().await;
                let monitor = diag.strays().clone();
                let _ = tokio::task::spawn_blocking(move || monitor.scan()).await;
            }
        });
        self.track(&task);
    }

    fn start_memory_v2_subsystems(&self) {
        let memory = self.inner.memory.clone();
        let control_plane = self.control_plane();
        let pen_links = self.inner.pen_links.clone();

        // Boot crash recovery + Home-leader oracle + hourly transactional dreaming scheduler.
        let mem_for_boot = memory.clone();
        let boot_task = tokio::spawn(async move {
            let device_id = mem_for_boot
                .device_id()
                .await
                .unwrap_or_else(|_| "local".to_owned());
            let oracle = Arc::new(crate::memory::HostDreamLeaderOracle::new(
                device_id,
                Arc::downgrade(&mem_for_boot),
                control_plane,
                pen_links,
            ));
            mem_for_boot.dream_engine().set_leader_oracle(oracle);
            if let Err(err) = mem_for_boot.recover_incomplete_dreams().await {
                tracing::warn!(%err, "startup memory dream crash recovery failed");
            }
            let _ = mem_for_boot.start_transactional_dream_scheduler(Duration::from_secs(3_600));
        });
        self.track(&boot_task);

        // Start 750ms-debounced recursive filesystem watcher on `<dataDir>/memory/`.
        if let Err(err) = memory.start_watcher(crate::memory::MemoryWatcherConfig::default()) {
            tracing::warn!(%err, "failed to start memory filesystem watcher");
        }
    }

    fn spawn_memory_sync_trigger_loop(&self) {
        let memory = self.inner.memory.clone();
        let pen_links = self.inner.pen_links.clone();
        let mut rx = memory.subscribe_sync_triggers();
        let task = tokio::spawn(async move {
            loop {
                let target = match rx.recv().await {
                    Ok(crate::memory::service::SyncTrigger::SyncNow { device_id }) => device_id,
                    Ok(crate::memory::service::SyncTrigger::LocalWrite) => None,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => None,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                };
                if !memory.is_sync_enabled() {
                    continue;
                }
                let links = pen_links.lock().unwrap_or_else(|p| p.into_inner()).clone();
                if let Some(links) = links {
                    links.sync_memory_all(&memory, target.as_deref()).await;
                }
            }
        });
        self.track(&task);
    }

    pub(crate) fn admit_start(&self) -> Option<u64> {
        let _sessions = self.inner.sessions.lock().expect("sessions");
        if self.is_shutting_down() {
            return None;
        }
        let id = self
            .inner
            .start_seq
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.inner.starting.lock().expect("starting").insert(
            id,
            StartInFlight {
                group: None,
                task: None,
            },
        );
        Some(id)
    }

    /// The task running an admitted start (aborted if it outlives the shutdown budget).
    pub(crate) fn start_task(&self, id: u64, task: tokio::task::AbortHandle) {
        if let Some(start) = self.inner.starting.lock().expect("starting").get_mut(&id) {
            start.task = Some(task);
        }
    }

    /// An admitted start produced an engine in this process group. True when the host is
    /// shutting down: the caller shuts the engine down instead of handing it on.
    pub(crate) fn start_produced(&self, id: u64, group: Option<i32>) -> bool {
        let _sessions = self.inner.sessions.lock().expect("sessions");
        if let Some(start) = self.inner.starting.lock().expect("starting").get_mut(&id) {
            start.group = group;
        }
        self.is_shutting_down()
    }

    /// Registers a started engine and settles its start, unless shutdown began (false: the caller
    /// shuts it down, then settles the start).
    pub(crate) fn register_session(
        &self,
        thread: &ThreadId,
        start: u64,
        pgen: u64,
        session: Arc<dyn EngineSession>,
    ) -> bool {
        let mut sessions = self.inner.sessions.lock().expect("sessions");
        if self.is_shutting_down() {
            return false;
        }
        sessions.insert(thread.clone(), (pgen, session));
        self.settle_start(start);
        true
    }

    /// An admitted start ended (registered, failed, or its engine was shut down).
    pub(crate) fn settle_start(&self, id: u64) {
        if self
            .inner
            .starting
            .lock()
            .expect("starting")
            .remove(&id)
            .is_some()
        {
            self.inner.starts_settled.notify_waiters();
        }
    }

    pub(crate) fn is_shutting_down(&self) -> bool {
        self.inner
            .shutting_down
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Engine starts admitted and not settled yet: launching, or waiting for a start slot.
    pub fn admitted_starts(&self) -> usize {
        self.inner.starting.lock().expect("starting").len()
    }

    /// Replace the peer dialer used for Pen 2 remote dispatch (tests).
    pub fn set_peer_dialer(&self, dialer: Arc<dyn crate::mcp::remote_dispatch::PeerDialer>) {
        self.inner.remote_dispatch.set_dialer(dialer);
    }

    /// Set this host's local `MachineRef` immediately (tests).
    pub fn set_machine(&self, machine: goat2_contracts::MachineRef) {
        let _ = self.inner.machine.set(Ok(machine));
    }

    /// Access this host's Pen 2 remote dispatch service.
    pub fn remote_dispatch(&self) -> Arc<crate::mcp::remote_dispatch::RemoteDispatchService> {
        self.inner.remote_dispatch.clone()
    }

    /// Access this host's embedded Raft control plane (returns a disabled handle if not started).
    pub fn control_plane(&self) -> Arc<crate::control_plane::ControlPlaneHandle> {
        self.inner
            .control_plane
            .get()
            .cloned()
            .unwrap_or_else(crate::control_plane::ControlPlaneHandle::disabled)
    }

    /// Stop every engine process (app quit).
    pub async fn shutdown(&self) {
        let _shutdown = self.inner.shutdown_lock.lock().await;
        self.shutdown_background_waits().await;
        // A round may be mid-update; each step is bounded by its own deadline.
        if let Some(task) = self
            .inner
            .auto_update_task
            .lock()
            .expect("auto_update")
            .take()
        {
            task.abort();
        }
        self.inner.project_clones.shutdown();
        self.inner.memory.shutdown();
        self.inner.usage_ledger.shutdown();
        self.inner.forge.shutdown().await;
        if let Some(phone_engine) = self.inner.opts.phone_engine.as_ref() {
            let _ = phone_engine.emergency_stop_all().await;
        }
        self.inner.devices.shutdown_all().await;
        self.inner.tab_port.shutdown().await;
        self.inner.remote_mcp.stop_tunnel();
        self.inner.remote_dispatch.shutdown();
        if let Some(links) = self.inner.remote_links.get() {
            links.stop_all();
        }
        if let Some(service) = self.inner.pen_service.get() {
            service.abort();
        }
        if let Some(control_plane) = self.inner.control_plane.get() {
            Box::pin(control_plane.shutdown()).await;
        }
        let sessions: Vec<_> = {
            let mut sessions = self.inner.sessions.lock().expect("sessions");
            self.inner
                .shutting_down
                .store(true, std::sync::atomic::Ordering::SeqCst);
            let _ = self.inner.secret_events.send(None);
            sessions.drain().collect()
        };
        self.inner.scheduled_tasks.notify_shutdown();
        #[cfg(test)]
        self.inner.merge_shutdown.notify_waiters();
        // Workspace preparations stop with the host: their git and setup children are killed
        // with the task (cancel-safe runs), and the card stays `preparing` for the next start.
        let preparations: Vec<_> = self
            .inner
            .preparations
            .lock()
            .expect("preparations")
            .drain()
            .map(|(_, task)| task)
            .collect();
        for task in &preparations {
            task.abort();
        }
        for task in preparations {
            let _ = tokio::time::timeout(ENGINE_SHUTDOWN_BUDGET, task).await;
        }
        let mut merges: Vec<_> = self
            .inner
            .merge_tasks
            .lock()
            .expect("merge tasks")
            .drain(..)
            .collect();
        let merge_shutdown = async {
            let mut aborted_merges = Vec::new();
            if tokio::time::timeout(
                MERGE_SHUTDOWN_WAIT,
                futures_util::future::join_all(merges.iter_mut()),
            )
            .await
            .is_err()
            {
                let remaining: Vec<_> = merges
                    .into_iter()
                    .filter(|merge| !merge.is_finished())
                    .collect();
                tracing::warn!(
                    count = remaining.len(),
                    "aborting merge tasks during shutdown"
                );
                for merge in &remaining {
                    merge.abort();
                    aborted_merges.push(merge.abort_handle());
                }
            }
            aborted_merges
        };
        let engine_shutdown = async {
            // All engines at once, within one budget; a group whose shutdown did not finish in time is
            // killed (only those: a group that ended cleanly is never signalled again).
            let mut set = tokio::task::JoinSet::new();
            let mut pending: HashMap<tokio::task::Id, Option<i32>> = HashMap::new();
            for (_, (_, session)) in sessions {
                let group = session.process_group_id();
                let task = set.spawn(async move { session.shutdown().await });
                pending.insert(task.id(), group);
            }
            let deadline = tokio::time::Instant::now() + ENGINE_SHUTDOWN_BUDGET;
            while !pending.is_empty() {
                match tokio::time::timeout_at(deadline, set.join_next_with_id()).await {
                    Ok(Some(Ok((id, ())))) => {
                        pending.remove(&id);
                    }
                    Ok(Some(Err(err))) => {
                        pending.remove(&err.id());
                    }
                    Ok(None) | Err(_) => break,
                }
            }
            set.abort_all();
            // Starts admitted before the fence end within the same budget: each one shuts its engine
            // down itself once it sees the fence. Whatever is left is aborted, and its group killed.
            loop {
                let settled = self.inner.starts_settled.notified();
                tokio::pin!(settled);
                settled.as_mut().enable();
                if self.inner.starting.lock().expect("starting").is_empty() {
                    break;
                }
                if tokio::time::timeout_at(deadline, settled).await.is_err() {
                    break;
                }
            }
            let stuck: Vec<StartInFlight> = self
                .inner
                .starting
                .lock()
                .expect("starting")
                .drain()
                .map(|(_, start)| start)
                .collect();
            (pending, stuck)
        };
        let (aborted_merges, (pending, stuck)) = tokio::join!(merge_shutdown, engine_shutdown);
        let mut groups: Vec<i32> = pending.into_values().flatten().collect();
        // Aborted starts are waited on below too: a start task holds a Host clone.
        let mut aborted: Vec<tokio::task::AbortHandle> = aborted_merges;
        for start in stuck {
            if let Some(task) = start.task {
                task.abort();
                aborted.push(task);
            }
            groups.extend(start.group);
        }
        for group in groups {
            tracing::warn!(
                group,
                "engine did not stop in time; killing its process group"
            );
            #[cfg(unix)]
            if group > 1 {
                // SAFETY: a negative pid signals that process group; errors are ignored.
                unsafe {
                    libc::kill(-group, libc::SIGKILL);
                }
            }
        }
        self.engine_groups_changed();
        let tasks: Vec<_> = self.inner.tasks.lock().expect("tasks").drain(..).collect();
        for task in &tasks {
            task.abort();
        }
        aborted.extend(tasks);
        // An aborted task drops its Host clone (and, with the last one, the store lock) only
        // when the runtime polls it again; the flush below may finish without yielding, so wait
        // for them (bounded) and a caller can reopen the data folder right after (P3-T: 4 of 722
        // reopens in the same runtime found the store still locked). A task aborted while it
        // awaits spawn_blocking reports finished while that blocking closure may still hold the
        // store until it returns.
        let deadline = Instant::now() + Duration::from_secs(2);
        while aborted.iter().any(|task| !task.is_finished()) && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        // The inbox feed's recompute in flight runs in spawn_blocking (abort cannot stop it) and
        // holds a Host clone while it reads the store; its task has ended above, so no new one
        // starts. Wait for it within the same budget.
        if let Some(job) = self.inner.inbox_feed.take_job() {
            while !job.is_finished() && Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            aborted.push(job);
        }
        let unfinished = aborted.iter().filter(|task| !task.is_finished()).count();
        if unfinished > 0 {
            tracing::warn!(
                unfinished,
                "shutdown: aborted tasks still running after 2 s; the store may stay locked"
            );
        }
        self.inner.actors.lock().expect("actors").clear();
        // The search backfill holds the store one thread at a time; stop and join it so it never
        // keeps the store (and its lock) past this host.
        if let Some(index) = self.search_index().cloned() {
            let _ = tokio::task::spawn_blocking(move || index.stop_backfill()).await;
        }
        // End-of-run checkpoint seals run on their own tasks (git captures, refs, index files):
        // they get a bounded wait, the rest are stopped and awaited, all while this host still
        // holds its store, so none of them touches a work tree, ref or index the next host owns
        // (goat2_win_store_write_gate R1 P1).
        self.inner.checkpoints.shutdown().await;
        // Bot attention events and read marks reach the disk once runs have ended (events a
        // run's end makes are included), off the async workers.
        let host = self.clone();
        let _ = tokio::task::spawn_blocking(move || crate::bot::shutdown(&host)).await;
        crate::channels::slack_runtime::shutdown(self).await;
        let store = self.inner.store.clone();
        let _ = tokio::task::spawn_blocking(move || store.flush()).await;
        self.inner.card_forward.stop();
    }

    pub(crate) fn fence_lock(&self, id: &ThreadId) -> Arc<tokio::sync::Mutex<()>> {
        self.inner
            .fences
            .lock()
            .expect("fences")
            .entry(id.clone())
            .or_default()
            .clone()
    }

    /// Ask an existing thread actor to stop its warm idle engine session before restoring or
    /// rebinding its worktree. Returns `Err(())` if the actor is busy.
    pub(crate) async fn stop_idle_session_for_workspace(&self, id: &ThreadId) -> Result<(), ()> {
        self.stop_idle_session_for_workspace_generation(id, None)
            .await
    }

    pub(crate) async fn stop_idle_session_for_workspace_generation(
        &self,
        id: &ThreadId,
        generation: Option<u64>,
    ) -> Result<(), ()> {
        let tx = self.inner.actors.lock().expect("actors").get(id).cloned();
        let Some(tx) = tx else {
            return Ok(());
        };
        let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
        // Inside an MCP call of the Pool's main bot (GOAT2_POOL=1) the stop carries the call's
        // brain deadline: the actor drops it if it takes it later, and checks it before it acts.
        let msg = actor::Msg::StopIdleForWorkspace(generation, reply_tx);
        let msg = match goat2_host_ports::brain_deadline::call_brain_deadline() {
            Some(deadline) => actor::Msg::Fenced(deadline, Box::new(msg)),
            None => msg,
        };
        if tx.send(msg).is_err() {
            return Ok(());
        }
        match reply_rx.await {
            Ok(Ok(())) => Ok(()),
            _ => Err(()),
        }
    }

    /// Interrupt one run of a thread (stop_agents; P5-M's v1 `thread.interrupt`), fenced in the
    /// thread's actor: with `args.run_id` only that run (another active run, or none, answers
    /// already_finished and does nothing), else the active run (or nothing_to_interrupt). It
    /// never stops the run's wait-mode children: their waits end with the run, they keep
    /// running. `hold_queue` holds the queue as the Stop button does (released by
    /// resume_queue or a send that releases a Stop hold); false leaves it, so the next queued
    /// input starts. The caller authorizes (a parent's child, the person's own thread).
    pub async fn interrupt_thread(
        &self,
        args: crate::api::InterruptArgs,
        hold_queue: bool,
    ) -> Result<crate::api::InterruptOutcome, actor::Refusal> {
        if args.stop_cascade {
            return Err(actor::Refusal::new(
                crate::api::Reason::NotAvailable,
                "stopCascade is not available for an interrupt",
            ));
        }
        let crate::api::InterruptArgs {
            thread_id,
            run_id,
            reason,
            stopped_by,
            ..
        } = args;
        commands::ask(self, &thread_id, |reply| actor::Msg::Interrupt {
            run_id,
            hold: hold_queue,
            reason,
            stopped_by,
            cascade: false,
            reply,
        })
        .await
    }

    /// Fenced cascading interrupt for `stop_agents` on a child thread: atomically checks `run_id`
    /// inside the target actor before holding its queue (`hold_queue`) and stopping wait-mode
    /// children with `hold_queue`. Keeps [`Self::interrupt_thread`] non-cascading.
    pub(crate) async fn interrupt_thread_cascading(
        &self,
        args: crate::api::InterruptArgs,
        hold_queue: bool,
    ) -> Result<crate::api::InterruptOutcome, actor::Refusal> {
        let crate::api::InterruptArgs {
            thread_id,
            run_id,
            reason,
            stopped_by,
            ..
        } = args;
        commands::ask(self, &thread_id, |reply| actor::Msg::Interrupt {
            run_id,
            hold: hold_queue,
            reason,
            stopped_by,
            cascade: true,
            reply,
        })
        .await
    }

    /// Like [`Self::interrupt_thread`], enforcing `ceiling` inside the target thread actor before
    /// interrupting.
    pub(crate) async fn interrupt_thread_with_ceiling(
        &self,
        args: crate::api::InterruptArgs,
        hold_queue: bool,
        ceiling: goat2_contracts::RuntimeMode,
    ) -> Result<crate::api::InterruptOutcome, actor::Refusal> {
        if args.stop_cascade {
            return Err(actor::Refusal::new(
                crate::api::Reason::NotAvailable,
                "stopCascade is not available for an interrupt",
            ));
        }
        let crate::api::InterruptArgs {
            thread_id,
            run_id,
            reason,
            stopped_by,
            ..
        } = args;
        commands::ask(self, &thread_id, |reply| actor::Msg::InterruptWithCeiling {
            run_id,
            hold: hold_queue,
            reason,
            stopped_by,
            ceiling,
            reply,
        })
        .await
    }

    /// Like [`Self::organize`], enforcing `ceiling` atomically against the target card's live
    /// `runtime_mode` under the card write lock.
    pub(crate) async fn organize_with_ceiling(
        &self,
        id: &ThreadId,
        op: crate::thread_actions::OrganizeOp,
        ceiling: goat2_contracts::RuntimeMode,
    ) -> Result<goat2_contracts::ThreadCard, actor::Refusal> {
        commands::ask(self, id, |tx| {
            actor::Msg::OrganizeWithCeiling(op, ceiling, tx)
        })
        .await
    }

    /// The host's keyed-record store: MCP keyed outcomes and the [crate::mcp::keys::KeyDomain]s
    /// (one file, one privacy check, one prune), opened on first use and kept for this host
    /// start; an open that failed is tried again on the next use.
    pub(crate) fn keys(&self) -> crate::mcp::keys::KeysHandle {
        use crate::mcp::keys::{Keys, KeysHandle, open_handle_explained};
        let mut cached = self.inner.keys.lock().expect("keys");
        // A store that could not be opened (no data dir yet, a passing filesystem error) is
        // tried again on the next use; until then keyed calls are refused (review P2).
        if let Some(handle) = cached
            .as_ref()
            .filter(|h| !matches!(h.0, Keys::Unavailable))
        {
            if let Some(store) = handle.durable() {
                store.ensure_pruning();
            }
            return handle.clone();
        }
        let (handle, refusal): (KeysHandle, _) =
            open_handle_explained(Some(self.inner.opts.data_dir.clone()));
        self.report_keys_refusal(refusal);
        *cached = Some(handle.clone());
        handle
    }

    /// Reports a refused keys store in the host's diagnostics log, once per reason (the store
    /// is tried again on every keyed call): keyed calls are refused until the person acts.
    fn report_keys_refusal(&self, refusal: Option<String>) {
        let mut last = self.inner.keys_refusal.lock().expect("keys refusal");
        let Some(reason) = refusal else {
            *last = None;
            return;
        };
        if last.as_deref() == Some(reason.as_str()) {
            return;
        }
        if let Some(diag) = self.diagnostics() {
            diag.host_log().record(
                crate::diagnostics::HostLogLevel::Warn,
                "mcp_keys",
                "keyed MCP calls are refused: the keyed-outcome store could not be opened privately",
                Some(serde_json::json!({ "reason": reason })),
            );
        }
        *last = Some(reason);
    }

    pub(crate) fn track(&self, task: &tokio::task::JoinHandle<()>) {
        self.inner
            .tasks
            .lock()
            .expect("tasks")
            .push(task.abort_handle());
    }

    /// How many tasks were tracked so far (tests: mark before a step that spawns some).
    #[cfg(test)]
    pub(crate) fn tracked_tasks(&self) -> usize {
        self.inner.tasks.lock().expect("tasks").len()
    }

    /// Aborts every task tracked after the first `from` (tests: a task stopped before it ran).
    #[cfg(all(test, unix))]
    pub(crate) fn abort_tracked_since(&self, from: usize) {
        for task in &self.inner.tasks.lock().expect("tasks")[from..] {
            task.abort();
        }
    }

    /// Whether every task tracked after the first `from` has finished.
    #[cfg(test)]
    pub(crate) fn tracked_finished_since(&self, from: usize) -> bool {
        self.inner.tasks.lock().expect("tasks")[from..]
            .iter()
            .all(|task| task.is_finished())
    }

    /// The actor mailbox for a thread, spawning the actor if needed. `None` if the thread is
    /// not in the store.
    pub(crate) fn actor(&self, id: &ThreadId) -> Option<mpsc::UnboundedSender<Msg>> {
        let mut actors = self.inner.actors.lock().expect("actors");
        if let Some(tx) = actors.get(id)
            && !tx.is_closed()
        {
            return Some(tx.clone());
        }
        let card = self.inner.store.card(id)?;
        let tx = actor::spawn(self.clone(), card);
        actors.insert(id.clone(), tx.clone());
        Some(tx)
    }

    pub(crate) fn send(&self, id: &ThreadId, msg: Msg) -> bool {
        self.actor(id).is_some_and(|tx| {
            if let Msg::TracedInput(_, _, trace) = &msg {
                trace.mark("mailbox_enqueue_attempt");
            }
            tx.send(msg).is_ok()
        })
    }

    /// Send to a thread's actor only if it is already running (never spawns one).
    pub(crate) fn send_if_live(&self, id: &ThreadId, msg: Msg) -> bool {
        let tx = self
            .inner
            .actors
            .lock()
            .expect("actors")
            .get(id)
            .filter(|tx| !tx.is_closed())
            .cloned();
        tx.is_some_and(|tx| tx.send(msg).is_ok())
    }

    /// Re-send a thread's card with its UI fields served again (`unread` after `mark_read`),
    /// under the thread's publish lock and read from the store inside it: a thread deleted
    /// meanwhile publishes nothing, so a refresh never follows its `CardRemoved` (lane E).
    pub(crate) fn publish_refreshed(&self, id: &ThreadId) -> bool {
        // Warm the unread cache first: serve() reads the log only when the thread's newest-news
        // seq is not cached, and that read must not happen under the publish lock.
        if let Some(card) = self.inner.store.card(id) {
            let _ = crate::bot::attention::serve(self, card);
        }
        let order = self.publish_order(id);
        let _ordered = order.lock().expect("publish order");
        let Some(card) = self.inner.store.card(id) else {
            return false;
        };
        let card = self.with_fence(crate::bot::attention::serve(self, card));
        let _ = self
            .inner
            .cards_tx
            .send(CardUpdate::Refreshed(Arc::new(card)));
        true
    }

    /// Re-publish a thread's card after its PR links or watch state changed (without advancing
    /// `cardSeq`), marking read-refresh state so resuming subscribers see the updated card.
    pub(crate) fn refresh_pr_card(&self, id: &ThreadId) {
        self.note_read_refreshed(id);
        self.publish_refreshed(id);
    }

    /// Synchronize one thread's branch PR discovery and open linked PR snapshots immediately.
    pub async fn sync_thread_prs(&self, id: &ThreadId, refresh: bool) -> Result<bool, String> {
        pr_sync::sync_thread_now(self, id, refresh).await
    }

    /// Run one bounded-concurrency headless PR sync sweep immediately.
    pub async fn sweep_pr_sync(&self, refresh: bool) -> usize {
        pr_sync::sweep_once(self, refresh).await
    }

    /// Run one pull request watch polling sweep immediately.
    pub async fn sweep_pr_watch(&self) -> Result<(), String> {
        pr_watch::sweep(self).await
    }

    /// Delete a thread from the store under the thread's publish lock, so no write of it is
    /// broadcast after the deletion. The card removal reaches `cards_tx` through the store's card
    /// channel ([card_forward]), in cardSeq order with every other card.
    pub(crate) fn delete_published(&self, id: &ThreadId) -> (Option<u64>, StoreResult<()>) {
        let order = self.publish_order(id);
        let _ordered = order.lock().expect("publish order");
        #[cfg(test)]
        if FAIL_PUBLISHED_DELETE
            .get_or_init(Default::default)
            .lock()
            .unwrap()
            .remove(id)
        {
            assert!(
                self.inner
                    .cell_journals
                    .fenced_threads()
                    .unwrap()
                    .iter()
                    .any(|thread| thread == id.as_str())
            );
            return (
                None,
                Err(crate::store::StoreError::Io(std::io::Error::other(
                    "injected published delete failure",
                ))),
            );
        }
        let (seq, result) = self.inner.store.delete_seq(id);
        if seq.is_some() {
            self.set_queue_held(id, false);
            crate::bot::attention::forget(self, id);
        }
        (seq, result)
    }

    #[cfg(test)]
    pub(crate) fn fail_next_published_delete(id: &ThreadId) {
        FAIL_PUBLISHED_DELETE
            .get_or_init(Default::default)
            .lock()
            .unwrap()
            .insert(id.clone());
    }

    pub(crate) fn is_queue_held(&self, id: &ThreadId) -> bool {
        self.inner
            .held_queues
            .lock()
            .expect("held queues")
            .contains(id)
    }

    pub(crate) fn set_queue_held(&self, id: &ThreadId, held: bool) {
        let mut set = self.inner.held_queues.lock().expect("held queues");
        let changed = if held {
            set.insert(id.clone())
        } else {
            set.remove(id)
        };
        if !changed {
            return;
        }
        if let Err(err) = save_held_queues(&self.inner.opts.data_dir, &set) {
            tracing::warn!(thread = %id, held, %err, "could not persist held queue state");
        }
    }

    /// Retire a deleted thread's actor (`tx`, the one that took [Msg::Delete]) once the store
    /// delete is done or failed. One step under the actors lock: its map entry goes (only if it is
    /// still this actor, never a newer one) and only then is it told to end, so no command can see
    /// its closed mailbox while the entry still names it. After a failed delete the card is still
    /// there and the next command spawns a fresh actor for it.
    pub(crate) fn retire_actor(&self, id: &ThreadId, tx: &mpsc::UnboundedSender<Msg>) {
        let mut actors = self.inner.actors.lock().expect("actors");
        if actors
            .get(id)
            .is_some_and(|current| current.same_channel(tx))
        {
            actors.remove(id);
        }
        let _ = tx.send(Msg::Forget);
    }

    /// After a thread was deleted from the store (its actor already retired by
    /// [Host::retire_actor]): drop what the host kept for it (its runtime row, session entry, live
    /// subscriptions, publish lock and agent tokens). A later message for the id finds no card and
    /// spawns nothing.
    pub(crate) fn forget_thread(&self, id: &ThreadId) {
        self.stream_clear(id);
        self.inner.runtime.lock().expect("runtime").remove(id);
        self.inner.sessions.lock().expect("sessions").remove(id);
        self.inner.live.lock().expect("live").remove(id);
        self.inner
            .publish_order
            .lock()
            .expect("publish order")
            .remove(id);
        self.revoke_tokens(id);
        self.inner.project_scripts.forget_thread(id);
        self.inner.forge.forget_thread_prs(id);
        self.notify_secret_request(id);
    }

    /// Read the observed check state (`runAsCheck`) for a thread's completed run.
    pub fn observed_check(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
    ) -> crate::projects::ObservedCheckState {
        self.inner
            .project_scripts
            .read_observed_check_state(thread_id, run_id)
    }

    /// Subscribe to the providers list; the first subscription starts the initial probes.
    pub(crate) fn providers_subscribe(
        &self,
    ) -> tokio::sync::watch::Receiver<crate::providers::ProviderList> {
        let rx = self.inner.providers.subscribe();
        if self.inner.providers.claim_initial_probe() {
            let host = self.clone();
            let probes = tokio::spawn(async move {
                let _ = host.inner.providers.refresh(&host, None).await;
            });
            self.track(&probes);
        }
        rx
    }

    /// The providers list for a caller that needs it now (agent paths, CLI control): starts the
    /// initial probes when nothing subscribed yet (a headless host has no UI that would) and
    /// waits up to `within` for the first list. `None` while the first probes are still running.
    pub(crate) async fn providers_ready(
        &self,
        within: std::time::Duration,
    ) -> crate::providers::ProviderList {
        let mut rx = self.providers_subscribe();
        match tokio::time::timeout(within, rx.wait_for(Option::is_some)).await {
            Ok(Ok(list)) => list.clone(),
            _ => self.inner.providers.current(),
        }
    }

    /// Issue a new MCP token for a thread's next engine process and revoke the old ones.
    pub fn issue_token(
        &self,
        id: &ThreadId,
        process_generation: u64,
        screen_capable: bool,
    ) -> String {
        let (provider_instance_id, driver_kind, code_mode_setting) = self
            .inner
            .store
            .card(id)
            .map(|card| {
                let instance_id = card.engine.provider_instance_id.as_str();
                let inst = self.inner.providers.instance(instance_id);
                let driver = inst.as_ref().map(|i| i.driver.clone()).or_else(|| {
                    matches!(
                        instance_id,
                        "codex"
                            | "claudeAgent"
                            | "opencode"
                            | "opencode2"
                            | "pi"
                            | "omo"
                            | "muse"
                            | "antigravity"
                            | "acpRegistry"
                            | "grok"
                            | "cursor"
                            | "fx"
                    )
                    .then(|| instance_id.to_owned())
                });
                let code_mode = inst
                    .as_ref()
                    .map(|i| crate::providers::settings::code_mode_of(&i.config))
                    .unwrap_or(goat2_contracts::ProviderCodeMode::Auto);
                (Some(instance_id.to_owned()), driver, code_mode)
            })
            .unwrap_or((None, None, goat2_contracts::ProviderCodeMode::Auto));
        let model_id = self
            .inner
            .store
            .card(id)
            .map(|card| card.engine.model_selection.model);
        let token = crate::util::new_token();
        let mut tokens = self.inner.tokens.lock().expect("tokens");
        tokens.retain(|_, g| &g.thread_id != id);
        tokens.insert(
            token.clone(),
            McpGrant {
                thread_id: id.clone(),
                process_generation,
                host_generation: self.inner.opts.host_generation,
                model_id,
                screen_capable,
                driver_kind,
                provider_instance_id,
                code_mode_setting,
                client: None,
            },
        );
        token
    }

    pub(crate) fn revoke_tokens(&self, id: &ThreadId) {
        self.inner
            .tokens
            .lock()
            .expect("tokens")
            .retain(|_, g| &g.thread_id != id);
        self.inner.code_mode_probes.clear_thread(id);
        self.inner.ephemeral_scripts.purge_thread(id.as_str());
    }

    /// Persistent external MCP client token store (`<data_dir>/client-tokens.json`).
    pub fn client_tokens(&self) -> &crate::auth::ClientTokenStore {
        &self.inner.client_tokens
    }

    /// Machine-level fail-closed OS sandbox probe state (`goat2-screen-cell`).
    pub fn sandbox_probe(&self) -> &Arc<crate::screen::win_sandbox::SandboxProbeState> {
        &self.inner.sandbox_probe
    }

    /// Build `CodeCellApprovalMeta` and bind the ephemeral redacted script + journal pin when an
    /// approval request is opened from inside an active `goat_run` code cell (`ACTIVE_CODE_CELL_CALL`).
    pub(crate) fn code_cell_approval_for_request(
        &self,
        thread: &ThreadId,
        request_id: &RequestId,
        active: &crate::api::ActiveCodeCellCall,
    ) -> goat2_contracts::CodeCellApprovalMeta {
        self.inner.cell_journals.pin_for_request(
            thread.as_str(),
            &active.lineage_id,
            request_id.as_str(),
            None,
        );
        let script_blob_id = self
            .inner
            .ephemeral_scripts
            .blob_id_for_request(request_id.as_str())
            .unwrap_or_else(|| {
                self.inner.ephemeral_scripts.insert(
                    thread.as_str(),
                    request_id.as_str(),
                    active.redacted_script.as_ref().clone(),
                )
            });
        goat2_contracts::CodeCellApprovalMeta {
            cell_id: active.cell_id.clone(),
            lineage_id: active.lineage_id.clone(),
            blocked_step: active.step_index,
            blocked_path: active.path.clone(),
            blocked_line: active.call_line,
            blocked_args_summary: active.args_summary.clone(),
            completed_steps: active.completed_steps.clone(),
            script_blob_id: Some(script_blob_id),
        }
    }

    /// Register a live value for exact-match removal from approval text. The issuer retains the
    /// returned guard until that value is no longer live; empty values are refused.
    pub fn register_approval_value(
        &self,
        value: &str,
    ) -> Option<crate::secrets::approval_values::ApprovalValueRegistration> {
        self.inner.approval_values.register(value)
    }

    /// The future screen token issuer must expose only this registered wrapper.
    pub fn register_screen_invocation_token(
        &self,
        value: String,
    ) -> Option<crate::secrets::approval_values::RegisteredScreenToken> {
        self.inner.approval_values.register_screen_token(value)
    }

    /// The bot profiles now.
    pub(crate) fn bots_snapshot(&self) -> Vec<BotProfile> {
        self.inner.bots.lock().expect("bots").clone()
    }

    pub(crate) fn bot(&self, id: &BotId) -> Option<BotProfile> {
        self.inner
            .bots
            .lock()
            .expect("bots")
            .iter()
            .find(|b| &b.bot_id == id)
            .cloned()
    }

    /// Wake `subscribe_host_status` subscribers whenever the folders that do not answer change
    /// (fs_gate): at once when a probe times out or a stuck one returns, and within 5 s otherwise
    /// (a backoff that runs out, or a probe whose request was cancelled turning stuck, wakes nobody
    /// by itself; the recheck is one scan of the gate's small map).
    pub(crate) fn spawn_folder_status_watch(&self) {
        let weak = Arc::downgrade(&self.inner);
        let mut changes = goat2_host_worktree::fs_gate::watch_changes();
        let task = tokio::spawn(async move {
            let mut last: Vec<std::path::PathBuf> = Vec::new();
            loop {
                let listed: Vec<std::path::PathBuf> =
                    goat2_host_worktree::fs_gate::not_responding_folders()
                        .into_iter()
                        .map(|folder| folder.path)
                        .collect();
                if listed != last {
                    let Some(inner) = weak.upgrade() else {
                        return;
                    };
                    Host { inner }.notify_host_status();
                    last = listed;
                }
                let recheck = Duration::from_secs(5);
                tokio::select! {
                    changed = changes.changed() => if changed.is_err() { return },
                    _ = tokio::time::sleep(recheck) => {}
                }
                if weak.strong_count() == 0 {
                    return;
                }
            }
        });
        self.track(&task);
    }

    /// Current Dev-to-Nightly/Release import availability and one-time prompt state.
    pub fn dev_import_status(&self) -> Option<goat2_contracts::DevImportStatus> {
        // Fresh hosts auto-create the default main GOAT bot thread at startup; only count
        // user-created threads or a main bot thread with activity as non-fresh.
        let has_threads = self.inner.store.cards().iter().any(|card| {
            let is_untouched_default_main_bot = card.kind == goat2_contracts::ThreadKind::Bot
                && card.bot_id.as_ref().map(|b| b.as_str()) == Some("goat")
                && card.latest_user_message_at.is_none()
                && card.active_run_id.is_none()
                && card.latest_run_outcome.is_none()
                && card.latest_run_completed_at.is_none()
                && card.latest_answer_excerpt.is_empty();
            !is_untouched_default_main_bot
        });
        crate::dev_import::status(
            &self.inner.opts.data_dir,
            self.inner.opts.dev_data_dir.as_deref(),
            has_threads,
        )
    }

    /// Person-only import from the local GOAT 2 (Dev) data directory.
    ///
    /// P0-01.8 (v1 #3973): the import can turn memory off on a live host, so it runs under the
    /// memory send fence like the settings change: it waits (bounded) for provider writes that
    /// carry memory to finish and holds new ones until the imported settings are applied; when
    /// such a write does not finish in time the import is refused and nothing is imported.
    pub async fn import_from_dev(
        &self,
    ) -> Result<goat2_contracts::DevImportReport, crate::dev_import::DevImportError> {
        let Some(memory_fence) = self.inner.memory.send_fence_pause().await else {
            return Err(crate::dev_import::DevImportError::Internal(
                "Nothing was imported: a provider write that carries memory is still in progress. Try again."
                    .into(),
            ));
        };
        let host = self.clone();
        // The fence moves into the blocking task: a cancelled caller cannot release it while the
        // import still runs (a running blocking task is not cancelled with its awaiting future).
        tokio::task::spawn_blocking(move || {
            let _memory_fence = memory_fence;
            let _guard = host
                .inner
                .dev_import_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let result = crate::dev_import::run_import(
                &host,
                &host.inner.opts.data_dir,
                host.inner.opts.dev_data_dir.as_deref(),
            );
            host.notify_host_status();
            result
        })
        .await
        .map_err(|e| crate::dev_import::DevImportError::Internal(format!("dev import join: {e}")))?
    }

    /// Person-only dismissal of the one-time first-run offer to import from GOAT 2 (Dev).
    pub fn dismiss_dev_import_offer(&self) -> Result<(), crate::dev_import::DevImportError> {
        let _guard = self
            .inner
            .dev_import_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        crate::dev_import::dismiss_offer(
            &self.inner.opts.data_dir,
            self.inner.opts.dev_data_dir.as_deref(),
        )?;
        self.notify_host_status();
        Ok(())
    }

    /// Admitted runs include parked runs: they remain running in v1's activity projection.
    pub fn watch_active_runs(&self) -> tokio::sync::watch::Receiver<usize> {
        self.inner.sched.watch_active()
    }

    /// PRD providers P9 (`restart_provider_sessions`): stop every live engine session of
    /// `instance_id` whose thread is idle (no run, no start in flight) and whose program changed
    /// since it started ([crate::engine::EngineSession::program_status] Stale), under the idle
    /// stop's conditions (no open runless request or session sign-in, no running engine
    /// subagent, no queued engine continuation). Each thread's actor decides on its own state; a
    /// busy thread is skipped and restarts before its next turn instead. Each actor has
    /// [HostOptions::restart_stale_deadline] to answer, so one actor stuck in its current
    /// message cannot hold the answer for every thread: a late answer counts as not stopped,
    /// and an actor that reads the ask after the deadline leaves its session alone. The next
    /// turn of a stopped thread starts a new process that resumes the engine thread. Returns how
    /// many sessions were stopped.
    pub async fn restart_stale_sessions(&self, instance_id: &str) -> usize {
        let live: Vec<ThreadId> = self
            .inner
            .sessions
            .lock()
            .expect("sessions")
            .keys()
            .cloned()
            .collect();
        // A thread's provider instance is fixed once it has an input, so the card names the
        // instance its session runs on.
        let threads = live.into_iter().filter(|id| {
            self.inner
                .store
                .card(id)
                .is_some_and(|c| c.engine.provider_instance_id.as_str() == instance_id)
        });
        let deadline = tokio::time::Instant::now() + self.inner.opts.restart_stale_deadline;
        let mut asks = tokio::task::JoinSet::new();
        for id in threads {
            let (tx, rx) = oneshot::channel();
            if self.send_if_live(&id, Msg::RestartIfStale(tx)) {
                // At the deadline the receiver drops, which tells the actor nobody waits.
                asks.spawn(tokio::time::timeout_at(deadline, rx));
            }
        }
        let (mut stopped, mut timed_out) = (0, 0);
        while let Some(answer) = asks.join_next().await {
            match answer {
                Ok(Ok(Ok(Ok(true)))) => stopped += 1,
                Ok(Err(_elapsed)) => timed_out += 1,
                _ => {}
            }
        }
        if timed_out > 0 {
            tracing::warn!(
                instance = instance_id,
                timed_out,
                stopped,
                "restarting stale engine sessions: some threads were busy past the deadline and were not stopped"
            );
        }
        stopped
    }

    /// Interrupt active runs and shut down warm engine sessions bound to `instance_id` before
    /// signing that provider instance out, preventing live agent processes (e.g. `agy acp`) from
    /// refreshing and rewriting stale OAuth credentials back onto disk after logout.
    pub async fn stop_sessions_for_instance(&self, instance_id: &str) -> usize {
        let mut live: std::collections::HashSet<ThreadId> = self
            .inner
            .sessions
            .lock()
            .expect("sessions")
            .keys()
            .cloned()
            .collect();
        live.extend(self.inner.actors.lock().expect("actors").keys().cloned());
        let threads: Vec<ThreadId> = live
            .into_iter()
            .filter(|id| {
                self.inner
                    .store
                    .card(id)
                    .is_some_and(|c| c.engine.provider_instance_id.as_str() == instance_id)
            })
            .collect();
        if threads.is_empty() {
            return 0;
        }
        let deadline = tokio::time::Instant::now() + self.inner.opts.restart_stale_deadline;
        let mut asks = tokio::task::JoinSet::new();
        for id in threads {
            let (tx, rx) = oneshot::channel();
            if self.send_if_live(&id, actor::Msg::StopForProviderLogout(tx)) {
                asks.spawn(tokio::time::timeout_at(deadline, rx));
            }
        }
        let mut stopped = 0;
        while let Some(answer) = asks.join_next().await {
            if matches!(answer, Ok(Ok(Ok(true)))) {
                stopped += 1;
            }
        }
        stopped
    }

    /// Sample every live engine group once (idle-stopped processes have no session).
    pub fn sample_memory(&self) {
        self.sample_memory_with_snapshot(read_os_group_rss_snapshot);
    }

    /// Like [Self::sample_memory], taking a caller-supplied O(1) process-table snapshot function
    /// (maps Unix `pgid -> total RSS bytes`) for sessions with `uses_os_group_rss() == true`.
    pub fn sample_memory_with_snapshot<F>(&self, snapshot_os: F)
    where
        F: FnOnce() -> Option<HashMap<u32, u64>>,
    {
        self.sample_memory_inner(snapshot_os, None);
    }

    fn sample_memory_inner<F>(
        &self,
        snapshot_os: F,
        cancelled: Option<&std::sync::atomic::AtomicBool>,
    ) where
        F: FnOnce() -> Option<HashMap<u32, u64>>,
    {
        let is_cancelled =
            || cancelled.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire));
        if is_cancelled() {
            return;
        }
        let limit = self.inner.opts.memory_limit_bytes;
        let sessions: Vec<_> = self
            .inner
            .sessions
            .lock()
            .expect("sessions")
            .iter()
            .map(|(id, (pgen, s))| (id.clone(), *pgen, s.clone()))
            .collect();
        if sessions.is_empty() {
            return;
        }
        let needs_os_snapshot = sessions.iter().any(|(_, _, s)| {
            s.uses_os_group_rss() && s.process_group_id().is_some_and(|pgid| pgid > 0)
        });
        let os_snapshot = if needs_os_snapshot {
            snapshot_os()
        } else {
            None
        };
        if is_cancelled() {
            return;
        }
        for (id, pgen, session) in sessions {
            if is_cancelled() {
                return;
            }
            let bytes = if session.uses_os_group_rss() {
                let Some(pgid) = session
                    .process_group_id()
                    .and_then(|g| u32::try_from(g).ok())
                    .filter(|&g| g > 0)
                else {
                    continue;
                };
                let Some(ref table) = os_snapshot else {
                    continue;
                };
                table.get(&pgid).copied().unwrap_or(0)
            } else {
                let Some(bytes) = session.group_rss_bytes() else {
                    continue;
                };
                bytes
            };
            if is_cancelled() {
                return;
            }
            if bytes > limit {
                self.send(&id, Msg::MemoryLimit { pgen, bytes });
            } else if bytes.saturating_mul(100)
                >= limit.saturating_mul(u64::from(ENGINE_MEMORY_WARN_PERCENT))
                && self
                    .inner
                    .memory_warned
                    .lock()
                    .expect("warned")
                    .insert((id.clone(), pgen))
            {
                self.inner.stall.note(
                    "memory_warning",
                    serde_json::json!({ "thread": id, "rssBytes": bytes, "limitBytes": limit }),
                );
            }
        }
    }
}

/// Read resident set size (bytes) summed by process group id in one O(1) `/bin/ps` invocation.
#[cfg(unix)]
fn read_os_group_rss_snapshot() -> Option<HashMap<u32, u64>> {
    let mut ps = std::process::Command::new("/bin/ps");
    ps.args(["-A", "-o", "pgid=,rss="])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    // std output()'s stdio, spawned under the host's spawn lock (goat2_engine_api::spawn_guard);
    // the wait runs outside it.
    let output = goat2_engine_api::spawn_guard::spawn_locked(|| ps.spawn())
        .and_then(std::process::Child::wait_with_output)
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut totals: HashMap<u32, u64> = HashMap::new();
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let (Some(group), Some(rss)) = (fields.next(), fields.next()) else {
            continue;
        };
        let (Ok(pgid), Ok(rss_kib)) = (group.parse::<u32>(), rss.parse::<u64>()) else {
            continue;
        };
        if pgid == 0 {
            continue;
        }
        let entry = totals.entry(pgid).or_insert(0);
        *entry = entry.saturating_add(rss_kib.saturating_mul(1024));
    }
    Some(totals)
}

#[cfg(not(unix))]
fn read_os_group_rss_snapshot() -> Option<HashMap<u32, u64>> {
    None
}

/// A reserved child slot; see [Host::reserve_child].
pub(crate) struct ChildReservation {
    host: Host,
    parent: ThreadId,
}

impl Drop for ChildReservation {
    fn drop(&mut self) {
        let mut reserved = self
            .host
            .inner
            .child_reservations
            .lock()
            .expect("reservations");
        if let Some(n) = reserved.get_mut(&self.parent) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                reserved.remove(&self.parent);
            }
        }
    }
}

const HELD_QUEUES_FILE: &str = "held-queues.json";

fn load_held_queues(data_dir: &std::path::Path) -> HashSet<ThreadId> {
    let path = data_dir.join(HELD_QUEUES_FILE);
    let Ok(bytes) = std::fs::read(&path) else {
        return HashSet::new();
    };
    serde_json::from_slice::<Vec<ThreadId>>(&bytes)
        .unwrap_or_default()
        .into_iter()
        .collect()
}

fn save_held_queues(data_dir: &std::path::Path, held: &HashSet<ThreadId>) -> std::io::Result<()> {
    let target = data_dir.join(HELD_QUEUES_FILE);
    if held.is_empty() {
        return match std::fs::remove_file(&target) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err),
        };
    }
    if !data_dir.exists() {
        return Ok(());
    }
    let mut sorted: Vec<&str> = held.iter().map(ThreadId::as_str).collect();
    sorted.sort_unstable();
    let bytes = serde_json::to_vec(&sorted).map_err(std::io::Error::other)?;
    let tmp = target.with_extension(format!("{}.tmp", crate::util::new_id("h")));
    std::fs::write(&tmp, bytes)
        .and_then(|()| std::fs::rename(&tmp, &target))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
}

fn new_live() -> LiveThread {
    LiveThread {
        tx: broadcast::channel(live_residency::LIVE_RING_CAPACITY).0,
        streaming: Vec::new(),
        running_items: HashMap::new(),
        ended: std::collections::HashSet::new(),
        last_use: live_residency::next_use(),
    }
}

/// [Host::start_queued_input]'s answer: the start was accepted (acceptance is not execution).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedStart {
    /// The run carrying the input, once its run.started is written. None: the run waits for a
    /// run or process-start slot and starts by itself when one frees (or the start did not
    /// happen after all: a Stop, the fence, shutdown); the queue shows where the input is.
    pub run_id: Option<RunId>,
}

impl Host {
    /// Start one queued input of a stopped thread now, alone (`queued_run.start`, a later UI
    /// command). Decided by the thread's actor in one message; the Stop hold stays, so the other
    /// queued inputs wait after this run. Refusals, all before any effect: `restart_required`
    /// (fenced), `thread_running` (no Stop hold, or a run active or starting), `not_queued`
    /// (stale selection), `resend_held`, and the terminal UI's refusal. Authority is the
    /// caller's surface's (MCP: the caller's own child).
    pub async fn start_queued_input(
        &self,
        thread_id: &ThreadId,
        input_id: &goat2_contracts::InputId,
    ) -> Result<QueuedStart, actor::Refusal> {
        self.probe_queued_start_plan(thread_id).await;
        self.start_queued_input_after_probe(thread_id, input_id)
            .await
    }

    /// Probe without holding the command lock, caller's run fence, or the target actor.
    /// Admission always checks the current card and provider state again in the actor.
    async fn probe_queued_start_plan(&self, thread_id: &ThreadId) {
        if let Some(card) = self.inner.store.card(thread_id)
            && actor::effective_card_plan(self, &card)
        {
            let _ = self
                .inner
                .providers
                .instance_plan_mode(
                    self,
                    &card.engine.provider_instance_id,
                    self.inner.opts.plan_mode_enabled,
                )
                .await;
        }
    }

    async fn start_queued_input_after_probe(
        &self,
        thread_id: &ThreadId,
        input_id: &goat2_contracts::InputId,
    ) -> Result<QueuedStart, actor::Refusal> {
        let run_id =
            commands::ask(self, thread_id, |tx| Msg::StartQueued(input_id.clone(), tx)).await?;
        Ok(QueuedStart { run_id })
    }
}

#[cfg(test)]
mod start_gate_tests {
    use super::*;
    use crate::store::LaneAStore;

    #[tokio::test]
    async fn late_start_gate_binding_preserves_stopping_run() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let id = ThreadId::new("late-gate-caller");
        let run = RunId::new("late-gate-run");
        let permit = host
            .inner
            .sched
            .acquire(sched::Priority::Human)
            .await
            .unwrap();
        host.open_start_gate(&id, &run, 1, permit.slot(), Default::default());
        host.runtime_update(&id, |rt| rt.stopping = true);
        host.bind_start_gate(&id, 1, &run, "late-gate-turn");
        let runtime = host.runtime_of(&id).unwrap();
        assert_eq!(runtime.active_run.as_ref(), Some(&run));
        assert!(runtime.stopping, "late TurnStarted cleared Stop");
    }
}

#[cfg(test)]
mod command_tail_tests {
    use super::*;
    use goat2_contracts::limits::{COMMAND_OUTPUT_LIVE_MAX, COMMAND_OUTPUT_TAIL_UTF16};

    fn stream(item: &str, kind: ContentStreamKind) -> StreamingText {
        StreamingText {
            item_id: ItemId::from(item),
            stream: 0,
            kind,
            text: String::new(),
            units: 0,
            base: 0,
            written: 0,
            after_seq: 0,
            at: String::new(),
        }
    }

    /// A command's output keeps its last 64 Ki units with offsets into the whole stream; other
    /// kinds keep everything.
    #[test]
    fn command_output_keeps_its_tail_with_whole_stream_offsets() {
        let tail = COMMAND_OUTPUT_TAIL_UTF16 as u64;
        let mut out = stream("cmd", ContentStreamKind::CommandOutput);
        let chunk = "x".repeat(10_000);
        let mut offsets = Vec::new();
        for _ in 0..10 {
            offsets.push(out.push(&chunk));
        }
        assert_eq!(offsets, (0..10).map(|i| i * 10_000).collect::<Vec<u64>>());
        assert_eq!(out.units, 100_000);
        // Stored: cut back to the tail only past the slack, so not on every append.
        let held = utf16_len(&out.text);
        assert!(
            held >= tail && held <= tail + crate::util::command_tail_slack(),
            "{held}"
        );
        assert_eq!(out.base + held, out.units);
        // Sent: exactly the tail, at its base.
        let (base, sent) = out.sendable();
        assert_eq!((base, utf16_len(sent)), (100_000 - tail, tail));
        let mut text = stream("msg", ContentStreamKind::AssistantText);
        for _ in 0..10 {
            text.push(&chunk);
        }
        assert_eq!((text.base, utf16_len(&text.text)), (0, 100_000));
    }

    /// Past the live limit the least recently written command loses its text, keeps its length,
    /// and a later append still lands at the right offset.
    #[test]
    fn past_the_live_limit_the_least_recently_written_tail_goes() {
        let mut live: HashMap<ThreadId, LiveThread> = HashMap::new();
        for i in 0..=COMMAND_OUTPUT_LIVE_MAX {
            let mut thread = new_live();
            let mut s = stream(&format!("cmd-{i}"), ContentStreamKind::CommandOutput);
            s.push("output");
            thread.streaming.push(s);
            live.insert(ThreadId::from(format!("t{i}").as_str()), thread);
            bound_command_tails(&mut live);
        }
        let kept: Vec<&StreamingText> = live.values().flat_map(|t| t.streaming.iter()).collect();
        assert_eq!(
            kept.iter().filter(|s| s.holds_command_tail()).count(),
            COMMAND_OUTPUT_LIVE_MAX
        );
        let first = live
            .get_mut(&ThreadId::from("t0"))
            .unwrap()
            .streaming
            .first_mut()
            .unwrap();
        assert_eq!((first.text.as_str(), first.base, first.units), ("", 6, 6));
        assert_eq!(
            first.push("more"),
            6,
            "offsets continue after the tail went"
        );
        assert_eq!((first.text.as_str(), first.base), ("more", 6));
    }
}

#[cfg(test)]
mod phone_invite_tests;
#[cfg(test)]
mod snapshot_reads_tests;
#[cfg(test)]
mod thread_start_replay_tests;

#[cfg(test)]
mod shutdown_tests;
/// The tool outputs of a batch as they came, and the approval-value registrations they were
/// redacted against ([Host::seal_tool_outputs]).
struct SealedToolOutputs {
    generation: u64,
    originals: Vec<(usize, ToolOutput)>,
}

/// A command's, dynamic tool's, or file change's output/patch as the engine gave it.
enum ToolOutput {
    Command(String),
    Dynamic(serde_json::Value),
    FileChangePatch(String),
}

impl ToolOutput {
    fn restore(self, body: &mut goat2_contracts::TurnItemBody) {
        use goat2_contracts::TurnItemBody;
        match (self, body) {
            (Self::Command(original), TurnItemBody::CommandExecution { output, .. }) => {
                *output = Some(original)
            }
            (Self::Dynamic(original), TurnItemBody::DynamicTool { output, .. }) => {
                *output = Some(original)
            }
            (Self::FileChangePatch(original), TurnItemBody::FileChange { patch, .. }) => {
                *patch = Some(original)
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tool_output_seal_tests;

/// R2 P1: a keys store that is no longer private is refused, and the host says so once in its
/// diagnostics log with what the person can do (Windows: the permissions are what is checked).
#[cfg(all(test, windows))]
mod keys_status_tests;

#[cfg(test)]
mod disk_integration_tests;
