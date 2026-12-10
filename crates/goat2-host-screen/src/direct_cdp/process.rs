//! Launching Chromium for the direct backend and ending it with its whole process tree.
//!
//! The browser runs with a cleared environment (the browser helper's allowlist), a private
//! throwaway profile folder, every connection forced through the egress policy proxy, local DNS
//! turned off (`--host-resolver-rules`), and no non-proxied WebRTC UDP. On Unix it talks over
//! the DevTools pipe (fds 3 and 4), so no other local process can reach a debugging port; the
//! port mode (`--remote-debugging-port=0`, loopback, URL read from stderr) serves Windows.
//! [BrowserProcess] kills the process group (Unix) or job (Windows) on shutdown and on drop.

use super::transport::{CdpConnection, CdpError, CdpEvents};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::time::Instant;

/// How the browser exposes its DevTools endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LaunchMode {
    /// `--remote-debugging-pipe` on fds 3/4 (Unix only).
    Pipe,
    /// `--remote-debugging-port=0` on loopback, the URL read from stderr.
    Port,
}

impl LaunchMode {
    pub(crate) fn platform_default() -> Self {
        if cfg!(unix) { Self::Pipe } else { Self::Port }
    }
}

/// What to launch.
#[derive(Clone, Debug)]
pub(crate) struct LaunchSpec {
    pub(crate) executable: PathBuf,
    /// The browser-wide egress proxy (`socks5://127.0.0.1:<port>`); contexts get their own.
    pub(crate) proxy_url: String,
    /// False only when the operator turned the renderer sandbox off (GOAT2_BROWSER_HELPER_SANDBOX=0).
    pub(crate) sandbox: bool,
    pub(crate) mode: LaunchMode,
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

/// Whether the operator turned the Chromium renderer sandbox off (same switches as the helper).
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
    let mut args: Vec<std::ffi::OsString> = vec![
        match spec.mode {
            LaunchMode::Pipe => "--remote-debugging-pipe".into(),
            LaunchMode::Port => "--remote-debugging-port=0".into(),
        },
        {
            let mut arg = std::ffi::OsString::from("--user-data-dir=");
            arg.push(profile_dir.as_os_str());
            arg
        },
        "--headless".into(),
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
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
        .or_else(crate::screen::browser_helper::playwright_chromium_in_env)
        .or_else(goat2_host_kit::chromium::system_browser)
}

/// A running browser. Dropping it kills the whole process tree and removes the profile folder.
pub(crate) struct BrowserProcess {
    child: Child,
    _tree: goat2_engine_api::spawn_guard::ProcessTree,
    pid: Option<u32>,
    reaped: bool,
    profile_dir: PathBuf,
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
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&dir)?;
    Ok(dir)
}

fn base_command(spec: &LaunchSpec, profile_dir: &Path) -> std::process::Command {
    let mut command = std::process::Command::new(&spec.executable);
    command
        .args(launch_args(spec, profile_dir))
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    for key in crate::screen::browser_helper::ALLOWED_ENV_VARS {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    command
}

#[cfg(unix)]
mod pipe_fds {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

    /// A pipe whose two ends are close-on-exec.
    pub(super) fn pipe() -> std::io::Result<(OwnedFd, OwnedFd)> {
        let mut fds = [0 as RawFd; 2];
        // SAFETY: fds points to two writable ints; pipe fills both on success.
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: both fds were just returned by pipe and are owned by nobody else.
        let (read, write) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        for fd in [&read, &write] {
            // SAFETY: fd is a valid open descriptor owned by this function.
            if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok((read, write))
    }

    /// In the child after fork: put `read` on fd 3 and `write` on fd 4 (both inheritable).
    /// Only async-signal-safe calls.
    pub(super) fn install(read: RawFd, write: RawFd) -> std::io::Result<()> {
        // Move both above the target slots first so one dup2 never clobbers the other.
        // SAFETY: plain descriptor syscalls in the forked child on descriptors it inherited.
        unsafe {
            let high_read = libc::fcntl(read, libc::F_DUPFD, 10);
            let high_write = libc::fcntl(write, libc::F_DUPFD, 10);
            if high_read < 0 || high_write < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::dup2(high_read, 3) < 0 || libc::dup2(high_write, 4) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            libc::close(high_read);
            libc::close(high_write);
        }
        Ok(())
    }
}

impl BrowserProcess {
    /// Starts the browser and opens its DevTools connection before `deadline`.
    pub(crate) async fn launch(
        spec: &LaunchSpec,
        deadline: Instant,
    ) -> Result<(Self, CdpConnection, CdpEvents), LaunchError> {
        let profile_dir = new_profile_dir().map_err(|_| LaunchError::Spawn)?;
        let result = Self::launch_in(spec, profile_dir.clone(), deadline).await;
        if result.is_err() {
            let _ = std::fs::remove_dir_all(&profile_dir);
        }
        result
    }

    async fn launch_in(
        spec: &LaunchSpec,
        profile_dir: PathBuf,
        deadline: Instant,
    ) -> Result<(Self, CdpConnection, CdpEvents), LaunchError> {
        let mut std_command = base_command(spec, &profile_dir);
        match spec.mode {
            LaunchMode::Pipe => {
                #[cfg(unix)]
                {
                    use std::os::fd::AsRawFd;
                    use std::os::unix::process::CommandExt;
                    let (chrome_read, our_write) =
                        pipe_fds::pipe().map_err(|_| LaunchError::Spawn)?;
                    let (our_read, chrome_write) =
                        pipe_fds::pipe().map_err(|_| LaunchError::Spawn)?;
                    let (raw_read, raw_write) = (chrome_read.as_raw_fd(), chrome_write.as_raw_fd());
                    std_command.stderr(Stdio::null());
                    // SAFETY: the hook only calls async-signal-safe descriptor syscalls.
                    unsafe {
                        std_command.pre_exec(move || pipe_fds::install(raw_read, raw_write));
                    }
                    let mut process = Self::spawn(std_command, profile_dir)?;
                    // The child holds its own copies now.
                    drop((chrome_read, chrome_write));
                    let write = tokio::net::unix::pipe::Sender::from_owned_fd(our_write)
                        .map_err(|_| LaunchError::Spawn)?;
                    let read = tokio::net::unix::pipe::Receiver::from_owned_fd(our_read)
                        .map_err(|_| LaunchError::Spawn)?;
                    let (connection, events) = CdpConnection::over_pipe(read, write);
                    // Prove the endpoint answers before handing it out.
                    match connection
                        .call(None, "Browser.getVersion", serde_json::json!({}), deadline)
                        .await
                    {
                        Ok(_) => Ok((process, connection, events)),
                        Err(CdpError::Timeout) => {
                            process.kill_now();
                            Err(LaunchError::Timeout)
                        }
                        Err(_) => {
                            process.kill_now();
                            Err(LaunchError::Exited)
                        }
                    }
                }
                #[cfg(not(unix))]
                {
                    let _ = (std_command, profile_dir, deadline);
                    Err(LaunchError::Spawn)
                }
            }
            LaunchMode::Port => {
                std_command.stderr(Stdio::piped());
                let mut process = Self::spawn(std_command, profile_dir)?;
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
                let url = match found {
                    Ok(Some(url)) => url,
                    Ok(None) => {
                        process.kill_now();
                        return Err(LaunchError::Exited);
                    }
                    Err(_) => {
                        process.kill_now();
                        return Err(LaunchError::Timeout);
                    }
                };
                // Keep draining stderr (never logged) so the browser never blocks on a full pipe.
                tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
                match CdpConnection::connect_ws(&url, deadline).await {
                    Ok((connection, events)) => Ok((process, connection, events)),
                    Err(error) => {
                        process.kill_now();
                        Err(error.into())
                    }
                }
            }
        }
    }

    fn spawn(
        std_command: std::process::Command,
        profile_dir: PathBuf,
    ) -> Result<Self, LaunchError> {
        let mut command = Command::from(std_command);
        command.kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);
        let (child, tree) = goat2_engine_api::spawn_guard::ProcessTree::spawn(&mut command, |c| {
            goat2_engine_api::spawn_guard::spawn_locked(|| c.spawn())
        })
        .map_err(|_| LaunchError::Spawn)?;
        Ok(Self {
            pid: child.id(),
            child,
            _tree: tree,
            reaped: false,
            profile_dir,
        })
    }

    /// The browser's process id (also its process group id on Unix).
    pub(crate) fn pid(&self) -> Option<u32> {
        self.pid
    }

    /// Kills the whole tree now without waiting.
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
        let _ = self.child.start_kill();
        if let Ok(Some(_)) = self.child.try_wait() {
            self.reaped = true;
        }
    }

    /// Kills the tree, reaps the browser (bounded) and removes the profile folder.
    pub(crate) async fn shutdown(mut self) {
        self.kill_now();
        if !self.reaped
            && let Ok(Ok(_)) = tokio::time::timeout(Duration::from_secs(5), self.child.wait()).await
        {
            self.reaped = true;
        }
        let _ = tokio::fs::remove_dir_all(&self.profile_dir).await;
    }
}

impl Drop for BrowserProcess {
    fn drop(&mut self) {
        self.kill_now();
        let _ = std::fs::remove_dir_all(&self.profile_dir);
    }
}

#[cfg(test)]
#[path = "process_tests.rs"]
mod tests;
