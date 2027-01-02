//! Launching Chromium for the direct backend and ending it with its whole process tree.
//!
//! The browser runs with a cleared environment ([ALLOWED_ENV_VARS]), a private
//! throwaway profile folder, every connection forced through the egress policy proxy, local DNS
//! turned off (`--host-resolver-rules`), and no non-proxied WebRTC UDP. DevTools listens on an
//! ephemeral loopback port (`--remote-debugging-port=0`) whose URL is read from stderr. While a Vault fence is installed it
//! listens on no port, because agents could connect to it. It then talks over the pipes of `--remote-debugging-pipe`, which
//! a shell puts in place before it becomes the browser (no `pre_exec` hook). [BrowserProcess] kills the process group
//! (Unix) or closes its kill-on-close job (Windows) on shutdown and on drop.

use super::diagnostics::{self, LaunchProblem};
#[cfg(target_os = "linux")]
use super::profile_lock::write_disable_printing_preference;
use super::profile_lock::{
    OrphanReapOutcome, ProcessIdentity, ProfileLock, clean_stale_chromium_singletons,
    clear_orphan_record, persistent_profile_path, prepare_profile_dirs, probe_devtools_active_port,
    read_orphan_record, reap_verified_orphan, write_orphan_record,
};
use super::stability::WsInstanceGuard;
use super::transport::{CdpConnection, CdpError, CdpEvents, CdpTarget, CdpTransport};
#[cfg(target_os = "linux")]
use super::virtual_screen::{VirtualScreen, VirtualScreenStart};
use goat2_engine_api::vault_fence::HostFolder;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::time::Instant;

#[path = "process_locale.rs"]
mod locale;

/// Whether a managed Chromium launch uses a throwaway profile or an opt-in persistent profile
/// under `<data_dir>/browser-profiles/<name>/`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ProfileMode {
    #[default]
    Ephemeral,
    Persistent {
        data_dir: PathBuf,
        name: String,
    },
}

/// What to launch.
#[derive(Clone, Debug)]
pub(crate) struct LaunchSpec {
    pub(crate) executable: PathBuf,
    /// The browser-wide egress proxy (`socks5://127.0.0.1:<port>`); contexts get their own.
    pub(crate) proxy_url: String,
    /// Talk over pipes, so that nothing else can connect ([wants_pipe]).
    pub(crate) by_pipe: bool,
    /// False only when the operator turned the renderer sandbox off (GOAT2_BROWSER_HELPER_SANDBOX=0).
    pub(crate) sandbox: bool,
    /// The BCP-47 language of its pages ([LaunchSpec::host_language]); None leaves it to the browser.
    pub(crate) language: Option<String>,
    /// Ephemeral throwaway profile (default) or opt-in persistent named profile.
    pub(crate) profile_mode: ProfileMode,
    /// Opt-in Linux `Xvfb` headed virtual-screen mode (falls back to headless if `Xvfb` is absent).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) virtual_screen: bool,
    /// Optional explicit `Xvfb` binary override on Linux (used by tests to simulate missing/custom `Xvfb`).
    #[cfg(target_os = "linux")]
    pub(crate) xvfb_path: Option<PathBuf>,
}

impl LaunchSpec {
    /// The language of this computer's user.
    pub(crate) fn host_language() -> Option<String> {
        locale::browser_language()
    }
}

/// Why a launch failed. Display carries no paths or browser output.
#[derive(Debug, thiserror::Error)]
pub(crate) enum LaunchError {
    #[error("the browser could not be started")]
    Spawn,
    #[error("the browser did not open its DevTools endpoint in time")]
    Timeout,
    #[error("the browser exited before it was ready")]
    Exited(Option<LaunchProblem>),
    #[error("the browser DevTools connection failed")]
    Connect(#[source] CdpError),
}

impl From<CdpError> for LaunchError {
    fn from(error: CdpError) -> Self {
        match error {
            CdpError::Timeout => Self::Timeout,
            error => Self::Connect(error),
        }
    }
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

/// The longest a browser may take from its start until it takes commands, whatever its caller would wait.
/// macOS first launch allows 60s for cold Gatekeeper/dyld initialization.
pub(crate) const MACOS_FIRST_LAUNCH_TIMEOUT: Duration = Duration::from_secs(60);
pub(crate) const STARTUP_TIMEOUT: Duration = Duration::from_secs(if cfg!(target_os = "macos") {
    60
} else if cfg!(windows) {
    25
} else {
    30
});

/// Tracks whether at least one managed browser launch has completed in this host process.
static COMPLETED_FIRST_LAUNCH: AtomicBool = AtomicBool::new(false);

/// Readiness timeout for a browser launch on `os`.
pub(crate) fn startup_timeout_for(os: &str, first_launch: bool) -> Duration {
    match os {
        "macos" if first_launch => MACOS_FIRST_LAUNCH_TIMEOUT,
        "windows" => Duration::from_secs(25),
        _ => Duration::from_secs(30),
    }
}

/// Readiness timeout for the next browser launch on this machine.
pub(crate) fn current_startup_timeout() -> Duration {
    startup_timeout_for(
        std::env::consts::OS,
        !COMPLETED_FIRST_LAUNCH.load(Ordering::Acquire),
    )
}

/// Graceful shutdown phases: `Browser.close` (5s) -> `SIGTERM` (2s) -> `SIGKILL`.
pub(crate) const GRACEFUL_CDP_CLOSE_WAIT: Duration = Duration::from_secs(5);
pub(crate) const GRACEFUL_SIGTERM_WAIT: Duration = Duration::from_secs(2);

/// Discovers the non-empty default browser context ID reported by Chromium's initial `about:blank`
/// page, used by persistent named profiles so non-incognito tabs persist storage across restarts.
pub(crate) async fn default_browser_context_id(
    transport: &dyn CdpTransport,
    deadline: Instant,
) -> Option<String> {
    let reply = transport
        .call(
            &CdpTarget::browser(),
            "Target.getTargets",
            json!({}),
            deadline,
        )
        .await
        .ok()?;
    reply
        .get("targetInfos")
        .and_then(Value::as_array)
        .and_then(|infos| {
            infos.iter().find_map(|info| {
                (info.get("type").and_then(Value::as_str) == Some("page"))
                    .then(|| info.get("browserContextId").and_then(Value::as_str))
                    .flatten()
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
            })
        })
}

/// The longest end of a start in which the port is also looked for in the profile folder.
const PORT_FILE_WAIT: Duration = Duration::from_millis(2500);
const PORT_FILE_TICK: Duration = Duration::from_millis(100);
const PORT_FILE_PROBE: Duration = Duration::from_millis(500);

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

/// Whether the browser has to do without a debugging port, which a fenced agent could connect to.
pub(crate) fn wants_pipe() -> bool {
    cfg!(unix) && goat2_engine_api::vault_fence::installed().is_some()
}

/// The process groups of the browsers that listen on a port. Their leaders are not reaped while they are on this list, so the
/// numbers stay theirs.
#[cfg(unix)]
static WITH_A_PORT: std::sync::Mutex<Vec<i32>> = std::sync::Mutex::new(Vec::new());

#[cfg(unix)]
fn with_a_port() -> std::sync::MutexGuard<'static, Vec<i32>> {
    WITH_A_PORT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// End every browser that listens on a port, when the Vault fence goes on. The next tab gets one with pipes.
#[cfg(unix)]
fn end_browsers_with_a_port() {
    for group in with_a_port().iter() {
        // SAFETY: the unreaped leader still pins this process group id, see [WITH_A_PORT].
        unsafe {
            libc::kill(-group, libc::SIGKILL);
        }
    }
}

/// Moves the shell's own input and output to where the browser reads and writes its messages, and becomes the browser. So the
/// process id, the group and the end are the browser's.
#[cfg(unix)]
const BECOME_THE_BROWSER: &str = r#"exec "$0" "$@" 3<&0 4>&1 </dev/null >/dev/null"#;

/// How long the last words of a browser that ended are waited for.
#[cfg(unix)]
const LAST_WORDS: Duration = Duration::from_millis(500);

/// PATH with only the folders that mean the same from every working directory.
fn fixed_folders(path: &std::ffi::OsStr) -> std::ffi::OsString {
    std::env::join_paths(goat2_engine_api::path_env::executable_folders(path)).unwrap_or_default()
}

/// The command for a launch, without its environment and pipes.
fn browser_command(spec: &LaunchSpec) -> Command {
    use goat2_engine_api::spawn_guard::NoConsoleWindow as _;
    // It starts in its profile folder.
    let executable = goat2_host_kit::chromium::absolute(&spec.executable);
    #[cfg(unix)]
    if spec.by_pipe {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", BECOME_THE_BROWSER]).arg(executable);
        return command;
    }
    let mut command = Command::new(executable);
    command.no_console_window();
    command
}

/// The GPU arguments that give headless pages WebGL: Metal on macOS, SwiftShader (on the CPU) elsewhere, where a host
/// may have no GPU. Chromium only draws WebGL without one, also as the way out when Metal does not start, when
/// `--enable-unsafe-swiftshader` allows it.
fn webgl_args(os: &str) -> &'static [&'static str] {
    match os {
        "macos" => &[
            "--use-gl=angle",
            "--use-angle=metal",
            "--enable-unsafe-swiftshader",
        ],
        _ => &[
            "--use-gl=angle",
            "--use-angle=swiftshader",
            "--enable-unsafe-swiftshader",
        ],
    }
}

/// Platform-specific credential store flags so headless/virtual-screen browsers never block on OS keyrings.
pub(crate) fn keychain_args(os: &str) -> &'static [&'static str] {
    match os {
        "macos" => &["--use-mock-keychain"],
        "linux" => &["--password-store=basic"],
        _ => &[],
    }
}

/// The browser arguments for a launch (without the executable).
#[cfg(test)]
pub(crate) fn launch_args(spec: &LaunchSpec, profile_dir: &Path) -> Vec<std::ffi::OsString> {
    launch_args_for(spec, profile_dir, false)
}

/// The browser arguments for a launch, switching between headless and Linux Xvfb headed mode.
pub(crate) fn launch_args_for(
    spec: &LaunchSpec,
    profile_dir: &Path,
    headed_virtual_screen: bool,
) -> Vec<std::ffi::OsString> {
    let mut user_data_dir = std::ffi::OsString::from("--user-data-dir=");
    user_data_dir.push(profile_dir.as_os_str());
    let mut args: Vec<std::ffi::OsString> = if spec.by_pipe {
        vec!["--remote-debugging-pipe".into()]
    } else {
        vec![
            "--remote-debugging-port=0".into(),
            "--remote-debugging-address=127.0.0.1".into(),
        ]
    };
    args.push(user_data_dir);
    if !headed_virtual_screen {
        // The full browser without a window. Chrome before 128 ran its old headless mode for a bare
        // --headless; chrome-headless-shell takes any value.
        args.push("--headless=new".into());
    }
    args.extend([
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
        // The last one lets Edge sign pages in with the account of this computer's user.
        "--disable-features=Translate,MediaRouter,OptimizationHints,msSingleSignOnOSForPrimaryAccountIsShared".into(),
        "--metrics-recording-only".into(),
        "--mute-audio".into(),
        "--hide-scrollbars".into(),
        "--window-size=1440,900".into(),
        "--disable-dev-shm-usage".into(),
        // Full Chrome blocks scripted popups by default. Each target attaches paused
        // for guard installation and tab-limit enforcement before it runs (popup.rs).
        "--disable-popup-blocking".into(),
        format!("--proxy-server={}", spec.proxy_url).into(),
        "--proxy-bypass-list=<-loopback>".into(),
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp".into(),
        "--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1".into(),
    ]);
    args.extend(keychain_args(std::env::consts::OS).iter().map(Into::into));
    if let Some(language) = &spec.language {
        args.push(format!("--lang={language}").into());
        // --lang is the language of the browser itself; pages and servers see this one.
        args.push(format!("--accept-lang={}", locale::accept_languages(language)).into());
    }
    if headed_virtual_screen {
        args.extend([
            "--ozone-platform=x11".into(),
            "--use-gl=angle".into(),
            "--use-angle=swiftshader-webgl".into(),
            "--enable-unsafe-swiftshader".into(),
            "--force-device-scale-factor=2".into(),
        ]);
    } else {
        args.extend(webgl_args(std::env::consts::OS).iter().map(Into::into));
    }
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

/// The browser to run: an explicit executable, GOAT's verified browser cache (unless GOAT2_MANAGED_CHROME=0), a
/// Playwright-managed Chromium, then an installed system browser.
pub(crate) fn resolve_browser(
    explicit: Option<&Path>,
    cache_dir: Option<&Path>,
) -> Option<PathBuf> {
    let managed = goat2_host_kit::chromium::managed_chrome_enabled();
    resolve_from(explicit, cache_dir, managed)
}

fn resolve_from(
    explicit: Option<&Path>,
    cache_dir: Option<&Path>,
    managed: bool,
) -> Option<PathBuf> {
    use goat2_host_kit::chromium::is_trusted;
    if let Some(path) = explicit {
        return is_trusted(path).then(|| path.to_path_buf());
    }
    cache_dir
        .filter(|_| managed)
        .and_then(|root| {
            goat2_host_kit::chromium::current_shell_platform()
                .and_then(|platform| goat2_host_kit::chromium::cached_shell(root, platform))
        })
        .filter(|path| is_trusted(path))
        .or_else(|| {
            crate::screen::headless_browser::playwright_chromium_in_env()
                .filter(|path| is_trusted(path))
        })
        .or_else(goat2_host_kit::chromium::system_browser)
}

/// Storage backing a browser profile: throwaway ephemeral folder (deleted on exit) or persistent
/// named profile (preserved across restarts).
enum ProfileStorage {
    Ephemeral(HostFolder),
    Persistent(PathBuf),
}

impl ProfileStorage {
    fn path(&self) -> &Path {
        match self {
            Self::Ephemeral(folder) => folder.path(),
            Self::Persistent(path) => path.as_path(),
        }
    }
}

/// Prepared profile state held before spawning Chromium.
struct PreparedProfile {
    storage: ProfileStorage,
    crashpad_dir: PathBuf,
    profile_lock: ProfileLock,
    use_lock: Option<goat2_host_kit::chromium::BrowserLock>,
}

/// A running browser. Dropping it kills the whole process tree and removes ephemeral profile folders.
pub(crate) struct BrowserProcess {
    child: Child,
    tree: goat2_engine_api::spawn_guard::ProcessTree,
    pid: Option<u32>,
    reaped: bool,
    headed_virtual_screen: bool,
    #[cfg(target_os = "linux")]
    virtual_screen: Option<VirtualScreen>,
    profile_lock: Option<ProfileLock>,
    _use_lock: Option<goat2_host_kit::chromium::BrowserLock>,
    /// None once cleanup began.
    profile_storage: Option<ProfileStorage>,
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
fn remove_profile_dir_blocking(folder: &HostFolder) {
    let removal_by = std::time::Instant::now() + PROFILE_REMOVAL_BUDGET;
    while !remove_profile_dir_once(folder.path()) {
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

impl BrowserProcess {
    fn profile_path(&self) -> &Path {
        self.profile_storage
            .as_ref()
            .map_or(Path::new(""), ProfileStorage::path)
    }

    /// Whether this browser is running headed inside a Linux `Xvfb` virtual screen.
    pub(crate) fn is_headed_virtual_screen(&self) -> bool {
        self.headed_virtual_screen
    }

    /// Starts the browser and opens its DevTools connection before `deadline`.
    #[cfg(test)]
    pub(crate) async fn launch(
        spec: &LaunchSpec,
        deadline: Instant,
    ) -> Result<(Self, CdpConnection, CdpEvents), LaunchError> {
        Self::launch_guarded(spec, deadline, WsInstanceGuard::new()).await
    }

    /// Starts the browser and opens its DevTools connection bound to a shared [`WsInstanceGuard`]. All of it is over by
    /// "deadline", and a start that fails ends the whole process tree.
    pub(crate) async fn launch_guarded(
        spec: &LaunchSpec,
        deadline: Instant,
        ws_guard: WsInstanceGuard,
    ) -> Result<(Self, CdpConnection, CdpEvents), LaunchError> {
        let prep_spec = spec.clone();
        let prepared = match tokio::time::timeout_at(
            deadline,
            tokio::task::spawn_blocking(move || Self::prepare_profile(&prep_spec)),
        )
        .await
        {
            Ok(Ok(result)) => result?,
            Ok(Err(_)) => return Err(LaunchError::Spawn),
            Err(_) => return Err(LaunchError::Timeout),
        };
        #[cfg(target_os = "linux")]
        let virtual_screen = if spec.virtual_screen {
            match VirtualScreen::start(prepared.storage.path(), spec.xvfb_path.as_deref()).await {
                Ok(VirtualScreenStart::Started(vs)) => {
                    if let Err(err) = write_disable_printing_preference(prepared.storage.path()) {
                        tracing::warn!(error = %err, "direct CDP: failed to disable printing preference");
                    }
                    Some(*vs)
                }
                Ok(VirtualScreenStart::FallbackHeadless { reason }) => {
                    tracing::info!(
                        reason,
                        "direct CDP: virtual screen unavailable; falling back to headless mode"
                    );
                    None
                }
                Err(err) => {
                    tracing::warn!(
                        error = %err,
                        "direct CDP: virtual screen start failed; falling back to headless mode"
                    );
                    None
                }
            }
        } else {
            None
        };

        #[cfg(not(windows))]
        let mut process = {
            #[cfg(target_os = "linux")]
            {
                Self::start(spec, prepared, virtual_screen)?
            }
            #[cfg(not(target_os = "linux"))]
            {
                Self::start(spec, prepared)?
            }
        };
        #[cfg(windows)]
        let mut process = {
            let spec = spec.clone();
            Self::started_by(deadline, move || Self::start(&spec, prepared)).await?
        };
        let stderr = process.child.stderr.take().ok_or(LaunchError::Spawn)?;
        let mut lines = BufReader::new(stderr).lines();
        #[cfg(unix)]
        if spec.by_pipe {
            let (Some(to), Some(from)) = (process.child.stdin.take(), process.child.stdout.take())
            else {
                return Err(LaunchError::Spawn);
            };
            let last_words = tokio::spawn(async move {
                let mut said = String::new();
                while let Ok(Some(line)) = lines.next_line().await {
                    diagnostics::remember(&mut said, &line);
                }
                said
            });
            let (connection, events) = CdpConnection::over_pipe_guarded(from, to, ws_guard);
            let version =
                connection.call(None, "Browser.getVersion", serde_json::json!({}), deadline);
            return match version.await {
                Ok(_) => {
                    COMPLETED_FIRST_LAUNCH.store(true, Ordering::Release);
                    process.touch_profile_heartbeat();
                    Ok((process, connection, events))
                }
                Err(CdpError::Closed) => {
                    let said = tokio::time::timeout(LAST_WORDS, last_words).await;
                    let said = said.ok().and_then(Result::ok).unwrap_or_default();
                    let problem = diagnostics::diagnose(&said, &spec.executable, deadline).await;
                    Err(LaunchError::Exited(problem))
                }
                Err(error) => Err(error.into()),
            };
        }
        let mut heard = String::new();
        let found = tokio::time::timeout_at(deadline, async {
            let port_file = || probe_devtools_active_port(process.profile_path(), PORT_FILE_PROBE);
            let said = async {
                while let Ok(Some(line)) = lines.next_line().await {
                    if let Some(url) = parse_devtools_ws_url(&line) {
                        return Some(url);
                    }
                    diagnostics::remember(&mut heard, &line);
                }
                port_file().await
            };
            // A browser that says nothing may still have written its port down. Looking for it begins early enough
            // to leave time to connect.
            let left = deadline.saturating_duration_since(Instant::now());
            let written = async {
                tokio::time::sleep_until(deadline - PORT_FILE_WAIT.min(left / 4)).await;
                loop {
                    if let Some(url) = port_file().await {
                        return Some(url);
                    }
                    tokio::time::sleep(PORT_FILE_TICK).await;
                }
            };
            tokio::select! {
                url = said => url,
                url = written => url,
            }
        })
        .await;
        // On every error below, dropping `process` kills the tree and removes ephemeral profiles.
        let url = match found {
            Ok(Some(url)) => url,
            Ok(None) => {
                let problem = diagnostics::diagnose(&heard, &spec.executable, deadline).await;
                return Err(LaunchError::Exited(problem));
            }
            Err(_) => return Err(LaunchError::Timeout),
        };
        // Keep draining stderr (never logged) so the browser never blocks on a full pipe.
        tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
        let (connection, events) =
            CdpConnection::connect_ws_guarded(&url, deadline, ws_guard).await?;
        COMPLETED_FIRST_LAUNCH.store(true, Ordering::Release);
        process.touch_profile_heartbeat();
        Ok((process, connection, events))
    }

    /// Prepares and validates the profile and crashpad directories, acquires exclusive `flock`
    /// ownership, reaps any PID+start-time verified orphan browser, and applies macOS Time Machine
    /// exclusion on persistent profiles.
    fn prepare_profile(spec: &LaunchSpec) -> Result<PreparedProfile, LaunchError> {
        let use_lock =
            goat2_host_kit::chromium::use_lock(&spec.executable).map_err(|_| LaunchError::Spawn)?;
        let (storage, persistent) = match &spec.profile_mode {
            ProfileMode::Ephemeral => (
                ProfileStorage::Ephemeral(
                    HostFolder::new("goat2-cdp-").map_err(|_| LaunchError::Spawn)?,
                ),
                false,
            ),
            ProfileMode::Persistent { data_dir, name } => {
                let path =
                    persistent_profile_path(data_dir, name).map_err(|_| LaunchError::Spawn)?;
                (ProfileStorage::Persistent(path), true)
            }
        };
        let crashpad_dir =
            prepare_profile_dirs(storage.path(), persistent).map_err(|_| LaunchError::Spawn)?;
        let profile_lock = ProfileLock::acquire(storage.path(), Duration::from_secs(60))
            .map_err(|_| LaunchError::Spawn)?;
        if persistent {
            if let Some(orphan) = read_orphan_record(storage.path()) {
                if reap_verified_orphan(&orphan, GRACEFUL_SIGTERM_WAIT) == OrphanReapOutcome::Failed
                {
                    return Err(LaunchError::Spawn);
                }
                clear_orphan_record(storage.path());
            }
            clean_stale_chromium_singletons(storage.path());
        }
        #[cfg(target_os = "macos")]
        if persistent {
            let outcome = super::profile_lock::exclude_from_time_machine(storage.path());
            if outcome != super::profile_lock::TmutilOutcome::Excluded {
                tracing::warn!(
                    ?outcome,
                    "direct CDP: macOS Time Machine exclusion could not be verified for persistent profile"
                );
            }
        }
        Ok(PreparedProfile {
            storage,
            crashpad_dir,
            profile_lock,
            use_lock,
        })
    }

    /// Windows can hold up the start of a program, a virus scanner for one, so that happens beside this task. A start whose
    /// turn comes after "deadline" does not happen. One that ends after it has no taker, so the runtime drops the process it
    /// brought up, and its tree and profile folder go with it.
    #[cfg(windows)]
    async fn started_by(
        deadline: Instant,
        start: impl FnOnce() -> Result<Self, LaunchError> + Send + 'static,
    ) -> Result<Self, LaunchError> {
        let started = tokio::task::spawn_blocking(move || {
            if Instant::now() >= deadline {
                return Err(LaunchError::Timeout);
            }
            start()
        });
        match tokio::time::timeout_at(deadline, started).await {
            Ok(started) => started.map_err(|_| LaunchError::Spawn)?,
            Err(_) => Err(LaunchError::Timeout),
        }
    }

    /// Starts the browser in a prepared profile folder. It can block on Windows, see [Self::launch_guarded].
    fn start(
        spec: &LaunchSpec,
        prepared: PreparedProfile,
        #[cfg(target_os = "linux")] virtual_screen: Option<VirtualScreen>,
    ) -> Result<Self, LaunchError> {
        #[cfg(target_os = "linux")]
        let headed_virtual_screen = virtual_screen.is_some();
        #[cfg(not(target_os = "linux"))]
        let headed_virtual_screen = false;

        let mut command = browser_command(spec);
        command
            .args(launch_args_for(
                spec,
                prepared.storage.path(),
                headed_virtual_screen,
            ))
            .env_clear()
            .current_dir(prepared.storage.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if spec.by_pipe {
            command.stdin(Stdio::piped()).stdout(Stdio::piped());
        }
        for key in ALLOWED_ENV_VARS {
            if headed_virtual_screen && matches!(*key, "DISPLAY" | "WAYLAND_DISPLAY") {
                continue;
            }
            if let Some(value) = std::env::var_os(key) {
                command.env(
                    key,
                    if *key == "PATH" {
                        fixed_folders(&value)
                    } else {
                        value
                    },
                );
            }
        }
        command.env("BREAKPAD_DUMP_LOCATION", &prepared.crashpad_dir);
        #[cfg(target_os = "linux")]
        if let Some(vs) = virtual_screen.as_ref() {
            command.env("DISPLAY", vs.display());
            command.env("XAUTHORITY", vs.xauthority());
        }
        #[cfg(unix)]
        command.process_group(0);
        let spawned = goat2_engine_api::spawn_guard::ProcessTree::spawn(&mut command, |c| {
            goat2_engine_api::spawn_guard::spawn_locked(|| c.spawn())
        });
        let (child, tree) = match spawned {
            Ok(spawned) => spawned,
            Err(_) => return Err(LaunchError::Spawn),
        };
        let pid = child.id();
        if let Some(pid) = pid
            && let Some(identity) = ProcessIdentity::for_pid(pid)
        {
            write_orphan_record(prepared.storage.path(), &identity);
        }
        let process = Self {
            pid,
            child,
            tree,
            reaped: false,
            headed_virtual_screen,
            #[cfg(target_os = "linux")]
            virtual_screen,
            profile_lock: Some(prepared.profile_lock),
            _use_lock: prepared.use_lock,
            profile_storage: Some(prepared.storage),
        };
        #[cfg(unix)]
        if !spec.by_pipe {
            goat2_engine_api::vault_fence::on_install(end_browsers_with_a_port);
            with_a_port().extend(process.pid.and_then(|pid| i32::try_from(pid).ok()));
            // The fence went on meanwhile, perhaps before this one was on the list.
            if wants_pipe() {
                return Err(LaunchError::Spawn);
            }
        }
        Ok(process)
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
        // Before it can be reaped.
        #[cfg(unix)]
        with_a_port().retain(|group| u32::try_from(*group).ok() != self.pid);
        if let Ok(Some(_)) = self.child.try_wait() {
            self.reaped = true;
        }
    }

    /// Gracefully closes the browser (`Browser.close` 5s -> `SIGTERM` 2s -> `SIGKILL`), reaps it,
    /// clears orphan tracking, shuts down any virtual screen, and removes ephemeral profile dirs
    /// (preserving persistent named profiles).
    pub(crate) async fn shutdown_graceful(mut self, transport: Option<&Arc<dyn CdpTransport>>) {
        if !self.reaped
            && let Some(transport) = transport
            && !transport.is_closed()
        {
            let close_deadline = Instant::now() + GRACEFUL_CDP_CLOSE_WAIT;
            let transport = transport.clone();
            let close_call = tokio::spawn(async move {
                let _ = transport
                    .call(
                        &CdpTarget::browser(),
                        "Browser.close",
                        json!({}),
                        close_deadline,
                    )
                    .await;
            });
            if matches!(
                tokio::time::timeout(GRACEFUL_CDP_CLOSE_WAIT, self.child.wait()).await,
                Ok(Ok(_))
            ) {
                self.reaped = true;
            }
            close_call.abort();
        }
        #[cfg(unix)]
        if !self.reaped
            && let Some(pid) = self.pid
            && let Ok(pgid) = i32::try_from(pid)
        {
            // SAFETY: the unreaped leader still pins this numeric process group id.
            unsafe {
                libc::kill(-pgid, libc::SIGTERM);
            }
            if matches!(
                tokio::time::timeout(GRACEFUL_SIGTERM_WAIT, self.child.wait()).await,
                Ok(Ok(_))
            ) {
                self.reaped = true;
            }
        }
        if !self.reaped {
            self.kill_now();
            if !self.reaped
                && let Ok(Ok(_)) =
                    tokio::time::timeout(Duration::from_secs(5), self.child.wait()).await
            {
                self.reaped = true;
            }
        } else {
            #[cfg(unix)]
            with_a_port().retain(|group| u32::try_from(*group).ok() != self.pid);
            self.tree.close();
        }
        if let Some(storage) = self.profile_storage.as_ref() {
            clear_orphan_record(storage.path());
        }
        // Release lockfile before profile directory removal.
        drop(self.profile_lock.take());
        #[cfg(target_os = "linux")]
        if let Some(vs) = self.virtual_screen.take() {
            vs.shutdown().await;
        }
        if let Some(ProfileStorage::Ephemeral(folder)) = self.profile_storage.take() {
            let _ = tokio::task::spawn_blocking(move || remove_profile_dir_blocking(&folder)).await;
        }
    }

    /// Shuts down the browser without a CDP transport handle (`SIGTERM` 2s -> `SIGKILL`).
    pub(crate) async fn shutdown(self) {
        self.shutdown_graceful(None).await;
    }
}

impl Drop for BrowserProcess {
    fn drop(&mut self) {
        self.kill_now();
        if let Some(storage) = self.profile_storage.as_ref() {
            clear_orphan_record(storage.path());
        }
        drop(self.profile_lock.take());
        #[cfg(target_os = "linux")]
        drop(self.virtual_screen.take());
        let Some(ProfileStorage::Ephemeral(folder)) = self.profile_storage.take() else {
            return;
        };
        // Off the async runtime: Windows keeps the files locked until the killed tree has exited. Without a thread the folder
        // itself tries once.
        let _ = std::thread::Builder::new()
            .name("goat2-cdp-profile-removal".to_owned())
            .spawn(move || remove_profile_dir_blocking(&folder));
    }
}

#[cfg(test)]
#[path = "process_tests.rs"]
mod tests;
