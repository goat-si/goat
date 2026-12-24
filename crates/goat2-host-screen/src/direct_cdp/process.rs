//! Launching Chromium for the direct backend and ending it with its whole process tree.
//!
//! The browser runs with a cleared environment ([ALLOWED_ENV_VARS]), a private
//! throwaway profile folder, every connection forced through the egress policy proxy, local DNS
//! turned off (`--host-resolver-rules`), and no non-proxied WebRTC UDP. DevTools listens on an
//! ephemeral loopback port (`--remote-debugging-port=0`) whose URL is read from stderr. A pipe
//! transport (no listening port at all) needs fds 3/4 set up without a `pre_exec` hook (the
//! production-pre-exec ratchet: on macOS a hook forces fork) and is a follow-up through
//! `posix_spawn` file actions under the spawn lock. [BrowserProcess] kills the process group
//! (Unix) or closes its kill-on-close job (Windows) on shutdown and on drop.

use super::profile_lock::{ProfileLock, probe_devtools_active_port};
use super::stability::WsInstanceGuard;
use super::transport::{CdpConnection, CdpError, CdpEvents};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::time::Instant;

/// What to launch.
#[derive(Clone, Debug)]
pub(crate) struct LaunchSpec {
    pub(crate) executable: PathBuf,
    /// The browser-wide egress proxy (`socks5://127.0.0.1:<port>`); contexts get their own.
    pub(crate) proxy_url: String,
    /// False only when the operator turned the renderer sandbox off (GOAT2_BROWSER_HELPER_SANDBOX=0).
    pub(crate) sandbox: bool,
}

/// Why a launch failed. Display carries no paths or browser output.
#[derive(Debug, thiserror::Error)]
pub(crate) enum LaunchError {
    #[error("the browser could not be started")]
    Spawn,
    #[error("the browser did not open its DevTools endpoint in time")]
    Timeout,
    #[error("the browser exited before it was ready")]
    Exited,
    #[error("the browser DevTools connection failed")]
    Connect(#[from] CdpError),
}

/// Environment variables passed from the host to the browser process; everything else is cleared, so host
/// tokens and ambient credentials never reach the browser.
pub(crate) const ALLOWED_ENV_VARS: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "TMPDIR",
    "TEMP",
    "TMP",
    "LANG",
    "LC_ALL",
    "XDG_CACHE_HOME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_RUNTIME_DIR",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "PLAYWRIGHT_BROWSERS_PATH",
    "GOAT2_BROWSER_HELPER_SANDBOX",
    "GOAT_SERVER_BROWSER_SANDBOX",
    "SYSTEMROOT",
    "WINDIR",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "PROGRAMFILES",
    "PROGRAMFILES(X86)",
    "COMSPEC",
    "PATHEXT",
];

/// Whether the operator turned the Chromium renderer sandbox off.
///
/// The renderer sandbox is on by default on every platform, Linux included; `--no-sandbox` is never
/// added on its own. A machine that cannot run it (an unprivileged container without user namespaces,
/// or Ubuntu with `kernel.apparmor_restrict_unprivileged_userns=1`, where Chromium exits "No usable
/// sandbox!") opts out explicitly with `GOAT2_BROWSER_HELPER_SANDBOX=0` (or the older
/// `GOAT_SERVER_BROWSER_SANDBOX=0`).
pub(crate) fn sandbox_disabled(get: &dyn Fn(&str) -> Option<std::ffi::OsString>) -> bool {
    [
        "GOAT2_BROWSER_HELPER_SANDBOX",
        "GOAT_SERVER_BROWSER_SANDBOX",
    ]
    .iter()
    .any(|key| get(key).as_deref() == Some(std::ffi::OsStr::new("0")))
}

/// The browser arguments for a launch (without the executable).
pub(crate) fn launch_args(spec: &LaunchSpec, profile_dir: &Path) -> Vec<std::ffi::OsString> {
    let mut user_data_dir = std::ffi::OsString::from("--user-data-dir=");
    user_data_dir.push(profile_dir.as_os_str());
    let mut args: Vec<std::ffi::OsString> = vec![
        "--remote-debugging-port=0".into(),
        "--remote-debugging-address=127.0.0.1".into(),
        user_data_dir,
        // The full browser without a window. Chrome before 128 ran its old headless mode for a bare
        // --headless; chrome-headless-shell takes any value.
        "--headless=new".into(),
        // Several tabs share one invisible window, and only one of them counts as visible. The others
        // must go on painting and running their timers, or a capture of them would wait or come out blank.
        "--disable-renderer-backgrounding".into(),
        "--disable-backgrounding-occluded-windows".into(),
        "--disable-background-timer-throttling".into(),
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
        // Playwright's default (as the retired Node helper's browser had it): no crash handler process, which
        // would also hold files in the profile folder and upload dumps of agent pages.
        "--disable-breakpad".into(),
        "--disable-background-networking".into(),
        "--disable-component-update".into(),
        "--disable-default-apps".into(),
        "--disable-extensions".into(),
        "--disable-sync".into(),
        "--disable-features=Translate,MediaRouter,OptimizationHints".into(),
        "--metrics-recording-only".into(),
        "--password-store=basic".into(),
        "--use-mock-keychain".into(),
        "--mute-audio".into(),
        "--hide-scrollbars".into(),
        "--disable-dev-shm-usage".into(),
        "--disable-gpu".into(),
        // Full Chrome blocks scripted popups by default. Each target attaches paused
        // for guard installation and tab-limit enforcement before it runs (popup.rs).
        "--disable-popup-blocking".into(),
        format!("--proxy-server={}", spec.proxy_url).into(),
        "--proxy-bypass-list=<-loopback>".into(),
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp".into(),
        "--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1".into(),
    ];
    if !spec.sandbox {
        args.push("--no-sandbox".into());
    }
    args.push("about:blank".into());
    args
}

/// The browser WebSocket URL in a "DevTools listening on ws://..." stderr line, loopback only.
pub(crate) fn parse_devtools_ws_url(line: &str) -> Option<String> {
    let rest = line.trim().strip_prefix("DevTools listening on ")?;
    let parsed = url::Url::parse(rest.trim()).ok()?;
    let loopback = match parsed.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    };
    (parsed.scheme() == "ws" && loopback && parsed.path().starts_with("/devtools/browser/"))
        .then(|| parsed.to_string())
}

/// The browser to run: an explicit executable, GOAT's verified headless shell cache, a
/// Playwright-managed Chromium, then an installed system browser.
pub(crate) fn resolve_browser(
    explicit: Option<&Path>,
    cache_dir: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(path) = explicit {
        return goat2_host_kit::chromium::is_runnable(path).then(|| path.to_path_buf());
    }
    cache_dir
        .and_then(|root| {
            goat2_host_kit::chromium::current_shell_platform()
                .and_then(|platform| goat2_host_kit::chromium::cached_shell(root, platform))
        })
        .or_else(crate::screen::headless_browser::playwright_chromium_in_env)
        .or_else(goat2_host_kit::chromium::system_browser)
}

/// A running browser. Dropping it kills the whole process tree and removes the profile folder.
pub(crate) struct BrowserProcess {
    child: Child,
    tree: goat2_engine_api::spawn_guard::ProcessTree,
    pid: Option<u32>,
    reaped: bool,
    profile_lock: Option<ProfileLock>,
    profile_dir: PathBuf,
}

/// How long a profile folder removal is retried after the kill (async shutdown and drop thread).
const PROFILE_REMOVAL_BUDGET: Duration = Duration::from_secs(10);
const PROFILE_REMOVAL_TICK: Duration = Duration::from_millis(50);

/// Whether `dir` is gone (removed now or already absent). Blocking: never on an async worker.
fn remove_profile_dir_once(dir: &Path) -> bool {
    match std::fs::remove_dir_all(dir) {
        Ok(()) => true,
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    }
}

/// Retries removing `dir` until it is gone or the budget ends (blocking; a thread of its own).
fn remove_profile_dir_blocking(dir: &Path) {
    let removal_by = std::time::Instant::now() + PROFILE_REMOVAL_BUDGET;
    while !remove_profile_dir_once(dir) {
        if std::time::Instant::now() >= removal_by {
            // The folder holds browsing data: say it stayed (never where, the path names the user).
            tracing::warn!("direct CDP: a browser profile folder could not be removed");
            return;
        }
        std::thread::sleep(PROFILE_REMOVAL_TICK);
    }
}

impl std::fmt::Debug for BrowserProcess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrowserProcess")
            .field("pid", &self.pid)
            .finish_non_exhaustive()
    }
}

fn new_profile_dir() -> std::io::Result<PathBuf> {
    use rand::RngCore;
    let dir = std::env::temp_dir().join(format!("goat2-cdp-{:016x}", rand::rng().next_u64()));
    // Only Unix narrows the mode; elsewhere the builder is used as made.
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&dir)?;
    Ok(dir)
}

impl BrowserProcess {
    /// Starts the browser and opens its DevTools connection before `deadline`.
    #[cfg(all(test, any(target_os = "linux", windows)))]
    pub(crate) async fn launch(
        spec: &LaunchSpec,
        deadline: Instant,
    ) -> Result<(Self, CdpConnection, CdpEvents), LaunchError> {
        Self::launch_guarded(spec, deadline, WsInstanceGuard::new()).await
    }

    /// Starts the browser and opens its DevTools connection bound to a shared [`WsInstanceGuard`].
    pub(crate) async fn launch_guarded(
        spec: &LaunchSpec,
        deadline: Instant,
        ws_guard: WsInstanceGuard,
    ) -> Result<(Self, CdpConnection, CdpEvents), LaunchError> {
        let profile_dir = new_profile_dir().map_err(|_| LaunchError::Spawn)?;
        let profile_lock = match ProfileLock::acquire(&profile_dir, Duration::from_secs(60)) {
            Ok(lock) => lock,
            Err(_) => {
                let _ = std::fs::remove_dir_all(&profile_dir);
                return Err(LaunchError::Spawn);
            }
        };
        let mut command = Command::new(&spec.executable);
        goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut command);
        command
            .args(launch_args(spec, &profile_dir))
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for key in ALLOWED_ENV_VARS {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        #[cfg(unix)]
        command.process_group(0);
        let spawned = goat2_engine_api::spawn_guard::ProcessTree::spawn(&mut command, |c| {
            goat2_engine_api::spawn_guard::spawn_locked(|| c.spawn())
        });
        let (child, tree) = match spawned {
            Ok(spawned) => spawned,
            Err(_) => {
                let _ = std::fs::remove_dir_all(&profile_dir);
                return Err(LaunchError::Spawn);
            }
        };
        let mut process = Self {
            pid: child.id(),
            child,
            tree,
            reaped: false,
            profile_lock: Some(profile_lock),
            profile_dir,
        };
        let stderr = process.child.stderr.take().ok_or(LaunchError::Spawn)?;
        let mut lines = BufReader::new(stderr).lines();
        let found = tokio::time::timeout_at(deadline, async {
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(url) = parse_devtools_ws_url(&line) {
                    return Some(url);
                }
            }
            None
        })
        .await;
        // On every error below, dropping `process` kills the tree and removes the profile.
        let (url, connect_deadline) = match found {
            Ok(Some(url)) => (url, deadline),
            Ok(None) => {
                if let Some(active_url) =
                    probe_devtools_active_port(&process.profile_dir, Duration::from_millis(500))
                        .await
                {
                    (
                        active_url,
                        deadline.max(Instant::now() + Duration::from_secs(2)),
                    )
                } else {
                    return Err(LaunchError::Exited);
                }
            }
            Err(_) => {
                if let Some(active_url) =
                    probe_devtools_active_port(&process.profile_dir, Duration::from_millis(500))
                        .await
                {
                    (
                        active_url,
                        deadline.max(Instant::now() + Duration::from_secs(2)),
                    )
                } else {
                    return Err(LaunchError::Timeout);
                }
            }
        };
        // Keep draining stderr (never logged) so the browser never blocks on a full pipe.
        tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
        let (connection, events) =
            CdpConnection::connect_ws_guarded(&url, connect_deadline, ws_guard).await?;
        process.touch_profile_heartbeat();
        Ok((process, connection, events))
    }

    /// Refreshes the managed profile lockfile's heartbeat timestamp.
    pub(crate) fn touch_profile_heartbeat(&self) {
        if let Some(lock) = self.profile_lock.as_ref() {
            let _ = lock.touch_heartbeat();
        }
    }

    /// The browser's process id (its process group id on Unix), for Linux zero-orphan tests.
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn pid(&self) -> Option<u32> {
        self.pid
    }

    /// Kills the whole tree now without waiting: the process group on Unix; on Windows the
    /// kill-on-close job, so renderer, GPU and utility processes end with the browser process
    /// (`start_kill` alone ends only the browser process).
    pub(crate) fn kill_now(&mut self) {
        #[cfg(unix)]
        if !self.reaped
            && let Some(pid) = self.pid
            && let Ok(pgid) = i32::try_from(pid)
        {
            // SAFETY: the unreaped leader still pins this numeric process group id.
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
        self.tree.kill(&mut self.child);
        if let Ok(Some(_)) = self.child.try_wait() {
            self.reaped = true;
        }
    }

    /// Kills the tree, reaps the browser (bounded) and removes the profile folder. Windows keeps
    /// the files of a killed process locked until it has fully exited, so removal is retried
    /// (bounded) instead of tried once.
    pub(crate) async fn shutdown(mut self) {
        self.kill_now();
        if !self.reaped
            && let Ok(Ok(_)) = tokio::time::timeout(Duration::from_secs(5), self.child.wait()).await
        {
            self.reaped = true;
        }
        // Release lockfile before profile directory removal.
        drop(self.profile_lock.take());
        // Taken, so the drop that follows has nothing left to remove.
        let dir = std::mem::take(&mut self.profile_dir);
        let _ = tokio::task::spawn_blocking(move || remove_profile_dir_blocking(&dir)).await;
    }
}

impl Drop for BrowserProcess {
    fn drop(&mut self) {
        self.kill_now();
        drop(self.profile_lock.take());
        if self.profile_dir.as_os_str().is_empty() {
            return;
        }
        // Off the async runtime: Windows keeps the files locked until the killed tree has exited.
        let dir = std::mem::take(&mut self.profile_dir);
        let fallback = dir.clone();
        let spawned = std::thread::Builder::new()
            .name("goat2-cdp-profile-removal".to_owned())
            .spawn(move || remove_profile_dir_blocking(&dir));
        if spawned.is_err() && !remove_profile_dir_once(&fallback) {
            tracing::warn!("direct CDP: a browser profile folder could not be removed");
        }
    }
}

#[cfg(test)]
#[path = "process_tests.rs"]
mod tests;
