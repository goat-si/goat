//! Sleep inhibition, ported from GOAT 1 `apps/server/src/background/KeepAwake.ts:20-144,238-273`
//! and `KeepAwake.test.ts:25-115,246-285` at 916b5ccc1b2. Activity integration is GOAT 2-specific.
#[cfg(not(windows))]
use std::process::Stdio;
use std::{io, process::ExitStatus, time::Duration};
#[cfg(not(windows))]
use tokio::process::{Child, Command};
use tokio::{
    sync::watch,
    time::{Instant, sleep_until},
};

#[cfg(any(windows, test))]
mod power;
#[cfg(windows)]
use power::acquire;
#[cfg(windows)]
type Inhibitor = power::Request<std::os::windows::io::OwnedHandle>;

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
async fn exited(inhibitor: &mut Inhibitor) -> io::Result<ExitStatus> {
    let child = &mut inhibitor.child;
    let pid = child
        .id()
        .ok_or_else(|| std::io::Error::other("missing child pid"))?;
    loop {
        let ready = {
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
            if result != 0 {
                return Err(std::io::Error::last_os_error());
            }
            unsafe { info.si_pid() != 0 }
        };
        if ready {
            return reap(inhibitor).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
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
    mut enabled: watch::Receiver<bool>,
    mut active: watch::Receiver<bool>,
    mut display: watch::Receiver<bool>,
    mut shutdown: watch::Receiver<bool>,
) {
    if !supports_keep_awake(std::env::consts::OS) {
        return;
    }
    let _sleep_monitor = crate::sleep_monitor::start_platform_sleep_monitor(
        crate::sleep_monitor::global_sleep_event_bus(),
    );
    run_with(
        &mut enabled,
        &mut active,
        &mut display,
        &mut shutdown,
        acquire,
        Duration::from_secs(60),
        Duration::from_secs(5),
    )
    .await;
}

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
    let mut held: Option<Inhibitor> = None;
    let mut grace_until: Option<Instant> = None;
    let mut retry_at: Option<Instant> = None;
    let mut backoff = initial_backoff;
    let mut level: Option<Level> = None;
    let mut degraded = None;
    loop {
        if *shutdown.borrow() {
            break;
        }
        let wanted = if *display.borrow() {
            Some(Level::Display)
        } else if *active.borrow() {
            Some(Level::Idle)
        } else {
            None
        };
        let next = if !*enabled.borrow() {
            None
        } else if wanted.is_none() && level.is_some() {
            let deadline = grace_until.get_or_insert_with(|| Instant::now() + grace);
            level.filter(|_| Instant::now() < *deadline)
        } else {
            wanted
        };
        if wanted.is_some() || next.is_none() {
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
        tokio::select! {
            changed = enabled.changed() => if changed.is_err() { break; },
            changed = active.changed() => if changed.is_err() { break; },
            changed = display.changed() => if changed.is_err() { break; },
            changed = shutdown.changed() => if changed.is_err() { break; },
            _ = async { sleep_until(grace_until.unwrap()).await }, if grace_until.is_some() => {},
            _ = async { sleep_until(retry_at.unwrap()).await }, if retry_at.is_some() => { retry_at = None; },
            result = async { exited(held.as_mut().unwrap()).await }, if held.is_some() => {
                let hold = held.take().expect("observed inhibitor");
                degraded = match result {
                    Ok(status) => rejected(status),
                    Err(_) => {
                        stop(hold).await;
                        None
                    }
                };
                if let Some(reason) = degraded {
                    report_degraded(reason, level.expect("active hold"));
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

// v1 KeepAwake.ts:189-199: settings changes take effect during a run.
pub fn keep_awake_setting_watch(
    mut settings: tokio::sync::watch::Receiver<goat2_contracts::HostSettings>,
    production: bool,
) -> (
    tokio::sync::watch::Receiver<bool>,
    tokio::task::JoinHandle<()>,
) {
    let mut enabled = production && settings.borrow().keep_awake_while_agents_work;
    tracing::info!(
        enabled,
        "keep-awake {} by setting",
        if enabled { "enabled" } else { "disabled" }
    );
    let (tx, rx) = tokio::sync::watch::channel(enabled);
    let task = tokio::spawn(async move {
        while settings.changed().await.is_ok() {
            let setting = settings.borrow_and_update().keep_awake_while_agents_work;
            let new = production && setting;
            if new != enabled {
                enabled = new;
                tracing::info!(
                    enabled,
                    "keep-awake {} by setting",
                    if enabled { "enabled" } else { "disabled" }
                );
            }
            tx.send_replace(enabled);
        }
        // If the settings store drops while the host runs (currently only at teardown), this
        // bridge ends and drops the enabled sender; keep_awake::run then ends, stopping keep-awake.
    });
    (rx, task)
}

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
