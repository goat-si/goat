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

/// What a helper's initialize lists when it enforces the blocked browser hosts each tab_request carries (Track 6A-2).
pub const BLOCKED_HOSTS_CAPABILITY: &str = "blocked_browser_hosts";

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
/// Longest a set_policy push may take before the helper is retired instead (Track 6A-2).
const POLICY_PUSH_TIMEOUT: Duration = Duration::from_secs(5);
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

mod client;
mod config;
mod discovery;
mod fallback;
mod generation;
mod inner;
mod io;
mod lazy_install;

pub use self::client::BrowserHelperClient;
use self::client::*;
pub use self::config::{BrowserHelperConfig, BrowserHelperReadiness};
pub(crate) use self::discovery::playwright_chromium_in_env;
use self::discovery::*;
pub use self::fallback::FallbackTabPort;
pub(crate) use self::fallback::request_tab;
use self::generation::*;
use self::inner::*;
use self::io::*;
pub use self::lazy_install::BrowserInstallFn;
use self::lazy_install::*;

#[cfg(test)]
mod discovery_tests;
#[cfg(test)]
mod lazy_install_tests;
#[cfg(test)]
mod protocol_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod wire_tests;
