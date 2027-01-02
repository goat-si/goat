//! One 127.0.0.1 axum server (`/ws`, `/mcp`, `/health`), `host.json`, the ready line.
//!
//! One server per machine and data dir (PRD /lifecycle, docs/DECISIONS.md 2026-11-29): the store
//! lock refuses a second host before it touches anything ([StartError::AlreadyRunning]), the port
//! is held on every local address ([bind_exclusive]), and `/health` names the server that answers
//! (pid, generation, instance) so a client checks it reached the server `host.json` describes.

use std::path::PathBuf;
use std::sync::Arc;
#[cfg(test)]
use std::{net::SocketAddr, path::Path};

use axum::Router;
use axum::routing::get;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::config::{EngineChoice, HostConfig, HostOwner};
use crate::control::fleet_http::{
    attach_origin_cors, cors_preflight_response, fleet_control_router,
};
use crate::core::{Host, HostOptions};
use crate::engine::EngineFactory;
use crate::engine::claude::claude_engine;
use crate::engine::codex::codex_factory;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

/// The host-process helpers (`host.json`, stop, status, the service probes) moved to
/// goat2-host-service (PART_HOT Wave 2, W2-service); `crate::server::...` keeps resolving.
pub use goat2_host_service::host_process::{
    GroupRecord, HostJson, HostJsonSnapshots, ensure_host_absent, get_health, process_gone,
    read_host_json, request_stop, request_stop_expecting, service_busy_threads, service_host,
    service_stopping, status, write_host_json,
};
// The owner log and the data dir moved to goat2-host-kit (R-FP-5); re-exported at their old path.
use goat2_host_assets::html_render::browser_install;
use goat2_host_kit::data_dir::prepare_data_dir_for_storage;
use goat2_host_kit::owner_log::append_owner_generation;
pub use goat2_host_kit::owner_log::{OWNER_LOG, OwnerGeneration, last_owner_generation};
use goat2_host_projects::vault_fence;
use goat2_host_service::maintenance::{HostMaintenanceRuntime, start_host};

/// The owner tag recorded in the owner log (v1 `serverOwnerTag`).
pub fn owner_tag(owner: HostOwner, owner_id: Option<&str>) -> String {
    match (owner, owner_id) {
        (HostOwner::App, Some(id)) => format!("app:{id}"),
        (HostOwner::App, None) => "app".to_owned(),
        (HostOwner::Service, _) => "service".to_owned(),
    }
}

/// The ready line printed to stdout once.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Ready {
    pub ws_url: String,
    pub mcp_url: String,
    pub port: u16,
    pub generation: u64,
}

/// Why a host did not start.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    /// Another host holds this data dir's store lock. Nothing was signalled or written; the app
    /// attaches to that host instead (`goat2-host` exits with [ALREADY_RUNNING_EXIT]).
    #[error("another goat2-host serves {}{}", .data_dir.display(), holder_text(.holder))]
    AlreadyRunning {
        data_dir: PathBuf,
        holder: Option<Box<HostJson>>,
    },
    #[error("{0}")]
    Failed(String),
}

impl From<String> for StartError {
    fn from(value: String) -> Self {
        Self::Failed(value)
    }
}

fn holder_text(holder: &Option<Box<HostJson>>) -> String {
    match holder {
        Some(h) => format!(
            " (pid {}, port {}, owner {})",
            h.pid,
            h.port,
            serde_json::to_value(h.owner)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default()
        ),
        None => String::new(),
    }
}

/// Exit code of `goat2-host` when another host already serves the data dir (EX_TEMPFAIL). The app
/// supervisor reads it as "attach to that one", never as a crash.
pub const ALREADY_RUNNING_EXIT: i32 = 75;

pub use crate::version::version;

/// Stamps [version] into goat2-host-kit's build info, which the crates below the facade read
/// (PART_HOT_W2 section 3 rule 6). Every entry point calls it first: `goat2-host`'s `main` and
/// [start_with_keep_awake] / [start_with_engine] / [start]. The first call wins. `bin/goat2.rs` stamps for itself.
pub fn stamp_build_info() {
    goat2_host_kit::build_info::set(version());
}

pub use goat2_host_kit::net::{PortGuard, bind_exclusive, with_tcp_nodelay};

pub struct Running {
    pub host: Host,
    pub ready: Ready,
    pub ui_token: String,
    pub data_dir: PathBuf,
    pub instance: String,
    server: tokio::task::JoinHandle<()>,
    /// Restart recovery (`Host::start`) and the search catch-up, after the listener answers.
    recovery: tokio::task::JoinHandle<()>,
    ticker: tokio::task::JoinHandle<()>,
    maintenance: HostMaintenanceRuntime,
    keep_awake_stop: tokio::sync::watch::Sender<bool>,
    keep_awake: tokio::task::JoinHandle<()>,
    port_guard: PortGuard,
    agent_listener: goat2_host_kit::agent_listener::AgentListener,
    snapshots: Arc<HostJsonSnapshots>,
    /// Keeps owned helper groups (phone daemon, speech worker) flowing into host.json (group_feed.rs).
    _owned_groups: goat2_engine_api::owned_groups::Subscription,
    _drain_listener: goat2_host_ports::control::machine::DrainListenerGuard,
    /// Detach / stop requests from the app (`/lifecycle`).
    pub lifecycle: Arc<crate::lifecycle::Lifecycle>,
    /// Voice PCM16 WebSocket relay & speech sidecar lifecycle handle (`/ws/speech/{session_id}`).
    pub speech: Arc<crate::speech::SpeechService>,
    chrome_bridge: Option<goat2_host_screen::chrome_bridge::broker::ChromeBridgeBroker>,
    cua: Option<Arc<crate::cua::engine::CuaAppEngine>>, // stopped after the engines (#4771)
}

impl Running {
    /// Handle to the local Chrome MV3 extension bridge broker, when active on this host.
    pub fn chrome_bridge(
        &self,
    ) -> Option<goat2_host_screen::chrome_bridge::broker::ChromeBridgeBrokerHandle> {
        self.chrome_bridge.as_ref().map(|b| b.handle())
    }

    /// The MCP endpoint of agent sessions, on their own port.
    pub fn agent_mcp_url(&self) -> &str {
        &self.agent_listener.mcp_url
    }

    /// Stop engines and the server.
    pub async fn shutdown(self) {
        // A recovery in flight ends first, as when start itself ran it (never cut halfway).
        let _ = self.recovery.await;
        self.keep_awake_stop.send_replace(true);
        let _ = self.keep_awake.await;
        if let Some(bridge) = self.chrome_bridge {
            bridge.shutdown().await;
        }
        self.speech.shutdown().await;
        self.host.shutdown().await;
        goat2_host_ports::apps::AppsHub::stop(&self.host.options().data_dir).await;
        futures_util::future::OptionFuture::from(self.cua.as_ref().map(|e| e.shutdown())).await;
        self.server.abort();
        self.ticker.abort();
        self.maintenance.shutdown().await;
        // The listener lives in the server task: wait until it is dropped, so the port is free
        // when shutdown returns.
        let _ = self.server.await;
        drop(self.port_guard);
        self.agent_listener.stop().await;
        // Still holding the store lock (self.host lives until the end of this function).
        self.snapshots.close();
    }
}

#[cfg(unix)]
fn own_pgid() -> i32 {
    // SAFETY: getpgrp has no preconditions.
    unsafe { libc::getpgrp() }
}

#[cfg(not(unix))]
fn own_pgid() -> i32 {
    0
}

/// Identity of a process (group leader): its start time and executable, read from the kernel
/// (goat2_host_service::host_process::process_identity). `None` when it is not alive.
pub(crate) fn process_identity(pid: i32) -> Option<String> {
    let pid = u32::try_from(pid).ok()?;
    goat2_host_service::host_process::process_identity(pid)
}

/// Kill process groups a previous host left behind. Called only after this host holds the
/// store lock (so the previous host is gone), never for our own group, and only for a group
/// whose leader still has exactly the identity recorded with it (start time + executable), so a
/// reused group id is never signalled. Returns what was killed and skipped, for the stall log.
#[cfg(unix)]
fn kill_leftovers(previous: &HostJson) -> serde_json::Value {
    let own = own_pgid();
    let mut groups: Vec<GroupRecord> = previous.engine_groups.clone();
    if previous.pid != std::process::id()
        && let Some(identity) = &previous.identity
    {
        groups.push(GroupRecord {
            pgid: previous.pgid,
            identity: identity.clone(),
        });
    }
    let (mut killed, mut skipped) = (Vec::new(), Vec::new());
    for group in groups {
        if group.pgid <= 1 || group.pgid == own {
            continue;
        }
        let now = process_identity(group.pgid);
        if now.as_deref() == Some(group.identity.as_str()) {
            // SAFETY: kill with a negative pid signals a process group; errors are ignored.
            unsafe {
                libc::kill(-group.pgid, libc::SIGKILL);
            }
            killed.push(json!({ "pgid": group.pgid, "identity": group.identity }));
        } else {
            skipped.push(json!({ "pgid": group.pgid, "recorded": group.identity, "now": now }));
        }
    }
    json!({ "killed": killed, "skipped": skipped })
}

#[cfg(not(unix))]
fn kill_leftovers(_previous: &HostJson) -> serde_json::Value {
    serde_json::Value::Null
}

/// Start the host: settle, serve, write `host.json`. The caller prints [Running::ready].
pub async fn start(cfg: HostConfig) -> Result<Running, StartError> {
    start_with_engine(cfg, None).await
}

/// Production follows v1 settings.ts:1217 and KeepAwake.ts:189-199.
pub async fn start_with_keep_awake(cfg: HostConfig) -> Result<Running, StartError> {
    start_inner(cfg, None, true).await
}

/// Like [start] with an explicit engine factory (tests).
pub async fn start_with_engine(
    cfg: HostConfig,
    engine: Option<Arc<dyn EngineFactory>>,
) -> Result<Running, StartError> {
    start_inner(cfg, engine, false).await
}

async fn start_inner(
    cfg: HostConfig,
    engine: Option<Arc<dyn EngineFactory>>,
    use_keep_awake_setting: bool,
) -> Result<Running, StartError> {
    stamp_build_info();
    // Before the store opens: it keeps a file open per thread it appends to.
    static RAISED: std::sync::Once = std::sync::Once::new();
    RAISED.call_once(|| {
        let (before, after) = raise_open_file_limit();
        tracing::info!(before, after, "open file limit");
    });
    let data_dir = prepare_data_dir_for_storage(&cfg.data_dir)
        .map_err(|e| format!("data dir {}: {e}", cfg.data_dir.display()))?;
    let host_json = data_dir.join("host.json");
    let ui_token = cfg.ui_token.clone().unwrap_or_else(crate::util::new_token);

    // The store lock comes first: a second host is refused here and signals or writes nothing.
    // host.json is read only afterwards (P5-S review): opening can wait for a lock a previous
    // host still held for a moment, and that host may have recorded engine groups meanwhile; the
    // record read after the lock is the one whose leftovers must be cleaned up.
    // A held lock is first waited for here, on the runtime: Store::open's own wait sleeps the
    // thread, and a previous host in this process (a restart) lets go of the lock when a task on
    // this runtime drops its last `Host` clone, which a current-thread runtime then never ran.
    // This wait holds nothing, so dropping the start in it leaves nothing behind. The open stays
    // on this thread: it settles runs the previous host left active, and its report belongs to
    // this start (an open detached from a dropped start would settle them unreported).
    let lock_wait = tokio::time::Instant::now() + goat2_thread_store::LOCK_WAIT;
    // A probe error is left to Store::open, which reports it.
    while goat2_thread_store::Store::lock_held(&data_dir).unwrap_or(false)
        && tokio::time::Instant::now() < lock_wait
    {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let (store, report) = match LaneAStore::open(&data_dir) {
        Ok(opened) => opened,
        Err(crate::store::StoreError::Locked) => {
            return Err(StartError::AlreadyRunning {
                data_dir: cfg.data_dir,
                holder: read_host_json(&host_json).map(Box::new),
            });
        }
        Err(e) => return Err(format!("thread store: {e}").into()),
    };
    let previous = read_host_json(&host_json);
    let stall = StallRecorder::open(&data_dir).map_err(|e| format!("stall log: {e}"))?;
    let ticker_stall = stall.clone();
    if let Some(previous) = &previous {
        stall.note("leftover_groups", kill_leftovers(previous));
    }
    stall.note(
        "store_open",
        serde_json::to_value(&report).unwrap_or_default(),
    );
    let settled: Vec<goat2_contracts::ThreadId> = report
        .settled
        .iter()
        .map(|s| goat2_contracts::ThreadId::new(s.thread_id.clone()))
        .collect();
    // Thread search (lane P5-S): every write indexes its own lines; the start-up catch-up below
    // reads only threads the index is behind. An index that cannot open leaves search off.
    let lane_a: Arc<dyn crate::store::ThreadStore> = Arc::new(store);
    let search = match crate::search::SearchIndex::open(&data_dir) {
        Ok(index) => Some(index),
        Err(why) => {
            tracing::warn!(%why, "thread search off");
            None
        }
    };
    let store: Arc<dyn crate::store::ThreadStore> = match &search {
        Some(index) => Arc::new(crate::search::SearchingStore::new(
            lane_a.clone(),
            index.clone(),
        )),
        None => lane_a.clone(),
    };
    // Bumped only once this host holds the store lock (a refused start changes nothing).
    // The generation outlives host.json (removed on a clean exit): `<dataDir>/generation`.
    let generation_path = data_dir.join("generation");
    let stored = std::fs::read_to_string(&generation_path)
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0);
    let generation = stored.max(previous.as_ref().map_or(0, |p| p.generation)) + 1;
    std::fs::write(&generation_path, format!("{generation}\n"))
        .map_err(|e| format!("generation file: {e}"))?;
    let real_engine = engine.is_none() && matches!(cfg.engine, EngineChoice::Codex);
    let factories = match engine {
        Some(engine) => std::collections::BTreeMap::from([("codex".to_owned(), engine)]),
        None => built_in_factories(&cfg, &data_dir),
    };
    let default_cwd = goat2_host_service::config::default_thread_cwd()?;
    let mut opts = HostOptions::new(data_dir.clone(), generation, ui_token.clone(), default_cwd)
        .with_peer_tools(Arc::new(goat2_host_mcp_dispatch::McpDispatch))
        .with_ws_remote(Arc::new(goat2_host_ws::WsRemoteDispatch))
        .with_scheduler_runner(Arc::new(goat2_host_scheduler::SchedulerDispatch))
        .with_slack_runtime(Arc::new(goat2_host_slack::SlackDispatch))
        .with_control_runtime(Arc::new(goat2_host_control_runtime::ControlRuntimeDispatch))
        .with_worktree_runtime(Arc::new(
            goat2_host_worktree_runtime::WorktreeRuntimeDispatch,
        ));
    opts.cloud_runtime = Some(Arc::new(
        goat2_host_cloud::cloud::CloudRuntimeDispatch::new(data_dir.clone()),
    ));
    opts.bot_runtime = Some(goat2_host_bot::BotService::FACTORY);
    opts.image_tools = image_tools_port(real_engine);
    opts.host_owner = cfg.owner;
    // GOAT2_MAX_RUNS: a fixed run cap (Part 1 demo, tests). Unset = admission by host pressure.
    opts.max_runs = max_runs_from_env()?;
    // GOAT2_AUTO_SETTLE_AFTER_SECS overrides HostOptions' 7-day auto-settle default (P5-T).
    if let Some(after) = auto_settle_after_from_env()? {
        opts.auto_settle_after = after;
    }
    goat2_host_core::core::production::apply_production_options(
        &mut opts,
        real_engine,
        use_keep_awake_setting.then_some(cfg.owner == HostOwner::Service),
    );
    // P3-U / WL-101 / WL-201: wire the real computer use engine (tests with fake engines keep none).
    let cua_desk = std::sync::Arc::new(crate::cua::desk::HostDesk::default());
    let mut cua_engine = None;
    let mut fake_preview_cua_stop = None;
    if let Some((hub, stop)) = crate::cua::live_frames::FakeE2eFrameSource::from_env() {
        opts.preview_frames = Some(hub);
        fake_preview_cua_stop = Some(stop);
    }
    if real_engine && crate::cua::status::serves() {
        let engine = std::sync::Arc::new(crate::cua::engine::CuaAppEngine::for_host_deferred(
            &data_dir,
            cua_desk.clone(),
        ));
        if opts.preview_frames.is_none() {
            opts.preview_frames = Some(engine.build_live_frames_hub());
        }
        cua_engine = Some(engine.clone());
        opts.app_engine = Some(engine);
        opts.cua_desk = Some(cua_desk.clone());
    }
    // S2-16: headless server browser fallback when no Electron desktop screen relay is attached.
    // Real hosts serve it from Rust over CDP (goat2_host_screen::direct_cdp) unless GOAT2_BROWSER_HELPER=0, and
    // download the pinned chrome-headless-shell once on the first openTab when no browser is installed.
    // Fake-engine test hosts get no headless browser, so no test host starts a browser it did not ask for.
    if real_engine
        && let Some(browser_cfg) =
            crate::screen::headless_browser::HeadlessBrowserConfig::for_host(&data_dir)
    {
        let install = browser_install::helper_installer(data_dir.clone());
        let headless = crate::screen::headless_browser::HeadlessBrowser::new(browser_cfg);
        opts.headless_browser = Some(Arc::new(headless.with_browser_installer(Some(install))));
    }
    if real_engine {
        let shared_daemon = crate::device::shared_native_phone_daemon(&data_dir);
        opts.shared_phone_daemon = shared_daemon.clone();
        opts.phone_engine = Some(std::sync::Arc::new(match shared_daemon {
            Some(daemon) => {
                crate::screen::phone_port::Goat2PhoneEngine::for_daemon_provider(daemon)
            }
            None => crate::screen::phone_port::Goat2PhoneEngine::for_host(&data_dir),
        }));
    }
    let chrome_bridge = if real_engine && std::env::var("GOAT2_CHROME_BRIDGE").as_deref() != Ok("0")
    {
        match goat2_host_screen::chrome_bridge::broker::ChromeBridgeBroker::start(
            &data_dir,
            version(),
        ) {
            Ok(broker) => Some(broker),
            Err(err) => {
                tracing::warn!(%err, "chrome bridge broker unavailable; continuing host startup");
                None
            }
        }
    } else {
        None
    };
    opts.chrome_bridge = chrome_bridge.as_ref().map(|b| b.handle());
    let phone_engine = opts.phone_engine.clone();
    let host = Host::open_with_factories(opts, store, factories, stall)
        .map_err(|e| format!("host: {e}"))?;
    if let Some(engine) = phone_engine {
        // A person's taps and typing on a device preview make agent phone mutations yield.
        use crate::screen::collab::HumanInputKind::{Tap, Typing};
        let sink = move |id: &str, typing: bool| {
            engine.note_human_input(id, if typing { Typing } else { Tap })
        };
        host.devices().attach_human_input_sink(Arc::new(sink));
    }
    // P4-B: new runs and commands wait for restart recovery, which runs once the listener answers.
    let sched = host.scheduler();
    sched.startup.begin(Box::new(sched.hold_new_runs()));
    let ticker = ticker_stall.spawn_ticker_while(host.watch_active_runs());
    // The doorbell decides every phone alert (output gate, settings, desktop hold and presence) and sends it to
    // the push relay when the host has one, and to paired phones' live sockets either way (phone_alerts/1), so a
    // phone without push still gets the host's decision instead of guessing it.
    // This machine's paired phones (R-D phones slice 3b), sent to the node on every registration.
    let phones = host.phones_or_init(|| Arc::new(crate::phones::Phones::load(&data_dir)));
    let phone_alerts =
        goat2_host_ports::push::phone_alerts::PhoneAlertHub::sealed(&data_dir, phones.clone());
    let relay = crate::pen_service::push_relay_for_server(&data_dir, real_engine);
    let doorbell = goat2_host_core::push::doorbell::Doorbell::spawn_routes(
        relay,
        Arc::new(host.doorbell_gate()),
        goat2_host_core::core::presence::system_probe(),
        goat2_host_core::push::doorbell::Timeouts::default(),
        Some(phone_alerts.clone()),
    )
    .map_err(|e| format!("push doorbell HTTP client: {e}"))?;
    if host.set_doorbell(doorbell).is_err() {
        return Err(String::from("push doorbell already installed").into());
    }
    if real_engine {
        host.start_real_server_services()?;
    }
    goat2_host_mcp_dispatch::overload_alerts::start(&host);
    cua_desk.attach(&host);
    if let Some(engine) = &cua_engine {
        engine.attach_settings(crate::api::WsHost::watch_settings(&host));
        engine.start_run_end_worker();
    }
    if let Some((stopped_flag, signal)) = fake_preview_cua_stop
        && let Some(mut rx) = crate::api::WsHost::watch_computer_use_state(&host)
    {
        tokio::spawn(async move {
            loop {
                stopped_flag.store(
                    rx.borrow().emergency_stopped,
                    std::sync::atomic::Ordering::Release,
                );
                signal.bump();
                if rx.changed().await.is_err() {
                    break;
                }
            }
        });
    }
    // G36 H3 part 2: the engine's permission guide goes through the attached desktop (the
    // screen relay's C5-44 frames, P3-S); the relay itself refuses when no capable desktop is
    // attached or the host does not serve the guide.
    if let (Some(engine), Some(relay)) = (&cua_engine, crate::api::WsHost::screen_relay(&host)) {
        engine.set_guide(std::sync::Arc::new(RelayGuide(relay)));
    }
    if let Some(index) = &search {
        host.set_search(index.clone());
    }
    // The provider rows hold the host's skills too: list them again when a skill file changes.
    let (weak, runtime) = (host.downgrade(), tokio::runtime::Handle::current());
    host.global_skills().on_change(move || {
        use goat2_host_engines::ProvidersHost;
        if let Some(host) = weak.upgrade() {
            let rows = host.clone();
            host.track(&runtime.spawn(async move {
                rows.providers().reload_host_skills(&rows).await;
            }));
        }
    });
    // Validate configured hook entries at startup on a blocking worker without blocking listener readiness.
    tokio::task::spawn_blocking(|| {
        if let Some(places) =
            goat2_host_diagnostics::doctor::hook_validation::StartupHookPlaces::from_system(None)
        {
            let _ = goat2_host_diagnostics::doctor::hook_validation::run_startup_hook_validation(
                &places,
                Some(&goat2_host_skills::parse_toml_to_json),
            );
        }
    });
    // ACP registry agents (v1 `acpRegistry`) beside the built-in drivers: catalog and installs
    // under the data dir. The fake engine stands in for Codex alone and has none.
    if real_engine {
        match crate::engine::acp::RegistrySource::new(&data_dir) {
            Ok(registry) => {
                registry.set_desktop_control_probe(std::sync::Arc::new(
                    goat2_host_cua::driver::is_helper_busy,
                ));
                host.set_acp_registry(registry);
            }
            // A fixed message from the HTTPS client builder: no path.
            Err(why) => tracing::warn!(%why, "ACP registry not available"),
        }
        // Provider CLIs a driver does not install itself install with their vendor's installer
        // (Settings > Providers Install, Reinstall, Update CLI; also from another machine).
        host.enable_provider_install_recipes();
    }

    let accounts = vault_fence_accounts(&cfg, &data_dir);
    let (listener, port_guard) =
        vault_fence::serve(cfg.port, &data_dir, host.settings_store(), accounts)?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let mcp_url = format!("http://127.0.0.1:{port}/mcp");
    host.set_mcp_url(mcp_url.clone());

    let instance = uuid::Uuid::new_v4().simple().to_string();
    let started_at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let owner_id = match cfg.owner {
        HostOwner::App => cfg.owner_id.clone(),
        HostOwner::Service => None,
    };
    append_owner_generation(
        &data_dir,
        &OwnerGeneration {
            generation,
            owner: owner_tag(cfg.owner, owner_id.as_deref()),
            instance: instance.clone(),
            pid: std::process::id(),
            started_at_ms,
        },
    )
    .map_err(|e| format!("{OWNER_LOG}: {e}"))?;
    let base = HostJson {
        pid: std::process::id(),
        pgid: own_pgid(),
        port,
        generation,
        token: Some(ui_token.clone()),
        screen_relay_credential: crate::api::WsHost::screen_relay(&host)
            .map(|relay| relay.credential_for_host_json().to_owned()),
        instance: instance.clone(),
        owner: cfg.owner,
        version: version(),
        identity: process_identity(own_pgid()),
        engine_groups: Vec::new(),
        owner_id: owner_id.clone(),
        started_at_ms,
        // The service verifies this against its registered path, which may traverse a junction.
        data_dir: cfg.data_dir.display().to_string(),
    };
    write_host_json(&host_json, &base).map_err(|e| format!("host.json: {e}"))?;
    let snapshots = Arc::new(HostJsonSnapshots::new(host_json.clone(), base));
    let (group_feed, owned_groups) =
        goat2_host_service::group_feed::GroupFeed::start(snapshots.clone());
    host.on_engine_groups(move |_seq, groups| group_feed.engines(groups));

    let (gateway_router, gateway_store) =
        crate::gateway::production(&host, ui_token.clone()).map_err(|e| format!("gateway: {e}"))?;
    let outbound_router = host.start_outbound_webhooks(ui_token.clone())?;
    // Test remotes and the mesh debug routes (debug builds only, logged; R-D S10). Real remotes come from the mesh
    // in a later slice.
    let test_remotes = crate::remote_links::test_remotes_from_env()?;
    let mesh_test = crate::remote_links::test_switch();
    // Remote card links, hydrated from <data dir>/remote_cards.sqlite before any link starts (never blocks start).
    let links = crate::remote_links::RemoteLinks::with_data_dir(&data_dir);
    for (machine, source) in test_remotes {
        links
            .add(machine, source, goat2_mesh::connect::DialRank::Direct)
            .map_err(|e| format!("{}: {e}", crate::remote_links::TEST_REMOTES_ENV))?;
    }
    let _ = host.set_remote_links(links.clone());
    // The test-only overflow trigger: the same object registers this host's cards subscriptions and serves
    // POST /debug/overflow below.
    let overflow = mesh_test.then(|| host.overflow_trigger_or_init());
    // Before any run starts (they wait for restart recovery): secrets that came sealed stay blocked until the phone
    // list and the first Pen snapshot were compared.
    let intake = Arc::new(goat2_host_mesh::secret_intake::SecretIntake::open_in(
        &data_dir,
        Box::new(goat2_host_mesh::secret_intake::HostKeys {
            pen_home: crate::pen_service::pen_node(&data_dir).dir,
            phones: phones.clone(),
        }),
    ));
    host.set_secret_intake(intake.clone());
    // Install one shared McpEnvBoundSink on McpServerStore so remote/local v2 MCP env secretRef
    // delivery and spawn-time resolution share the same live revocation-checked sink.
    if let Ok(mcp_store) = host.mcp_state().mcp_servers() {
        let sink = Arc::new(
            goat2_host_mesh::secret_intake::mcp_env_sink::McpEnvBoundSink::new(
                intake.clone(),
                Arc::clone(mcp_store.secret_store()),
            ),
        );
        let _ = mcp_store.set_bound_resolver(sink);
    }
    goat2_host_mesh::machine_check::serve(&phones, crate::pen_service::pen_node(&data_dir).dir);
    intake.watch_phones(&phones);
    // Fresh real hosts form an automatic solo. A failed identity lookup must never
    // make the display fallback "local" a voter.
    let control_machine_id =
        goat2_fleet::identity::device_id(&data_dir, || uuid::Uuid::new_v4().to_string())
            .unwrap_or_else(|_| "local".to_owned());
    let control_plane = crate::control_plane::ControlPlaneHandle::start_for_host(
        crate::control_plane::ControlPlaneConfig::for_host(
            data_dir.clone(),
            control_machine_id.clone(),
            real_engine,
        ),
        host.pen_links_slot(),
        host.memory(),
    )
    .await;
    let _ = host.set_control_plane(control_plane.clone());
    // Hook authoritative drain-state registry into both live fleet wakeups and Pen PeerAccess.
    let drain_registry = crate::control::machine::drain_registry_for_host(&host);
    let drain_sched_touch = host.scheduler().clone();
    let drain_listener = drain_registry.listen(Arc::new(move || drain_sched_touch.touch()));
    // #4437: load the decommission records; a decommission a restart interrupted (running, or waiting on the
    // machine's last run) carries on.
    let _ = crate::control::decommission::store_for_host(&host);
    // Host-managed speech service (wired into both the loopback HTTP router and the paired-phone
    // Pen router so paired phones can reach `/ws/speech/{session_id}` and `/api/voice/*`).
    let speech = crate::speech::SpeechService::new(data_dir.clone(), ui_token.clone());
    speech
        .attach_live_action_port(goat2_host_mcp_dispatch::live_actions::port(host.clone()))
        .map_err(|_| "Live action port already installed".to_string())?;
    // This host's Pen service goat2 (R-D S14): other machines of its mesh read its cards over Pen.
    let sched_touch = host.scheduler().clone();
    let _ = host.set_pen_service(crate::pen_service::spawn_managed(
        Arc::new(host.clone()),
        data_dir.clone(),
        crate::ws::WsOptions {
            phone_alerts: Some(phone_alerts.clone()),
            orchestration: Some(Arc::new(goat2_host_mcp_dispatch::McpSurface(host.clone()))),
            ..crate::ws::WsOptions::default()
        },
        crate::pen_service::MeshParts {
            links,
            bindings: Arc::new(crate::pen_links::Bindings::load(&data_dir)),
            alerts: host.identity_alerts().clone(),
            current: host.pen_links_slot().clone(),
            phones,
            secret_intake: Some(intake),
            on_change: Some(Arc::new(move || sched_touch.touch())),
            lan: crate::pen_lan::LIVE.then(|| crate::pen_lan::LanParts {
                switch: host.lan_switch().clone(),
                settings: host.settings_store().clone(),
            }),
            control_plane: Some(control_plane.clone()),
            drain_registry: Some(drain_registry),
            local_device_id: Some(control_machine_id),
            raft_reconnect_policy: crate::pen_service::RaftReconnectPolicy::default(),
            speech: Some(speech.clone()),
            devices: Some(host.devices().clone()),
            diagnostics: host.diagnostics().cloned(),
        },
    ));

    let apps = goat2_host_mcp_dispatch::goat_apps::start(&host);
    let app_webhooks = goat2_host_ws::goat_apps_http::webhook_router(apps.clone());
    let lifecycle = crate::lifecycle::Lifecycle::new(snapshots.clone(), cfg.owner);
    let health = json!({
        "ok": true,
        "generation": generation,
        "pid": std::process::id(),
        "pgid": own_pgid(),
        "instance": instance,
        "version": version(),
        "desktopHostCompatibility": goat2_host_kit::build_info::desktop_host_compatibility(),
        "ownerId": owner_id,
        "startedAtMs": started_at_ms,
        "dataDir": cfg.data_dir.display().to_string(),
    });
    let http_guard = crate::http_guard::HttpGuard::for_server(port);
    let ws_tickets = crate::auth::ws_ticket::WsTicketStore::default();
    let health_lifecycle = lifecycle.clone();
    let health_host = host.clone();
    let health_control_plane = control_plane.clone();
    let health_get_guard = http_guard.clone();
    let health_options_guard = http_guard.clone();
    // Weak ETag + zstd on read-heavy GETs (goat2_host_ws::http_wire): fleet reads, artifact frames,
    // code cell scripts, mesh debug. Writes, non-200 and `no-store` bodies (frames, scripts) pass
    // untouched; never on ws tickets, speech, device proxy, uploads, MCP or OAuth routes.
    let wire = || axum::middleware::from_fn(goat2_host_ws::http_wire::snapshot);
    // One router with one state, on both listeners.
    let for_agents = crate::mcp::router_with_challenge_store(
        Arc::new(goat2_host_mcp_dispatch::McpSurface(host.clone())),
        http_guard.challenges(),
        http_guard.config().require_mcp_runtime_challenge,
    )
    .merge(crate::assets::upload_router(host.attachment_uploads()))
    .merge(host.mcp_oauth_gateway_router());
    // Before the main server answers, so that a failure here leaves nothing running.
    let agent_listener = goat2_host_kit::agent_listener::AgentListener::start(
        goat2_host_control_runtime::control::agent_callers::only_agents(
            crate::diagnostics::otlp::http::traced(for_agents.clone()),
            host.clone(),
        ),
    )?;
    host.set_agent_mcp_url(agent_listener.mcp_url.clone());
    let app = Router::new()
        .merge(gateway_router)
        .merge(goat2_host_ws::bot_api_http::router(&host))
        .merge(outbound_router)
        .route(
            "/health",
            get(move |headers: axum::http::HeaderMap| {
                let mut health = health.clone();
                let detached = health_lifecycle.detached();
                let health_control_plane = health_control_plane.clone();
                let guard = health_get_guard.clone();
                async move {
                    use axum::response::IntoResponse;
                    health["owner"] = json!(if detached {
                        HostOwner::Service
                    } else {
                        HostOwner::App
                    });
                    health["startup"] = json!(health_host.scheduler().startup.phase());
                    let cp_health = match tokio::time::timeout(
                        std::time::Duration::from_millis(500),
                        health_control_plane.health_snapshot(),
                    )
                    .await
                    {
                        Ok(snapshot) => snapshot,
                        Err(_) => crate::control_plane::ControlPlaneHealth::failed(
                            "health snapshot timed out".to_owned(),
                        ),
                    };
                    health["controlPlane"] = json!(cp_health);
                    let mut resp = axum::Json(health).into_response();
                    attach_origin_cors(&guard, &headers, &mut resp);
                    resp
                }
            })
            .options(move |headers: axum::http::HeaderMap| {
                let guard = health_options_guard.clone();
                async move {
                    cors_preflight_response(
                        &guard,
                        &headers,
                        "GET, OPTIONS",
                        "authorization, content-type",
                    )
                }
            }),
        )
        .merge(crate::auth::ws_ticket::router_with_guard(
            ui_token.clone(),
            ws_tickets.clone(),
            http_guard.clone(),
        ))
        .merge(crate::ws::router_with_tickets_data_dir_and_orchestration(
            Arc::new(host.clone()),
            ws_tickets.clone(),
            data_dir.clone(),
            Some(Arc::new(goat2_host_mcp_dispatch::McpSurface(host.clone()))),
        ))
        .merge(crate::speech::router_with_tickets_and_guard(
            speech.clone(),
            ws_tickets,
            http_guard.clone(),
        ))
        .merge(crate::device::proxy::router(
            host.devices().clone(),
            http_guard.clone(),
        ))
        .merge(for_agents)
        .merge(crate::lifecycle::router(host.clone(), lifecycle.clone()))
        .merge(
            fleet_control_router(host.clone(), ui_token.clone(), http_guard.clone()).layer(wire()),
        )
        .merge(goat2_host_ws::auth_routing_router(
            (Arc::new(host.clone()), host.settings_store().clone()),
            (data_dir.clone(), ui_token.clone(), http_guard.clone()),
        ))
        .merge(goat2_host_ws::agent_approvals_http::router(
            Arc::new(goat2_host_mcp_dispatch::McpSurface(host.clone())),
            ui_token.clone(),
            http_guard.clone(),
        ))
        .merge(crate::assets::router(host.asset_service().clone()))
        .merge(host.artifact_render_router().layer(wire()))
        .merge(goat2_host_ws::goat_apps_http::router(
            apps,
            ui_token.clone(),
            http_guard.clone(),
        ))
        .merge(code_cell_scripts_router(host.clone(), http_guard.clone()).layer(wire()))
        .merge(goat2_host_ws::stage_http::router(
            cua_engine.clone(),
            ui_token.clone(),
            http_guard.clone(),
        ))
        .merge(crate::control::repl::router(
            host.clone(),
            http_guard.clone(),
        ));
    let app = match (host.remote_links(), overflow) {
        (Some(links), Some(overflow)) => app.merge(
            crate::remote_links::debug_router(
                links.clone(),
                crate::api::WsHost::ui_token(&host),
                overflow,
            )
            .layer(wire()),
        ),
        _ => app,
    }
    .layer(axum::middleware::from_fn_with_state(
        http_guard,
        crate::http_guard::middleware,
    ));
    let app = crate::diagnostics::otlp::http::traced(app);
    let server = tokio::spawn(async move {
        if let Err(err) = goat2_host_ws::ws::tcp_drain::serve(listener, app).await {
            tracing::error!(%err, "server stopped");
        }
    });
    // OperationalReady: recovery opens the startup barrier (or keeps it closed when it fails).
    let recovering = host.clone();
    let recovery = tokio::spawn(async move {
        // Search catches up first, so no command searches an index behind the store.
        if let Some(index) = search {
            crate::search::catch_up_at_start(index, recovering.store().clone()).await;
        }
        match recovering.start(&settled).await {
            Ok(()) => {
                goat2_host_control_runtime::control::account_moves::start(&recovering);
                goat2_host_bot::bot::auto_hub::webhook_transfer::start_webhook_ingress(
                    &recovering,
                    gateway_store,
                    app_webhooks,
                );
            }
            Err(err) => tracing::error!(%err, "recovery failed: writes and new runs stay closed"),
        }
    });
    let (keep_awake_stop, keep_awake) = crate::keep_awake::spawn_host_keep_awake(
        host.watch_active_runs(),
        host.keep_awake_activity_leases(),
        host.settings_store().watch(),
        use_keep_awake_setting,
    );

    Ok(Running {
        maintenance: start_host(&data_dir, real_engine, host.store(), host.diagnostics()),
        host,
        ready: Ready {
            ws_url: format!("ws://127.0.0.1:{port}/ws"),
            mcp_url,
            port,
            generation,
        },
        ui_token,
        data_dir: cfg.data_dir,
        instance,
        server,
        recovery,
        ticker,
        keep_awake_stop,
        keep_awake,
        port_guard,
        agent_listener,
        snapshots,
        _owned_groups: owned_groups,
        _drain_listener: drain_listener,
        lifecycle,
        speech,
        chrome_bridge,
        cua: cua_engine,
    })
}

mod open_files;
mod start_support;
pub use open_files::*;
pub(crate) use start_support::*;

/// Reads the provider accounts for the Vault fence, when it asks. Neither of their crates knows the other.
pub fn vault_fence_accounts(
    cfg: &HostConfig,
    data_dir: &std::path::Path,
) -> vault_fence::AskChosen {
    use goat2_contracts::EngineDriver::{Antigravity, ClaudeAgent, Codex, Fx, Grok};
    use goat2_host_engines::providers::fence_choices::{chosen, host_programs};
    let (programs, data_dir) = (
        host_programs([
            ("GOAT2_CODEX_BIN", Codex, cfg.codex_bin.clone()),
            ("GOAT2_CLAUDE_BIN", ClaudeAgent, cfg.claude_bin.clone()),
            ("GOAT2_GROK_BIN", Grok, cfg.grok_bin.clone()),
            ("GOAT2_FX_BIN", Fx, cfg.fx_bin.clone()),
            (
                "GOAT2_ANTIGRAVITY_BIN",
                Antigravity,
                cfg.antigravity_bin.clone(),
            ),
        ]),
        data_dir.to_path_buf(),
    );
    Arc::new(move || chosen(&data_dir, &programs))
}

#[cfg(all(test, unix))]
mod tests;

/// The image readiness check for session instructions. Real engines only: it runs the signed-in
/// image CLIs.
fn image_tools_port(real_engine: bool) -> Option<goat2_host_core::core::ImageToolsPort> {
    real_engine.then(|| -> goat2_host_core::core::ImageToolsPort {
        Arc::new(|assets, data_dir| {
            Box::pin(goat2_host_mcp::media_gen::session_image_tools(
                assets, data_dir,
            ))
        })
    })
}

#[cfg(test)]
pub(crate) mod test_support;

/// Port contract tests, on every OS (Windows: loopback exclusive, wildcard coexistence allowed).
#[cfg(test)]
mod port_tests;
/// `goat2-host stop` decides "gone" from the process itself on every OS (Windows included: a
/// stale host.json left by an exited process is not an error).
#[cfg(test)]
mod stop_tests;

#[cfg(test)]
mod image_port_tests;

#[cfg(test)]
mod fleet_cors_tests;
