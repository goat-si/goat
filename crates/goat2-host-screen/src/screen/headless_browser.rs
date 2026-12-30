//! The headless agent browser: [HeadlessBrowser], the Rust DirectCDP backend
//! ([crate::direct_cdp::DirectCdpTabPort]) a host runs when no desktop is attached, and the
//! desktop-first routing in front of it ([FallbackTabPort]).
//!
//! When the desktop Electron app is attached to [TabRelay], desktop tabs always win. When no
//! desktop is attached (a headless Linux server or a standalone host), [FallbackTabPort] routes
//! `screen_run` browser tab calls to the [HeadlessBrowser], which drives Chromium over the
//! DevTools protocol from Rust. A host with no browser installs GOAT's verified
//! Chrome for Testing once on first use (lazy_install.rs).
//!
//! The settings it reads (the env names keep the retired Node helper's prefix):
//! - `GOAT2_BROWSER_HELPER=0` switches the headless browser off.
//! - `GOAT2_BROWSER_HELPER_EXECUTABLE` names the browser to run; it is never replaced by a download.
//! - `GOAT2_CHROME_HEADLESS_SHELL_DIR` moves GOAT's browser cache root.
//! - `GOAT2_MANAGED_CHROME=0` keeps GOAT from downloading or running a browser of its own.
//! - `GOAT2_BROWSER_HELPER_SANDBOX=0` turns the renderer sandbox off
//!   ([crate::direct_cdp::process::sandbox_disabled]).

use async_trait::async_trait;
use goat2_contracts::screen_relay::{
    ScreenRelayRequestId, ScreenRelayThreadKey, ScreenRelayValue, ScreenTabOutcome, ScreenTabRef,
    ScreenTabRefusalReason, ScreenTabRequest,
};
use goat2_contracts::{EngineBackend, ThreadId};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::Instant;

use super::relay::{TabPort, TabRelay, TabSend};

/// Environment variable that switches the headless browser off when set to `"0"`.
pub const ENV_HEADLESS_BROWSER: &str = "GOAT2_BROWSER_HELPER";
/// Optional explicit path to the Chrome/Chromium executable the headless browser runs.
pub const ENV_BROWSER_EXECUTABLE: &str = goat2_host_kit::chromium::ENV_EXECUTABLE;
/// Optional path to GOAT's browser cache root
/// (`<data_dir>/tools/chrome-headless-shell`).
pub const ENV_CHROME_HEADLESS_SHELL_DIR: &str = goat2_host_kit::chromium::ENV_CACHE_DIR;

/// User-facing hint returned when no Chromium/Chrome binary is installed on the host.
pub const INSTALL_HINT: &str = "Install Google Chrome or Chromium, let GOAT download its verified Chrome for Testing, or set GOAT2_BROWSER_HELPER_EXECUTABLE.";

/// Maximum tracked tab-to-backend ownership entries before FIFO eviction.
const TABS_KEPT: usize = 4096;

mod client;
mod config;
mod discovery;
mod fallback;
mod lazy_install;
mod listing;

pub use self::client::HeadlessBrowser;
use self::client::*;
pub use self::config::{HeadlessBrowserConfig, HeadlessReadiness};
#[cfg(test)]
use self::discovery::has_playwright_chromium_in_dir;
pub(crate) use self::discovery::playwright_chromium_in_env;
pub use self::fallback::FallbackTabPort;
pub(crate) use self::fallback::{
    append_tabs, listed_tabs, request_tab, request_tab_owned, tag_tabs,
};
pub use self::lazy_install::BrowserInstallFn;
use self::lazy_install::*;

#[cfg(test)]
mod discovery_tests;
#[cfg(test)]
mod lazy_install_tests;
#[cfg(test)]
mod listing_tests;
#[cfg(test)]
mod scripted;
#[cfg(test)]
mod tests;
