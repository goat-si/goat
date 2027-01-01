//! Configuration and per-thread receipt ledger split from `port.rs`.

use super::super::browser::{Browser, OpenError};
use super::super::egress::{self, AgentPolicy};
use super::super::ops_nav;
use super::super::outcome::refused;
use super::super::process;
use super::super::tab::TabHandle;
use goat2_contracts::screen_relay::ScreenBrowserPolicy;
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

/// Tab limits (the retired Node helper's tabManager.ts defaults).
const DEFAULT_MAX_TABS_PER_THREAD: usize = 8;
const DEFAULT_MAX_TABS_TOTAL: usize = 32;
/// Receipts kept per thread for receipt lookups after a lost reply.
const RECEIPTS_PER_THREAD: usize = 256;

/// Trusted configuration of the direct backend.
#[derive(Clone, Debug)]
pub struct DirectCdpConfig {
    pub executable: Option<PathBuf>,
    pub cache_dir: Option<PathBuf>,
    pub sandbox: bool,
    pub allow_loopback: bool,
    pub max_tabs_per_thread: usize,
    pub max_tabs_total: usize,
    pub launch_timeout: Duration,
    /// Ephemeral throwaway profile (default) or opt-in persistent named profile.
    pub profile_mode: process::ProfileMode,
    /// Opt-in Linux virtual-screen (`Xvfb`) headed mode; falls back to headless if `Xvfb` is absent.
    pub virtual_screen: bool,
    #[cfg(target_os = "linux")]
    pub xvfb_path: Option<PathBuf>,
}

impl DirectCdpConfig {
    /// The configuration a host uses: its executable and cache settings and the sandbox
    /// switches.
    pub fn for_host(executable: Option<PathBuf>, cache_dir: Option<PathBuf>) -> Self {
        let virtual_screen = std::env::var_os("GOAT2_BROWSER_VIRTUAL_SCREEN").as_deref()
            == Some(std::ffi::OsStr::new("1"));
        Self {
            executable,
            cache_dir,
            sandbox: !process::sandbox_disabled(&|key| std::env::var_os(key)),
            allow_loopback: true,
            max_tabs_per_thread: DEFAULT_MAX_TABS_PER_THREAD,
            max_tabs_total: DEFAULT_MAX_TABS_TOTAL,
            launch_timeout: process::STARTUP_TIMEOUT,
            profile_mode: process::ProfileMode::Ephemeral,
            virtual_screen,
            #[cfg(target_os = "linux")]
            xvfb_path: None,
        }
    }

    /// Configures an opt-in persistent named profile at `<data_dir>/browser-profiles/<name>/`.
    pub fn with_persistent_profile(mut self, data_dir: PathBuf, name: impl Into<String>) -> Self {
        self.profile_mode = process::ProfileMode::Persistent {
            data_dir,
            name: name.into(),
        };
        self
    }

    /// Opts into Linux `Xvfb` virtual-screen headed mode (falls back to headless if `Xvfb` is absent).
    pub fn with_virtual_screen(mut self, enabled: bool) -> Self {
        self.virtual_screen = enabled;
        self
    }
}

#[derive(Default)]
pub(super) struct Receipts {
    by_thread: HashMap<String, (HashMap<String, Value>, VecDeque<String>)>,
}

impl Receipts {
    pub(super) fn record(&mut self, thread: &str, request_id: &str, outcome: &Value) {
        if self.by_thread.len() > 1024 && !self.by_thread.contains_key(thread) {
            self.by_thread.clear();
        }
        let (map, order) = self.by_thread.entry(thread.to_owned()).or_default();
        if map.insert(request_id.to_owned(), outcome.clone()).is_none() {
            order.push_back(request_id.to_owned());
        }
        while order.len() > RECEIPTS_PER_THREAD {
            if let Some(oldest) = order.pop_front() {
                map.remove(&oldest);
            }
        }
    }

    pub(super) fn lookup(&self, thread: &str, request_id: &str) -> Value {
        self.by_thread
            .get(thread)
            .and_then(|(map, _)| map.get(request_id))
            .cloned()
            .unwrap_or_else(|| json!({"kind": "unknown", "reason": "not_in_ledger"}))
    }
}

pub(super) fn agent_policy(policy: &ScreenBrowserPolicy) -> AgentPolicy {
    AgentPolicy {
        agent_access: policy.agent_access,
        blocked_hosts: policy.blocked_browser_hosts.clone(),
        capture_redaction: policy.capture_redaction,
    }
}

#[allow(clippy::too_many_arguments)] // reason: one open request's validated routing context
pub(super) async fn open_tab_request(
    browser: &Arc<Browser>,
    policy: &ScreenBrowserPolicy,
    config: &DirectCdpConfig,
    thread: &str,
    url: &str,
    incognito: bool,
    request_id: &str,
    deadline: Instant,
) -> Value {
    if !egress::is_allowed_navigation_url(url, browser.egress) {
        return refused("params_not_allowed");
    }
    if agent_policy(policy).refusal(url).is_some() {
        return refused("blocked_host");
    }
    let limits = (config.max_tabs_per_thread, config.max_tabs_total);
    let Some(opening) = browser.reserve_tab(thread, limits) else {
        return refused("tab_limit");
    };
    let tab_id = match browser.open_tab(opening, incognito, deadline).await {
        Ok(tab_id) => tab_id,
        Err(OpenError::Expired) => return refused("expired"),
        Err(OpenError::Unavailable) => return refused("unavailable"),
    };
    let Some((session_id, external_tab_id, op_lock)) = browser.with_tab(&tab_id, |t| {
        (t.session_id.clone(), t.external_tab_id, t.op_lock.clone())
    }) else {
        return refused("disconnected");
    };
    let _guard = op_lock.lock().await;
    let (_fence, _fence_guard) = browser.call_fences.start(request_id);
    let handle = TabHandle {
        browser: browser.clone(),
        tab_id: tab_id.clone(),
        session_id,
        external_tab_id,
        request_id: request_id.to_owned(),
        deadline,
        frame: None,
    };
    let opened = ops_nav::open_navigate(&handle, url).await;
    if opened.get("kind").and_then(Value::as_str) != Some("ok") {
        browser
            .close_tab(&tab_id, Instant::now() + Duration::from_secs(2))
            .await;
    }
    opened
}
