//! OS PAC/WPAD auto-proxy evaluation, PAC answer parsing, bounded failure counting,
//! and persistent on-disk latch-off so broken corporate PAC scripts fail open cleanly.

use super::{ProxyEndpoint, ProxyRoute, ProxyScheme, matches_no_proxy_entry};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Default consecutive PAC failure count before latching PAC evaluation off persistently.
pub const DEFAULT_PAC_FAILURE_THRESHOLD: u32 = 3;

/// Default maximum time allowed for one OS PAC/WPAD evaluation before failing open.
pub const DEFAULT_PAC_EVAL_TIMEOUT: Duration = Duration::from_secs(3);

/// Why an OS PAC/WPAD evaluation failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PacError {
    #[error("PAC evaluation timed out")]
    Timeout,
    #[error("PAC evaluation failed: {0}")]
    EvalFailed(String),
}

/// Pluggable OS PAC evaluator (`OsPacEvaluator` in production, deterministic mocks in tests).
pub trait PacEvaluator: Send + Sync {
    fn evaluate(&self, target_url: &str, timeout: Duration) -> Result<Option<String>, PacError>;
}

/// Native OS PAC/WPAD evaluator (macOS SystemConfiguration/CFNetwork, Windows WinHTTP, no-op on Linux).
#[derive(Debug, Default, Clone, Copy)]
pub struct OsPacEvaluator;

impl PacEvaluator for OsPacEvaluator {
    fn evaluate(&self, target_url: &str, timeout: Duration) -> Result<Option<String>, PacError> {
        #[cfg(target_os = "macos")]
        {
            super::pac_macos::evaluate_os_pac(target_url, timeout)
        }
        #[cfg(target_os = "windows")]
        {
            super::pac_windows::evaluate_os_pac(target_url, timeout)
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            let _ = (target_url, timeout);
            Ok(None)
        }
    }
}

/// Persisted on-disk latch-off state written atomically when PAC failures reach threshold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PacLatchState {
    pub version: u32,
    pub latched_off: bool,
    pub consecutive_failures: u32,
    pub last_failure_reason: Option<String>,
    pub latched_at_unix_secs: Option<u64>,
}

impl Default for PacLatchState {
    fn default() -> Self {
        Self {
            version: 1,
            latched_off: false,
            consecutive_failures: 0,
            last_failure_reason: None,
            latched_at_unix_secs: None,
        }
    }
}

/// Configuration for [`PacResolver`].
#[derive(Debug, Clone)]
pub struct PacLatchConfig {
    /// On-disk latch-off file path; when `None`, latch-off applies in memory only.
    pub latch_file: Option<PathBuf>,
    /// Number of consecutive PAC evaluation failures before latching off.
    pub failure_threshold: u32,
    /// Hard per-evaluation timeout before failing open.
    pub eval_timeout: Duration,
}

impl Default for PacLatchConfig {
    fn default() -> Self {
        Self {
            latch_file: None,
            failure_threshold: DEFAULT_PAC_FAILURE_THRESHOLD,
            eval_timeout: DEFAULT_PAC_EVAL_TIMEOUT,
        }
    }
}

/// Default maximum concurrent blocking OS PAC evaluations before failing open.
const MAX_CONCURRENT_PAC_EVALS: usize = 2;

/// Default on-disk latch-off file path for production OS PAC evaluation.
/// Returns `None` in unit tests unless configured explicitly via [`PacLatchConfig`].
pub fn default_pac_latch_path() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    if let Ok(dir) = std::env::var("GOAT2_DATA_DIR")
        && !dir.trim().is_empty()
    {
        return Some(PathBuf::from(dir).join("pac-latch.json"));
    }
    if let Ok(dir) = std::env::var("XDG_CACHE_HOME")
        && !dir.trim().is_empty()
    {
        return Some(PathBuf::from(dir).join("goat2").join("pac-latch.json"));
    }
    #[cfg(windows)]
    if let Ok(dir) = std::env::var("LOCALAPPDATA")
        && !dir.trim().is_empty()
    {
        return Some(PathBuf::from(dir).join("goat2").join("pac-latch.json"));
    }
    std::env::var("HOME")
        .ok()
        .filter(|h| !h.trim().is_empty())
        .map(|h| {
            PathBuf::from(h)
                .join(".cache")
                .join("goat2")
                .join("pac-latch.json")
        })
}

/// Evaluates OS PAC/WPAD routes with a bounded failure counter and persistent on-disk latch-off.
pub struct PacResolver {
    evaluator: Arc<dyn PacEvaluator>,
    config: PacLatchConfig,
    state: Mutex<PacLatchState>,
    in_flight: Arc<tokio::sync::Semaphore>,
    hung_workers: Arc<AtomicUsize>,
}

impl std::fmt::Debug for PacResolver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PacResolver")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl PacResolver {
    /// Creates a resolver backed by `evaluator`, loading any existing on-disk latch-off state.
    pub fn new(evaluator: Arc<dyn PacEvaluator>, mut config: PacLatchConfig) -> Self {
        config.failure_threshold = config.failure_threshold.max(1);
        let initial = config
            .latch_file
            .as_deref()
            .and_then(load_latch_file)
            .unwrap_or_default();
        Self {
            evaluator,
            config,
            state: Mutex::new(initial),
            in_flight: Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_PAC_EVALS)),
            hung_workers: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// Creates a resolver backed by [`OsPacEvaluator`].
    pub fn system(config: PacLatchConfig) -> Self {
        Self::new(Arc::new(OsPacEvaluator), config)
    }

    /// Whether PAC evaluation is currently latched off.
    pub fn is_latched_off(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .latched_off
    }

    /// Snapshot of the current counter and latch state.
    pub fn state(&self) -> PacLatchState {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Clears the latch-off state in memory and removes the on-disk latch file if present.
    pub fn reset(&self) -> std::io::Result<()> {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = PacLatchState::default();
        if let Some(path) = &self.config.latch_file {
            match fs::remove_file(path) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(err),
            }
        }
        Ok(())
    }

    /// Evaluates PAC routes for `target_url`, failing open to `[ProxyRoute::Direct]` on error or latch-off.
    pub fn resolve(&self, target_url: &str) -> Vec<ProxyRoute> {
        if self.is_latched_off() {
            return vec![ProxyRoute::Direct];
        }
        match self
            .evaluator
            .evaluate(target_url, self.config.eval_timeout)
        {
            Ok(Some(answer)) => {
                self.record_success();
                parse_pac_answer(&answer)
            }
            Ok(None) => {
                self.record_success();
                vec![ProxyRoute::Direct]
            }
            Err(err) => {
                self.record_failure(&err);
                vec![ProxyRoute::Direct]
            }
        }
    }

    /// Async wrapper running blocking OS PAC evaluation off Tokio's async worker threads, bounded by `eval_timeout`.
    /// Healthy contention waits within the deadline without latching; saturation caused by already-timed-out hung
    /// workers counts as a timeout so the bounded failure threshold always latches off persistently.
    pub async fn resolve_async(self: &Arc<Self>, target_url: String) -> Vec<ProxyRoute> {
        if self.is_latched_off() {
            return vec![ProxyRoute::Direct];
        }
        let deadline = tokio::time::Instant::now() + self.config.eval_timeout;
        let Ok(Ok(permit)) =
            tokio::time::timeout_at(deadline, Arc::clone(&self.in_flight).acquire_owned()).await
        else {
            if self.hung_workers.load(Ordering::Acquire) > 0 {
                self.record_failure(&PacError::Timeout);
            }
            return vec![ProxyRoute::Direct];
        };
        if self.is_latched_off() {
            return vec![ProxyRoute::Direct];
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            if self.hung_workers.load(Ordering::Acquire) > 0 {
                self.record_failure(&PacError::Timeout);
            }
            return vec![ProxyRoute::Direct];
        }
        const WORKER_RUNNING: u8 = 0;
        const WORKER_TIMED_OUT: u8 = 1;
        const WORKER_DONE: u8 = 2;

        let this = Arc::clone(self);
        let worker_state = Arc::new(std::sync::atomic::AtomicU8::new(WORKER_RUNNING));
        let drop_state = Arc::clone(&worker_state);
        let drop_counter = Arc::clone(&self.hung_workers);
        let eval_task = tokio::task::spawn_blocking(move || {
            struct HungGuard {
                _permit: tokio::sync::OwnedSemaphorePermit,
                state: Arc<std::sync::atomic::AtomicU8>,
                counter: Arc<AtomicUsize>,
            }
            impl Drop for HungGuard {
                fn drop(&mut self) {
                    if self.state.swap(WORKER_DONE, Ordering::AcqRel) == WORKER_TIMED_OUT {
                        self.counter.fetch_sub(1, Ordering::AcqRel);
                    }
                }
            }
            let _guard = HungGuard {
                _permit: permit,
                state: drop_state,
                counter: drop_counter,
            };
            this.evaluator.evaluate(&target_url, remaining)
        });
        match tokio::time::timeout_at(deadline, eval_task).await {
            Ok(Ok(Ok(Some(answer)))) => {
                self.record_success();
                parse_pac_answer(&answer)
            }
            Ok(Ok(Ok(None))) => {
                self.record_success();
                vec![ProxyRoute::Direct]
            }
            Ok(Ok(Err(err))) => {
                self.record_failure(&err);
                vec![ProxyRoute::Direct]
            }
            Ok(Err(_)) => {
                self.record_failure(&PacError::EvalFailed("PAC worker task aborted".into()));
                vec![ProxyRoute::Direct]
            }
            Err(_) => {
                if worker_state
                    .compare_exchange(
                        WORKER_RUNNING,
                        WORKER_TIMED_OUT,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    )
                    .is_ok()
                {
                    self.hung_workers.fetch_add(1, Ordering::AcqRel);
                }
                self.record_failure(&PacError::Timeout);
                vec![ProxyRoute::Direct]
            }
        }
    }

    fn record_success(&self) {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !guard.latched_off {
            guard.consecutive_failures = 0;
            guard.last_failure_reason = None;
        }
    }

    fn record_failure(&self, err: &PacError) {
        let persist_snapshot = {
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if guard.latched_off {
                return;
            }
            guard.consecutive_failures = guard
                .consecutive_failures
                .saturating_add(1)
                .min(self.config.failure_threshold);
            guard.last_failure_reason = Some(err.to_string());
            if guard.consecutive_failures >= self.config.failure_threshold {
                guard.latched_off = true;
                guard.latched_at_unix_secs = Some(now_unix_secs());
                tracing::warn!(
                    target: "goat2_pen_net::pac",
                    consecutive_failures = guard.consecutive_failures,
                    reason = %err,
                    "OS PAC evaluation latched off after repeated failures; failing open to DIRECT"
                );
                Some(guard.clone())
            } else {
                tracing::debug!(
                    target: "goat2_pen_net::pac",
                    consecutive_failures = guard.consecutive_failures,
                    threshold = self.config.failure_threshold,
                    reason = %err,
                    "OS PAC evaluation failed; failing open to DIRECT"
                );
                None
            }
        };

        if let (Some(snapshot), Some(path)) = (persist_snapshot, &self.config.latch_file)
            && let Err(write_err) = persist_latch_file(path, &snapshot)
        {
            tracing::warn!(
                target: "goat2_pen_net::pac",
                error = %write_err,
                "failed to persist PAC latch-off file"
            );
        }
    }
}

/// Parses a standard PAC return string (`PROXY host:port; SOCKS5 host:port; DIRECT`) into ordered routes.
pub fn parse_pac_answer(answer: &str) -> Vec<ProxyRoute> {
    let mut routes = Vec::new();
    for raw_entry in answer.split(';') {
        let entry = raw_entry.trim();
        if entry.is_empty() {
            continue;
        }
        let mut parts = entry.split_whitespace();
        let Some(directive) = parts.next() else {
            continue;
        };
        if directive.eq_ignore_ascii_case("DIRECT") {
            if !routes.contains(&ProxyRoute::Direct) {
                routes.push(ProxyRoute::Direct);
            }
            continue;
        }
        let Some(authority) = parts.next() else {
            continue;
        };
        if parts.next().is_some() {
            continue;
        }
        let scheme = match directive.to_ascii_uppercase().as_str() {
            "PROXY" | "HTTP" => ProxyScheme::Http,
            "HTTPS" => ProxyScheme::Https,
            "SOCKS" | "SOCKS5" => ProxyScheme::Socks5,
            "SOCKS5H" => ProxyScheme::Socks5h,
            "SOCKS4" => ProxyScheme::Socks4,
            "SOCKS4A" => ProxyScheme::Socks4a,
            _ => continue,
        };
        if let Some((host, port)) = parse_host_port(authority) {
            let route = ProxyRoute::Proxy(ProxyEndpoint {
                scheme,
                host,
                port,
                auth: None,
            });
            if !routes.contains(&route) {
                routes.push(route);
            }
        }
    }
    if routes.is_empty() {
        routes.push(ProxyRoute::Direct);
    }
    routes
}

/// Converts a WinHTTP proxy list (`host:port` or `http=...;https=...;socks=...`) plus optional bypass list
/// into a canonical PAC answer string for `target_url`.
pub fn winhttp_proxy_list_to_pac_answer(
    target_url: &str,
    proxy_list: &str,
    bypass_list: Option<&str>,
) -> Option<String> {
    let parsed_target = url::Url::parse(target_url).ok();
    let target_host = parsed_target
        .as_ref()
        .and_then(url::Url::host_str)
        .unwrap_or_default();
    let target_port = parsed_target
        .as_ref()
        .and_then(url::Url::port_or_known_default);
    let target_scheme = parsed_target
        .as_ref()
        .map(url::Url::scheme)
        .unwrap_or("https");

    if let Some(bypass) = bypass_list {
        for raw in bypass.split([';', ',', ' ']) {
            let rule = raw.trim();
            if rule.is_empty() {
                continue;
            }
            if rule.eq_ignore_ascii_case("<local>") && !target_host.contains('.') {
                return Some("DIRECT".to_owned());
            }
            let normalized = rule.trim_start_matches('*');
            if !normalized.is_empty()
                && matches_no_proxy_entry(normalized, target_host, target_port)
            {
                return Some("DIRECT".to_owned());
            }
        }
    }

    let want_key = match target_scheme {
        "ws" | "http" => "http",
        _ => "https",
    };

    let mut matched = Vec::new();
    let mut fallback_socks = Vec::new();
    let mut untyped = Vec::new();

    for token in proxy_list.split([';', ' ']) {
        let item = token.trim();
        if item.is_empty() {
            continue;
        }
        if let Some((proto, addr)) = item.split_once('=') {
            let proto_lower = proto.trim().to_ascii_lowercase();
            let addr = addr
                .trim()
                .trim_start_matches("http://")
                .trim_start_matches("https://")
                .trim_start_matches("socks5://")
                .trim_start_matches("socks://");
            if proto_lower == want_key {
                matched.push(format!("PROXY {addr}"));
            } else if proto_lower == "socks" || proto_lower == "socks5" {
                fallback_socks.push(format!("SOCKS5 {addr}"));
            } else if proto_lower == "socks4" {
                fallback_socks.push(format!("SOCKS4 {addr}"));
            }
        } else if let Some(rest) = item.strip_prefix("https://") {
            untyped.push(format!("HTTPS {rest}"));
        } else if let Some(rest) = item.strip_prefix("http://") {
            untyped.push(format!("PROXY {rest}"));
        } else if let Some(rest) = item.strip_prefix("socks5h://") {
            untyped.push(format!("SOCKS5H {rest}"));
        } else if let Some(rest) = item.strip_prefix("socks5://") {
            untyped.push(format!("SOCKS5 {rest}"));
        } else if let Some(rest) = item.strip_prefix("socks4a://") {
            untyped.push(format!("SOCKS4A {rest}"));
        } else if let Some(rest) = item.strip_prefix("socks4://") {
            untyped.push(format!("SOCKS4 {rest}"));
        } else {
            untyped.push(format!("PROXY {item}"));
        }
    }

    let chosen = if !matched.is_empty() {
        matched
    } else if !untyped.is_empty() {
        untyped
    } else {
        fallback_socks
    };
    if chosen.is_empty() {
        None
    } else {
        Some(chosen.join("; "))
    }
}

fn parse_host_port(authority: &str) -> Option<(String, u16)> {
    // Reject embedded userinfo, paths, or control characters inside PAC proxy tokens.
    if authority.contains('@') || authority.contains('/') || authority.chars().any(char::is_control)
    {
        return None;
    }
    let (host, port_str) = if let Some(rest) = authority.strip_prefix('[') {
        let (ip, tail) = rest.split_once(']')?;
        let port = tail.strip_prefix(':')?;
        (ip, port)
    } else {
        authority.rsplit_once(':')?
    };
    if host.is_empty() || host.contains(':') && authority.as_bytes().first() != Some(&b'[') {
        return None;
    }
    let port = port_str.parse::<u16>().ok().filter(|&p| p > 0)?;
    Some((host.to_owned(), port))
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn load_latch_file(path: &Path) -> Option<PacLatchState> {
    let raw = fs::read_to_string(path).ok()?;
    let state: PacLatchState = serde_json::from_str(&raw).ok()?;
    (state.version == 1).then_some(state)
}

fn persist_latch_file(path: &Path, state: &PacLatchState) -> std::io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let bytes = serde_json::to_vec_pretty(state)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let nonce: u64 = rand::random();
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("pac-latch.json");
    let tmp_path = parent.join(format!(".{file_name}.tmp.{nonce:016x}"));
    {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
    }
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    #[cfg(unix)]
    if let Ok(dir) = fs::File::open(parent) {
        let _ = dir.sync_all();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct FailingPac {
        calls: Arc<AtomicUsize>,
        fail: bool,
    }

    impl PacEvaluator for FailingPac {
        fn evaluate(
            &self,
            _target_url: &str,
            _timeout: Duration,
        ) -> Result<Option<String>, PacError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.fail {
                Err(PacError::EvalFailed("broken corporate PAC script".into()))
            } else {
                Ok(Some("PROXY corp-proxy.test:8080; DIRECT".into()))
            }
        }
    }

    #[test]
    fn pac_latch_off_persists_across_restart_and_resets_cleanly() {
        let dir = tempfile::tempdir().expect("tempdir");
        let latch_file = dir.path().join("pac-latch.json");
        let calls = Arc::new(AtomicUsize::new(0));
        let resolver = PacResolver::new(
            Arc::new(FailingPac {
                calls: Arc::clone(&calls),
                fail: true,
            }),
            PacLatchConfig {
                latch_file: Some(latch_file.clone()),
                failure_threshold: 3,
                eval_timeout: Duration::from_secs(1),
            },
        );

        assert_eq!(
            resolver.resolve("https://relay.example"),
            vec![ProxyRoute::Direct]
        );
        assert!(!resolver.is_latched_off());
        assert_eq!(resolver.state().consecutive_failures, 1);
        assert!(!latch_file.exists());

        assert_eq!(
            resolver.resolve("https://relay.example"),
            vec![ProxyRoute::Direct]
        );
        assert!(!resolver.is_latched_off());
        assert_eq!(resolver.state().consecutive_failures, 2);

        assert_eq!(
            resolver.resolve("https://relay.example"),
            vec![ProxyRoute::Direct]
        );
        assert!(resolver.is_latched_off());
        assert_eq!(resolver.state().consecutive_failures, 3);
        assert!(latch_file.exists());
        assert_eq!(calls.load(Ordering::SeqCst), 3);

        assert_eq!(
            resolver.resolve("https://relay.example"),
            vec![ProxyRoute::Direct]
        );
        assert_eq!(calls.load(Ordering::SeqCst), 3);

        let restart_calls = Arc::new(AtomicUsize::new(0));
        let restarted = PacResolver::new(
            Arc::new(FailingPac {
                calls: Arc::clone(&restart_calls),
                fail: false,
            }),
            PacLatchConfig {
                latch_file: Some(latch_file.clone()),
                failure_threshold: 3,
                eval_timeout: Duration::from_secs(1),
            },
        );
        assert!(restarted.is_latched_off());
        assert_eq!(
            restarted.resolve("https://relay.example"),
            vec![ProxyRoute::Direct]
        );
        assert_eq!(restart_calls.load(Ordering::SeqCst), 0);

        restarted.reset().expect("reset latch");
        assert!(!restarted.is_latched_off());
        assert!(!latch_file.exists());
        let routes = restarted.resolve("https://relay.example");
        assert_eq!(restart_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            routes,
            vec![
                ProxyRoute::Proxy(ProxyEndpoint {
                    scheme: ProxyScheme::Http,
                    host: "corp-proxy.test".into(),
                    port: 8080,
                    auth: None,
                }),
                ProxyRoute::Direct,
            ]
        );
    }

    #[test]
    fn pac_and_winhttp_parsers_handle_all_proxy_schemes() {
        let routes = parse_pac_answer(
            "PROXY p1.corp:8080; HTTPS p2.corp:8443; SOCKS4 s4.corp:1080; SOCKS4A s4a.corp:1080; SOCKS5 [::1]:1081; SOCKS5H s5h.corp:1082; PROXY bad@evil:80; DIRECT",
        );
        assert_eq!(routes.len(), 7);
        assert_eq!(
            routes[0],
            ProxyRoute::Proxy(ProxyEndpoint::parse("http://p1.corp:8080").unwrap())
        );
        assert_eq!(
            routes[1],
            ProxyRoute::Proxy(ProxyEndpoint::parse("https://p2.corp:8443").unwrap())
        );
        assert_eq!(
            routes[2],
            ProxyRoute::Proxy(ProxyEndpoint::parse("socks4://s4.corp:1080").unwrap())
        );
        assert_eq!(
            routes[3],
            ProxyRoute::Proxy(ProxyEndpoint::parse("socks4a://s4a.corp:1080").unwrap())
        );
        assert_eq!(
            routes[4],
            ProxyRoute::Proxy(ProxyEndpoint::parse("socks5://[::1]:1081").unwrap())
        );
        assert_eq!(
            routes[5],
            ProxyRoute::Proxy(ProxyEndpoint::parse("socks5h://s5h.corp:1082").unwrap())
        );
        assert_eq!(routes[6], ProxyRoute::Direct);

        assert_eq!(
            winhttp_proxy_list_to_pac_answer(
                "https://api.example.com",
                "http=h.corp:8080;https=s.corp:8443;socks=k.corp:1080",
                Some("<local>;*.internal.corp")
            )
            .as_deref(),
            Some("PROXY s.corp:8443")
        );
        assert_eq!(
            winhttp_proxy_list_to_pac_answer(
                "https://intranet",
                "https=s.corp:8443",
                Some("<local>")
            )
            .as_deref(),
            Some("DIRECT")
        );
    }

    #[tokio::test]
    async fn blocked_pac_evaluator_times_out_fails_open_and_latches_off() {
        struct BlockedPac {
            release: Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
        }
        impl PacEvaluator for BlockedPac {
            fn evaluate(&self, _url: &str, _timeout: Duration) -> Result<Option<String>, PacError> {
                let (lock, cv) = &*self.release;
                let mut done = lock.lock().unwrap();
                while !*done {
                    done = cv.wait(done).unwrap();
                }
                Ok(Some("PROXY never.used:8080".into()))
            }
        }
        struct ReleaseOnDrop(Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>);
        impl Drop for ReleaseOnDrop {
            fn drop(&mut self) {
                *self.0.0.lock().unwrap() = true;
                self.0.1.notify_all();
            }
        }
        let release = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
        let _release_guard = ReleaseOnDrop(Arc::clone(&release));
        let dir = tempfile::tempdir().expect("tempdir");
        let latch_file = dir.path().join("slow-pac.json");
        // Uses production default threshold (3) > MAX_CONCURRENT_PAC_EVALS (2) to prove
        // saturation by hung workers still reaches latch-off and writes the persistent file.
        let resolver = Arc::new(PacResolver::new(
            Arc::new(BlockedPac {
                release: Arc::clone(&release),
            }),
            PacLatchConfig {
                latch_file: Some(latch_file.clone()),
                failure_threshold: DEFAULT_PAC_FAILURE_THRESHOLD,
                eval_timeout: Duration::from_millis(30),
            },
        ));
        let r1 = resolver.resolve_async("https://relay.example".into()).await;
        let latched_after_1 = resolver.is_latched_off();
        let r2 = resolver.resolve_async("https://relay.example".into()).await;
        let latched_after_2 = resolver.is_latched_off();
        let r3 = resolver.resolve_async("https://relay.example".into()).await;
        let latched_after_3 = resolver.is_latched_off();
        let file_exists = latch_file.exists();
        drop(_release_guard);

        assert_eq!(r1, vec![ProxyRoute::Direct]);
        assert!(!latched_after_1);
        assert_eq!(r2, vec![ProxyRoute::Direct]);
        assert!(!latched_after_2);
        assert_eq!(r3, vec![ProxyRoute::Direct]);
        assert!(latched_after_3);
        assert!(file_exists);
    }

    #[tokio::test]
    async fn healthy_concurrent_burst_waits_for_capacity_without_latching_off() {
        struct SynchronizedPac {
            started: Arc<AtomicUsize>,
            gate: Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
        }
        impl PacEvaluator for SynchronizedPac {
            fn evaluate(&self, _url: &str, _timeout: Duration) -> Result<Option<String>, PacError> {
                if self.started.fetch_add(1, Ordering::SeqCst) + 1 >= MAX_CONCURRENT_PAC_EVALS {
                    *self.gate.0.lock().unwrap() = true;
                    self.gate.1.notify_all();
                } else {
                    let mut open = self.gate.0.lock().unwrap();
                    while !*open {
                        open = self.gate.1.wait(open).unwrap();
                    }
                }
                Ok(Some("PROXY burst.corp:8080".into()))
            }
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let latch_file = dir.path().join("burst-pac.json");
        let resolver = Arc::new(PacResolver::new(
            Arc::new(SynchronizedPac {
                started: Arc::new(AtomicUsize::new(0)),
                gate: Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new())),
            }),
            PacLatchConfig {
                latch_file: Some(latch_file.clone()),
                failure_threshold: 2,
                eval_timeout: Duration::from_secs(2),
            },
        ));
        let mut tasks = Vec::new();
        for i in 0..6 {
            let r = Arc::clone(&resolver);
            tasks.push(tokio::spawn(async move {
                r.resolve_async(format!("https://relay-{i}.example")).await
            }));
        }
        let want = vec![ProxyRoute::Proxy(
            ProxyEndpoint::parse("http://burst.corp:8080").unwrap(),
        )];
        for task in tasks {
            assert_eq!(task.await.expect("join"), want);
        }
        assert!(!resolver.is_latched_off());
        assert_eq!(resolver.state().consecutive_failures, 0);
        assert!(!latch_file.exists());
    }
}
