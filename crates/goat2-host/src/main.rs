//! `goat2-host`: started by GOAT 2's Electron main (lane G), or `goat2-host serve` as this
//! machine's service. See README.md.

use goat2_host_kit::shell_environment;

use std::io::Read;

use goat2_host::config::{Command, UpdateCommand, home_dir};
use goat2_host::diagnostics::otlp;
use goat2_host::server::{ALREADY_RUNNING_EXIT, StartError};

/// Runs the calling thread at macOS QoS user-initiated, so the host stays responsive when the
/// machine is loaded (PRD perf.md: measured host stalls of 0.45 s median at load 40+). Engine
/// processes keep their own lower priority (nice 10 in the drivers).
fn user_initiated_qos() {
    #[cfg(target_os = "macos")]
    // SAFETY: sets the QoS class of the calling thread only; no memory is touched.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INITIATED, 0);
    }
}

/// Keep-alive for idle Tokio blocking-pool threads.
///
/// Tokio's default (10 s) interacts with glibc futex FIFO wakeups on Linux so a light background
/// trickle (~1-2 blocking ops/s) rotates through every parked thread and pins ~16+ idle blocking
/// threads indefinitely. Keeping `max_blocking_threads` at Tokio's default (512) preserves
/// `fs_gate::PROBES_IN_FLIGHT = 256` and nested `probe_blocking` headroom, while a 1 s keep-alive
/// lets transient bursts drain promptly when activity subsides.
const HOST_BLOCKING_THREAD_KEEP_ALIVE: std::time::Duration = std::time::Duration::from_secs(1);

/// Async worker threads for the I/O-bound host orchestrator (engine work runs in child processes).
/// Capping to `4..=8` avoids spawning 16-24+ idle async workers on high-core macOS/Linux machines
/// and cuts per-thread allocator arena RSS.
fn host_worker_threads(parallelism: usize) -> usize {
    parallelism.clamp(4, 8)
}

fn host_runtime_builder() -> tokio::runtime::Builder {
    let workers = host_worker_threads(std::thread::available_parallelism().map_or(4, |n| n.get()));
    let mut builder = tokio::runtime::Builder::new_multi_thread();
    builder
        .worker_threads(workers)
        .enable_all()
        .thread_keep_alive(HOST_BLOCKING_THREAD_KEEP_ALIVE)
        .on_thread_start(user_initiated_qos);
    builder
}

fn main() {
    // `goat2-host --chrome-native-host <origin>` (or Windows `goat2-chrome-native-host.exe`):
    // <10 ms stdio Native Messaging shim. Must run before any logging or Tokio server startup.
    if let Some(code) = goat2_host_screen::chrome_bridge::shim::maybe_run_from_args() {
        std::process::exit(code);
    }

    // Also `goat2-host --speech-worker <engine dir>`: the speech engine, one process per dictation;
    // and `goat2-host --document-text-worker <format>`: the text of one file, for thread search.
    if let Some(code) = goat2_host_kit::swap_exchange::maybe_run_from_args()
        .or_else(goat2_host_speech::worker::maybe_run_from_args)
        .or_else(goat2_host_search::documents::worker::maybe_run_from_args)
    {
        std::process::exit(code);
    }

    // `goat2-host --memory-embed-worker`: the out-of-process Bekko embedder the memory service
    // starts on demand (goat2_host_memory::embed_helper). It touches no host state.
    {
        use goat2_host_memory::embed_worker;
        let mut argv = std::env::args_os().skip(1);
        if argv.next().as_deref() == Some(std::ffi::OsStr::new(embed_worker::WORKER_FLAG)) {
            std::process::exit(embed_worker::run_from_args(argv));
        }
    }

    // `goat2-host --claude-orphan-reaper <root> <owner> <group>`: the host's Claude reaper (#5694), which waits for
    // its host to exit and then ends the processes of that host's Claude launches.
    if let Some(code) = goat2_engine_claude::process::orphans::maybe_run_reaper_from_args(|| {
        tracing_subscriber::fmt()
            .with_writer(std::io::stderr)
            .with_ansi(false)
            .with_max_level(tracing::Level::WARN)
            .init()
    }) {
        std::process::exit(code);
    }

    // Capture the Desktop passkey bridge socket & per-session bearer token into process-local
    // memory and immediately scrub them from the process environment before any exec, thread, or
    // Tokio runtime spawn so child engines/terminals can never inherit them.
    goat2_host::secrets::passkeys::capture_and_scrub_passkey_bridge_env();
    // A native binary has no use for ELECTRON_RUN_AS_NODE, which a host started from a shell under an
    // Electron app's Node-mode backend inherits; every shell, script, git, terminal and agent the host
    // starts would inherit it in turn and run Electron apps (`code`, Cursor, Slack, GOAT) as Node.
    // Helpers that run as Node get it set on their own command.
    // SAFETY: startup runs before the runtime or any other threads are created.
    unsafe { std::env::remove_var("ELECTRON_RUN_AS_NODE") };
    // An AppImage's library, Python and data folders are for the desktop app, not for what the host starts.
    shell_environment::leave_app_image();
    // The launchers' allocator settings took effect when the process started; drop the ones they
    // added so no child inherits them (service/env.rs HOST_MALLOC_ENV).
    goat2_host::service::env::take_host_malloc_env();

    // The build stamp the crates below the facade read (PART_HOT_W2 section 3 rule 6).
    goat2_host::server::stamp_build_info();

    // herdr-core runs `goat2-host --terminal-tui <cli> <args>` for a session's terminal UI. It
    // execs the CLI before any host argument parsing, logging, process group or runtime.
    {
        use goat2_host::terminal::tui;
        let mut argv = std::env::args_os().skip(1);
        if argv.next().as_deref() == Some(std::ffi::OsStr::new(tui::LAUNCH_FLAG)) {
            let err = tui::exec(argv);
            eprintln!("Could not launch the session's terminal UI: {err}");
            std::process::exit(1);
        }
    }
    shell_environment::restore_home();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // A one-shot scheduled task (service::windows_detached) names its log: stdout and stderr go there.
    if let Err(err) = goat2_host_service::service::windows_detached::apply_detached_log(&mut args) {
        eprintln!("goat2-host: {err}");
        std::process::exit(2);
    }
    // #4437: the decommission finalizer a retiring host starts detached (stop and uninstall it, then wipe).
    if args.first().map(String::as_str)
        == Some(goat2_host_service::decommission::FINALIZE_SUBCOMMAND)
    {
        std::process::exit(goat2_host_service::decommission::run_from_args(&args[1..]));
    }
    if let Some(code) = goat2_host::cli::try_run_host_subcommand(&args) {
        std::process::exit(code);
    }
    match goat2_host::service::env::take_service_unit(&mut args) {
        Ok(Some(unit)) => {
            #[cfg(windows)]
            if let Err(error) =
                goat2_host_service::service::windows_console::detach_private_console()
            {
                eprintln!("goat2-host: cannot detach service console: {error}");
                std::process::exit(1);
            }
            // SAFETY: startup runs before the runtime or any other threads are created.
            unsafe { std::env::set_var("GOAT2_SERVICE_UNIT", unit) };
        }
        Ok(None) => {}
        Err(err) => {
            eprintln!("goat2-host: {err}");
            std::process::exit(2);
        }
    }
    if std::env::var_os("GOAT2_SERVICE_UNIT").is_some()
        && args.first().is_some_and(|arg| arg == "serve")
    {
        let result = goat2_host::service::env::startup_data_dir(
            &args,
            goat2_engine_api::home::data_dir_env(),
            goat2_host::config::home_dir(),
        )
        .and_then(|dir| goat2_host::service::env::apply(&dir));
        if let Err(err) = result {
            eprintln!("goat2-host service: {err}");
            std::process::exit(1);
        }
    }
    let (cfg, wait) = match Command::from_env_and_args(args) {
        Ok(Command::Run { cfg, wait }) => (cfg, wait),
        Ok(Command::Service { command, data_dir }) => {
            return goat2_host::service::print_report(goat2_host::service::dispatch(
                command, &data_dir,
            ));
        }
        Ok(Command::ServiceActivate { data_dir }) => {
            let version = goat2_host::server::version();
            let result = goat2_host::service::activate::run(&data_dir, &version);
            return goat2_host::service::print_report(result);
        }
        Ok(Command::Version) => {
            println!(
                "{}",
                serde_json::json!({ "version": goat2_host::server::version() })
            );
            return;
        }
        Ok(Command::Status { data_dir }) => {
            let status = goat2_host::server::status(&data_dir);
            println!("{status}");
            std::process::exit(if status["running"] == true { 0 } else { 1 });
        }
        Ok(Command::Connect { data_dir, json }) => {
            let (report, running) = goat2_host::connect::report(&data_dir, json);
            println!("{report}");
            std::process::exit(if running { 0 } else { 1 });
        }
        Ok(Command::Update(UpdateCommand::Archive(options))) => {
            match goat2_host::update::run(&options) {
                Ok(report) => {
                    println!("{report}");
                    return;
                }
                Err(err) => {
                    eprintln!("goat2-host update: {err}");
                    std::process::exit(1);
                }
            }
        }
        Ok(Command::Update(UpdateCommand::Signed(options))) => {
            match goat2_host::service::updater::run_signed_cli_update(&options, home_dir()) {
                Ok(receipt) => {
                    println!(
                        "{}",
                        serde_json::to_string(&receipt).expect("signed update receipt json")
                    );
                    return;
                }
                Err(err) => {
                    eprintln!("goat2-host update: {err}");
                    std::process::exit(1);
                }
            }
        }
        Ok(Command::Stop { data_dir }) => match goat2_host::server::request_stop(&data_dir) {
            Ok(report) => {
                println!("{report}");
                return;
            }
            Err(err) => {
                eprintln!("goat2-host stop: {err}");
                std::process::exit(1);
            }
        },
        Err(err) => {
            eprintln!("goat2-host: {err}");
            std::process::exit(2);
        }
    };
    // Best-effort cleanup of any stale `.old` / `.old.<pid>-<nonce>` binaries left behind after a
    // Windows self-update swap; runs only when starting the host server, never on child `version`,
    // `status`, or `update` invocations.
    #[cfg(windows)]
    if let Ok(exe) = std::env::current_exe() {
        let _ = goat2_host::service::updater::cleanup_stale_old_binary(&exe);
    }
    // A serving host starts its Claude reaper with its first Claude launch (#5694); only this binary can, never a test.
    goat2_engine_claude::process::orphans::enable_reaper();
    // All changes here precede runtime threads. The collector's address and credentials leave the environment before
    // the login shell or anything else can inherit them.
    let otlp = otlp::take_env();
    // Before the login shell runs.
    let accounts = goat2_host::server::vault_fence_accounts(&cfg, &cfg.data_dir);
    goat2_host_projects::vault_fence::start_early(&cfg.data_dir, cfg.port, accounts);
    // Cache-first single-threaded hydration (<1 ms on warm boots; probes once on cold headless
    // miss and caches for future starts, strictly before Tokio threads start).
    shell_environment::hydrate_cached(&cfg.data_dir);
    #[cfg(unix)]
    // SAFETY: setpgid(0, 0) puts this process in its own group so the shell can stop the whole
    // host tree with one signal; no memory is touched.
    unsafe {
        libc::setpgid(0, 0);
    }
    user_initiated_qos();
    // Tracing is off by default (warnings and errors only); GOAT2_LOG turns more on, except the
    // WebSocket transport's payload lines (goat2_host::logging). Host tracing events also stream
    // into the rotated `<data_dir>/logs/host.jsonl` writer shared with `HostDiagnostics`.
    let export = {
        use tracing_subscriber::util::SubscriberInitExt;
        let host_log = match goat2_host::diagnostics::HostLogWriter::open(&cfg.data_dir) {
            Ok(writer) => {
                goat2_host::diagnostics::HostLogWriter::install_global(
                    &cfg.data_dir,
                    writer.clone(),
                );
                Some(writer)
            }
            Err(err) => {
                eprintln!("goat2-host: could not open host.jsonl diagnostic log: {err}");
                None
            }
        };
        let filter = tracing_subscriber::EnvFilter::try_from_env("GOAT2_LOG")
            .unwrap_or_else(|_| "warn".into());
        // host.log and the service log are files: colour only on a terminal.
        let ansi = std::io::IsTerminal::is_terminal(&std::io::stderr());
        let (config, problem) = match otlp {
            Ok(config) => (config, None),
            Err(problem) => (None, Some(problem)),
        };
        use goat2_host::logging::{subscriber_with_export, subscriber_with_host_log};
        let worker = if let Some((layer, worker)) = config.map(otlp::exporter) {
            subscriber_with_export(filter, std::io::stderr, ansi, host_log, layer).init();
            Some(worker)
        } else {
            subscriber_with_host_log(filter, std::io::stderr, ansi, host_log).init();
            None
        };
        if let Some(problem) = problem {
            tracing::warn!("telemetry export is off: {problem}");
        }
        worker
    };
    // From the start, not only once a vault key is loaded. Debug builds can be inspected until then.
    if !cfg!(debug_assertions) {
        goat2_host::secrets::harden_process();
    }
    let exit_on_stdin_close = cfg.exit_on_stdin_close;
    // Memory runs Bekko embeddings in `goat2-host --memory-embed-worker`, started on demand and
    // stopped when idle, so ONNX Runtime memory never stays in this process.
    goat2_host_memory::embed_helper::install_self_exec_worker();
    goat2_host_speech::install_self_exec_worker();
    goat2_host_search::documents::install_self_exec_worker();
    let runtime = host_runtime_builder().build().expect("tokio runtime");
    runtime.block_on(async move {
        let export = export.and_then(otlp::Worker::spawn);
        let mut waiting = false;
        let running = loop {
            // Keep disabled until the setting and its person-facing switch land.
            match goat2_host::server::start_with_keep_awake(cfg.clone()).await {
                Ok(running) => break running,
                Err(err @ StartError::AlreadyRunning { .. }) if wait => {
                    // A service waits for the app-owned host to leave (no restart loop).
                    if !waiting {
                        eprintln!("goat2-host: {err}; waiting for it to stop");
                        waiting = true;
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                }
                Err(err @ StartError::AlreadyRunning { .. }) => {
                    // One server per machine: the caller attaches to the running one.
                    eprintln!("goat2-host: {err}");
                    std::process::exit(ALREADY_RUNNING_EXIT);
                }
                Err(err) => {
                    eprintln!("goat2-host: {err}");
                    std::process::exit(1);
                }
            }
        };
        println!(
            "{}",
            serde_json::to_string(&running.ready).expect("ready line")
        );
        let (stop_tx, mut stop_rx) = tokio::sync::mpsc::unbounded_channel::<&'static str>();
        if exit_on_stdin_close {
            let tx = stop_tx.clone();
            let lifecycle = running.lifecycle.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 256];
                let mut stdin = std::io::stdin();
                while matches!(stdin.read(&mut buf), Ok(n) if n > 0) {}
                // The app went: an owned stop, decided under the lifecycle lock, so a detach that
                // won first keeps the host running and a detach after this is refused.
                if lifecycle.stop_if_owned().is_ok() {
                    let _ = tx.send("stdin closed");
                }
            });
        }
        {
            let tx = stop_tx.clone();
            let lifecycle = running.lifecycle.clone();
            tokio::spawn(async move {
                lifecycle.stopped().await;
                let _ = tx.send("stop requested");
            });
        }
        goat2_host::lifecycle::stop_on_signals(running.lifecycle.clone(), stop_tx.clone());
        let why = stop_rx.recv().await.unwrap_or("stopped");
        tracing::info!(why, "shutting down");
        running.shutdown().await;
        if let Some(export) = export {
            export.shutdown().await;
        }
    });
    runtime.shutdown_timeout(std::time::Duration::from_millis(500));
}

#[cfg(test)]
mod tests {
    use super::host_worker_threads;

    #[test]
    fn host_worker_threads_clamps_to_bounded_range() {
        assert_eq!(host_worker_threads(1), 4);
        assert_eq!(host_worker_threads(4), 4);
        assert_eq!(host_worker_threads(8), 8);
        assert_eq!(host_worker_threads(16), 8);
        assert_eq!(host_worker_threads(64), 8);
    }
}
