//! Sleep inhibition, ported from GOAT 1 `apps/server/src/background/KeepAwake.ts:20-144,238-273`
//! and `KeepAwake.test.ts:25-115,246-285` at 916b5ccc1b2. Activity integration is GOAT 2-specific.
#[cfg(not(windows))]
use std::process::Stdio;
use std::{io, process::ExitStatus, sync::Arc, time::Duration};
#[cfg(not(windows))]
use tokio::process::{Child, Command};
use tokio::{
    sync::watch,
    time::{Instant, sleep_until},
};

pub mod lease;
pub use lease::{
    ActivityLease, ActivityLeaseRegistry, DEFAULT_ACTIVITY_LEASE_TTL, DEFAULT_MAX_ACTIVITY_LEASES,
    MAX_ACTIVITY_LEASE_TTL, watch_combined_activity,
};

use crate::power::{PowerState, PowerStateProvider, SystemPowerStateProvider};

#[cfg(any(windows, test))]
mod power;
#[cfg(windows)]
use power::acquire;
#[cfg(windows)]
type Inhibitor = power::Request<std::os::windows::io::OwnedHandle>;

/// Default interval between battery-level safety checks while a hold is active or battery-blocked.
pub const DEFAULT_POWER_POLL_INTERVAL: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Idle,
    Display,
}

/// Static platform support. A rejected Linux request degrades only the current hold.
pub fn supports_keep_awake(platform: &str) -> bool {
    matches!(platform, "macos" | "linux" | "windows")
}

#[cfg(any(not(windows), test))]
fn inhibitor(platform: &str, pid: u32, level: Level) -> Option<(String, Vec<String>)> {
    let pid = pid.to_string();
    let args = match platform {
        "macos" => {
            let mut a = Vec::new();
            if level == Level::Display {
                a.push("-d".into());
            }
            a.extend(["-i".into(), "-w".into(), pid]);
            return Some(("caffeinate".into(), a));
        }
        "linux" => vec![
            if level == Level::Display {
                "--what=idle:sleep"
            } else {
                "--what=sleep"
            }
            .into(),
            "--who=GOAT".into(),
            "--why=Agents are working".into(),
            "--mode=block".into(),
            "tail".into(),
            format!("--pid={pid}"),
            "-f".into(),
            "/dev/null".into(),
        ],
        _ => return None,
    };
    Some(("systemd-inhibit".into(), args))
}

#[cfg(not(windows))]
fn acquire(level: Level) -> io::Result<Inhibitor> {
    let (program, args) = inhibitor(std::env::consts::OS, std::process::id(), level)
        .ok_or(io::ErrorKind::Unsupported)?;
    spawn(&program, &args)
}

#[cfg(not(windows))]
struct Inhibitor {
    child: Child,
}

#[cfg(unix)]
impl Drop for Inhibitor {
    fn drop(&mut self) {
        if let Some(pid) = self.child.id() {
            // The unreaped leader reserves this process-group ID even if it has exited.
            unsafe {
                libc::killpg(pid as i32, libc::SIGKILL);
            }
        }
    }
}

#[cfg(not(windows))]
fn spawn(program: &str, args: &[String]) -> std::io::Result<Inhibitor> {
    let program = goat2_engine_api::vault_fence::program::unchangeable(program)?;
    let mut cmd = Command::new(program);
    goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    let child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())?;
    Ok(Inhibitor { child })
}

#[cfg(windows)]
async fn stop(inhibitor: Inhibitor) {
    drop(inhibitor);
}

#[cfg(not(windows))]
async fn stop(mut inhibitor: Inhibitor) {
    if reap(&mut inhibitor).await.is_err() {
        tracing::warn!("keep-awake could not reap inhibitor");
    }
}

#[cfg(not(windows))]
async fn reap(inhibitor: &mut Inhibitor) -> io::Result<ExitStatus> {
    let child = &mut inhibitor.child;
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        // The unreaped child reserves its PID, so the group cannot belong to a later process.
        unsafe {
            libc::killpg(pid as i32, libc::SIGKILL);
        }
    }
    #[cfg(not(unix))]
    let _ = child.start_kill();
    child.wait().await
}

#[cfg(windows)]
async fn exited(_: &mut Inhibitor) -> io::Result<ExitStatus> {
    // A native request remains owned until the hold is dropped.
    std::future::pending().await
}

#[cfg(unix)]
fn waitid_exited_nowait(pid: u32) -> io::Result<bool> {
    loop {
        let mut info = unsafe { std::mem::zeroed::<libc::siginfo_t>() };
        // Observe without reaping: the PID stays reserved until the group is killed.
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                pid,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if result == 0 {
            return Ok(unsafe { info.si_pid() != 0 });
        }
        let err = std::io::Error::last_os_error();
        if err.kind() == io::ErrorKind::Interrupted {
            continue;
        }
        return Err(err);
    }
}

#[cfg(unix)]
async fn exited(inhibitor: &mut Inhibitor) -> io::Result<ExitStatus> {
    exited_counted(inhibitor, None).await
}

#[cfg(unix)]
async fn exited_counted(
    inhibitor: &mut Inhibitor,
    probes: Option<&std::sync::atomic::AtomicUsize>,
) -> io::Result<ExitStatus> {
    let pid = inhibitor
        .child
        .id()
        .ok_or_else(|| std::io::Error::other("missing child pid"))?;
    // Subscribe to SIGCHLD BEFORE probing waitid so an exit right after the probe cannot be missed.
    let mut sigchld = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::child())?;
    loop {
        if let Some(counter) = probes {
            counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        if waitid_exited_nowait(pid)? {
            return reap(inhibitor).await;
        }
        if sigchld.recv().await.is_none() {
            return Err(std::io::Error::other("SIGCHLD stream closed"));
        }
    }
}

#[cfg(not(any(unix, windows)))]
async fn exited(inhibitor: &mut Inhibitor) -> io::Result<ExitStatus> {
    inhibitor.child.wait().await
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Degraded {
    Missing,
    Denied,
    Rejected,
}

fn unavailable(error: &io::Error) -> Option<Degraded> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    match error.kind() {
        io::ErrorKind::NotFound => Some(Degraded::Missing),
        io::ErrorKind::PermissionDenied => Some(Degraded::Denied),
        _ => None,
    }
}

fn rejected(status: ExitStatus) -> Option<Degraded> {
    // The helper reports bus and policy failures via a nonzero exit. Avoid parsing
    // localized stderr or claiming a specific cause. Signals still get backoff.
    (cfg!(target_os = "linux") && status.code().is_some_and(|code| code != 0))
        .then_some(Degraded::Rejected)
}

/// Watches enabled and local activity until shutdown or a sender closes. False activity has v1's
/// 60-second grace; disabling or shutting down releases immediately. The task must be awaited.
pub async fn run(
    enabled: watch::Receiver<bool>,
    active: watch::Receiver<bool>,
    shutdown: watch::Receiver<bool>,
) {
    let (_display_tx, display) = watch::channel(false);
    run_with_display(enabled, active, display, shutdown).await;
}

/// A desktop-control assertion upgrades the inhibitor to display, independent of run activity.
pub async fn run_with_display(
    enabled: watch::Receiver<bool>,
    active: watch::Receiver<bool>,
    display: watch::Receiver<bool>,
    shutdown: watch::Receiver<bool>,
) {
    let (_display_setting_tx, display_setting) = watch::channel(false);
    run_with_display_setting(enabled, active, display_setting, display, shutdown).await;
}

/// Runs keep-awake with both the user's `keep_awake_display` setting (which upgrades active holds
/// to [`Level::Display`] without keeping the screen awake while idle) and an optional independent
/// desktop-control `display_override`.
pub async fn run_with_display_setting(
    mut enabled: watch::Receiver<bool>,
    mut active: watch::Receiver<bool>,
    mut display_setting: watch::Receiver<bool>,
    mut display_override: watch::Receiver<bool>,
    mut shutdown: watch::Receiver<bool>,
) {
    if !supports_keep_awake(std::env::consts::OS) {
        return;
    }
    let _sleep_monitor = crate::sleep_monitor::start_platform_sleep_monitor(
        crate::sleep_monitor::global_sleep_event_bus(),
    );
    run_with_power(
        &mut enabled,
        &mut active,
        &mut display_setting,
        &mut display_override,
        &mut shutdown,
        Arc::new(SystemPowerStateProvider),
        DEFAULT_POWER_POLL_INTERVAL,
        acquire,
        Duration::from_secs(60),
        Duration::from_secs(5),
    )
    .await;
}

/// Spawns the host keep-awake coordinator combining active agent runs, remote-client
/// [`ActivityLeaseRegistry`] leases, `keep_awake_while_agents_work` / `keep_awake_display`
/// settings, and the low-battery `< 20%` safety guard.
pub fn spawn_host_keep_awake(
    runs: watch::Receiver<usize>,
    leases: Arc<ActivityLeaseRegistry>,
    settings: watch::Receiver<goat2_contracts::HostSettings>,
    production: bool,
) -> (watch::Sender<bool>, tokio::task::JoinHandle<()>) {
    let (activity_rx, activity_bridge) = watch_combined_activity(runs, leases);
    let (enabled_rx, display_rx, settings_bridge) = keep_awake_settings_watch(settings, production);
    let (_override_tx, override_rx) = watch::channel(false);
    let (stop_tx, stop_rx) = watch::channel(false);
    let task = tokio::spawn(async move {
        let _keep_override_open = _override_tx;
        run_with_display_setting(enabled_rx, activity_rx, display_rx, override_rx, stop_rx).await;
        settings_bridge.abort();
        let _ = settings_bridge.await;
        activity_bridge.abort();
        let _ = activity_bridge.await;
    });
    (stop_tx, task)
}

#[cfg(all(test, unix))]
async fn run_with<F>(
    enabled: &mut watch::Receiver<bool>,
    active: &mut watch::Receiver<bool>,
    display: &mut watch::Receiver<bool>,
    shutdown: &mut watch::Receiver<bool>,
    acquire: F,
    grace: Duration,
    initial_backoff: Duration,
) where
    F: Fn(Level) -> io::Result<Inhibitor>,
{
    struct NeverLowBattery;
    impl PowerStateProvider for NeverLowBattery {
        fn power_state(&self) -> PowerState {
            PowerState {
                on_battery: Some(false),
                battery_percent: Some(100),
            }
        }
    }
    let (_display_setting_tx, mut display_setting) = watch::channel(false);
    run_with_power(
        enabled,
        active,
        &mut display_setting,
        display,
        shutdown,
        Arc::new(NeverLowBattery),
        DEFAULT_POWER_POLL_INTERVAL,
        acquire,
        grace,
        initial_backoff,
    )
    .await;
}

#[allow(clippy::too_many_arguments)] // discipline-allow: suppression-reason explicit channels and injectable power/acquire dependencies for deterministic unit testing
async fn run_with_power<F>(
    enabled: &mut watch::Receiver<bool>,
    active: &mut watch::Receiver<bool>,
    display_setting: &mut watch::Receiver<bool>,
    display_override: &mut watch::Receiver<bool>,
    shutdown: &mut watch::Receiver<bool>,
    power: Arc<dyn PowerStateProvider>,
    power_poll_interval: Duration,
    acquire: F,
    grace: Duration,
    initial_backoff: Duration,
) where
    F: Fn(Level) -> io::Result<Inhibitor>,
{
    let mut held: Option<Inhibitor> = None;
    let mut grace_until: Option<Instant> = None;
    let mut retry_at: Option<Instant> = None;
    let mut backoff = initial_backoff;
    let mut level: Option<Level> = None;
    let mut degraded = None;
    let mut low_battery_blocked = false;
    loop {
        if *shutdown.borrow() {
            break;
        }
        let is_enabled = *enabled.borrow();
        let wanted = if *display_override.borrow() {
            Some(Level::Display)
        } else if *active.borrow() {
            Some(if *display_setting.borrow() {
                Level::Display
            } else {
                Level::Idle
            })
        } else {
            None
        };
        let needs_power_check = is_enabled && (wanted.is_some() || level.is_some());
        let low_battery = if needs_power_check {
            let state = power.power_state();
            if state.is_low_battery() {
                if held.is_some() {
                    tracing::warn!(
                        battery_percent = ?state.battery_percent,
                        threshold = PowerState::LOW_BATTERY_THRESHOLD_PERCENT,
                        "releasing keep-awake assertion due to low battery"
                    );
                } else if !low_battery_blocked && wanted.is_some() {
                    tracing::info!(
                        battery_percent = ?state.battery_percent,
                        threshold = PowerState::LOW_BATTERY_THRESHOLD_PERCENT,
                        "declining keep-awake assertion while on low battery"
                    );
                }
                low_battery_blocked = true;
                true
            } else {
                if low_battery_blocked {
                    tracing::info!(
                        on_battery = ?state.on_battery,
                        battery_percent = ?state.battery_percent,
                        "power state recovered; keep-awake assertions re-enabled"
                    );
                    low_battery_blocked = false;
                }
                false
            }
        } else {
            low_battery_blocked = false;
            false
        };
        let next = if !is_enabled || low_battery {
            None
        } else if wanted.is_none() && level.is_some() {
            let deadline = grace_until.get_or_insert_with(|| Instant::now() + grace);
            level.filter(|_| Instant::now() < *deadline)
        } else {
            wanted
        };
        if low_battery || wanted.is_some() || next.is_none() {
            grace_until = None;
        }
        if next != level {
            if let Some(hold) = held.take() {
                stop(hold).await;
            }
            retry_at = None;
            backoff = initial_backoff;
            level = next;
            // A level change or brief idle gap belongs to the same hold.
            // Only a release permits another probe of a degraded capability.
            if level.is_none() {
                degraded = None;
            }
        }
        if let Some(level) = level
            && held.is_none()
            && retry_at.is_none()
            && degraded.is_none()
        {
            match acquire(level) {
                Ok(hold) => {
                    tracing::debug!(?level, "keep-awake inhibitor started");
                    held = Some(hold);
                }
                Err(err) => {
                    degraded = unavailable(&err);
                    if let Some(reason) = degraded {
                        report_degraded(reason, level);
                    } else {
                        tracing::warn!(kind = ?err.kind(), "keep-awake acquisition failed");
                        retry_at = Some(Instant::now() + backoff);
                        backoff = (backoff * 2).min(Duration::from_secs(600));
                    }
                }
            }
        }
        let power_check_at =
            (is_enabled && (wanted.is_some() || level.is_some()) && !power_poll_interval.is_zero())
                .then(|| Instant::now() + power_poll_interval);
        tokio::select! {
            changed = enabled.changed() => if changed.is_err() { break; },
            changed = active.changed() => if changed.is_err() { break; },
            changed = display_setting.changed() => if changed.is_err() { break; },
            changed = display_override.changed() => if changed.is_err() { break; },
            changed = shutdown.changed() => if changed.is_err() { break; },
            _ = async {
                if let Some(deadline) = grace_until {
                    sleep_until(deadline).await;
                }
            }, if grace_until.is_some() => {},
            _ = async {
                if let Some(deadline) = retry_at {
                    sleep_until(deadline).await;
                }
            }, if retry_at.is_some() => { retry_at = None; },
            _ = async {
                if let Some(deadline) = power_check_at {
                    sleep_until(deadline).await;
                }
            }, if power_check_at.is_some() => {},
            result = async {
                let hold = held.as_mut()?;
                Some(exited(hold).await)
            }, if held.is_some() => {
                let Some(result) = result else { continue };
                let Some(hold) = held.take() else { continue };
                degraded = match result {
                    Ok(status) => rejected(status),
                    Err(_) => {
                        stop(hold).await;
                        None
                    }
                };
                if let Some(reason) = degraded {
                    if let Some(level) = level {
                        report_degraded(reason, level);
                    } else {
                        tracing::warn!("keep-awake inhibitor ended without an active level");
                    }
                } else {
                    tracing::warn!("keep-awake inhibitor stopped");
                    retry_at = Some(Instant::now() + backoff);
                    backoff = (backoff * 2).min(Duration::from_secs(600));
                }
            }
        }
    }
    if let Some(hold) = held {
        stop(hold).await;
    }
}

fn report_degraded(reason: Degraded, level: Level) {
    tracing::info!(
        capability = "keep_awake",
        status = "degraded",
        ?reason,
        ?level,
        "continuing without sleep inhibition"
    );
}

/// Watches both `keep_awake_while_agents_work` and `keep_awake_display` from `HostSettings`.
pub fn keep_awake_settings_watch(
    mut settings: tokio::sync::watch::Receiver<goat2_contracts::HostSettings>,
    production: bool,
) -> (
    tokio::sync::watch::Receiver<bool>,
    tokio::sync::watch::Receiver<bool>,
    tokio::task::JoinHandle<()>,
) {
    let initial = settings.borrow().clone();
    let mut enabled = production && initial.keep_awake_while_agents_work;
    let mut keep_display = production && initial.keep_awake_display;
    tracing::info!(
        enabled,
        keep_display,
        "keep-awake {} by setting",
        if enabled { "enabled" } else { "disabled" }
    );
    let (enabled_tx, enabled_rx) = tokio::sync::watch::channel(enabled);
    let (display_tx, display_rx) = tokio::sync::watch::channel(keep_display);
    let task = tokio::spawn(async move {
        while settings.changed().await.is_ok() {
            let current = settings.borrow_and_update().clone();
            let next_enabled = production && current.keep_awake_while_agents_work;
            let next_display = production && current.keep_awake_display;
            if next_enabled != enabled || next_display != keep_display {
                enabled = next_enabled;
                keep_display = next_display;
                tracing::info!(
                    enabled,
                    keep_display,
                    "keep-awake {} by setting",
                    if enabled { "enabled" } else { "disabled" }
                );
            }
            enabled_tx.send_replace(enabled);
            display_tx.send_replace(keep_display);
        }
    });
    (enabled_rx, display_rx, task)
}

// v1 KeepAwake.ts:189-199: settings changes take effect during a run.
pub fn keep_awake_setting_watch(
    settings: tokio::sync::watch::Receiver<goat2_contracts::HostSettings>,
    production: bool,
) -> (
    tokio::sync::watch::Receiver<bool>,
    tokio::task::JoinHandle<()>,
) {
    let (enabled_rx, _display_rx, task) = keep_awake_settings_watch(settings, production);
    (enabled_rx, task)
}

#[cfg(test)]
mod extra_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_unix_platforms_use_helper_commands() {
        assert!(!supports_keep_awake("other"));
        assert_eq!(
            inhibitor("macos", 123, Level::Idle).unwrap().1,
            ["-i", "-w", "123"]
        );
        assert_eq!(
            inhibitor("macos", 123, Level::Display).unwrap().1,
            ["-d", "-i", "-w", "123"]
        );
        assert_eq!(
            inhibitor("linux", 123, Level::Display).unwrap().1[0],
            "--what=idle:sleep"
        );
        for level in [Level::Idle, Level::Display] {
            assert!(inhibitor("windows", 123, level).is_none());
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn helper_rejection_degrades_but_unexpected_termination_retries() {
        use std::os::unix::process::ExitStatusExt;

        let mut helper = spawn("false", &[]).unwrap();
        let status = exited(&mut helper).await.unwrap();
        assert_eq!(rejected(status), Some(Degraded::Rejected));
        assert!(helper.child.id().is_none());
        assert_eq!(rejected(ExitStatus::from_raw(libc::SIGKILL)), None);
        assert_eq!(rejected(ExitStatus::from_raw(0)), None);
        assert_eq!(
            unavailable(&io::ErrorKind::PermissionDenied.into()),
            Some(Degraded::Denied)
        );
        assert_eq!(unavailable(&io::ErrorKind::WouldBlock.into()), None);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test(start_paused = true)]
    async fn unavailable_helper_is_attempted_once_per_hold() {
        let (enabled_tx, mut enabled) = watch::channel(true);
        let (active_tx, mut active) = watch::channel(true);
        let (display_tx, mut display) = watch::channel(false);
        let (shutdown_tx, mut shutdown) = watch::channel(false);
        let directory = tempfile::tempdir().unwrap();
        let missing = directory.path().join("missing-inhibitor");
        let attempts = std::cell::Cell::new(0);
        let grace = Duration::from_secs(60);
        let runner = run_with(
            &mut enabled,
            &mut active,
            &mut display,
            &mut shutdown,
            |_| {
                attempts.set(attempts.get() + 1);
                spawn(missing.to_str().unwrap(), &[])
            },
            grace,
            Duration::from_secs(5),
        );
        tokio::pin!(runner);
        let tick = Duration::from_secs(10);
        for display in [false, true, false] {
            display_tx.send_replace(display);
            tokio::time::timeout(tick, &mut runner).await.unwrap_err();
            assert_eq!(attempts.get(), 1);
        }
        active_tx.send_replace(false);
        tokio::time::timeout(tick, &mut runner).await.unwrap_err();
        active_tx.send_replace(true);
        tokio::time::timeout(tick, &mut runner).await.unwrap_err();
        assert_eq!(attempts.get(), 1);
        active_tx.send_replace(false);
        tokio::time::timeout(grace + tick, &mut runner)
            .await
            .unwrap_err();
        active_tx.send_replace(true);
        tokio::time::timeout(tick, &mut runner).await.unwrap_err();
        assert_eq!(attempts.get(), 2);
        enabled_tx.send_replace(false);
        tokio::time::timeout(tick, &mut runner).await.unwrap_err();
        enabled_tx.send_replace(true);
        tokio::time::timeout(tick, &mut runner).await.unwrap_err();
        assert_eq!(attempts.get(), 3);
        shutdown_tx.send_replace(true);
        runner.await;
    }

    #[cfg(unix)]
    async fn started(path: &std::path::Path, previous: i32) -> i32 {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Ok(s) = std::fs::read_to_string(path)
                    && let Ok(pid) = s.trim().parse::<i32>()
                    && pid > 0
                    && pid != previous
                {
                    break pid;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("child started")
    }

    #[cfg(unix)]
    async fn reaped(pid: i32) {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if unsafe { libc::kill(pid, 0) } != 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("child reaped");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn host_settings_control_the_inhibitor() {
        let base = goat2_engine_api::home::home_dir()
            .unwrap()
            .join(".cache/goat2/scratch/desktop-keepawake");
        std::fs::create_dir_all(&base).unwrap();
        let dir = tempfile::tempdir_in(base).unwrap();
        let store = crate::settings::SettingsStore::open(dir.path());
        store
            .update(|s| s.keep_awake_while_agents_work = false)
            .unwrap();
        let (mut enabled, bridge) = keep_awake_setting_watch(store.watch(), true);
        let (mut embedded, embedded_bridge) = keep_awake_setting_watch(store.watch(), false);
        assert!(!*enabled.borrow());
        let ready = dir.path().join("ready");
        let arg = ready.to_string_lossy().into_owned();
        let attempts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let task_attempts = attempts.clone();
        let (_active_tx, mut active) = watch::channel(true);
        let (_display_tx, mut display) = watch::channel(false);
        let (shutdown_tx, mut shutdown) = watch::channel(false);
        let task = tokio::spawn(async move {
            run_with(
                &mut enabled,
                &mut active,
                &mut display,
                &mut shutdown,
                |_| {
                    task_attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    spawn(
                        "sh",
                        &[
                            "-c".into(),
                            "echo $$ > \"$1\"; exec sleep 300".into(),
                            "test".into(),
                            arg.clone(),
                        ],
                    )
                },
                Duration::from_secs(60),
                Duration::from_millis(50),
            )
            .await;
        });
        assert!(!ready.exists());
        store
            .update(|s| s.keep_awake_while_agents_work = true)
            .unwrap();
        embedded.changed().await.unwrap();
        assert!(!*embedded.borrow_and_update());
        let pid = started(&ready, 0).await;
        store
            .update(|s| s.keep_awake_while_agents_work = false)
            .unwrap();
        reaped(pid).await;
        shutdown_tx.send_replace(true);
        task.await.unwrap();
        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 1);
        bridge.abort();
        embedded_bridge.abort();
        let _ = bridge.await;
        let _ = embedded_bridge.await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn grace_disable_and_shutdown_reap_the_inhibitor() {
        let base = goat2_engine_api::home::home_dir()
            .unwrap()
            .join(".cache/goat2/scratch/desktop-keepawake");
        std::fs::create_dir_all(&base).unwrap();
        let dir = tempfile::tempdir_in(base).unwrap();
        let ready = dir.path().join("ready");
        let ready_arg = ready.to_string_lossy().into_owned();
        let (enabled_tx, mut enabled) = watch::channel(true);
        let (active_tx, mut active) = watch::channel(true);
        let (display_tx, mut display) = watch::channel(false);
        let (shutdown_tx, mut shutdown) = watch::channel(false);
        let task = tokio::spawn(async move {
            run_with(
                &mut enabled,
                &mut active,
                &mut display,
                &mut shutdown,
                |_| {
                    spawn(
                        "sh",
                        &[
                            "-c".into(),
                            "trap '' TERM; echo $$ > \"$1\"; exec sleep 300".into(),
                            "inhibitor-test".into(),
                            ready_arg.clone(),
                        ],
                    )
                },
                Duration::from_millis(300),
                Duration::from_millis(50),
            )
            .await;
        });
        // The child's readiness precedes every deadline being exercised.
        let pid = started(&ready, 0).await;
        active_tx.send_replace(false);
        tokio::time::sleep(Duration::from_millis(50)).await;
        active_tx.send_replace(true);
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(
            unsafe { libc::kill(pid, 0) },
            0,
            "short idle gap retains child"
        );
        display_tx.send_replace(true);
        let display_pid = started(&ready, pid).await;
        reaped(pid).await;
        display_tx.send_replace(false);
        let idle_pid = started(&ready, display_pid).await;
        reaped(display_pid).await;
        enabled_tx.send_replace(false);
        reaped(idle_pid).await;
        enabled_tx.send_replace(true);
        let pid2 = started(&ready, idle_pid).await;
        active_tx.send_replace(false);
        reaped(pid2).await;
        active_tx.send_replace(true);
        let pid3 = started(&ready, pid2).await;
        // An unexpected exit is retried with backoff.
        unsafe {
            libc::kill(pid3, libc::SIGKILL);
        }
        let pid4 = started(&ready, pid3).await;
        shutdown_tx.send_replace(true);
        task.await.unwrap();
        reaped(pid4).await;
    }
}
