//! Sleep inhibition, ported from GOAT 1 `apps/server/src/background/KeepAwake.ts:20-144,238-273`
//! and `KeepAwake.test.ts:25-115,246-285` at 916b5ccc1b2. Activity integration is GOAT 2-specific.
use std::{process::Stdio, time::Duration};
use tokio::{
    process::{Child, Command},
    sync::watch,
    time::{Instant, sleep_until},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Idle,
    Display,
}

pub fn supports_keep_awake(platform: &str) -> bool {
    matches!(platform, "macos" | "linux" | "windows")
}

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
        "windows" => {
            let flags = if level == Level::Display {
                2147483651u32
            } else {
                2147483649u32
            };
            return Some((
                "powershell.exe".into(),
                vec![
                    "-NoProfile".into(),
                    "-NonInteractive".into(),
                    "-Command".into(),
                    format!(
                        "$t = Add-Type -Name Power -Namespace GOAT -PassThru -MemberDefinition '[DllImport(\"kernel32.dll\")] public static extern uint SetThreadExecutionState(uint f);'; [void]$t::SetThreadExecutionState([uint32]{flags}); Wait-Process -Id {pid}"
                    ),
                ],
            ));
        }
        _ => return None,
    };
    Some(("systemd-inhibit".into(), args))
}

struct Inhibitor {
    child: Child,
    #[cfg(windows)]
    job: std::os::windows::io::OwnedHandle,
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

fn spawn(program: &str, args: &[String]) -> std::io::Result<Inhibitor> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    cmd.no_console_window_with(0x00000200); // CREATE_NEW_PROCESS_GROUP
    #[cfg(windows)]
    let job = windows_job()?;
    // Spawned under the host's spawn lock (goat2_engine_api::spawn_guard).
    let child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())?;
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
        let process = child
            .raw_handle()
            .ok_or_else(|| std::io::Error::other("missing inhibitor handle"))?;
        // SAFETY: both handles are live and remain owned by this inhibitor.
        if unsafe { AssignProcessToJobObject(job.as_raw_handle(), process) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(Inhibitor {
        child,
        #[cfg(windows)]
        job,
    })
}

#[cfg(windows)]
fn windows_job() -> std::io::Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use windows_sys::Win32::System::JobObjects::{
        CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, SetInformationJobObject,
    };
    // SAFETY: null security/name select an unnamed job with default security.
    let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if raw.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: CreateJobObjectW returned a new owned handle.
    let job = unsafe { std::os::windows::io::OwnedHandle::from_raw_handle(raw) };
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: limits points to the correctly sized job information structure.
    if unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&limits) as u32,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    Ok(job)
}

async fn stop(inhibitor: &mut Inhibitor) {
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        // SAFETY: the job handle is live and belongs exclusively to this inhibitor.
        unsafe {
            windows_sys::Win32::System::JobObjects::TerminateJobObject(
                inhibitor.job.as_raw_handle(),
                1,
            );
        }
    }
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
    if let Err(err) = child.wait().await {
        tracing::warn!(%err, "keep-awake could not reap inhibitor");
    }
}

#[cfg(unix)]
async fn exited(child: &mut Child) -> std::io::Result<()> {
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
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[cfg(not(unix))]
async fn exited(child: &mut Child) -> std::io::Result<()> {
    child.wait().await.map(|_| ())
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
    run_with(
        &mut enabled,
        &mut active,
        &mut display,
        &mut shutdown,
        |level| {
            inhibitor(std::env::consts::OS, std::process::id(), level).expect("supported platform")
        },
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
    command: F,
    grace: Duration,
    initial_backoff: Duration,
) where
    F: Fn(Level) -> (String, Vec<String>),
{
    let mut child: Option<Inhibitor> = None;
    let mut grace_until: Option<Instant> = None;
    let mut retry_at: Option<Instant> = None;
    let mut backoff = initial_backoff;
    let mut level: Option<Level> = None;
    loop {
        if *shutdown.borrow() {
            break;
        }
        let on = *enabled.borrow();
        let wanted = if *display.borrow() {
            Some(Level::Display)
        } else if *active.borrow() {
            Some(Level::Idle)
        } else {
            None
        };
        if !on {
            grace_until = None;
            retry_at = None;
            level = None;
            backoff = initial_backoff;
            if let Some(mut c) = child.take() {
                stop(&mut c).await;
            }
        } else {
            if let Some(wanted) = wanted {
                grace_until = None;
                if level != Some(wanted) {
                    if let Some(mut c) = child.take() {
                        stop(&mut c).await;
                    }
                    retry_at = None;
                    backoff = initial_backoff;
                    level = Some(wanted);
                }
            } else if (child.is_some() || retry_at.is_some()) && grace_until.is_none() {
                grace_until = Some(Instant::now() + grace);
            }
            if (wanted.is_some() || grace_until.is_some()) && child.is_none() && retry_at.is_none()
            {
                let command = command(level.expect("held level"));
                match spawn(&command.0, &command.1) {
                    Ok(c) => {
                        tracing::info!(pid = ?c.child.id(), "keep-awake holding sleep inhibitor");
                        child = Some(c);
                    }
                    Err(err) => {
                        tracing::warn!(%err, "keep-awake inhibitor spawn failed");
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
            _ = async { sleep_until(grace_until.unwrap()).await }, if grace_until.is_some() => {
                grace_until = None; retry_at = None; level = None; backoff = initial_backoff;
                if let Some(mut c) = child.take() { stop(&mut c).await; }
            },
            _ = async { sleep_until(retry_at.unwrap()).await }, if retry_at.is_some() => { retry_at = None; },
            result = async { exited(&mut child.as_mut().unwrap().child).await }, if child.is_some() => {
                tracing::warn!(?result, "keep-awake inhibitor stopped");
                if let Some(mut c) = child.take() { stop(&mut c).await; }
                retry_at = Some(Instant::now() + backoff);
                backoff = (backoff * 2).min(Duration::from_secs(600));
            }
        }
    }
    if let Some(mut c) = child {
        stop(&mut c).await;
    }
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
    fn platform_commands_match_v1() {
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
        assert!(inhibitor("windows", 123, Level::Idle).unwrap().1[3].contains("2147483649"));
        assert!(inhibitor("windows", 123, Level::Display).unwrap().1[3].contains("2147483651"));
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
        let base = std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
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
                    (
                        "sh".into(),
                        vec![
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
        let base = std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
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
                    (
                        "sh".into(),
                        vec![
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
