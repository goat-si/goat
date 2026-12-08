//! Lazy JSONL supervisor for the headless server browser helper (`@goat2/browser-helper`)
//! and desktop-first fallback routing ([FallbackTabPort]).
//!
//! When the desktop Electron app is attached to [TabRelay], desktop tabs always win. When no
//! desktop is attached (e.g. a headless Linux server or a standalone host), [FallbackTabPort]
//! routes `screen_run` browser tab calls to a lazily spawned Node child running
//! `@goat2/browser-helper` over newline-delimited JSON on stdin/stdout.
//!
//! Security and hygiene invariants:
//! - Child processes run with `env_clear()` and a strict allowlist; host tokens and ambient
//!   credentials are never forwarded.
//! - Stderr is discarded and no URLs, typed text, page content, or environment values appear in
//!   `Debug` output or logs.
//! - Every tab request obeys the same write-gate semantics as [TabRelay]: if a deadline expires
//!   or the generation retires before stdin write admission, nothing was sent ([TabSend::NotSent]);
//!   once admitted, any timeout, crash, or protocol failure ends [TabSend::NoAnswer] (possibly
//!   landed, never replayed).

use async_trait::async_trait;
use goat2_contracts::ThreadId;
use goat2_contracts::screen_relay::{
    ScreenRelayEpoch, ScreenRelayRequestId, ScreenRelayThreadKey, ScreenTabOutcome, ScreenTabRef,
    ScreenTabRefusalReason, ScreenTabRequest, ScreenTabUnknownReason,
};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{
    Arc, Mutex, OnceLock, Weak,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;

use super::relay::{TabPort, TabRelay, TabSend};

/// Environment variable that disables headless browser helper fallback when set to `"0"`.
pub const ENV_BROWSER_HELPER: &str = "GOAT2_BROWSER_HELPER";
/// Explicit path to the `@goat2/browser-helper` entrypoint (`dist/main.js` or `src/main.ts`).
pub const ENV_BROWSER_HELPER_ENTRY: &str = "GOAT2_BROWSER_HELPER_ENTRY";
/// Explicit path to the Node (or Electron-as-Node) executable.
pub const ENV_BROWSER_HELPER_NODE: &str = "GOAT2_BROWSER_HELPER_NODE";
/// When set to `"1"`, sets `ELECTRON_RUN_AS_NODE=1` on the spawned helper process.
pub const ENV_BROWSER_HELPER_RUN_AS_NODE: &str = "GOAT2_BROWSER_HELPER_RUN_AS_NODE";
/// Optional explicit path to a Chrome/Chromium executable forwarded to the helper.
pub const ENV_BROWSER_HELPER_EXECUTABLE: &str = goat2_host_kit::chromium::ENV_EXECUTABLE;
/// Optional path to GOAT's `chrome-headless-shell` cache root
/// (`<data_dir>/tools/chrome-headless-shell`).
pub const ENV_CHROME_HEADLESS_SHELL_DIR: &str = goat2_host_kit::chromium::ENV_CACHE_DIR;

/// User-facing hint returned when no Chromium/Chrome binary is installed on the host.
pub const INSTALL_HINT: &str = "Install Google Chrome or Chromium, let GOAT download its verified chrome-headless-shell cache, or set GOAT2_BROWSER_HELPER_EXECUTABLE.";

/// Protocol version spoken by `@goat2/browser-helper`.
const PROTOCOL_VERSION: u64 = 1;
/// Maximum JSONL frame size in bytes (8 MiB, matching `SCREEN_RELAY_VALUE_MAX_BYTES + 64 KiB`).
const FRAME_MAX_BYTES: usize = 8 * 1024 * 1024;
/// Maximum concurrent in-flight calls per helper generation.
const MAX_PENDING: usize = 64;
/// Default initialization handshake timeout.
const DEFAULT_INIT_TIMEOUT: Duration = Duration::from_secs(10);
/// Timeout for graceful `shutdown` RPC and child reaping.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);
/// Backoff window after a helper spawn or `initialize` failure before retrying.
const INIT_FAILURE_BACKOFF: Duration = Duration::from_secs(5);
/// TTL for cached browser binary disk probes and negative browser availability checks.
const BINARY_PROBE_TTL: Duration = Duration::from_secs(5);
/// Maximum tracked tab-to-backend ownership entries before FIFO eviction.
const TABS_KEPT: usize = 4096;
/// Brief grace window on Unix for a cleanly shut down child to exit before `SIGKILL`.
#[cfg(unix)]
const GRACEFUL_EXIT_WAIT: Duration = Duration::from_millis(200);
/// Maximum JS safe integer for JSON-RPC wire ids.
const MAX_WIRE_ID: u64 = 9_007_199_254_740_991;
/// Maximum 15-digit request sequence number (matches `ScreenRelayRequestId` regex).
const SEQ_MAX: u64 = 999_999_999_999_999;
/// Maximum ancestor directory levels searched during automatic helper discovery.
const DISCOVERY_ANCESTOR_DEPTH: usize = 6;

/// Allowlisted environment variables forwarded from the host to the browser helper child.
const ALLOWED_ENV_VARS: &[&str] = &[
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

/// Trusted host configuration for spawning the headless `@goat2/browser-helper` child.
#[derive(Clone, Debug)]
pub struct BrowserHelperConfig {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub run_as_node: bool,
    pub executable_path: Option<PathBuf>,
    pub chrome_headless_shell_dir: Option<PathBuf>,
    pub max_tabs_per_thread: Option<u32>,
    pub max_tabs_total: Option<u32>,
    pub idle_timeout_ms: Option<u64>,
    pub init_timeout: Duration,
}

/// V8 old-space ceiling of the browser helper (PERF-P1-04). Idle it holds about 30 MB of heap; page snapshots and
/// screenshots pass through it. Past the ceiling it dies with V8's out-of-memory error and the next browser call
/// starts it again.
const BROWSER_HELPER_HEAP_MB: u32 = 512;

/// The heap ceiling, then the helper's entry.
fn helper_args(entry: OsString) -> Vec<OsString> {
    vec![
        goat2_engine_api::process::node_heap_limit_arg(BROWSER_HELPER_HEAP_MB),
        entry,
    ]
}

impl BrowserHelperConfig {
    /// Builds configuration strictly from environment variables.
    ///
    /// Returns `None` if `GOAT2_BROWSER_HELPER=0`, if `GOAT2_BROWSER_HELPER_ENTRY` is unset,
    /// empty, or does not exist on disk, or if no Node executable can be resolved.
    pub fn from_env() -> Option<Self> {
        Self::from_env_vars(
            std::env::var_os(ENV_BROWSER_HELPER),
            std::env::var_os(ENV_BROWSER_HELPER_ENTRY),
            std::env::var_os(ENV_BROWSER_HELPER_NODE),
            std::env::var_os(ENV_BROWSER_HELPER_RUN_AS_NODE),
            std::env::var_os(ENV_BROWSER_HELPER_EXECUTABLE),
            std::env::var_os("PATH"),
        )
    }

    /// Discovers a browser helper configuration from environment variables or standard layout
    /// paths relative to the current executable.
    ///
    /// Returns `None` if `GOAT2_BROWSER_HELPER=0`. If `GOAT2_BROWSER_HELPER_ENTRY` is set at all,
    /// delegates strictly to [Self::from_env] with no silent fallback.
    pub fn discover() -> Option<Self> {
        let exe = std::env::current_exe()
            .ok()
            .map(|p| std::fs::canonicalize(&p).unwrap_or(p));
        Self::discover_with(
            std::env::var_os(ENV_BROWSER_HELPER),
            std::env::var_os(ENV_BROWSER_HELPER_ENTRY),
            std::env::var_os(ENV_BROWSER_HELPER_NODE),
            std::env::var_os(ENV_BROWSER_HELPER_RUN_AS_NODE),
            std::env::var_os(ENV_BROWSER_HELPER_EXECUTABLE),
            std::env::var_os("PATH"),
            exe.as_deref(),
        )
    }

    fn from_env_vars(
        switch: Option<OsString>,
        entry: Option<OsString>,
        node: Option<OsString>,
        run_as_node: Option<OsString>,
        executable_path: Option<OsString>,
        path_var: Option<OsString>,
    ) -> Option<Self> {
        if switch.as_deref() == Some(OsStr::new("0")) {
            return None;
        }
        let entry_path = entry.filter(|v| !v.is_empty()).map(PathBuf::from)?;
        if !entry_path.is_file() {
            return None;
        }
        let program = resolve_node_program(node.as_deref(), path_var.as_deref())?;
        Some(Self {
            program,
            args: helper_args(entry_path.into_os_string()),
            run_as_node: run_as_node.as_deref() == Some(OsStr::new("1")),
            executable_path: executable_path.filter(|v| !v.is_empty()).map(PathBuf::from),
            chrome_headless_shell_dir: std::env::var_os(ENV_CHROME_HEADLESS_SHELL_DIR)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from),
            max_tabs_per_thread: None,
            max_tabs_total: None,
            idle_timeout_ms: None,
            init_timeout: DEFAULT_INIT_TIMEOUT,
        })
    }

    fn discover_with(
        switch: Option<OsString>,
        entry: Option<OsString>,
        node: Option<OsString>,
        run_as_node: Option<OsString>,
        executable_path: Option<OsString>,
        path_var: Option<OsString>,
        current_exe: Option<&Path>,
    ) -> Option<Self> {
        if switch.as_deref() == Some(OsStr::new("0")) {
            return None;
        }
        if entry.is_some() {
            return Self::from_env_vars(
                switch,
                entry,
                node,
                run_as_node,
                executable_path,
                path_var,
            );
        }
        let found_entry = find_candidate_entry(current_exe)?;
        let (program, effective_run_as_node) =
            if let Some(explicit_node) = node.as_deref().filter(|v| !v.is_empty()) {
                (
                    resolve_node_program(Some(explicit_node), path_var.as_deref())?,
                    run_as_node.as_deref() == Some(OsStr::new("1")),
                )
            } else if run_as_node.as_deref() != Some(OsStr::new("0"))
                && is_packaged_app_entry(current_exe, &found_entry)
                && let Some(electron_bin) = resolve_packaged_electron_program(current_exe)
            {
                (electron_bin, true)
            } else if let Some(bundled) = current_exe
                .and_then(Path::parent)
                .and_then(goat2_engine_api::process::bundled_node)
            {
                // A headless install: the Node the server archive ships beside goat2-host.
                (bundled, run_as_node.as_deref() == Some(OsStr::new("1")))
            } else {
                (
                    resolve_node_in_path(path_var.as_deref())?,
                    run_as_node.as_deref() == Some(OsStr::new("1")),
                )
            };
        Some(Self {
            program,
            args: helper_args(found_entry.into_os_string()),
            run_as_node: effective_run_as_node,
            executable_path: executable_path.filter(|v| !v.is_empty()).map(PathBuf::from),
            chrome_headless_shell_dir: std::env::var_os(ENV_CHROME_HEADLESS_SHELL_DIR)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from),
            max_tabs_per_thread: None,
            max_tabs_total: None,
            idle_timeout_ms: None,
            init_timeout: DEFAULT_INIT_TIMEOUT,
        })
    }

    /// Sets the fallback `<data_dir>/tools/chrome-headless-shell` cache root when not already set.
    pub fn with_default_data_dir(mut self, data_dir: &Path) -> Self {
        // The first root html.preview installs into (goat2_host_kit::chromium::cache_roots), made absolute
        // so the helper resolves a relative override the same way.
        let root = self
            .chrome_headless_shell_dir
            .take()
            .unwrap_or_else(|| goat2_host_kit::chromium::default_cache_root(data_dir));
        self.chrome_headless_shell_dir = Some(goat2_host_kit::chromium::absolute(&root));
        self
    }

    /// Fast synchronous probe for an installed Chrome/Chromium binary before spawning Node.
    pub fn has_browser_binary(&self) -> bool {
        if let Some(path) = &self.executable_path {
            return path.is_file();
        }
        has_playwright_chromium_in_env()
            || has_system_browser_binary()
            || self
                .chrome_headless_shell_dir
                .as_deref()
                .is_some_and(has_verified_chrome_headless_shell_in_dir)
    }

    fn helper_files_present(&self) -> bool {
        let program_ok = if self.program.is_absolute() || self.program.components().count() > 1 {
            self.program.is_file()
        } else {
            resolve_program_in_path(
                self.program.as_os_str(),
                std::env::var_os("PATH").as_deref(),
            )
            .is_some()
        };
        if !program_ok {
            return false;
        }
        // The entry is the first argument that is not a flag (the heap ceiling comes before it).
        if let Some(entry) = self
            .args
            .iter()
            .find(|arg| !arg.to_str().is_some_and(|s| s.starts_with('-')))
            && !Path::new(entry).is_file()
        {
            return false;
        }
        true
    }
}

/// Authoritative or probed readiness of the headless browser helper.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserHelperReadiness {
    Ready,
    BrowserNotInstalled,
    HelperUnavailable,
}

fn resolve_node_program(
    override_node: Option<&OsStr>,
    path_var: Option<&OsStr>,
) -> Option<PathBuf> {
    if let Some(val) = override_node.filter(|v| !v.is_empty()) {
        let path = PathBuf::from(val);
        if is_windows_batch_file(&path) {
            // std runs .cmd/.bat through cmd.exe; the helper is always started as node.exe itself.
            return None;
        }
        if path.is_absolute() || path.components().count() > 1 {
            return path.is_file().then_some(path);
        }
        return resolve_program_in_path(val, path_var);
    }
    resolve_node_in_path(path_var)
}

/// `true` for a `.cmd` or `.bat` file on Windows, which only cmd.exe can start.
fn is_windows_batch_file(path: &Path) -> bool {
    cfg!(windows)
        && path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
}

/// A bare program name in PATH. On Windows a name without an extension is looked up as
/// `<name>.exe` (what a shell would run), never as a `.cmd` shim.
fn resolve_program_in_path(program: &OsStr, path_var: Option<&OsStr>) -> Option<PathBuf> {
    if cfg!(windows) && Path::new(program).extension().is_none() {
        let mut exe = program.to_os_string();
        exe.push(".exe");
        if let Some(found) = resolve_in_path(&exe, path_var) {
            return Some(found);
        }
    }
    resolve_in_path(program, path_var)
}

fn resolve_node_in_path(path_var: Option<&OsStr>) -> Option<PathBuf> {
    // On Windows only node.exe: a node.cmd shim would run through cmd.exe.
    resolve_in_path(
        OsStr::new(if cfg!(windows) { "node.exe" } else { "node" }),
        path_var,
    )
}

fn resolve_in_path(program: &OsStr, path_var: Option<&OsStr>) -> Option<PathBuf> {
    let path_var = path_var?;
    for dir in goat2_engine_api::path_env::executable_folders(path_var) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(program);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        (meta.permissions().mode() & 0o111) != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn find_candidate_entry(current_exe: Option<&Path>) -> Option<PathBuf> {
    let exe_dir = current_exe.and_then(Path::parent)?;
    let packaged = [
        // Standalone binary sitting beside browser-helper/.
        exe_dir.join("browser-helper").join("dist").join("main.js"),
        // macOS app bundle: Contents/Resources/bin/goat2-host -> Contents/Resources/browser-helper/dist/main.js
        exe_dir
            .join("..")
            .join("browser-helper")
            .join("dist")
            .join("main.js"),
        // Alternative macOS layout: Contents/MacOS/goat2-host -> Contents/Resources/browser-helper/dist/main.js
        exe_dir
            .join("..")
            .join("Resources")
            .join("browser-helper")
            .join("dist")
            .join("main.js"),
        // Linux/Windows layout: <app>/bin/goat2-host -> <app>/resources/browser-helper/dist/main.js
        exe_dir
            .join("..")
            .join("resources")
            .join("browser-helper")
            .join("dist")
            .join("main.js"),
    ];
    for candidate in packaged {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    search_ancestors_for_entry(exe_dir)
}

/// Returns the enclosing macOS `.app/Contents` directory when `current_exe` is
/// `<App>.app/Contents/Resources/bin/<exe>` or `<App>.app/Contents/MacOS/<exe>`.
fn macos_bundle_contents_dir(current_exe: Option<&Path>) -> Option<PathBuf> {
    let exe_dir = current_exe.and_then(Path::parent)?;
    if exe_dir.file_name() == Some(OsStr::new("bin")) {
        let resources = exe_dir.parent()?;
        if resources.file_name() == Some(OsStr::new("Resources")) {
            let contents = resources.parent()?;
            if contents.file_name() == Some(OsStr::new("Contents")) {
                return Some(contents.to_path_buf());
            }
        }
    } else if exe_dir.file_name() == Some(OsStr::new("MacOS")) {
        let contents = exe_dir.parent()?;
        if contents.file_name() == Some(OsStr::new("Contents")) {
            return Some(contents.to_path_buf());
        }
    }
    None
}

fn is_packaged_app_entry(current_exe: Option<&Path>, entry: &Path) -> bool {
    let Some(contents) = macos_bundle_contents_dir(current_exe) else {
        return false;
    };
    let expected = contents
        .join("Resources")
        .join("browser-helper")
        .join("dist")
        .join("main.js");
    if let (Ok(a), Ok(b)) = (
        std::fs::canonicalize(entry),
        std::fs::canonicalize(&expected),
    ) {
        a == b
    } else {
        entry == expected
    }
}

/// Extracts `CFBundleExecutable` from an XML macOS `Info.plist` without invoking external tools.
fn parse_cf_bundle_executable(plist_xml: &str) -> Option<String> {
    let key_tag = "<key>CFBundleExecutable</key>";
    let after_key = plist_xml.split_once(key_tag)?.1;
    let after_open = after_key.split_once("<string>")?.1;
    let value = after_open.split_once("</string>")?.0.trim();
    if value.is_empty()
        || value == "."
        || value == ".."
        || value.contains('/')
        || value.contains('\\')
        || value.contains('\0')
    {
        return None;
    }
    Some(value.to_owned())
}

/// Discovers the enclosing macOS app's Electron binary (`Contents/MacOS/<CFBundleExecutable>`)
/// so a standalone packaged `goat2-host` can run `browser-helper` with `ELECTRON_RUN_AS_NODE=1`
/// even when no system `node` is on `PATH`.
fn resolve_packaged_electron_program(current_exe: Option<&Path>) -> Option<PathBuf> {
    let contents = macos_bundle_contents_dir(current_exe)?;
    let macos_dir = contents.join("MacOS");
    let plist_path = contents.join("Info.plist");
    if let Ok(plist_text) = std::fs::read_to_string(&plist_path)
        && let Some(exec_name) = parse_cf_bundle_executable(&plist_text)
    {
        let candidate = macos_dir.join(exec_name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    for known in ["GOAT 2 (Dev)", "GOAT 2 (Nightly)", "GOAT 2"] {
        let candidate = macos_dir.join(known);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn search_ancestors_for_entry(start: &Path) -> Option<PathBuf> {
    for ancestor in start.ancestors().take(DISCOVERY_ANCESTOR_DEPTH) {
        let dist = ancestor
            .join("apps")
            .join("browser-helper")
            .join("dist")
            .join("main.js");
        if dist.is_file() {
            return Some(dist);
        }
        let src = ancestor
            .join("apps")
            .join("browser-helper")
            .join("src")
            .join("main.ts");
        if src.is_file() {
            return Some(src);
        }
    }
    None
}

fn has_playwright_chromium_in_env() -> bool {
    let mut cache_dirs = Vec::new();
    if let Some(custom) = std::env::var_os("PLAYWRIGHT_BROWSERS_PATH")
        .filter(|v| !v.is_empty() && v != OsStr::new("0"))
    {
        cache_dirs.push(PathBuf::from(custom));
    } else {
        #[cfg(target_os = "macos")]
        {
            if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
                cache_dirs.push(
                    PathBuf::from(home)
                        .join("Library")
                        .join("Caches")
                        .join("ms-playwright"),
                );
            }
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
                cache_dirs.push(PathBuf::from(xdg).join("ms-playwright"));
            }
            if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
                let default = PathBuf::from(home).join(".cache").join("ms-playwright");
                if !cache_dirs.contains(&default) {
                    cache_dirs.push(default);
                }
            }
        }
        #[cfg(windows)]
        {
            if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
                cache_dirs.push(PathBuf::from(local).join("ms-playwright"));
            }
            if let Some(profile) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
                let fallback = PathBuf::from(profile)
                    .join("AppData")
                    .join("Local")
                    .join("ms-playwright");
                if !cache_dirs.contains(&fallback) {
                    cache_dirs.push(fallback);
                }
            }
        }
    }
    cache_dirs
        .iter()
        .any(|dir| has_playwright_chromium_in_dir(dir))
}

fn has_playwright_chromium_in_dir(cache_dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(cache_dir) else {
        return false;
    };
    #[cfg(target_os = "macos")]
    const RELATIVE_BINARIES: &[&str] = &[
        "chrome-mac/Chromium.app/Contents/MacOS/Chromium",
        "chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
        "chrome-mac-x64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
        "chrome-mac/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
        "chrome-headless-shell-mac-arm64/chrome-headless-shell",
        "chrome-headless-shell-mac-x64/chrome-headless-shell",
    ];
    #[cfg(all(unix, not(target_os = "macos")))]
    const RELATIVE_BINARIES: &[&str] = &[
        "chrome-linux/chrome",
        "chrome-linux64/chrome",
        "chrome-linux/headless_shell",
        "chrome-headless-shell-linux64/chrome-headless-shell",
    ];
    #[cfg(windows)]
    const RELATIVE_BINARIES: &[&str] = &[
        "chrome-win\\chrome.exe",
        "chrome-win64\\chrome.exe",
        "chrome-headless-shell-win64\\chrome-headless-shell.exe",
    ];

    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.starts_with("chromium-") && !name_str.starts_with("chromium_headless_shell-") {
            continue;
        }
        let root = entry.path();
        for rel in RELATIVE_BINARIES {
            if root.join(rel).is_file() {
                return true;
            }
        }
    }
    false
}

/// The shared system candidate list (fixed locations, then PATH), the one html.preview and the helper read.
fn has_system_browser_binary() -> bool {
    goat2_host_kit::chromium::system_browser().is_some()
}

/// A cached shell in GOAT's cache root, by the shared scan (no symlinks, contained in the root, newest
/// version first), the folders the helper scans too.
fn has_verified_chrome_headless_shell_in_dir(cache_root: &Path) -> bool {
    goat2_host_kit::chromium::current_shell_platform()
        .and_then(|platform| goat2_host_kit::chromium::cached_shell(cache_root, platform))
        .is_some()
}

/// Lazily spawned client supervising a single `@goat2/browser-helper` Node process at a time.
pub struct BrowserHelperClient {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for BrowserHelperClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrowserHelperClient")
            .field("readiness", &self.readiness())
            .finish_non_exhaustive()
    }
}

struct InitBackoff {
    failed_until: Option<Instant>,
    duration: Duration,
}

struct BrowserProbeCache {
    readiness: Option<BrowserHelperReadiness>,
    verified: bool,
    checked_at: Instant,
    ttl: Duration,
}

struct Inner {
    config: BrowserHelperConfig,
    /// Random per client instance (16 lowercase hex, not secret): request ids name it so a
    /// restarted host never reuses an id in the helper's receipt ledger.
    start: String,
    closed: AtomicBool,
    machine: Mutex<Machine>,
    gen_counter: AtomicU64,
    changed: watch::Sender<u64>,
    init_backoff: Mutex<InitBackoff>,
    browser_probe: Mutex<BrowserProbeCache>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Ok(machine) = self.machine.get_mut()
            && let Machine::Starting(g) | Machine::Ready(g) | Machine::Stopping(g) = machine
        {
            g.retire();
        }
    }
}

enum Machine {
    Stopped,
    Starting(Arc<Generation>),
    Ready(Arc<Generation>),
    Stopping(Arc<Generation>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GenStatus {
    Starting,
    Ready,
    Dead,
}

enum ReadyError {
    Deadline,
    Unavailable,
}

enum PendingReply {
    Rpc(Result<Value, RpcError>),
    NotSent,
}

enum RpcError {
    BrowserNotInstalled,
    Remote,
}

struct CancelNotice {
    wire_id: u64,
    request_id: Option<ScreenRelayRequestId>,
}

struct PendingCall {
    answer: oneshot::Sender<PendingReply>,
    deadline: Instant,
    written: bool,
    is_shutdown: bool,
    request_id: Option<ScreenRelayRequestId>,
}

enum OutboundPayload {
    Raw {
        method: &'static str,
        params: Value,
    },
    TabRequest {
        request_id: ScreenRelayRequestId,
        thread_key: ScreenRelayThreadKey,
        request: Box<ScreenTabRequest>,
        allowed_upload_roots: Vec<String>,
    },
}

struct OutboundFrame {
    wire_id: u64,
    deadline: Instant,
    payload: OutboundPayload,
}

struct Generation {
    owner: Weak<Inner>,
    gen_seq: u64,
    epoch: OnceLock<ScreenRelayEpoch>,
    next_wire_id: AtomicU64,
    next_req_seq: AtomicU64,
    pending: Mutex<HashMap<u64, PendingCall>>,
    writer: mpsc::Sender<OutboundFrame>,
    cancel_writer: mpsc::UnboundedSender<CancelNotice>,
    status: watch::Sender<GenStatus>,
    stop: watch::Sender<bool>,
    reader_done: watch::Sender<bool>,
    retired: AtomicBool,
    closing: AtomicBool,
}

struct PendingGuard<'a> {
    generation: &'a Generation,
    wire_id: u64,
}

impl PendingGuard<'_> {
    fn take_with_cancel(&self, cancel_if_written: bool) -> Option<bool> {
        let removed = {
            let mut pending = self
                .generation
                .pending
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            pending.remove(&self.wire_id)
        };
        let call = removed?;
        if call.written
            && cancel_if_written
            && call.request_id.is_some()
            && !self.generation.retired.load(Ordering::SeqCst)
        {
            let _ = self.generation.cancel_writer.send(CancelNotice {
                wire_id: self.wire_id,
                request_id: call.request_id,
            });
        }
        Some(call.written)
    }
}

impl Drop for PendingGuard<'_> {
    fn drop(&mut self) {
        let _ = self.take_with_cancel(true);
    }
}

type SpawnedGeneration = (
    Arc<Generation>,
    Child,
    ChildStdin,
    ChildStdout,
    mpsc::Receiver<OutboundFrame>,
    mpsc::UnboundedReceiver<CancelNotice>,
);

impl BrowserHelperClient {
    /// Creates a browser helper client; no child process is started until the first [Self::send]
    /// or [Self::probe].
    pub fn new(config: BrowserHelperConfig) -> Self {
        use rand::RngCore;
        let start = format!("{:016x}", rand::rng().next_u64());
        let (changed, _) = watch::channel(0);
        Self {
            inner: Arc::new(Inner {
                config,
                start,
                closed: AtomicBool::new(false),
                machine: Mutex::new(Machine::Stopped),
                gen_counter: AtomicU64::new(0),
                changed,
                init_backoff: Mutex::new(InitBackoff {
                    failed_until: None,
                    duration: INIT_FAILURE_BACKOFF,
                }),
                browser_probe: Mutex::new(BrowserProbeCache {
                    readiness: None,
                    verified: false,
                    checked_at: Instant::now(),
                    ttl: BINARY_PROBE_TTL,
                }),
            }),
        }
    }

    /// Returns whether [Self::shutdown] has permanently closed this client.
    pub fn is_closed(&self) -> bool {
        self.inner.closed.load(Ordering::SeqCst)
    }

    #[cfg(test)]
    fn set_init_failure_backoff(&self, duration: Duration) {
        self.inner
            .init_backoff
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .duration = duration;
    }

    #[cfg(test)]
    fn set_init_backoff_deadline_for_test(&self, until: Instant) {
        self.inner
            .init_backoff
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .failed_until = Some(until);
    }

    #[cfg(test)]
    fn set_binary_probe_ttl(&self, ttl: Duration) {
        self.inner
            .browser_probe
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .ttl = ttl;
    }

    /// Fast synchronous readiness check for truthful `tabs_ready` reporting.
    ///
    /// Returns `HelperUnavailable` if shut down or backed off after a spawn/`initialize` failure.
    /// Otherwise returns the cached authoritative or disk-probed status, re-checking disk once the
    /// probe TTL expires (including after a previous `BrowserNotInstalled` result so a newly
    /// installed Chromium binary is picked up without restarting the host).
    pub fn readiness(&self) -> BrowserHelperReadiness {
        if self.inner.closed.load(Ordering::SeqCst) {
            return BrowserHelperReadiness::HelperUnavailable;
        }
        if self.inner.is_init_backed_off() {
            return BrowserHelperReadiness::HelperUnavailable;
        }
        let now = Instant::now();
        {
            let cache = self
                .inner
                .browser_probe
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(readiness) = cache.readiness {
                let still_fresh = (cache.verified && readiness == BrowserHelperReadiness::Ready)
                    || now.saturating_duration_since(cache.checked_at) < cache.ttl;
                if still_fresh {
                    return readiness;
                }
            }
        }
        let probed = if !self.inner.config.helper_files_present() {
            BrowserHelperReadiness::HelperUnavailable
        } else if self.inner.config.has_browser_binary() {
            BrowserHelperReadiness::Ready
        } else {
            BrowserHelperReadiness::BrowserNotInstalled
        };
        let mut cache = self
            .inner
            .browser_probe
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if !(cache.verified && cache.checked_at > now) {
            cache.readiness = Some(probed);
            cache.verified = false;
            cache.checked_at = Instant::now();
        }
        probed
    }

    /// Sends one tab request to the headless browser helper, lazily spawning it if needed.
    pub async fn send(
        &self,
        thread_key: &ScreenRelayThreadKey,
        request: ScreenTabRequest,
        deadline: Instant,
    ) -> TabSend {
        self.send_with_upload_roots(thread_key, request, deadline, &[])
            .await
    }

    /// Sends one tab request with authorized local upload roots for defense-in-depth containment.
    pub async fn send_with_upload_roots(
        &self,
        thread_key: &ScreenRelayThreadKey,
        request: ScreenTabRequest,
        deadline: Instant,
        upload_roots: &[PathBuf],
    ) -> TabSend {
        if self.inner.closed.load(Ordering::SeqCst) {
            return TabSend::Unavailable;
        }
        if Instant::now() >= deadline {
            return TabSend::NotSent;
        }
        let generation = match self.inner.ready(deadline).await {
            Ok(gen_arc) => gen_arc,
            Err(ReadyError::Deadline) => return TabSend::NotSent,
            Err(ReadyError::Unavailable) => return TabSend::Unavailable,
        };
        let Some(epoch) = generation.epoch.get() else {
            return TabSend::Unavailable;
        };
        let req_seq = generation.next_req_seq.fetch_add(1, Ordering::Relaxed);
        if req_seq == 0 || req_seq > SEQ_MAX {
            return TabSend::Unavailable;
        }
        let Some(req_id) = ScreenRelayRequestId::new(format!(
            "{}.host{}-{}:{}",
            epoch.as_str(),
            self.inner.start,
            generation.gen_seq,
            req_seq
        )) else {
            return TabSend::Unavailable;
        };
        let expected_receipt_for = match &request {
            ScreenTabRequest::Receipt { request_id } => request_id.as_str().to_owned(),
            _ => req_id.as_str().to_owned(),
        };
        let allowed_upload_roots: Vec<String> = upload_roots
            .iter()
            .filter_map(|p| p.to_str().filter(|s| !s.is_empty()).map(str::to_owned))
            .collect();
        let payload = OutboundPayload::TabRequest {
            request_id: req_id,
            thread_key: thread_key.clone(),
            request: Box::new(request),
            allowed_upload_roots,
        };
        match generation.call_payload(payload, deadline, false).await {
            CallOutcome::NotSent => TabSend::NotSent,
            CallOutcome::NoAnswer => TabSend::NoAnswer,
            CallOutcome::BrowserNotInstalled => {
                self.inner.record_verified_browser(false);
                TabSend::Answered(ScreenTabOutcome::Refused {
                    reason: ScreenTabRefusalReason::Unavailable,
                    receipt: None,
                })
            }
            CallOutcome::Answered(result) => {
                let Some(outcome_value) = result.get("outcome") else {
                    generation.retire();
                    return TabSend::NoAnswer;
                };
                let Ok(outcome) = serde_json::from_value::<ScreenTabOutcome>(outcome_value.clone())
                else {
                    generation.retire();
                    return TabSend::NoAnswer;
                };
                let receipt = match &outcome {
                    ScreenTabOutcome::Ok { receipt, .. }
                    | ScreenTabOutcome::Refused { receipt, .. } => receipt.as_ref(),
                    _ => None,
                };
                let outcome =
                    if receipt.is_some_and(|r| r.request_id.as_str() != expected_receipt_for) {
                        ScreenTabOutcome::Unknown {
                            reason: ScreenTabUnknownReason::NotInLedger,
                        }
                    } else {
                        outcome
                    };
                TabSend::Answered(outcome)
            }
        }
    }

    /// Queries the helper's `probe` method and refreshes cached browser availability.
    pub async fn probe(&self, deadline: Instant) -> BrowserHelperReadiness {
        if self.inner.closed.load(Ordering::SeqCst) {
            return BrowserHelperReadiness::HelperUnavailable;
        }
        if Instant::now() >= deadline {
            return BrowserHelperReadiness::HelperUnavailable;
        }
        let Ok(generation) = self.inner.ready(deadline).await else {
            return BrowserHelperReadiness::HelperUnavailable;
        };
        match generation
            .call_payload(
                OutboundPayload::Raw {
                    method: "probe",
                    params: json!({}),
                },
                deadline,
                false,
            )
            .await
        {
            CallOutcome::Answered(result) => {
                let Some(available) = result.get("browserAvailable").and_then(Value::as_bool)
                else {
                    generation.retire();
                    return BrowserHelperReadiness::HelperUnavailable;
                };
                self.inner.record_verified_browser(available);
                if available {
                    BrowserHelperReadiness::Ready
                } else {
                    BrowserHelperReadiness::BrowserNotInstalled
                }
            }
            CallOutcome::BrowserNotInstalled => {
                self.inner.record_verified_browser(false);
                BrowserHelperReadiness::BrowserNotInstalled
            }
            CallOutcome::NotSent | CallOutcome::NoAnswer => {
                BrowserHelperReadiness::HelperUnavailable
            }
        }
    }

    /// Gracefully shuts down any running helper generation, closing stdin and reaping the child
    /// process group. Permanently closes the client so no subsequent request can respawn a child.
    pub async fn shutdown(&self) {
        self.inner.closed.store(true, Ordering::SeqCst);
        let generation = {
            let mut machine = self.inner.machine.lock().unwrap_or_else(|e| e.into_inner());
            let generation = match &*machine {
                Machine::Starting(g) | Machine::Ready(g) | Machine::Stopping(g) => Some(g.clone()),
                Machine::Stopped => None,
            };
            if let Some(g) = &generation {
                g.closing.store(true, Ordering::SeqCst);
                *machine = Machine::Stopping(g.clone());
            }
            self.inner.notify();
            generation
        };
        let Some(generation) = generation else {
            return;
        };
        let deadline = Instant::now() + SHUTDOWN_TIMEOUT;
        if !generation.retired.load(Ordering::SeqCst) {
            let _ = generation
                .call_payload(
                    OutboundPayload::Raw {
                        method: "shutdown",
                        params: json!({}),
                    },
                    deadline,
                    true,
                )
                .await;
        }
        generation.retire();
        let mut changed = self.inner.changed.subscribe();
        let _ = tokio::time::timeout_at(deadline, async {
            loop {
                if matches!(
                    *self.inner.machine.lock().unwrap_or_else(|e| e.into_inner()),
                    Machine::Stopped
                ) {
                    break;
                }
                if changed.changed().await.is_err() {
                    break;
                }
            }
        })
        .await;
    }
}

enum CallOutcome {
    NotSent,
    NoAnswer,
    BrowserNotInstalled,
    Answered(Value),
}

impl Inner {
    fn notify(&self) {
        self.changed.send_modify(|n| *n = n.wrapping_add(1));
    }

    fn is_init_backed_off(&self) -> bool {
        let mut backoff = self.init_backoff.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(until) = backoff.failed_until {
            if Instant::now() < until {
                return true;
            }
            backoff.failed_until = None;
        }
        false
    }

    fn record_init_failure(&self) {
        let mut backoff = self.init_backoff.lock().unwrap_or_else(|e| e.into_inner());
        backoff.failed_until = Some(Instant::now() + backoff.duration);
    }

    fn clear_init_failure(&self) {
        let mut backoff = self.init_backoff.lock().unwrap_or_else(|e| e.into_inner());
        backoff.failed_until = None;
    }

    fn record_verified_browser(&self, available: bool) {
        let mut cache = self.browser_probe.lock().unwrap_or_else(|e| e.into_inner());
        cache.readiness = Some(if available {
            BrowserHelperReadiness::Ready
        } else {
            BrowserHelperReadiness::BrowserNotInstalled
        });
        cache.verified = true;
        cache.checked_at = Instant::now();
    }

    fn build_std_command(&self) -> std::process::Command {
        self.build_std_command_with_env(|k| std::env::var_os(k))
    }

    fn build_std_command_with_env<F>(&self, lookup: F) -> std::process::Command
    where
        F: Fn(&str) -> Option<OsString>,
    {
        let mut command = std::process::Command::new(&self.config.program);
        goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut command);
        command
            .args(&self.config.args)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for key in ALLOWED_ENV_VARS {
            if let Some(value) = lookup(key) {
                command.env(key, value);
            }
        }
        if self.config.run_as_node {
            command.env("ELECTRON_RUN_AS_NODE", "1");
        }
        if let Some(exe) = &self.config.executable_path {
            command.env(ENV_BROWSER_HELPER_EXECUTABLE, exe);
        }
        if let Some(shell_dir) = &self.config.chrome_headless_shell_dir {
            command.env(ENV_CHROME_HEADLESS_SHELL_DIR, shell_dir);
        }
        command
    }

    fn init_params(&self) -> Value {
        let mut obj = serde_json::Map::new();
        obj.insert("protocol".to_owned(), json!(PROTOCOL_VERSION));
        if let Some(exe) = &self.config.executable_path
            && let Some(s) = exe.to_str().filter(|s| !s.is_empty())
        {
            obj.insert("executablePath".to_owned(), json!(s));
        }
        if let Some(shell_dir) = &self.config.chrome_headless_shell_dir
            && let Some(s) = shell_dir.to_str().filter(|s| !s.is_empty())
        {
            obj.insert("chromeHeadlessShellDir".to_owned(), json!(s));
        }
        if let Some(max_per_thread) = self.config.max_tabs_per_thread {
            obj.insert("maxTabsPerThread".to_owned(), json!(max_per_thread));
        }
        if let Some(max_total) = self.config.max_tabs_total {
            obj.insert("maxTabsTotal".to_owned(), json!(max_total));
        }
        if let Some(idle_ms) = self.config.idle_timeout_ms {
            obj.insert("idleTimeoutMs".to_owned(), json!(idle_ms));
        }
        Value::Object(obj)
    }

    fn spawn(self: &Arc<Self>) -> Result<SpawnedGeneration, ReadyError> {
        let mut command = Command::from(self.build_std_command());
        command.kill_on_drop(true);
        #[cfg(unix)]
        {
            command.process_group(0);
        }
        // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard).
        let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())
            .map_err(|_| ReadyError::Unavailable)?;
        let stdin = child.stdin.take().ok_or(ReadyError::Unavailable)?;
        let stdout = child.stdout.take().ok_or(ReadyError::Unavailable)?;
        let (writer, receiver) = mpsc::channel(MAX_PENDING + 4);
        let (cancel_writer, cancel_rx) = mpsc::unbounded_channel();
        let (status, _) = watch::channel(GenStatus::Starting);
        let (stop, _) = watch::channel(false);
        let (reader_done, _) = watch::channel(false);
        let gen_seq = self.gen_counter.fetch_add(1, Ordering::Relaxed) + 1;
        let generation = Arc::new(Generation {
            owner: Arc::downgrade(self),
            gen_seq,
            epoch: OnceLock::new(),
            next_wire_id: AtomicU64::new(1),
            next_req_seq: AtomicU64::new(1),
            pending: Mutex::new(HashMap::new()),
            writer,
            cancel_writer,
            status,
            stop,
            reader_done,
            retired: AtomicBool::new(false),
            closing: AtomicBool::new(false),
        });
        Ok((generation, child, stdin, stdout, receiver, cancel_rx))
    }

    async fn ready(self: &Arc<Self>, deadline: Instant) -> Result<Arc<Generation>, ReadyError> {
        let mut changed = self.changed.subscribe();
        let generation = loop {
            if self.closed.load(Ordering::SeqCst) {
                return Err(ReadyError::Unavailable);
            }
            if Instant::now() >= deadline {
                return Err(ReadyError::Deadline);
            }
            let candidate = {
                let mut machine = self.machine.lock().unwrap_or_else(|e| e.into_inner());
                if self.closed.load(Ordering::SeqCst) {
                    return Err(ReadyError::Unavailable);
                }
                match &*machine {
                    Machine::Ready(g) | Machine::Starting(g)
                        if !g.retired.load(Ordering::SeqCst)
                            && !g.closing.load(Ordering::SeqCst) =>
                    {
                        Some(g.clone())
                    }
                    Machine::Ready(_) | Machine::Starting(_) | Machine::Stopping(_) => {
                        if self.is_init_backed_off() {
                            return Err(ReadyError::Unavailable);
                        }
                        None
                    }
                    Machine::Stopped => {
                        if self.is_init_backed_off() {
                            return Err(ReadyError::Unavailable);
                        }
                        let spawned = match self.spawn() {
                            Ok(spawned) => spawned,
                            Err(err) => {
                                self.record_init_failure();
                                return Err(err);
                            }
                        };
                        let generation = spawned.0.clone();
                        *machine = Machine::Starting(generation.clone());
                        let init_deadline = Instant::now() + self.config.init_timeout;
                        launch_generation_tasks(spawned, self.init_params(), init_deadline);
                        Some(generation)
                    }
                }
            };
            if let Some(generation) = candidate {
                break generation;
            }
            tokio::time::timeout_at(deadline, changed.changed())
                .await
                .map_err(|_| ReadyError::Deadline)?
                .map_err(|_| ReadyError::Unavailable)?;
        };

        let mut status = generation.status.subscribe();
        loop {
            let current = *status.borrow_and_update();
            match current {
                GenStatus::Ready => {
                    if self.closed.load(Ordering::SeqCst) {
                        return Err(ReadyError::Unavailable);
                    }
                    return Ok(generation);
                }
                GenStatus::Dead => return Err(ReadyError::Unavailable),
                GenStatus::Starting => {
                    tokio::time::timeout_at(deadline, status.changed())
                        .await
                        .map_err(|_| ReadyError::Deadline)?
                        .map_err(|_| ReadyError::Unavailable)?;
                }
            }
        }
    }
}

fn launch_generation_tasks(spawned: SpawnedGeneration, init_params: Value, init_deadline: Instant) {
    let (generation, child, stdin, stdout, receiver, cancel_rx) = spawned;
    tokio::spawn(writer_task(generation.clone(), stdin, receiver, cancel_rx));
    tokio::spawn({
        let generation = generation.clone();
        async move {
            reader_task(generation.clone(), stdout).await;
            let _ = generation.reader_done.send_replace(true);
        }
    });
    tokio::spawn(child_task(generation.clone(), child));
    tokio::spawn(initialize_generation(
        generation,
        init_params,
        init_deadline,
    ));
}

async fn initialize_generation(
    generation: Arc<Generation>,
    init_params: Value,
    init_deadline: Instant,
) {
    let outcome = generation
        .call_payload(
            OutboundPayload::Raw {
                method: "initialize",
                params: init_params,
            },
            init_deadline,
            false,
        )
        .await;
    let CallOutcome::Answered(result) = outcome else {
        generation.retire();
        return;
    };
    let Some(obj) = result.as_object() else {
        generation.retire();
        return;
    };
    if obj.get("protocol").and_then(Value::as_u64) != Some(PROTOCOL_VERSION) {
        generation.retire();
        return;
    }
    let Some(epoch) = obj
        .get("epoch")
        .and_then(Value::as_str)
        .and_then(ScreenRelayEpoch::new)
    else {
        generation.retire();
        return;
    };
    let Some(browser_available) = obj.get("browserAvailable").and_then(Value::as_bool) else {
        generation.retire();
        return;
    };
    let _ = generation.epoch.set(epoch);
    if let Some(owner) = generation.owner.upgrade() {
        let mut machine = owner.machine.lock().unwrap_or_else(|e| e.into_inner());
        if !owner.closed.load(Ordering::SeqCst)
            && matches!(&*machine, Machine::Starting(g) if Arc::ptr_eq(g, &generation))
            && !generation.retired.load(Ordering::SeqCst)
            && !generation.closing.load(Ordering::SeqCst)
        {
            owner.record_verified_browser(browser_available);
            owner.clear_init_failure();
            *machine = Machine::Ready(generation.clone());
            let _ = generation.status.send_replace(GenStatus::Ready);
            owner.notify();
            return;
        }
    }
    generation.retire();
}

impl Generation {
    fn next_wire_id(&self) -> Option<u64> {
        self.next_wire_id
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| {
                (id <= MAX_WIRE_ID).then_some(id + 1)
            })
            .ok()
    }

    async fn call_payload(
        self: &Arc<Self>,
        payload: OutboundPayload,
        deadline: Instant,
        is_shutdown: bool,
    ) -> CallOutcome {
        if Instant::now() >= deadline {
            return CallOutcome::NotSent;
        }
        let Some(wire_id) = self.next_wire_id() else {
            return CallOutcome::NotSent;
        };
        let request_id = match &payload {
            OutboundPayload::TabRequest { request_id, .. } => Some(request_id.clone()),
            OutboundPayload::Raw { .. } => None,
        };
        let mut rx = {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            if self.retired.load(Ordering::SeqCst)
                || (!is_shutdown && self.closing.load(Ordering::SeqCst))
            {
                return CallOutcome::NotSent;
            }
            if is_shutdown {
                if pending.values().any(|c| c.is_shutdown) {
                    return CallOutcome::NotSent;
                }
            } else if pending.values().filter(|c| !c.is_shutdown).count() >= MAX_PENDING {
                return CallOutcome::NotSent;
            }
            let (tx, rx) = oneshot::channel();
            pending.insert(
                wire_id,
                PendingCall {
                    answer: tx,
                    deadline,
                    written: false,
                    is_shutdown,
                    request_id,
                },
            );
            rx
        };
        let guard = PendingGuard {
            generation: self,
            wire_id,
        };
        let frame = OutboundFrame {
            wire_id,
            deadline,
            payload,
        };
        let enqueue = tokio::time::timeout_at(deadline, self.writer.send(frame)).await;
        if !matches!(enqueue, Ok(Ok(()))) {
            return match guard.take_with_cancel(true) {
                Some(false) => CallOutcome::NotSent,
                Some(true) => CallOutcome::NoAnswer,
                None => match rx.try_recv() {
                    Ok(PendingReply::NotSent) => CallOutcome::NotSent,
                    Ok(PendingReply::Rpc(Ok(v))) => CallOutcome::Answered(v),
                    Ok(PendingReply::Rpc(Err(RpcError::BrowserNotInstalled))) => {
                        CallOutcome::BrowserNotInstalled
                    }
                    Ok(PendingReply::Rpc(Err(RpcError::Remote))) | Err(_) => CallOutcome::NoAnswer,
                },
            };
        }
        match tokio::time::timeout_at(deadline, &mut rx).await {
            Ok(Ok(PendingReply::NotSent)) => {
                let _ = guard.take_with_cancel(false);
                CallOutcome::NotSent
            }
            Ok(Ok(PendingReply::Rpc(Ok(value)))) => {
                let _ = guard.take_with_cancel(false);
                CallOutcome::Answered(value)
            }
            Ok(Ok(PendingReply::Rpc(Err(RpcError::BrowserNotInstalled)))) => {
                let _ = guard.take_with_cancel(false);
                CallOutcome::BrowserNotInstalled
            }
            Ok(Ok(PendingReply::Rpc(Err(RpcError::Remote)))) | Ok(Err(_)) => {
                let _ = guard.take_with_cancel(false);
                CallOutcome::NoAnswer
            }
            Err(_) => match guard.take_with_cancel(true) {
                Some(false) => CallOutcome::NotSent,
                Some(true) => CallOutcome::NoAnswer,
                None => match rx.try_recv() {
                    Ok(PendingReply::NotSent) => CallOutcome::NotSent,
                    Ok(PendingReply::Rpc(Ok(v))) => CallOutcome::Answered(v),
                    Ok(PendingReply::Rpc(Err(RpcError::BrowserNotInstalled))) => {
                        CallOutcome::BrowserNotInstalled
                    }
                    Ok(PendingReply::Rpc(Err(RpcError::Remote))) | Err(_) => CallOutcome::NoAnswer,
                },
            },
        }
    }

    fn retire(&self) {
        if self.retired.swap(true, Ordering::SeqCst) {
            return;
        }
        // Publish Stopping before waking child_task so a fast exit never completes retirement
        // while this generation is still recorded as Starting or Ready.
        if let Some(owner) = self.owner.upgrade() {
            let mut machine = owner.machine.lock().unwrap_or_else(|e| e.into_inner());
            match &*machine {
                Machine::Starting(g) if std::ptr::eq(Arc::as_ptr(g), self) => {
                    if !self.closing.load(Ordering::SeqCst) && !owner.closed.load(Ordering::SeqCst)
                    {
                        owner.record_init_failure();
                    }
                    *machine = Machine::Stopping(g.clone());
                    owner.notify();
                }
                Machine::Ready(g) if std::ptr::eq(Arc::as_ptr(g), self) => {
                    *machine = Machine::Stopping(g.clone());
                    owner.notify();
                }
                _ => {}
            }
        }
        let calls = {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *pending)
        };
        for (_, call) in calls {
            if !call.written {
                let _ = call.answer.send(PendingReply::NotSent);
            }
            // Calls already written have their oneshot sender dropped, signalling NoAnswer.
        }
        let _ = self.status.send_replace(GenStatus::Dead);
        let _ = self.stop.send_replace(true);
    }
}

fn encode_outbound(
    wire_id: u64,
    payload: &OutboundPayload,
    now: Instant,
    deadline: Instant,
) -> Result<Vec<u8>, ()> {
    let frame = match payload {
        OutboundPayload::Raw { method, params } => {
            json!({
                "id": wire_id,
                "method": method,
                "params": params,
            })
        }
        OutboundPayload::TabRequest {
            request_id,
            thread_key,
            request,
            allowed_upload_roots,
        } => {
            let left = deadline.saturating_duration_since(now);
            let budget_ms = u32::try_from(left.as_millis()).unwrap_or(u32::MAX).max(1);
            let deadline_at_ms = SystemTime::now()
                .checked_add(left)
                .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |at| u64::try_from(at.as_millis()).unwrap_or(u64::MAX));
            let mut params = serde_json::Map::new();
            params.insert("requestId".to_owned(), json!(request_id));
            params.insert("threadKey".to_owned(), json!(thread_key));
            params.insert("budgetMs".to_owned(), json!(budget_ms));
            params.insert("deadlineAtMs".to_owned(), json!(deadline_at_ms));
            params.insert("request".to_owned(), json!(request));
            if !allowed_upload_roots.is_empty()
                || matches!(request.as_ref(), ScreenTabRequest::Upload { .. })
            {
                params.insert("allowedUploadRoots".to_owned(), json!(allowed_upload_roots));
            }
            json!({
                "id": wire_id,
                "method": "tab_request",
                "params": Value::Object(params),
            })
        }
    };
    let mut bytes = serde_json::to_vec(&frame).map_err(|_| ())?;
    if bytes.len() >= FRAME_MAX_BYTES {
        return Err(());
    }
    bytes.push(b'\n');
    Ok(bytes)
}

fn encode_cancel(cancel: &CancelNotice) -> Result<Vec<u8>, ()> {
    let mut params = serde_json::Map::new();
    params.insert("wireId".to_owned(), json!(cancel.wire_id));
    if let Some(request_id) = &cancel.request_id {
        params.insert("requestId".to_owned(), json!(request_id));
    }
    let frame = json!({
        "method": "cancel",
        "params": Value::Object(params),
    });
    let mut bytes = serde_json::to_vec(&frame).map_err(|_| ())?;
    if bytes.len() >= FRAME_MAX_BYTES {
        return Err(());
    }
    bytes.push(b'\n');
    Ok(bytes)
}

async fn writer_task<W: AsyncWrite + Unpin>(
    generation: Arc<Generation>,
    mut stdin: W,
    mut receiver: mpsc::Receiver<OutboundFrame>,
    mut cancel_rx: mpsc::UnboundedReceiver<CancelNotice>,
) {
    enum NextWrite {
        Cancel(CancelNotice),
        Frame(OutboundFrame),
    }

    let mut stop = generation.stop.subscribe();
    loop {
        if *stop.borrow() {
            break;
        }
        let next = tokio::select! {
            biased;
            _ = stop.changed() => break,
            Some(cancel) = cancel_rx.recv() => NextWrite::Cancel(cancel),
            frame = receiver.recv() => match frame {
                Some(frame) => NextWrite::Frame(frame),
                None => break,
            },
        };
        match next {
            NextWrite::Cancel(cancel) => {
                let Ok(bytes) = encode_cancel(&cancel) else {
                    continue;
                };
                let write_result = tokio::select! {
                    _ = stop.changed() => break,
                    res = tokio::time::timeout(SHUTDOWN_TIMEOUT, async {
                        stdin.write_all(&bytes).await?;
                        stdin.flush().await
                    }) => res,
                };
                if !matches!(write_result, Ok(Ok(()))) {
                    generation.retire();
                    break;
                }
            }
            NextWrite::Frame(frame) => {
                let bytes = {
                    let mut pending = generation.pending.lock().unwrap_or_else(|e| e.into_inner());
                    let Some(call) = pending.get(&frame.wire_id) else {
                        continue;
                    };
                    let now = Instant::now();
                    if now >= call.deadline {
                        if let Some(call) = pending.remove(&frame.wire_id) {
                            let _ = call.answer.send(PendingReply::NotSent);
                        }
                        continue;
                    }
                    let Ok(encoded) =
                        encode_outbound(frame.wire_id, &frame.payload, now, call.deadline)
                    else {
                        if let Some(call) = pending.remove(&frame.wire_id) {
                            let _ = call.answer.send(PendingReply::NotSent);
                        }
                        continue;
                    };
                    if let Some(call) = pending.get_mut(&frame.wire_id) {
                        call.written = true;
                    }
                    encoded
                };
                let write_result = tokio::select! {
                    _ = stop.changed() => break,
                    res = tokio::time::timeout_at(frame.deadline, async {
                        stdin.write_all(&bytes).await?;
                        stdin.flush().await
                    }) => res,
                };
                if !matches!(write_result, Ok(Ok(()))) {
                    generation.retire();
                    break;
                }
            }
        }
    }
}

async fn reader_task<R: AsyncRead + Unpin>(generation: Arc<Generation>, mut stdout: R) {
    let mut line = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let count = match stdout.read(&mut chunk).await {
            Ok(n) => n,
            Err(_) => {
                generation.retire();
                return;
            }
        };
        if count == 0 {
            if !line.is_empty() && !receive_frame(&generation, &line) {
                generation.retire();
            }
            generation.retire();
            return;
        }
        for &byte in &chunk[..count] {
            if byte == b'\n' {
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                if !line.is_empty() && !receive_frame(&generation, &line) {
                    generation.retire();
                    return;
                }
                line.clear();
            } else {
                line.push(byte);
                if line.len() > FRAME_MAX_BYTES {
                    generation.retire();
                    return;
                }
            }
        }
    }
}

fn receive_frame(generation: &Generation, bytes: &[u8]) -> bool {
    let Ok(value) = serde_json::from_slice::<Value>(bytes) else {
        return false;
    };
    let Some(object) = value.as_object() else {
        return false;
    };
    let Some(wire_id) = object
        .get("id")
        .and_then(Value::as_u64)
        .filter(|id| *id >= 1 && *id <= MAX_WIRE_ID)
    else {
        return false;
    };
    let reply = match (object.get("result"), object.get("error")) {
        (Some(result), None) => Ok(result.clone()),
        (None, Some(error)) if error.is_object() => {
            if error.get("code").and_then(Value::as_str) == Some("browser_not_installed") {
                Err(RpcError::BrowserNotInstalled)
            } else {
                Err(RpcError::Remote)
            }
        }
        _ => return false,
    };
    let issued_limit = generation.next_wire_id.load(Ordering::Relaxed);
    let sender = {
        let mut pending = generation.pending.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(call) = pending.get(&wire_id) {
            if !call.written {
                return false;
            }
            pending.remove(&wire_id).map(|c| c.answer)
        } else if wire_id < issued_limit {
            // Late reply for a request whose caller already timed out or dropped.
            None
        } else {
            // Unsolicited id that this generation never issued.
            return false;
        }
    };
    if let Some(answer) = sender {
        let _ = answer.send(PendingReply::Rpc(reply));
    }
    true
}

#[cfg(unix)]
fn child_exited_unreaped(pid: u32) -> std::io::Result<bool> {
    // SAFETY: zero is a valid initial value for siginfo_t; waitid fills it for our child.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    loop {
        // SAFETY: the PID is our direct child and info points to valid writable storage.
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if result == 0 {
            break;
        }
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
    // SAFETY: waitid initialized info; zero si_pid means no waitable exit yet.
    Ok(unsafe { info.si_pid() } != 0)
}

#[cfg(unix)]
async fn signal_group_and_reap(child: &mut Child, pid: u32) {
    // Signal the process group while the unreaped leader still pins the numeric PGID.
    if child_exited_unreaped(pid).is_ok() {
        // SAFETY: our direct child is the leader of this helper's process group.
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
        }
    }
    let _ = child.wait().await;
}

async fn child_task(generation: Arc<Generation>, mut child: Child) {
    let pid = child.id();
    let mut stop = generation.stop.subscribe();
    #[cfg(unix)]
    if let Some(pid) = pid {
        while !*stop.borrow() {
            match child_exited_unreaped(pid) {
                Ok(true) | Err(_) => {
                    generation.retire();
                    break;
                }
                Ok(false) => {}
            }
            tokio::select! {
                _ = stop.changed() => {}
                _ = tokio::time::sleep(Duration::from_millis(20)) => {}
            }
        }
    }
    #[cfg(not(unix))]
    if !*stop.borrow() {
        tokio::select! {
            _ = stop.changed() => {}
            _ = child.wait() => {
                generation.retire();
            }
        }
    }

    let mut status = generation.status.subscribe();
    loop {
        if matches!(*status.borrow_and_update(), GenStatus::Dead) {
            break;
        }
        if status.changed().await.is_err() {
            return;
        }
    }

    #[cfg(unix)]
    if let Some(pid) = pid {
        if generation.closing.load(Ordering::SeqCst) {
            let grace_until = Instant::now() + GRACEFUL_EXIT_WAIT;
            while Instant::now() < grace_until {
                if matches!(child_exited_unreaped(pid), Ok(true) | Err(_)) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
        signal_group_and_reap(&mut child, pid).await;
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        let _ = child.start_kill();
        let _ = child.wait().await;
    }

    let mut reader_done = generation.reader_done.subscribe();
    let _ = tokio::time::timeout(SHUTDOWN_TIMEOUT, async {
        while !*reader_done.borrow_and_update() {
            if reader_done.changed().await.is_err() {
                break;
            }
        }
    })
    .await;

    if let Some(owner) = generation.owner.upgrade() {
        let mut machine = owner.machine.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(&*machine, Machine::Stopping(g) if Arc::ptr_eq(g, &generation)) {
            *machine = Machine::Stopped;
            owner.notify();
        }
    }
}

fn request_tab(request: &ScreenTabRequest) -> Option<&ScreenTabRef> {
    match request {
        ScreenTabRequest::Close { tab_ref }
        | ScreenTabRequest::Navigate { tab_ref, .. }
        | ScreenTabRequest::History { tab_ref, .. }
        | ScreenTabRequest::Observe { tab_ref, .. }
        | ScreenTabRequest::Logs { tab_ref, .. }
        | ScreenTabRequest::Click { tab_ref, .. }
        | ScreenTabRequest::Hover { tab_ref, .. }
        | ScreenTabRequest::TypeText { tab_ref, .. }
        | ScreenTabRequest::PressKey { tab_ref, .. }
        | ScreenTabRequest::Scroll { tab_ref, .. }
        | ScreenTabRequest::SetValue { tab_ref, .. }
        | ScreenTabRequest::Drag { tab_ref, .. }
        | ScreenTabRequest::SelectText { tab_ref, .. }
        | ScreenTabRequest::VerifyState { tab_ref, .. }
        | ScreenTabRequest::Screenshot { tab_ref, .. }
        | ScreenTabRequest::LiveFrame { tab_ref, .. }
        | ScreenTabRequest::HumanTakeControl { tab_ref }
        | ScreenTabRequest::HumanReleaseControl { tab_ref }
        | ScreenTabRequest::HumanInput { tab_ref, .. }
        | ScreenTabRequest::Claim { tab_ref }
        | ScreenTabRequest::Keep { tab_ref, .. }
        | ScreenTabRequest::Reload { tab_ref, .. }
        | ScreenTabRequest::Status { tab_ref }
        | ScreenTabRequest::ReadPage { tab_ref, .. }
        | ScreenTabRequest::Select { tab_ref, .. }
        | ScreenTabRequest::WaitFor { tab_ref, .. }
        | ScreenTabRequest::Evaluate { tab_ref, .. }
        | ScreenTabRequest::Dialog { tab_ref, .. }
        | ScreenTabRequest::Upload { tab_ref, .. }
        | ScreenTabRequest::Fetch { tab_ref, .. }
        | ScreenTabRequest::FillSecret { tab_ref, .. }
        | ScreenTabRequest::FillLogin { tab_ref, .. }
        | ScreenTabRequest::FillCard { tab_ref, .. } => Some(tab_ref),
        ScreenTabRequest::Open { .. }
        | ScreenTabRequest::ListTabs {}
        | ScreenTabRequest::SelectTab { .. }
        | ScreenTabRequest::Receipt { .. }
        | ScreenTabRequest::Unknown(_) => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TabBackend {
    Desktop,
    Helper,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TabOwnerRecord {
    backend: TabBackend,
    generation: u64,
    seq: u64,
}

#[derive(Default)]
struct TabOwners {
    by_tab: HashMap<(String, String), TabOwnerRecord>,
    order: VecDeque<(String, String)>,
    next_seq: u64,
}

impl TabOwners {
    fn get(&self, key: &(String, String)) -> Option<TabBackend> {
        self.by_tab.get(key).map(|record| record.backend)
    }

    fn record(&mut self, thread_id: String, tab_id: String, backend: TabBackend, generation: u64) {
        self.next_seq = self.next_seq.saturating_add(1);
        let seq = self.next_seq;
        let key = (thread_id, tab_id);
        if let Some(existing) = self.by_tab.get_mut(&key) {
            existing.backend = backend;
            existing.generation = existing.generation.max(generation);
            existing.seq = seq;
            return;
        }
        while self.by_tab.len() >= TABS_KEPT {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.by_tab.remove(&oldest);
        }
        self.order.push_back(key.clone());
        self.by_tab.insert(
            key,
            TabOwnerRecord {
                backend,
                generation,
                seq,
            },
        );
    }

    fn forget(&mut self, key: &(String, String)) {
        if self.by_tab.remove(key).is_some()
            && let Some(pos) = self.order.iter().position(|k| k == key)
        {
            self.order.remove(pos);
        }
    }

    fn resolve_for_thread(
        &self,
        thread_key: &str,
        tab_id: Option<&str>,
    ) -> Option<(String, TabOwnerRecord)> {
        if let Some(wanted) = tab_id {
            let key = (thread_key.to_owned(), wanted.to_owned());
            return self.by_tab.get(&key).copied().map(|rec| (key.1, rec));
        }
        self.by_tab
            .iter()
            .filter(|((tk, _), _)| tk == thread_key)
            .max_by_key(|(_, rec)| rec.seq)
            .map(|((_, tid), rec)| (tid.clone(), *rec))
    }
}

/// Desktop-first [TabPort] that falls back to a headless [BrowserHelperClient] when no desktop
/// relay is attached, preserving per-tab backend affinity so a tab opened on one backend is
/// never silently routed to the other.
pub struct FallbackTabPort {
    desktop: Arc<TabRelay>,
    helper: Option<Arc<BrowserHelperClient>>,
    tab_owners: Mutex<TabOwners>,
}

impl std::fmt::Debug for FallbackTabPort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FallbackTabPort")
            .field("desktop_ready", &self.desktop_ready())
            .field("helper_configured", &self.helper.is_some())
            .finish()
    }
}

impl FallbackTabPort {
    pub fn new(desktop: Arc<TabRelay>, helper: Option<Arc<BrowserHelperClient>>) -> Self {
        Self {
            desktop,
            helper,
            tab_owners: Mutex::new(TabOwners::default()),
        }
    }

    pub fn desktop_ready(&self) -> bool {
        self.desktop.serves() && self.desktop.is_attached()
    }

    pub fn helper_ready(&self) -> bool {
        self.helper
            .as_ref()
            .is_some_and(|h| h.readiness() == BrowserHelperReadiness::Ready)
    }

    pub fn tabs_ready(&self) -> bool {
        self.desktop_ready() || self.helper_ready()
    }

    pub fn availability_json(&self) -> Value {
        if self.tabs_ready() {
            json!({"kind": "tab", "available": true})
        } else if !self.desktop_ready()
            && self
                .helper
                .as_ref()
                .is_some_and(|h| h.readiness() == BrowserHelperReadiness::BrowserNotInstalled)
        {
            json!({"kind": "tab", "available": false, "reason": "browser_not_installed"})
        } else {
            json!({"kind": "tab", "available": false, "reason": "helper_unavailable"})
        }
    }

    pub async fn shutdown(&self) {
        if let Some(helper) = &self.helper {
            helper.shutdown().await;
        }
    }

    /// Resolves the live [ScreenTabRef] for `thread` (specific `tab_id`, or the newest open tab).
    pub fn resolve_live_tab(
        &self,
        thread: &ThreadId,
        tab_id: Option<&str>,
    ) -> Option<ScreenTabRef> {
        let thread_key = self.desktop.thread_key(thread)?;
        // Desktop relay tracks live owners + closes authoritatively when attached.
        if self.desktop_ready() {
            let (owners, _) = self.desktop.watch_owners(thread);
            let matched = if let Some(wanted) = tab_id {
                owners
                    .into_iter()
                    .find(|entry| !entry.closed && entry.tab_ref.tab_id.as_str() == wanted)
            } else {
                owners
                    .into_iter()
                    .filter(|entry| !entry.closed)
                    .max_by_key(|entry| entry.sequence)
            };
            if let Some(entry) = matched {
                return Some(entry.tab_ref);
            }
        }
        let found = self
            .tab_owners
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .resolve_for_thread(thread_key.as_str(), tab_id)?;
        let (resolved_tab_id, record) = found;
        match record.backend {
            TabBackend::Desktop if !self.desktop_ready() => return None,
            TabBackend::Helper if self.helper.as_ref().is_none_or(|h| h.is_closed()) => {
                return None;
            }
            _ => {}
        }
        let parsed_tab_id = goat2_contracts::screen_relay::ScreenRelayTabId::new(resolved_tab_id)?;
        Some(ScreenTabRef {
            thread_id: ThreadId::new(thread_key.as_str()),
            tab_id: parsed_tab_id,
            generation: record.generation.max(1),
        })
    }

    /// Forgets a closed or stale tab entry so subsequent live-view lookups do not retry it.
    pub fn forget_live_tab(&self, thread: &ThreadId, tab_id: &str) {
        let Some(thread_key) = self.desktop.thread_key(thread) else {
            return;
        };
        let key = (thread_key.as_str().to_owned(), tab_id.to_owned());
        self.tab_owners
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .forget(&key);
    }

    /// Subscribes to desktop tab owner/close events for immediate live-view gate fencing.
    pub fn subscribe_desktop_owners(
        &self,
    ) -> tokio::sync::broadcast::Receiver<crate::screen::relay::TabOwner> {
        self.desktop.subscribe_owners()
    }

    /// Registers the browser live-frames synchronous gate signal on the desktop [TabRelay].
    pub fn set_live_frames_signal(&self, signal: Arc<crate::screen::live_frames::LiveStateSignal>) {
        self.desktop.set_live_frames_signal(signal);
    }
}

#[async_trait]
impl TabPort for FallbackTabPort {
    fn enabled(&self) -> bool {
        self.desktop.serves() || self.helper.is_some()
    }

    fn thread_key(&self, thread: &ThreadId) -> Option<ScreenRelayThreadKey> {
        self.desktop.thread_key(thread)
    }

    async fn send(
        &self,
        thread: &ThreadId,
        request: ScreenTabRequest,
        deadline: Instant,
    ) -> TabSend {
        self.send_with_upload_roots(thread, request, deadline, &[])
            .await
    }

    async fn send_with_upload_roots(
        &self,
        thread: &ThreadId,
        request: ScreenTabRequest,
        deadline: Instant,
        upload_roots: &[PathBuf],
    ) -> TabSend {
        let Some(thread_key) = self.desktop.thread_key(thread) else {
            return TabSend::Unavailable;
        };
        let target_tab = request_tab(&request).map(|tab| {
            (
                tab.thread_id.as_str().to_owned(),
                tab.tab_id.as_str().to_owned(),
            )
        });
        // Cross-thread tab refs are refused before anything leaves the host.
        if let Some((ref tab_thread, _)) = target_tab
            && tab_thread != thread_key.as_str()
        {
            return TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::NotOwner,
                receipt: None,
            });
        }
        let is_close = matches!(request, ScreenTabRequest::Close { .. });
        let tracks_tab = matches!(
            request,
            ScreenTabRequest::Open { .. } | ScreenTabRequest::SelectTab { .. }
        );

        let backend = if let Some(ref key) = target_tab {
            let owner = self
                .tab_owners
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(key);
            match owner {
                Some(TabBackend::Desktop) => {
                    if self.desktop_ready() {
                        TabBackend::Desktop
                    } else {
                        return TabSend::Answered(ScreenTabOutcome::Refused {
                            reason: ScreenTabRefusalReason::Disconnected,
                            receipt: None,
                        });
                    }
                }
                Some(TabBackend::Helper) => {
                    if self.helper.as_ref().is_some_and(|h| !h.is_closed()) {
                        TabBackend::Helper
                    } else {
                        return TabSend::Answered(ScreenTabOutcome::Refused {
                            reason: ScreenTabRefusalReason::Disconnected,
                            receipt: None,
                        });
                    }
                }
                None => {
                    if self.desktop_ready() {
                        TabBackend::Desktop
                    } else if self.helper.is_some() {
                        TabBackend::Helper
                    } else {
                        return TabSend::Unavailable;
                    }
                }
            }
        } else if self.desktop_ready() {
            TabBackend::Desktop
        } else if self.helper.is_some() {
            TabBackend::Helper
        } else {
            return TabSend::Unavailable;
        };

        // The headless helper has no credential fill ops; refuse before a secret value leaves the host.
        if matches!(backend, TabBackend::Helper)
            && matches!(
                request,
                ScreenTabRequest::FillSecret { .. }
                    | ScreenTabRequest::FillLogin { .. }
                    | ScreenTabRequest::FillCard { .. }
            )
        {
            return TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::UnsupportedOp,
                receipt: None,
            });
        }
        let sent = match backend {
            TabBackend::Desktop => self.desktop.send(thread, request, deadline).await,
            TabBackend::Helper => match &self.helper {
                Some(helper) => {
                    helper
                        .send_with_upload_roots(&thread_key, request, deadline, upload_roots)
                        .await
                }
                None => return TabSend::Unavailable,
            },
        };

        if let TabSend::Answered(ScreenTabOutcome::Ok { ref tab_ref, .. }) = sent {
            if tracks_tab && let Some(r) = tab_ref {
                self.tab_owners
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .record(
                        r.thread_id.as_str().to_owned(),
                        r.tab_id.as_str().to_owned(),
                        backend,
                        r.generation,
                    );
            }
            if is_close && let Some(ref key) = target_tab {
                self.tab_owners
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .forget(key);
            }
        }

        sent
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::relay::{fake::FakeDesktop, new_credential};
    use goat2_contracts::screen_relay::{
        ScreenRelaySelector, ScreenRelayTabId, ScreenRelayUrl, ScreenTabTarget,
    };
    use std::fs;
    use tempfile::TempDir;

    fn node_binary() -> PathBuf {
        resolve_node_in_path(std::env::var_os("PATH").as_deref())
            .expect("node must be available on PATH for browser_helper tests")
    }

    fn write_mock_script(dir: &TempDir, name: &str, source: &str) -> PathBuf {
        let path = dir.path().join(name);
        fs::write(&path, source).expect("write mock helper script");
        path
    }

    fn write_fake_browser_file(dir: &TempDir) -> PathBuf {
        let path = dir.path().join("fake-chromium");
        fs::write(&path, "fake-browser").expect("write fake browser");
        path
    }

    fn make_config(script: PathBuf, executable_path: Option<PathBuf>) -> BrowserHelperConfig {
        BrowserHelperConfig {
            program: node_binary(),
            args: vec![script.into_os_string()],
            run_as_node: false,
            executable_path,
            chrome_headless_shell_dir: None,
            max_tabs_per_thread: Some(8),
            max_tabs_total: Some(16),
            idle_timeout_ms: Some(60_000),
            init_timeout: Duration::from_secs(10),
        }
    }

    fn make_relay(serves: bool) -> Arc<TabRelay> {
        let relay = TabRelay::with_credential(new_credential());
        let relay = if serves { relay } else { relay.disabled() };
        relay.set_environment("env".to_owned());
        Arc::new(relay)
    }

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(10)
    }

    fn open_req(url: &str) -> ScreenTabRequest {
        ScreenTabRequest::Open {
            url: ScreenRelayUrl::new(url).unwrap(),
        }
    }

    fn tab_ref(thread_key: &str, tab_id: &str, generation: u64) -> ScreenTabRef {
        ScreenTabRef {
            thread_id: ThreadId::new(thread_key),
            tab_id: ScreenRelayTabId::new(tab_id).unwrap(),
            generation,
        }
    }

    /// Standard full-featured mock Node helper supporting initialize, probe, tab_request
    /// (open, observe, click, close), and shutdown, with optional marker file on spawn.
    const FULL_MOCK_SCRIPT: &str = r#"
const fs = require("fs");
const readline = require("readline");

const markerPath = process.argv[2] || "";
if (markerPath) {
  fs.writeFileSync(markerPath, "spawned");
}

const EPOCH = "0123456789abcdef0123456789abcdef";
let nextTab = 1;

function send(msg) {
  process.stdout.write(JSON.stringify(msg) + "\n");
}

const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on("line", (line) => {
  if (!line.trim()) return;
  const req = JSON.parse(line);
  if (req.method === "initialize") {
    send({
      id: req.id,
      result: {
        protocol: 1,
        epoch: EPOCH,
        browserAvailable: true,
        receivedMaxTabs: req.params.maxTabsPerThread ?? null,
      },
    });
    return;
  }
  if (req.method === "probe") {
    send({ id: req.id, result: { browserAvailable: true } });
    return;
  }
  if (req.method === "shutdown") {
    send({ id: req.id, result: { ok: true } });
    rl.close();
    process.exit(0);
    return;
  }
  if (req.method === "tab_request") {
    const p = req.params;
    const op = p.request.op;
    if (op === "open") {
      const id = "tab-" + nextTab++;
      send({
        id: req.id,
        result: {
          outcome: {
            kind: "ok",
            tabRef: { threadId: p.threadKey, tabId: id, generation: 1 },
            value: {
              url: p.request.url,
              budgetMs: p.budgetMs,
              deadlineAtMs: p.deadlineAtMs,
              requestId: p.requestId,
            },
            truncated: false,
            receipt: { kind: "dispatched", requestId: p.requestId },
          },
        },
      });
      return;
    }
    if (op === "observe") {
      send({
        id: req.id,
        result: {
          outcome: {
            kind: "ok",
            value: {
              url: "http://127.0.0.1:4123/",
              title: "Example Page",
              surfaceGeneration: 1,
              elements: [{ frameId: "main", backendNodeId: 101, role: "button", name: "Go", bounds: { x: 10, y: 20, width: 80, height: 30 } }],
            },
            truncated: false,
          },
        },
      });
      return;
    }
    if (op === "click") {
      send({
        id: req.id,
        result: {
          outcome: {
            kind: "ok",
            value: { clicked: true },
            truncated: false,
            receipt: { kind: "dispatched", requestId: p.requestId },
          },
        },
      });
      return;
    }
    if (op === "close") {
      send({
        id: req.id,
        result: {
          outcome: {
            kind: "ok",
            truncated: false,
            receipt: { kind: "dispatched", requestId: p.requestId },
          },
        },
      });
      return;
    }
    send({
      id: req.id,
      result: {
        outcome: { kind: "refused", reason: "unsupported_op" },
      },
    });
  }
});
"#;

    #[tokio::test]
    async fn fallback_desktop_attached_wins_and_never_spawns_helper() {
        let dir = TempDir::new().unwrap();
        let script = write_mock_script(&dir, "mock.js", FULL_MOCK_SCRIPT);
        let marker = dir.path().join("helper-spawned");
        let fake_browser = write_fake_browser_file(&dir);
        let mut cfg = make_config(script, Some(fake_browser));
        cfg.args.push(marker.clone().into_os_string());
        let helper = Arc::new(BrowserHelperClient::new(cfg));
        let relay = make_relay(true);
        let desktop = FakeDesktop::attach(&relay, |_| {
            Some(ScreenTabOutcome::Ok {
                tab_ref: Some(tab_ref("env:t1", "desktop-tab", 1)),
                value: None,
                truncated: false,
                receipt: None,
            })
        });
        let port = FallbackTabPort::new(relay.clone(), Some(helper));
        assert!(port.desktop_ready());
        assert!(port.tabs_ready());
        assert_eq!(
            port.availability_json(),
            json!({"kind": "tab", "available": true})
        );

        let sent = port
            .send(
                &ThreadId::new("t1"),
                open_req("https://example.com"),
                soon(),
            )
            .await;
        match sent {
            TabSend::Answered(ScreenTabOutcome::Ok { tab_ref, .. }) => {
                assert_eq!(tab_ref.unwrap().tab_id.as_str(), "desktop-tab");
            }
            other => panic!("expected desktop Ok, got {other:?}"),
        }
        assert_eq!(desktop.requests().len(), 1);
        assert!(
            !marker.exists(),
            "helper must never spawn while desktop is attached"
        );
        port.shutdown().await;
    }

    #[tokio::test]
    async fn fallback_desktop_detached_routes_to_helper_and_enabled_on_disabled_relay() {
        let dir = TempDir::new().unwrap();
        let script = write_mock_script(&dir, "mock.js", FULL_MOCK_SCRIPT);
        let fake_browser = write_fake_browser_file(&dir);
        let helper = Arc::new(BrowserHelperClient::new(make_config(
            script,
            Some(fake_browser),
        )));
        // Linux default: desktop relay disabled (serves() == false).
        let relay = make_relay(false);
        assert!(!relay.serves());

        let port = FallbackTabPort::new(relay, Some(helper));
        assert!(
            port.enabled(),
            "enabled() must be true when helper is configured even if desktop relay is disabled"
        );
        assert!(!port.desktop_ready());
        assert!(port.helper_ready());
        assert!(port.tabs_ready());
        assert_eq!(
            port.availability_json(),
            json!({"kind": "tab", "available": true})
        );

        let sent = port
            .send(
                &ThreadId::new("t1"),
                open_req("https://example.com"),
                soon(),
            )
            .await;
        match sent {
            TabSend::Answered(ScreenTabOutcome::Ok { tab_ref, value, .. }) => {
                let tab_ref = tab_ref.expect("tabRef from helper");
                assert_eq!(tab_ref.thread_id.as_str(), "env:t1");
                assert_eq!(tab_ref.tab_id.as_str(), "tab-1");
                assert_eq!(tab_ref.generation, 1);
                let val = value.expect("value from helper");
                assert_eq!(val.as_value()["url"], "https://example.com");
            }
            other => panic!("expected helper Ok, got {other:?}"),
        }
        port.shutdown().await;
    }

    #[tokio::test]
    async fn fallback_cross_thread_tab_ref_refused_before_spawning_helper() {
        let dir = TempDir::new().unwrap();
        let script = write_mock_script(&dir, "mock.js", FULL_MOCK_SCRIPT);
        let marker = dir.path().join("should-not-spawn");
        let fake_browser = write_fake_browser_file(&dir);
        let mut cfg = make_config(script, Some(fake_browser));
        cfg.args.push(marker.clone().into_os_string());
        let helper = Arc::new(BrowserHelperClient::new(cfg));
        let relay = make_relay(false);
        let port = FallbackTabPort::new(relay, Some(helper));

        let foreign_tab = tab_ref("env:other-thread", "tab-9", 1);
        let sent = port
            .send(
                &ThreadId::new("t1"),
                ScreenTabRequest::Observe {
                    interactive_only: None,
                    full_page: None,
                    scope: None,
                    tab_ref: foreign_tab,
                    limits: None,
                },
                soon(),
            )
            .await;
        assert!(matches!(
            sent,
            TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::NotOwner,
                receipt: None,
            })
        ));
        assert!(
            !marker.exists(),
            "cross-thread refusal must happen before touching helper"
        );
        port.shutdown().await;
    }

    #[test]
    fn fallback_availability_json_covers_all_states() {
        let dir = TempDir::new().unwrap();
        let script = write_mock_script(&dir, "mock.js", FULL_MOCK_SCRIPT);
        let fake_browser = write_fake_browser_file(&dir);
        let missing_browser = dir.path().join("no-such-chromium");

        // 1. Desktop attached -> available: true
        let relay_attached = make_relay(true);
        let _desktop = FakeDesktop::attach(&relay_attached, |_| None);
        let port_desktop = FallbackTabPort::new(relay_attached, None);
        assert_eq!(
            port_desktop.availability_json(),
            json!({"kind": "tab", "available": true})
        );

        // 2. Desktop detached + helper ready -> available: true
        let helper_ready = Arc::new(BrowserHelperClient::new(make_config(
            script.clone(),
            Some(fake_browser),
        )));
        let port_ready = FallbackTabPort::new(make_relay(false), Some(helper_ready));
        assert_eq!(
            port_ready.availability_json(),
            json!({"kind": "tab", "available": true})
        );

        // 3. Desktop detached + helper configured without browser binary -> browser_not_installed
        let helper_no_browser = Arc::new(BrowserHelperClient::new(make_config(
            script,
            Some(missing_browser),
        )));
        let port_no_browser = FallbackTabPort::new(make_relay(false), Some(helper_no_browser));
        assert_eq!(
            port_no_browser.availability_json(),
            json!({"kind": "tab", "available": false, "reason": "browser_not_installed"})
        );

        // 4. Neither desktop nor helper -> helper_unavailable
        let port_none = FallbackTabPort::new(make_relay(false), None);
        assert_eq!(
            port_none.availability_json(),
            json!({"kind": "tab", "available": false, "reason": "helper_unavailable"})
        );
    }

    #[tokio::test]
    async fn full_protocol_round_trip_open_observe_click_close_shutdown() {
        let dir = TempDir::new().unwrap();
        let script = write_mock_script(&dir, "full.js", FULL_MOCK_SCRIPT);
        let fake_browser = write_fake_browser_file(&dir);
        let client = BrowserHelperClient::new(make_config(script, Some(fake_browser)));
        let thread_key = ScreenRelayThreadKey::new("env:thread-42").unwrap();

        // 1. open
        let opened_tab = match client
            .send(&thread_key, open_req("https://example.org/app"), soon())
            .await
        {
            TabSend::Answered(ScreenTabOutcome::Ok {
                tab_ref: Some(tab),
                value: Some(val),
                receipt: Some(receipt),
                ..
            }) => {
                assert_eq!(tab.thread_id.as_str(), "env:thread-42");
                assert_eq!(tab.tab_id.as_str(), "tab-1");
                assert!(val.as_value()["budgetMs"].as_u64().unwrap_or(0) >= 1);
                assert!(val.as_value()["deadlineAtMs"].as_u64().unwrap_or(0) > 0);
                let req_id_str = val.as_value()["requestId"].as_str().unwrap();
                assert!(ScreenRelayRequestId::new(req_id_str).is_some());
                assert_eq!(receipt.request_id.as_str(), req_id_str);
                assert!(req_id_str.ends_with("-1:1"), "unexpected id: {req_id_str}");
                tab
            }
            other => panic!("open failed: {other:?}"),
        };

        // 2. observe
        match client
            .send(
                &thread_key,
                ScreenTabRequest::Observe {
                    interactive_only: None,
                    full_page: None,
                    scope: None,
                    tab_ref: opened_tab.clone(),
                    limits: None,
                },
                soon(),
            )
            .await
        {
            TabSend::Answered(ScreenTabOutcome::Ok {
                value: Some(val), ..
            }) => {
                assert_eq!(val.as_value()["title"], "Example Page");
            }
            other => panic!("observe failed: {other:?}"),
        }

        // 3. click
        match client
            .send(
                &thread_key,
                ScreenTabRequest::Click {
                    checked: None,
                    timeout_ms: None,
                    tab_ref: opened_tab.clone(),
                    target: ScreenTabTarget::Selector {
                        selector: ScreenRelaySelector::new("button.go").unwrap(),
                    },
                    button: None,
                    count: None,
                    modifiers: None,
                },
                soon(),
            )
            .await
        {
            TabSend::Answered(ScreenTabOutcome::Ok {
                value: Some(val),
                receipt: Some(_),
                ..
            }) => {
                assert_eq!(val.as_value()["clicked"], true);
            }
            other => panic!("click failed: {other:?}"),
        }

        // 4. close
        match client
            .send(
                &thread_key,
                ScreenTabRequest::Close {
                    tab_ref: opened_tab,
                },
                soon(),
            )
            .await
        {
            TabSend::Answered(ScreenTabOutcome::Ok {
                receipt: Some(_), ..
            }) => {}
            other => panic!("close failed: {other:?}"),
        }

        // 5. probe & shutdown
        assert_eq!(client.probe(soon()).await, BrowserHelperReadiness::Ready);
        client.shutdown().await;
    }

    #[tokio::test]
    async fn browser_not_installed_truthful_refusal_without_crashing_host() {
        let dir = TempDir::new().unwrap();
        let script = write_mock_script(
            &dir,
            "no_browser.js",
            r#"
const readline = require("readline");
const EPOCH = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
function send(msg) { process.stdout.write(JSON.stringify(msg) + "\n"); }
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on("line", (line) => {
  if (!line.trim()) return;
  const req = JSON.parse(line);
  if (req.method === "initialize") {
    send({ id: req.id, result: { protocol: 1, epoch: EPOCH, browserAvailable: false } });
  } else if (req.method === "probe") {
    send({ id: req.id, result: { browserAvailable: false } });
  } else if (req.method === "tab_request") {
    send({
      id: req.id,
      result: {
        outcome: { kind: "refused", reason: "unavailable" },
      },
    });
  } else if (req.method === "shutdown") {
    send({ id: req.id, result: { ok: true } });
    process.exit(0);
  }
});
"#,
        );
        let fake_browser = write_fake_browser_file(&dir);
        // Even if the file probe initially saw a file, initialize/probe is authoritative.
        let client = BrowserHelperClient::new(make_config(script, Some(fake_browser)));
        assert_eq!(
            client.probe(soon()).await,
            BrowserHelperReadiness::BrowserNotInstalled
        );
        assert_eq!(
            client.readiness(),
            BrowserHelperReadiness::BrowserNotInstalled
        );

        let thread_key = ScreenRelayThreadKey::new("env:t1").unwrap();
        let outcome = client
            .send(&thread_key, open_req("https://example.com"), soon())
            .await;
        assert!(matches!(
            outcome,
            TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::Unavailable,
                receipt: None,
            })
        ));
        client.shutdown().await;
    }

    #[tokio::test]
    async fn crash_recovery_returns_no_answer_then_respawns_fresh_generation() {
        let dir = TempDir::new().unwrap();
        let counter_path = dir.path().join("gen_count.txt");
        let script = write_mock_script(
            &dir,
            "crash_once.js",
            r#"
const fs = require("fs");
const readline = require("readline");
const counterFile = process.argv[2];
let run = 0;
if (fs.existsSync(counterFile)) {
  run = parseInt(fs.readFileSync(counterFile, "utf8"), 10) || 0;
}
run += 1;
fs.writeFileSync(counterFile, String(run));

const EPOCH = run === 1
  ? "11111111111111111111111111111111"
  : "22222222222222222222222222222222";

function send(msg) { process.stdout.write(JSON.stringify(msg) + "\n"); }
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on("line", (line) => {
  if (!line.trim()) return;
  const req = JSON.parse(line);
  if (req.method === "initialize") {
    send({ id: req.id, result: { protocol: 1, epoch: EPOCH, browserAvailable: true } });
  } else if (req.method === "tab_request") {
    if (run === 1) {
      // Crash after receiving the written request.
      process.exit(1);
    }
    send({
      id: req.id,
      result: {
        outcome: {
          kind: "ok",
          tabRef: { threadId: req.params.threadKey, tabId: "recovered-tab", generation: 1 },
          value: { run, requestId: req.params.requestId },
          truncated: false,
          receipt: { kind: "dispatched", requestId: req.params.requestId },
        },
      },
    });
  } else if (req.method === "shutdown") {
    send({ id: req.id, result: { ok: true } });
    process.exit(0);
  }
});
"#,
        );
        let fake_browser = write_fake_browser_file(&dir);
        let mut cfg = make_config(script, Some(fake_browser));
        cfg.args.push(counter_path.clone().into_os_string());
        let client = BrowserHelperClient::new(cfg);
        let thread_key = ScreenRelayThreadKey::new("env:crash-test").unwrap();

        // Request 1 crashes helper after frame is written -> NoAnswer.
        let first = client
            .send(&thread_key, open_req("https://first.test"), soon())
            .await;
        assert!(
            matches!(first, TabSend::NoAnswer),
            "expected NoAnswer on crash, got {first:?}"
        );

        // Request 2 transparently respawns generation 2 and succeeds.
        let second = client
            .send(&thread_key, open_req("https://second.test"), soon())
            .await;
        match second {
            TabSend::Answered(ScreenTabOutcome::Ok {
                tab_ref: Some(tab),
                value: Some(val),
                ..
            }) => {
                assert_eq!(tab.tab_id.as_str(), "recovered-tab");
                assert_eq!(val.as_value()["run"], 2);
                let req_id = val.as_value()["requestId"].as_str().unwrap();
                assert!(req_id.starts_with("22222222222222222222222222222222.host"));
                assert!(req_id.ends_with("-2:1"), "expected gen 2 seq 1: {req_id}");
            }
            other => panic!("expected respawned Ok, got {other:?}"),
        }
        client.shutdown().await;
    }

    #[tokio::test]
    async fn deadline_expiry_distinguishes_not_sent_and_no_answer() {
        let dir = TempDir::new().unwrap();
        let received_marker = dir.path().join("slow-received");
        let script = write_mock_script(
            &dir,
            "slow.js",
            r#"
const fs = require("fs");
const readline = require("readline");
const receivedMarker = process.argv[2] || "";
const EPOCH = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
function send(msg) { process.stdout.write(JSON.stringify(msg) + "\n"); }
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on("line", (line) => {
  if (!line.trim()) return;
  const req = JSON.parse(line);
  if (req.method === "initialize") {
    send({ id: req.id, result: { protocol: 1, epoch: EPOCH, browserAvailable: true } });
  } else if (req.method === "tab_request") {
    if (req.params.request.url === "https://slow.test") {
      if (receivedMarker) {
        fs.writeFileSync(receivedMarker, "received");
      }
      setTimeout(() => {
        send({
          id: req.id,
          result: {
            outcome: { kind: "ok", truncated: false },
          },
        });
      }, 5000);
    } else {
      send({
        id: req.id,
        result: {
          outcome: {
            kind: "ok",
            value: { fast: true },
            truncated: false,
            receipt: { kind: "dispatched", requestId: req.params.requestId },
          },
        },
      });
    }
  } else if (req.method === "shutdown") {
    send({ id: req.id, result: { ok: true } });
    process.exit(0);
  }
});
"#,
        );
        let fake_browser = write_fake_browser_file(&dir);
        let mut cfg = make_config(script, Some(fake_browser));
        cfg.args.push(received_marker.clone().into_os_string());
        let client = BrowserHelperClient::new(cfg);
        let thread_key = ScreenRelayThreadKey::new("env:deadline").unwrap();

        // Already-expired deadline before spawning -> NotSent immediately.
        let expired = Instant::now() - Duration::from_millis(5);
        assert!(matches!(
            client
                .send(&thread_key, open_req("https://never.test"), expired)
                .await,
            TabSend::NotSent
        ));

        // AGENTS.md fake-child rule: prove the child is spawned, initialized, and responding
        // with a generous deadline BEFORE arming the short deadline under test.
        let warmup = client
            .send(
                &thread_key,
                open_req("https://warmup.test"),
                Instant::now() + Duration::from_secs(10),
            )
            .await;
        assert!(
            matches!(warmup, TabSend::Answered(ScreenTabOutcome::Ok { .. })),
            "warmup call must prove helper is running: {warmup:?}"
        );

        // Now arm a generous 400ms deadline against the slow operation -> frame is written and
        // received by the warm child, then times out before the 5s reply -> NoAnswer.
        let slow = client
            .send(
                &thread_key,
                open_req("https://slow.test"),
                Instant::now() + Duration::from_millis(400),
            )
            .await;
        let marker_wait_until = Instant::now() + Duration::from_secs(2);
        while !received_marker.exists() && Instant::now() < marker_wait_until {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            received_marker.exists(),
            "slow helper must have received the written frame"
        );
        assert!(
            matches!(slow, TabSend::NoAnswer),
            "written slow call past deadline must return NoAnswer, got {slow:?}"
        );

        // Already-expired deadline while child is warm -> NotSent.
        let expired_warm = Instant::now() - Duration::from_millis(1);
        assert!(matches!(
            client
                .send(&thread_key, open_req("https://never2.test"), expired_warm)
                .await,
            TabSend::NotSent
        ));

        // Subsequent fast call still succeeds on the same healthy generation (late reply ignored).
        let after = client
            .send(&thread_key, open_req("https://after.test"), soon())
            .await;
        assert!(matches!(
            after,
            TabSend::Answered(ScreenTabOutcome::Ok { .. })
        ));

        client.shutdown().await;
    }

    #[tokio::test]
    async fn receipt_request_id_mismatch_becomes_unknown_not_in_ledger() {
        let dir = TempDir::new().unwrap();
        let script = write_mock_script(
            &dir,
            "bad_receipt.js",
            r#"
const readline = require("readline");
const EPOCH = "cccccccccccccccccccccccccccccccc";
function send(msg) { process.stdout.write(JSON.stringify(msg) + "\n"); }
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on("line", (line) => {
  if (!line.trim()) return;
  const req = JSON.parse(line);
  if (req.method === "initialize") {
    send({ id: req.id, result: { protocol: 1, epoch: EPOCH, browserAvailable: true } });
  } else if (req.method === "tab_request") {
    send({
      id: req.id,
      result: {
        outcome: {
          kind: "ok",
          truncated: false,
          receipt: {
            kind: "dispatched",
            requestId: "cccccccccccccccccccccccccccccccc.host0000000000000000-99:999"
          }
        }
      }
    });
  } else if (req.method === "shutdown") {
    send({ id: req.id, result: { ok: true } });
    process.exit(0);
  }
});
"#,
        );
        let fake_browser = write_fake_browser_file(&dir);
        let client = BrowserHelperClient::new(make_config(script, Some(fake_browser)));
        let thread_key = ScreenRelayThreadKey::new("env:receipt").unwrap();

        let outcome = client
            .send(&thread_key, open_req("https://example.com"), soon())
            .await;
        assert!(matches!(
            outcome,
            TabSend::Answered(ScreenTabOutcome::Unknown {
                reason: ScreenTabUnknownReason::NotInLedger,
            })
        ));
        client.shutdown().await;
    }

    #[tokio::test]
    async fn child_environment_is_allowlisted_and_never_leaks_host_token() {
        let dir = TempDir::new().unwrap();
        let script = write_mock_script(
            &dir,
            "check_env.js",
            r#"
const readline = require("readline");
const EPOCH = "dddddddddddddddddddddddddddddddd";
function send(msg) { process.stdout.write(JSON.stringify(msg) + "\n"); }
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on("line", (line) => {
  if (!line.trim()) return;
  const req = JSON.parse(line);
  if (req.method === "initialize") {
    send({ id: req.id, result: { protocol: 1, epoch: EPOCH, browserAvailable: true } });
  } else if (req.method === "tab_request") {
    send({
      id: req.id,
      result: {
        outcome: {
          kind: "ok",
          value: {
            hasHostToken: Object.prototype.hasOwnProperty.call(process.env, "GOAT2_HOST_TOKEN"),
            hasCargoManifestDir: Object.prototype.hasOwnProperty.call(process.env, "CARGO_MANIFEST_DIR"),
            hasExecutable: Object.prototype.hasOwnProperty.call(process.env, "GOAT2_BROWSER_HELPER_EXECUTABLE"),
            runAsNode: process.env.ELECTRON_RUN_AS_NODE || null,
          },
          truncated: false,
          receipt: { kind: "dispatched", requestId: req.params.requestId },
        },
      },
    });
  } else if (req.method === "shutdown") {
    send({ id: req.id, result: { ok: true } });
    process.exit(0);
  }
});
"#,
        );
        let fake_browser = write_fake_browser_file(&dir);
        let cfg = make_config(script, Some(fake_browser.clone()));
        let client = BrowserHelperClient::new(cfg);

        // 1. Builder-level check with a simulated parent env containing GOAT2_HOST_TOKEN.
        let mut fake_parent_env: HashMap<&str, OsString> = HashMap::new();
        fake_parent_env.insert("PATH", OsString::from("/usr/bin"));
        fake_parent_env.insert("HOME", OsString::from("/tmp/home"));
        fake_parent_env.insert("GOAT2_HOST_TOKEN", OsString::from("canary-host-secret"));
        fake_parent_env.insert("AWS_SECRET_ACCESS_KEY", OsString::from("canary-aws-secret"));
        let cmd = client
            .inner
            .build_std_command_with_env(|k| fake_parent_env.get(k).cloned());
        let env_keys: Vec<String> = cmd
            .get_envs()
            .filter_map(|(k, v)| v.map(|_| k.to_string_lossy().into_owned()))
            .collect();
        assert!(env_keys.iter().any(|k| k == "PATH"));
        assert!(env_keys.iter().any(|k| k == "HOME"));
        assert!(env_keys.iter().any(|k| k == ENV_BROWSER_HELPER_EXECUTABLE));
        assert!(!env_keys.iter().any(|k| k == "GOAT2_HOST_TOKEN"));
        assert!(!env_keys.iter().any(|k| k == "AWS_SECRET_ACCESS_KEY"));
        assert!(!env_keys.iter().any(|k| k == "ELECTRON_RUN_AS_NODE"));

        // 2. Live child process check: no GOAT2_HOST_TOKEN and no ambient Cargo env vars.
        let thread_key = ScreenRelayThreadKey::new("env:iso").unwrap();
        match client
            .send(&thread_key, open_req("https://env.test"), soon())
            .await
        {
            TabSend::Answered(ScreenTabOutcome::Ok {
                value: Some(val), ..
            }) => {
                assert_eq!(val.as_value()["hasHostToken"], false);
                assert_eq!(val.as_value()["hasCargoManifestDir"], false);
                assert_eq!(val.as_value()["hasExecutable"], true);
                assert_eq!(val.as_value()["runAsNode"], Value::Null);
            }
            other => panic!("unexpected env check outcome: {other:?}"),
        }
        client.shutdown().await;
    }

    // goat2_server_full_archive: a headless install (no variables, no Node on PATH) runs the browser helper on the
    // Node the server archive ships beside goat2-host.
    // PERF-P1-04 review: the heap ceiling now leads the arguments; the entry check must still look at the entry.
    #[test]
    fn helper_files_present_checks_the_entry_after_the_heap_flag() {
        let dir = TempDir::new().unwrap();
        let entry = dir.path().join("main.js");
        fs::write(&entry, "// helper").unwrap();
        let mut cfg = make_config(entry.clone(), None);
        cfg.args = helper_args(entry.clone().into_os_string());
        assert!(cfg.helper_files_present());
        fs::remove_file(&entry).unwrap();
        assert!(!cfg.helper_files_present(), "a missing entry is not ready");
    }

    /// Windows starts the helper as node.exe itself: a PATH with only a node.cmd shim (which std would
    /// run through cmd.exe) has no usable Node, a bare `node` override means node.exe, and an explicit
    /// .cmd override is refused.
    #[cfg(windows)]
    #[test]
    fn windows_node_lookup_takes_node_exe_and_never_a_cmd_shim() {
        let dir = TempDir::new().unwrap();
        let shim = dir.path().join("node.cmd");
        fs::write(&shim, "@echo off").unwrap();
        let path = Some(dir.path().as_os_str());
        assert_eq!(resolve_node_in_path(path), None);
        assert_eq!(resolve_node_program(Some(OsStr::new("node")), path), None);
        assert_eq!(resolve_node_program(Some(shim.as_os_str()), path), None);
        let exe = dir.path().join("node.exe");
        fs::write(&exe, "MZ").unwrap();
        assert_eq!(resolve_node_in_path(path), Some(exe.clone()));
        assert_eq!(
            resolve_node_program(Some(OsStr::new("node")), path),
            Some(exe)
        );
    }

    #[test]
    fn a_headless_install_runs_the_browser_helper_on_the_node_beside_the_host() {
        let dir = TempDir::new().unwrap();
        let exe = dir.path().join("goat2-host");
        fs::write(&exe, "host").unwrap();
        let entry = dir
            .path()
            .join("browser-helper")
            .join("dist")
            .join("main.js");
        fs::create_dir_all(entry.parent().unwrap()).unwrap();
        fs::write(&entry, "// helper").unwrap();
        let no_path = Some(OsString::new());
        assert!(
            BrowserHelperConfig::discover_with(
                None,
                None,
                None,
                None,
                None,
                no_path.clone(),
                Some(&exe)
            )
            .is_none(),
            "no Node beside the host and none on PATH"
        );
        let node = if cfg!(windows) {
            dir.path().join("node").join("node.exe")
        } else {
            dir.path().join("node").join("bin").join("node")
        };
        fs::create_dir_all(node.parent().unwrap()).unwrap();
        fs::write(&node, "node").unwrap();
        let cfg =
            BrowserHelperConfig::discover_with(None, None, None, None, None, no_path, Some(&exe))
                .expect("browser helper on the bundled Node");
        assert_eq!(cfg.program, node);
        // PERF-P1-04: the heap ceiling goes before the entry.
        assert_eq!(
            cfg.args,
            vec![
                OsString::from("--max-old-space-size=512"),
                entry.into_os_string()
            ]
        );
        assert!(!cfg.run_as_node);
    }

    #[test]
    fn config_discovery_respects_disable_explicit_entry_and_priority() {
        let dir = TempDir::new().unwrap();
        let fake_node = dir.path().join("fake-node");
        fs::write(&fake_node, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&fake_node).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&fake_node, perms).unwrap();
        }
        let repo_root = dir.path().join("repo");
        let dist_entry = repo_root
            .join("apps")
            .join("browser-helper")
            .join("dist")
            .join("main.js");
        let src_entry = repo_root
            .join("apps")
            .join("browser-helper")
            .join("src")
            .join("main.ts");
        fs::create_dir_all(dist_entry.parent().unwrap()).unwrap();
        fs::create_dir_all(src_entry.parent().unwrap()).unwrap();
        fs::write(&src_entry, "// src").unwrap();

        let fake_exe = repo_root.join("target").join("debug").join("goat2-host");
        fs::create_dir_all(fake_exe.parent().unwrap()).unwrap();

        // Finds src/main.ts when dist/main.js does not exist yet.
        let cfg = BrowserHelperConfig::discover_with(
            None,
            None,
            Some(fake_node.clone().into_os_string()),
            None,
            None,
            None,
            Some(&fake_exe),
        )
        .expect("should discover src/main.ts");
        assert_eq!(cfg.args, helper_args(src_entry.clone().into_os_string()));

        // Prefers dist/main.js over src/main.ts when both exist.
        fs::write(&dist_entry, "// dist").unwrap();
        let cfg_dist = BrowserHelperConfig::discover_with(
            None,
            None,
            Some(fake_node.clone().into_os_string()),
            Some(OsString::from("1")),
            None,
            None,
            Some(&fake_exe),
        )
        .expect("should prefer dist/main.js");
        assert_eq!(cfg_dist.args, helper_args(dist_entry.into_os_string()));
        assert!(cfg_dist.run_as_node);

        // GOAT2_BROWSER_HELPER=0 disables discovery.
        assert!(
            BrowserHelperConfig::discover_with(
                Some(OsString::from("0")),
                None,
                Some(fake_node.clone().into_os_string()),
                None,
                None,
                None,
                Some(&fake_exe),
            )
            .is_none()
        );

        // Explicit GOAT2_BROWSER_HELPER_ENTRY set to nonexistent path does NOT silently fall back.
        assert!(
            BrowserHelperConfig::discover_with(
                None,
                Some(dir.path().join("does-not-exist.js").into_os_string()),
                Some(fake_node.into_os_string()),
                None,
                None,
                None,
                Some(&fake_exe),
            )
            .is_none()
        );
    }

    #[test]
    fn discover_never_executes_helper_from_untrusted_cwd() {
        let dir = TempDir::new().unwrap();
        let fake_node = dir.path().join("fake-node");
        fs::write(&fake_node, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&fake_node).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&fake_node, perms).unwrap();
        }

        // Untrusted directory containing helper files unrelated to current_exe.
        let untrusted_cwd = dir.path().join("untrusted-cwd");
        let untrusted_src = untrusted_cwd
            .join("apps")
            .join("browser-helper")
            .join("src")
            .join("main.ts");
        let untrusted_dist = untrusted_cwd
            .join("apps")
            .join("browser-helper")
            .join("dist")
            .join("main.js");
        fs::create_dir_all(untrusted_src.parent().unwrap()).unwrap();
        fs::create_dir_all(untrusted_dist.parent().unwrap()).unwrap();
        fs::write(&untrusted_src, "// untrusted src").unwrap();
        fs::write(&untrusted_dist, "// untrusted dist").unwrap();

        // Executable in an unrelated directory must NEVER discover untrusted_cwd's helper.
        let fake_exe = dir.path().join("install").join("bin").join("goat2-host");
        fs::create_dir_all(fake_exe.parent().unwrap()).unwrap();
        assert!(find_candidate_entry(Some(&fake_exe)).is_none());
        assert!(find_candidate_entry(None).is_none());
        assert!(
            BrowserHelperConfig::discover_with(
                None,
                None,
                Some(fake_node.clone().into_os_string()),
                None,
                None,
                None,
                Some(&fake_exe),
            )
            .is_none()
        );

        // Packaged helper relative to current_exe IS discovered.
        let packaged_entry = fake_exe
            .parent()
            .unwrap()
            .join("browser-helper")
            .join("dist")
            .join("main.js");
        fs::create_dir_all(packaged_entry.parent().unwrap()).unwrap();
        fs::write(&packaged_entry, "// packaged dist").unwrap();
        let cfg = BrowserHelperConfig::discover_with(
            None,
            None,
            Some(fake_node.into_os_string()),
            None,
            None,
            None,
            Some(&fake_exe),
        )
        .expect("should discover packaged entry next to current_exe");
        assert_eq!(cfg.args, helper_args(packaged_entry.into_os_string()));
    }

    #[test]
    fn packaged_macos_dev_and_nightly_bundles_discover_helper_and_electron_runtime() {
        for app_name in ["GOAT 2 (Dev)", "GOAT 2 (Nightly)"] {
            let dir = TempDir::new().unwrap();
            let contents = dir.path().join(format!("{app_name}.app")).join("Contents");
            let host_exe = contents.join("Resources").join("bin").join("goat2-host");
            let helper_entry = contents
                .join("Resources")
                .join("browser-helper")
                .join("dist")
                .join("main.js");
            let electron_bin = contents.join("MacOS").join(app_name);
            let info_plist = contents.join("Info.plist");

            fs::create_dir_all(host_exe.parent().unwrap()).unwrap();
            fs::create_dir_all(helper_entry.parent().unwrap()).unwrap();
            fs::create_dir_all(electron_bin.parent().unwrap()).unwrap();
            fs::write(&host_exe, "#!/bin/sh\n").unwrap();
            fs::write(&helper_entry, "// bundled browser helper").unwrap();
            fs::write(&electron_bin, "#!/bin/sh\n").unwrap();
            fs::write(
                &info_plist,
                format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>CFBundleExecutable</key><string>{app_name}</string></dict></plist>\n"
                ),
            )
            .unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mut perms = fs::metadata(&electron_bin).unwrap().permissions();
                perms.set_mode(0o755);
                fs::set_permissions(&electron_bin, perms).unwrap();
            }

            // Even with an empty PATH (no system `node`), packaged discovery resolves
            // Contents/Resources/browser-helper/dist/main.js (NOT Resources/Resources/...)
            // and runs it with the app's own Electron binary (run_as_node = true).
            let cfg = BrowserHelperConfig::discover_with(
                None,
                None,
                None,
                None,
                None,
                Some(OsString::from("")),
                Some(&host_exe),
            )
            .unwrap_or_else(|| panic!("expected packaged discovery for {app_name}"));
            // The heap ceiling, then the entry (the app's Electron as Node reads V8 flags from its arguments).
            assert_eq!(cfg.args.len(), 2);
            assert_eq!(cfg.args[0], OsString::from("--max-old-space-size=512"));
            assert_eq!(
                fs::canonicalize(&cfg.args[1]).unwrap(),
                fs::canonicalize(&helper_entry).unwrap()
            );
            assert_eq!(
                fs::canonicalize(&cfg.program).unwrap(),
                fs::canonicalize(&electron_bin).unwrap()
            );
            assert!(cfg.run_as_node);

            // When GOAT2_BROWSER_HELPER_RUN_AS_NODE=0, packaged Electron is skipped and PATH node is used.
            let fake_path_dir = dir.path().join("path-bin");
            let path_node = fake_path_dir.join(format!("node{}", std::env::consts::EXE_SUFFIX));
            fs::create_dir_all(&fake_path_dir).unwrap();
            fs::write(&path_node, "#!/bin/sh\n").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mut perms = fs::metadata(&path_node).unwrap().permissions();
                perms.set_mode(0o755);
                fs::set_permissions(&path_node, perms).unwrap();
            }
            let cfg_no_run_as_node = BrowserHelperConfig::discover_with(
                None,
                None,
                None,
                Some(OsString::from("0")),
                None,
                Some(fake_path_dir.into_os_string()),
                Some(&host_exe),
            )
            .expect("should fall back to PATH node when run_as_node=0");
            assert_eq!(cfg_no_run_as_node.program, path_node);
            assert!(!cfg_no_run_as_node.run_as_node);
        }
    }

    #[tokio::test]
    async fn shutdown_sets_closed_and_prevents_late_respawn() {
        let dir = TempDir::new().unwrap();
        let count_script = write_mock_script(
            &dir,
            "count_spawn.js",
            r#"
const fs = require("fs");
const readline = require("readline");
const countFile = process.argv[2];
let count = 0;
if (fs.existsSync(countFile)) {
  count = parseInt(fs.readFileSync(countFile, "utf8"), 10) || 0;
}
count += 1;
fs.writeFileSync(countFile, String(count));
const EPOCH = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
function send(msg) { process.stdout.write(JSON.stringify(msg) + "\n"); }
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on("line", (line) => {
  if (!line.trim()) return;
  const req = JSON.parse(line);
  if (req.method === "initialize") {
    send({ id: req.id, result: { protocol: 1, epoch: EPOCH, browserAvailable: true } });
  } else if (req.method === "probe") {
    send({ id: req.id, result: { browserAvailable: true } });
  } else if (req.method === "tab_request") {
    send({
      id: req.id,
      result: {
        outcome: {
          kind: "ok",
          tabRef: { threadId: req.params.threadKey, tabId: "tab-1", generation: 1 },
          truncated: false,
          receipt: { kind: "dispatched", requestId: req.params.requestId },
        },
      },
    });
  } else if (req.method === "shutdown") {
    send({ id: req.id, result: { ok: true } });
    rl.close();
    process.exit(0);
  }
});
"#,
        );
        let fake_browser = write_fake_browser_file(&dir);
        let thread_key = ScreenRelayThreadKey::new("env:closed").unwrap();

        // 1. Shutdown before any spawn permanently blocks spawning.
        let never_spawned_count = dir.path().join("count_before.txt");
        let mut cfg1 = make_config(count_script.clone(), Some(fake_browser.clone()));
        cfg1.args.push(never_spawned_count.clone().into_os_string());
        let client1 = BrowserHelperClient::new(cfg1);
        assert_eq!(client1.readiness(), BrowserHelperReadiness::Ready);
        client1.shutdown().await;
        assert!(client1.is_closed());
        assert_eq!(
            client1.readiness(),
            BrowserHelperReadiness::HelperUnavailable
        );
        assert_eq!(
            client1.probe(soon()).await,
            BrowserHelperReadiness::HelperUnavailable
        );
        assert!(matches!(
            client1
                .send(&thread_key, open_req("https://closed1.test"), soon())
                .await,
            TabSend::Unavailable
        ));
        assert!(
            !never_spawned_count.exists(),
            "shutdown client must never spawn a child process"
        );

        // 2. Shutdown after active use stops the child and prevents any late respawn.
        let active_count = dir.path().join("count_after.txt");
        let mut cfg2 = make_config(count_script, Some(fake_browser));
        cfg2.args.push(active_count.clone().into_os_string());
        let client2 = BrowserHelperClient::new(cfg2);
        let first = client2
            .send(&thread_key, open_req("https://alive.test"), soon())
            .await;
        assert!(matches!(
            first,
            TabSend::Answered(ScreenTabOutcome::Ok { .. })
        ));
        assert_eq!(fs::read_to_string(&active_count).unwrap().trim(), "1");

        client2.shutdown().await;
        assert!(client2.is_closed());
        assert_eq!(
            client2.readiness(),
            BrowserHelperReadiness::HelperUnavailable
        );
        assert_eq!(
            client2.probe(soon()).await,
            BrowserHelperReadiness::HelperUnavailable
        );
        assert!(matches!(
            client2
                .send(&thread_key, open_req("https://closed2.test"), soon())
                .await,
            TabSend::Unavailable
        ));
        assert_eq!(
            fs::read_to_string(&active_count).unwrap().trim(),
            "1",
            "closed client must never respawn a second generation"
        );
    }

    #[tokio::test]
    async fn init_failure_sets_backoff_and_truthful_readiness() {
        let dir = TempDir::new().unwrap();
        let count_file = dir.path().join("init_spawn_count.txt");
        let fail_flag = dir.path().join("fail_init.flag");
        fs::write(&fail_flag, "fail").unwrap();

        let script = write_mock_script(
            &dir,
            "flaky_init.js",
            r#"
const fs = require("fs");
const readline = require("readline");
const countFile = process.argv[2];
const failFlag = process.argv[3];
let count = 0;
if (fs.existsSync(countFile)) {
  count = parseInt(fs.readFileSync(countFile, "utf8"), 10) || 0;
}
count += 1;
fs.writeFileSync(countFile, String(count));
if (fs.existsSync(failFlag)) {
  process.exit(1);
}
const EPOCH = "ffffffffffffffffffffffffffffffff";
function send(msg) { process.stdout.write(JSON.stringify(msg) + "\n"); }
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on("line", (line) => {
  if (!line.trim()) return;
  const req = JSON.parse(line);
  if (req.method === "initialize") {
    send({ id: req.id, result: { protocol: 1, epoch: EPOCH, browserAvailable: true } });
  } else if (req.method === "tab_request") {
    send({
      id: req.id,
      result: {
        outcome: {
          kind: "ok",
          tabRef: { threadId: req.params.threadKey, tabId: "recovered-init", generation: 1 },
          truncated: false,
          receipt: { kind: "dispatched", requestId: req.params.requestId },
        },
      },
    });
  } else if (req.method === "shutdown") {
    send({ id: req.id, result: { ok: true } });
    rl.close();
    process.exit(0);
  }
});
"#,
        );
        let fake_browser = write_fake_browser_file(&dir);
        let mut cfg = make_config(script, Some(fake_browser));
        cfg.args.push(count_file.clone().into_os_string());
        cfg.args.push(fail_flag.clone().into_os_string());
        let client = BrowserHelperClient::new(cfg);
        // Use a long backoff while asserting suppression so CPU load cannot race expiry.
        client.set_init_failure_backoff(Duration::from_secs(30));
        let thread_key = ScreenRelayThreadKey::new("env:init-backoff").unwrap();

        // First attempt fails during startup -> Unavailable + truthful HelperUnavailable readiness.
        let failed = client
            .send(&thread_key, open_req("https://fail1.test"), soon())
            .await;
        assert!(matches!(failed, TabSend::Unavailable));
        assert_eq!(fs::read_to_string(&count_file).unwrap().trim(), "1");
        assert_eq!(
            client.readiness(),
            BrowserHelperReadiness::HelperUnavailable
        );

        // Immediate retry during backoff returns Unavailable without respawning Node.
        let suppressed = client
            .send(&thread_key, open_req("https://fail2.test"), soon())
            .await;
        assert!(matches!(suppressed, TabSend::Unavailable));
        assert_eq!(
            fs::read_to_string(&count_file).unwrap().trim(),
            "1",
            "backoff must prevent tight-loop respawning"
        );

        // Fix the helper script and shorten the active backoff deadline so expiry is fast.
        fs::remove_file(&fail_flag).unwrap();
        client.set_init_backoff_deadline_for_test(Instant::now() + Duration::from_millis(30));
        let wait_limit = Instant::now() + Duration::from_secs(2);
        while client.inner.is_init_backed_off() && Instant::now() < wait_limit {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(!client.inner.is_init_backed_off());

        // After backoff expires, the next call retries, succeeds, and restores Ready readiness.
        let recovered = client
            .send(&thread_key, open_req("https://recovered.test"), soon())
            .await;
        match recovered {
            TabSend::Answered(ScreenTabOutcome::Ok {
                tab_ref: Some(tab), ..
            }) => {
                assert_eq!(tab.tab_id.as_str(), "recovered-init");
            }
            other => panic!("expected Ok after backoff expiry, got {other:?}"),
        }
        assert_eq!(fs::read_to_string(&count_file).unwrap().trim(), "2");
        assert_eq!(client.readiness(), BrowserHelperReadiness::Ready);

        client.shutdown().await;
    }

    #[tokio::test]
    async fn fallback_tab_owner_affinity_prevents_cross_backend_routing() {
        let dir = TempDir::new().unwrap();
        let script = write_mock_script(&dir, "mock.js", FULL_MOCK_SCRIPT);
        let marker = dir.path().join("helper-spawned");
        let fake_browser = write_fake_browser_file(&dir);
        let mut cfg = make_config(script, Some(fake_browser));
        cfg.args.push(marker.clone().into_os_string());
        let helper = Arc::new(BrowserHelperClient::new(cfg));
        let relay = make_relay(true);
        let desktop1 = FakeDesktop::attach(&relay, |req| match req {
            ScreenTabRequest::Open { .. } => Some(ScreenTabOutcome::Ok {
                tab_ref: Some(tab_ref("env:t1", "desktop-tab-1", 1)),
                value: None,
                truncated: false,
                receipt: None,
            }),
            _ => Some(ScreenTabOutcome::Ok {
                tab_ref: None,
                value: None,
                truncated: false,
                receipt: None,
            }),
        });
        let port = FallbackTabPort::new(relay.clone(), Some(helper));

        // 1. Open tab on attached desktop -> recorded as desktop-owned, helper never spawned.
        let desktop_tab = match port
            .send(
                &ThreadId::new("t1"),
                open_req("https://desktop.test"),
                soon(),
            )
            .await
        {
            TabSend::Answered(ScreenTabOutcome::Ok {
                tab_ref: Some(tab), ..
            }) => {
                assert_eq!(tab.tab_id.as_str(), "desktop-tab-1");
                tab
            }
            other => panic!("expected desktop Open Ok, got {other:?}"),
        };
        assert_eq!(desktop1.requests().len(), 1);
        assert!(!marker.exists());

        // 2. Detach desktop -> operation on desktop tabRef returns Refused(Disconnected) and
        // NEVER spawns or routes to the headless helper.
        relay.detach(desktop1.seq);
        assert!(!port.desktop_ready());
        let detached_obs = port
            .send(
                &ThreadId::new("t1"),
                ScreenTabRequest::Observe {
                    interactive_only: None,
                    full_page: None,
                    scope: None,
                    tab_ref: desktop_tab,
                    limits: None,
                },
                soon(),
            )
            .await;
        assert!(matches!(
            detached_obs,
            TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::Disconnected,
                receipt: None,
            })
        ));
        assert!(
            !marker.exists(),
            "desktop-owned tabRef must never route to helper when desktop detaches"
        );

        // 3. Open two tabs on helper while desktop is detached -> recorded as helper-owned.
        let helper_tab = match port
            .send(
                &ThreadId::new("t1"),
                open_req("https://helper.test"),
                soon(),
            )
            .await
        {
            TabSend::Answered(ScreenTabOutcome::Ok {
                tab_ref: Some(tab), ..
            }) => {
                assert_eq!(tab.tab_id.as_str(), "tab-1");
                tab
            }
            other => panic!("expected helper Open Ok, got {other:?}"),
        };
        let helper_tab_2 = match port
            .send(
                &ThreadId::new("t1"),
                open_req("https://helper2.test"),
                soon(),
            )
            .await
        {
            TabSend::Answered(ScreenTabOutcome::Ok {
                tab_ref: Some(tab), ..
            }) => {
                assert_eq!(tab.tab_id.as_str(), "tab-2");
                tab
            }
            other => panic!("expected second helper Open Ok, got {other:?}"),
        };
        assert!(marker.exists());

        // 4. Reattach desktop -> operation on helper tabRef STILL routes to helper (never hits
        // desktop!), while a new tabless Open goes to desktop.
        let desktop2 = FakeDesktop::attach(&relay, |req| match req {
            ScreenTabRequest::Open { .. } => Some(ScreenTabOutcome::Ok {
                tab_ref: Some(tab_ref("env:t1", "desktop-tab-2", 1)),
                value: None,
                truncated: false,
                receipt: None,
            }),
            _ => Some(ScreenTabOutcome::Ok {
                tab_ref: None,
                value: None,
                truncated: false,
                receipt: None,
            }),
        });
        assert!(port.desktop_ready());

        let helper_obs = port
            .send(
                &ThreadId::new("t1"),
                ScreenTabRequest::Observe {
                    interactive_only: None,
                    full_page: None,
                    scope: None,
                    tab_ref: helper_tab.clone(),
                    limits: None,
                },
                soon(),
            )
            .await;
        match helper_obs {
            TabSend::Answered(ScreenTabOutcome::Ok {
                value: Some(val), ..
            }) => {
                assert_eq!(val.as_value()["title"], "Example Page");
            }
            other => panic!("expected helper Observe Ok, got {other:?}"),
        }
        assert!(
            desktop2.requests().is_empty(),
            "helper-owned tabRef must never route to reattached desktop"
        );

        let new_desktop_tab = port
            .send(
                &ThreadId::new("t1"),
                open_req("https://desktop2.test"),
                soon(),
            )
            .await;
        match new_desktop_tab {
            TabSend::Answered(ScreenTabOutcome::Ok {
                tab_ref: Some(tab), ..
            }) => {
                assert_eq!(tab.tab_id.as_str(), "desktop-tab-2");
            }
            other => panic!("expected new Open to route to desktop, got {other:?}"),
        }
        assert_eq!(desktop2.requests().len(), 1);

        // 5. Closing helper tab routes to helper and forgets ownership; helper shutdown refuses
        // any remaining helper-owned tabRef with Disconnected rather than routing to desktop.
        let helper_close = port
            .send(
                &ThreadId::new("t1"),
                ScreenTabRequest::Close {
                    tab_ref: helper_tab,
                },
                soon(),
            )
            .await;
        assert!(matches!(
            helper_close,
            TabSend::Answered(ScreenTabOutcome::Ok { .. })
        ));
        assert_eq!(desktop2.requests().len(), 1);

        port.shutdown().await;
        let closed_helper_obs = port
            .send(
                &ThreadId::new("t1"),
                ScreenTabRequest::Observe {
                    interactive_only: None,
                    full_page: None,
                    scope: None,
                    tab_ref: helper_tab_2,
                    limits: None,
                },
                soon(),
            )
            .await;
        assert!(matches!(
            closed_helper_obs,
            TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::Disconnected,
                receipt: None,
            })
        ));
        assert_eq!(
            desktop2.requests().len(),
            1,
            "closed helper-owned tabRef must never fall through to desktop"
        );
    }

    #[tokio::test]
    async fn binary_probe_cache_refreshes_after_ttl_when_browser_installed() {
        let dir = TempDir::new().unwrap();
        let script = write_mock_script(&dir, "probe_ttl.js", FULL_MOCK_SCRIPT);
        let browser_path = dir.path().join("late-chromium");
        let client = BrowserHelperClient::new(make_config(script, Some(browser_path.clone())));

        // Initially missing -> BrowserNotInstalled, cached for default 5s TTL.
        assert_eq!(
            client.readiness(),
            BrowserHelperReadiness::BrowserNotInstalled
        );
        // Creating the binary on disk is not observed until the TTL expires (proves cache hit).
        fs::write(&browser_path, "installed-chromium").unwrap();
        assert_eq!(
            client.readiness(),
            BrowserHelperReadiness::BrowserNotInstalled
        );

        // Shorten TTL so the cached disk probe expires and picks up the newly installed browser.
        client.set_binary_probe_ttl(Duration::from_millis(15));
        let deadline = Instant::now() + Duration::from_secs(2);
        while client.readiness() != BrowserHelperReadiness::Ready && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(client.readiness(), BrowserHelperReadiness::Ready);

        // Even an authoritative BrowserNotInstalled re-checks after the TTL expires.
        client.set_binary_probe_ttl(Duration::from_secs(30));
        client.inner.record_verified_browser(false);
        assert_eq!(
            client.readiness(),
            BrowserHelperReadiness::BrowserNotInstalled
        );
        client.set_binary_probe_ttl(Duration::from_millis(15));
        let deadline2 = Instant::now() + Duration::from_secs(2);
        while client.readiness() != BrowserHelperReadiness::Ready && Instant::now() < deadline2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(client.readiness(), BrowserHelperReadiness::Ready);
    }

    #[test]
    fn playwright_cache_probe_detects_installed_chromium() {
        let dir = TempDir::new().unwrap();
        assert!(!has_playwright_chromium_in_dir(dir.path()));
        #[cfg(target_os = "macos")]
        let bin = dir
            .path()
            .join("chromium-1234")
            .join("chrome-mac/Chromium.app/Contents/MacOS/Chromium");
        #[cfg(all(unix, not(target_os = "macos")))]
        let bin = dir.path().join("chromium-1234").join("chrome-linux/chrome");
        #[cfg(windows)]
        let bin = dir
            .path()
            .join("chromium-1234")
            .join("chrome-win\\chrome.exe");
        fs::create_dir_all(bin.parent().unwrap()).unwrap();
        fs::write(&bin, "binary").unwrap();
        assert!(has_playwright_chromium_in_dir(dir.path()));
    }

    #[test]
    fn debug_output_never_leaks_credentials_or_sensitive_values() {
        let relay = make_relay(false);
        let cred = relay.credential_for_host_json().to_owned();
        let dir = TempDir::new().unwrap();
        let script = write_mock_script(&dir, "dbg.js", FULL_MOCK_SCRIPT);
        let client = Arc::new(BrowserHelperClient::new(make_config(script, None)));
        let port = FallbackTabPort::new(relay, Some(client.clone()));
        assert!(!format!("{client:?}").contains(&cred));
        assert!(!format!("{port:?}").contains(&cred));
    }

    #[tokio::test]
    async fn real_browser_helper_stdio_protocol_round_trip() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let repo_root = manifest_dir
            .parent()
            .and_then(|p| p.parent())
            .expect("workspace root");
        let dist_entry = repo_root.join("apps/browser-helper/dist/main.js");
        let src_entry = repo_root.join("apps/browser-helper/src/main.ts");
        let entry = if dist_entry.is_file() {
            dist_entry
        } else {
            src_entry
        };
        if !entry.is_file() {
            return;
        }
        let Some(node) = resolve_node_program(None, std::env::var_os("PATH").as_deref()) else {
            return;
        };
        let cfg = BrowserHelperConfig {
            program: node,
            args: vec![entry.into_os_string()],
            run_as_node: false,
            executable_path: None,
            chrome_headless_shell_dir: None,
            max_tabs_per_thread: Some(4),
            max_tabs_total: Some(8),
            idle_timeout_ms: Some(60_000),
            init_timeout: Duration::from_secs(15),
        };
        let client = BrowserHelperClient::new(cfg.clone());
        let readiness = client.probe(Instant::now() + Duration::from_secs(15)).await;
        if readiness != BrowserHelperReadiness::Ready {
            client.shutdown().await;
            return;
        }

        // Start a minimal local HTTP server so Chromium loads a deterministic local page.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_task = tokio::spawn(async move {
            let body = "<!doctype html><html><head><title>Rust Helper E2E</title></head><body><h1>Hello Headless</h1><button id=\"go\" onclick=\"document.querySelector('h1').textContent='Clicked!'\">Press Me</button></body></html>";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            for _ in 0..8 {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let resp = response.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    let _ = stream.read(&mut buf).await;
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });

        let thread_key = ScreenRelayThreadKey::new("goat2-local:rust-e2e").unwrap();
        let url = ScreenRelayUrl::new(format!("http://127.0.0.1:{}/", addr.port())).unwrap();
        let opened = client
            .send(
                &thread_key,
                ScreenTabRequest::Open { url },
                Instant::now() + Duration::from_secs(20),
            )
            .await;
        let TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: Some(tab_ref),
            ..
        }) = opened
        else {
            client.shutdown().await;
            server_task.abort();
            panic!("expected real open ok, got {opened:?}");
        };
        assert_eq!(tab_ref.thread_id.as_str(), thread_key.as_str());

        let observed = client
            .send(
                &thread_key,
                ScreenTabRequest::Observe {
                    interactive_only: None,
                    full_page: None,
                    scope: None,
                    tab_ref: tab_ref.clone(),
                    limits: None,
                },
                Instant::now() + Duration::from_secs(10),
            )
            .await;
        let TabSend::Answered(ScreenTabOutcome::Ok {
            value: Some(obs_val),
            ..
        }) = observed
        else {
            client.shutdown().await;
            server_task.abort();
            panic!("expected real observe ok, got {observed:?}");
        };
        assert_eq!(obs_val.as_value()["title"], "Rust Helper E2E");

        let clicked = client
            .send(
                &thread_key,
                ScreenTabRequest::Click {
                    checked: None,
                    timeout_ms: None,
                    tab_ref: tab_ref.clone(),
                    target: ScreenTabTarget::Selector {
                        selector: ScreenRelaySelector::new("#go").unwrap(),
                    },
                    button: None,
                    count: None,
                    modifiers: None,
                },
                Instant::now() + Duration::from_secs(10),
            )
            .await;
        assert!(
            matches!(clicked, TabSend::Answered(ScreenTabOutcome::Ok { .. })),
            "expected real click ok, got {clicked:?}"
        );

        let read_page = client
            .send(
                &thread_key,
                ScreenTabRequest::ReadPage {
                    format: None,
                    offset: None,
                    revision: None,
                    max_bytes: None,
                    settle_ms: None,
                    timeout_ms: None,
                    scope: None,
                    tab_ref: tab_ref.clone(),
                    max_chars: Some(2000),
                },
                Instant::now() + Duration::from_secs(10),
            )
            .await;
        let TabSend::Answered(ScreenTabOutcome::Ok {
            value: Some(page_val),
            ..
        }) = read_page
        else {
            client.shutdown().await;
            server_task.abort();
            panic!("expected real read_page ok, got {read_page:?}");
        };
        assert!(
            page_val.as_value()["text"]
                .as_str()
                .is_some_and(|t| t.contains("Clicked!")),
            "expected Clicked! in read_page: {:?}",
            page_val.as_value()
        );

        let closed = client
            .send(
                &thread_key,
                ScreenTabRequest::Close { tab_ref },
                Instant::now() + Duration::from_secs(10),
            )
            .await;
        assert!(matches!(
            closed,
            TabSend::Answered(ScreenTabOutcome::Ok { .. })
        ));

        client.shutdown().await;
        server_task.abort();
    }

    #[test]
    fn allowed_env_vars_include_required_windows_keys() {
        for key in [
            "SYSTEMROOT",
            "WINDIR",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "PROGRAMFILES",
            "PROGRAMFILES(X86)",
            "COMSPEC",
            "PATHEXT",
        ] {
            assert!(
                ALLOWED_ENV_VARS.contains(&key),
                "missing Windows env key {key} in ALLOWED_ENV_VARS"
            );
        }
    }

    #[test]
    fn verified_chrome_headless_shell_cache_is_detected_and_wired_to_child() {
        let Some(platform) = goat2_host_kit::chromium::current_shell_platform() else {
            return;
        };
        let (platform_key, binary_name) = (platform.key, platform.binary);
        let dir = TempDir::new().expect("tempdir");
        let cache_root = dir.path().join("tools").join("chrome-headless-shell");
        let version_dir = cache_root.join(platform_key).join("157.0.8103.78");
        fs::create_dir_all(&version_dir).expect("create cache version dir");

        // Empty cache is not ready.
        assert!(!has_verified_chrome_headless_shell_in_dir(&cache_root));

        // Symlinked binary must be rejected.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let outside = dir.path().join("outside-chrome");
            fs::write(&outside, "#!/bin/sh\nexit 0\n").expect("write outside");
            fs::set_permissions(&outside, fs::Permissions::from_mode(0o755)).expect("chmod");
            std::os::unix::fs::symlink(&outside, version_dir.join(binary_name)).expect("symlink");
            assert!(
                !has_verified_chrome_headless_shell_in_dir(&cache_root),
                "symlinked chrome-headless-shell must be rejected"
            );
            fs::remove_file(version_dir.join(binary_name)).expect("remove symlink");
        }

        // Regular executable binary is detected.
        let bin = version_dir.join(binary_name);
        fs::write(&bin, "#!/bin/sh\nexit 0\n").expect("write binary");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&bin, fs::Permissions::from_mode(0o644)).expect("chmod 644");
            assert!(
                !has_verified_chrome_headless_shell_in_dir(&cache_root),
                "non-executable binary must be rejected"
            );
            fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).expect("chmod 755");
        }
        assert!(has_verified_chrome_headless_shell_in_dir(&cache_root));

        // Client forwards GOAT2_CHROME_HEADLESS_SHELL_DIR env and chromeHeadlessShellDir init param.
        let mut cfg = make_config(dir.path().join("helper.js"), None);
        cfg.chrome_headless_shell_dir = Some(cache_root.clone());
        let client = BrowserHelperClient::new(cfg);
        let cmd = client.inner.build_std_command_with_env(|_| None);
        let has_env = cmd.get_envs().any(|(k, v)| {
            k == OsStr::new(ENV_CHROME_HEADLESS_SHELL_DIR) && v == Some(cache_root.as_os_str())
        });
        assert!(
            has_env,
            "expected GOAT2_CHROME_HEADLESS_SHELL_DIR on child command"
        );
        let init = client.inner.init_params();
        assert_eq!(
            init.get("chromeHeadlessShellDir").and_then(Value::as_str),
            cache_root.to_str()
        );
    }

    const CANCEL_OBSERVING_MOCK_SCRIPT: &str = r#"
const fs = require("fs");
const readline = require("readline");

const logPath = process.argv[2];
const receivedMarker = process.argv[3];
const cancelMarker = process.argv[4];
const EPOCH = "0123456789abcdef0123456789abcdef";

function send(msg) {
  process.stdout.write(JSON.stringify(msg) + "\n");
}

function appendLog(line) {
  fs.appendFileSync(logPath, line + "\n");
}

const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on("line", (line) => {
  if (!line.trim()) return;
  appendLog(line);
  const req = JSON.parse(line);
  if (req.method === "initialize") {
    send({
      id: req.id,
      result: { protocol: 1, epoch: EPOCH, browserAvailable: true },
    });
    return;
  }
  if (req.method === "probe") {
    send({ id: req.id, result: { browserAvailable: true } });
    return;
  }
  if (req.method === "shutdown") {
    send({ id: req.id, result: { ok: true } });
    rl.close();
    process.exit(0);
    return;
  }
  if (req.method === "tab_request") {
    // Signal test harness that tab_request arrived, then stay silent (blocked op).
    fs.writeFileSync(receivedMarker, JSON.stringify({ wireId: req.id, requestId: req.params.requestId }));
    return;
  }
  if (req.method === "cancel") {
    fs.writeFileSync(cancelMarker, line);
    return;
  }
});
"#;

    async fn wait_for_file(path: &Path, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if path.is_file() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        path.is_file()
    }

    #[tokio::test]
    async fn dropping_in_flight_send_future_sends_cancel_notification_after_tab_request() {
        let dir = TempDir::new().unwrap();
        let script = write_mock_script(&dir, "cancel_drop.js", CANCEL_OBSERVING_MOCK_SCRIPT);
        let log_path = dir.path().join("frames.jsonl");
        let received_marker = dir.path().join("received.json");
        let cancel_marker = dir.path().join("cancel.json");
        let fake_browser = write_fake_browser_file(&dir);
        let mut cfg = make_config(script, Some(fake_browser));
        cfg.args.push(log_path.clone().into_os_string());
        cfg.args.push(received_marker.clone().into_os_string());
        cfg.args.push(cancel_marker.clone().into_os_string());

        let client = Arc::new(BrowserHelperClient::new(cfg));
        // Prove child spawned & initialized before testing cancel timing.
        assert_eq!(
            client.probe(Instant::now() + Duration::from_secs(10)).await,
            BrowserHelperReadiness::Ready
        );

        let thread_key = ScreenRelayThreadKey::new("env:cancel-drop").unwrap();
        let client_for_task = client.clone();
        let task = tokio::spawn(async move {
            client_for_task
                .send(
                    &thread_key,
                    open_req("https://slow.example.test/"),
                    Instant::now() + Duration::from_secs(15),
                )
                .await
        });

        // Wait until the helper child proves it received the tab_request frame.
        assert!(
            wait_for_file(&received_marker, Duration::from_secs(10)).await,
            "helper child never received tab_request"
        );
        let received: Value =
            serde_json::from_str(&fs::read_to_string(&received_marker).unwrap()).unwrap();
        let expected_wire_id = received["wireId"].as_u64().expect("wireId");
        let expected_request_id = received["requestId"]
            .as_str()
            .expect("requestId")
            .to_owned();

        // Simulate Supervisor::cancel dropping the in-flight cell future.
        task.abort();
        let _ = task.await;

        assert!(
            wait_for_file(&cancel_marker, Duration::from_secs(2)).await,
            "dropping in-flight BrowserHelperClient::send future must emit cancel notification"
        );

        let log_text = fs::read_to_string(&log_path).unwrap();
        let frames: Vec<Value> = log_text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let tab_req_idx = frames
            .iter()
            .position(|f| {
                f.get("method").and_then(Value::as_str) == Some("tab_request")
                    && f.get("id").and_then(Value::as_u64) == Some(expected_wire_id)
            })
            .expect("tab_request frame in log");
        let cancel_idx = frames
            .iter()
            .position(|f| f.get("method").and_then(Value::as_str) == Some("cancel"))
            .expect("cancel frame in log");
        assert!(
            cancel_idx > tab_req_idx,
            "cancel notification must be written strictly AFTER tab_request"
        );
        let cancel_frame = &frames[cancel_idx];
        assert!(
            cancel_frame.get("id").is_none(),
            "cancel must be an id-less notification, got {cancel_frame}"
        );
        assert_eq!(cancel_frame["params"]["wireId"], json!(expected_wire_id));
        assert_eq!(
            cancel_frame["params"]["requestId"],
            json!(expected_request_id)
        );

        // Generation remains healthy after cancel notification.
        assert_eq!(
            client.probe(Instant::now() + Duration::from_secs(5)).await,
            BrowserHelperReadiness::Ready
        );
        client.shutdown().await;
    }

    #[tokio::test]
    async fn timing_out_written_tab_request_sends_cancel_notification_and_returns_no_answer() {
        let dir = TempDir::new().unwrap();
        let script = write_mock_script(&dir, "cancel_timeout.js", CANCEL_OBSERVING_MOCK_SCRIPT);
        let log_path = dir.path().join("frames.jsonl");
        let received_marker = dir.path().join("received.json");
        let cancel_marker = dir.path().join("cancel.json");
        let fake_browser = write_fake_browser_file(&dir);
        let mut cfg = make_config(script, Some(fake_browser));
        cfg.args.push(log_path.clone().into_os_string());
        cfg.args.push(received_marker.clone().into_os_string());
        cfg.args.push(cancel_marker.clone().into_os_string());

        let client = BrowserHelperClient::new(cfg);
        // Prove child spawned & initialized before arming the request deadline.
        assert_eq!(
            client.probe(Instant::now() + Duration::from_secs(10)).await,
            BrowserHelperReadiness::Ready
        );

        let thread_key = ScreenRelayThreadKey::new("env:cancel-timeout").unwrap();
        let outcome = client
            .send(
                &thread_key,
                open_req("https://timeout.example.test/"),
                Instant::now() + Duration::from_millis(500),
            )
            .await;
        assert!(
            matches!(outcome, TabSend::NoAnswer),
            "timed-out written tab_request must return TabSend::NoAnswer, got {outcome:?}"
        );

        assert!(
            wait_for_file(&received_marker, Duration::from_secs(5)).await,
            "helper child never received tab_request"
        );
        assert!(
            wait_for_file(&cancel_marker, Duration::from_secs(2)).await,
            "timing out written tab_request must emit cancel notification"
        );

        let received: Value =
            serde_json::from_str(&fs::read_to_string(&received_marker).unwrap()).unwrap();
        let cancel_frame: Value =
            serde_json::from_str(&fs::read_to_string(&cancel_marker).unwrap()).unwrap();
        assert!(cancel_frame.get("id").is_none());
        assert_eq!(cancel_frame["method"], "cancel");
        assert_eq!(cancel_frame["params"]["wireId"], received["wireId"]);
        assert_eq!(cancel_frame["params"]["requestId"], received["requestId"]);

        client.shutdown().await;
    }

    #[tokio::test]
    async fn dropping_request_before_writer_writes_sends_neither_tab_request_nor_cancel() {
        use tokio::io::{AsyncBufReadExt as _, BufReader};

        let (writer, receiver) = mpsc::channel(MAX_PENDING + 4);
        let (cancel_writer, cancel_rx) = mpsc::unbounded_channel();
        let (status, _) = watch::channel(GenStatus::Ready);
        let (stop, _) = watch::channel(false);
        let (reader_done, _) = watch::channel(false);
        let generation = Arc::new(Generation {
            owner: Weak::new(),
            gen_seq: 1,
            epoch: OnceLock::new(),
            next_wire_id: AtomicU64::new(1),
            next_req_seq: AtomicU64::new(1),
            pending: Mutex::new(HashMap::new()),
            writer,
            cancel_writer,
            status,
            stop,
            reader_done,
            retired: AtomicBool::new(false),
            closing: AtomicBool::new(false),
        });

        let deadline = Instant::now() + Duration::from_secs(10);
        let req_id =
            ScreenRelayRequestId::new("0123456789abcdef0123456789abcdef.host0000000000000001-1:1")
                .unwrap();
        let thread_key = ScreenRelayThreadKey::new("env:pre-write-drop").unwrap();

        // Enqueue tab_request while writer_task is NOT yet polling receiver, then drop the future.
        {
            let fut = generation.call_payload(
                OutboundPayload::TabRequest {
                    request_id: req_id,
                    thread_key,
                    request: Box::new(open_req("https://never-sent.example.test/")),
                    allowed_upload_roots: Vec::new(),
                },
                deadline,
                false,
            );
            tokio::pin!(fut);
            // Poll once: `self.writer.send(frame)` succeeds immediately into the buffered channel,
            // and the future parks on `&mut rx` before writer_task ever runs.
            let waker = std::task::Waker::noop();
            let mut cx = std::task::Context::from_waker(waker);
            assert!(
                matches!(fut.as_mut().poll(&mut cx), std::task::Poll::Pending),
                "call_payload should park awaiting reply"
            );
            // Dropping `fut` here runs PendingGuard::drop while `written == false`.
        }

        // Enqueue a sentinel probe frame so we know deterministically when writer_task has drained
        // both the dropped tab_request slot and any queued cancel notices.
        let sentinel_task = {
            let gen_clone = generation.clone();
            tokio::spawn(async move {
                gen_clone
                    .call_payload(
                        OutboundPayload::Raw {
                            method: "probe",
                            params: json!({}),
                        },
                        deadline,
                        false,
                    )
                    .await
            })
        };

        let (stdin_writer, stdin_reader) = tokio::io::duplex(64 * 1024);
        let writer_handle = tokio::spawn(writer_task(
            generation.clone(),
            stdin_writer,
            receiver,
            cancel_rx,
        ));

        let mut lines = BufReader::new(stdin_reader).lines();
        let first_line = tokio::time::timeout(Duration::from_secs(5), lines.next_line())
            .await
            .expect("writer timed out")
            .expect("read error")
            .expect("expected sentinel line");
        let parsed: Value = serde_json::from_str(&first_line).unwrap();
        assert_eq!(
            parsed["method"], "probe",
            "expected ONLY the sentinel probe frame; dropped pre-write tab_request must emit neither tab_request nor cancel, got: {parsed}"
        );

        generation.retire();
        let _ = writer_handle.await;
        sentinel_task.abort();
        let _ = sentinel_task.await;
    }
}
