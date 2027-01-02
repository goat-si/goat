//! Shared single-flight cache for live CLI readiness.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::future::join_all;
use goat2_contracts::{
    MediaCapabilitiesResponse, MediaCliAuthState, MediaProviderCircuitStatus, MediaProviderStatus,
    MediaRouteKind,
};
use tokio::sync::Mutex;

use crate::byos::grok_launch::{self, GrokCliLaunch};
use crate::byos::video_backend::{ByosVideoRegistry, is_builtin_cli_provider};
use crate::byos::{ByosCliRunner, SystemByosCliRunner, antigravity_cli, codex_cli, grok_cli};
use crate::capabilities::{
    SECRET_GEMINI_API_KEY, SECRET_OPENAI_API_KEY, SECRET_XAI_API_KEY, build_capabilities,
};
use crate::provider_prefs::MediaProviderPrefs;

/// TTL for live CLI route readiness probes (shared per `data_dir`).
pub const LIVE_PROBE_TTL: Duration = Duration::from_secs(15);

const TOTAL_PROBE_BUDGET: Duration = Duration::from_millis(2400);

#[derive(Clone)]
pub struct ByosRuntime {
    pub cli_runner: Arc<dyn ByosCliRunner>,
    pub codex_home: Option<PathBuf>,
    pub agy_brain_dir: Option<PathBuf>,
    /// CLI home override when no GOAT Grok slot is signed in.
    pub grok_home: Option<PathBuf>,
    /// When false, skips probing host CLIs (used by pure BYOK tests).
    pub enable_live_probes: bool,
}

impl Default for ByosRuntime {
    fn default() -> Self {
        Self {
            cli_runner: Arc::new(SystemByosCliRunner),
            codex_home: None,
            agy_brain_dir: None,
            grok_home: None,
            enable_live_probes: true,
        }
    }
}

impl ByosRuntime {
    /// Disabled live probes (BYOK-only deterministic unit test mode).
    pub fn disabled_for_tests() -> Self {
        Self {
            enable_live_probes: false,
            ..Self::default()
        }
    }
}

/// Snapshot of live non-BYOK route availability (install and sign-in state per CLI).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveRoutesSnapshot {
    pub codex_cli: MediaCliAuthState,
    pub antigravity_cli: MediaCliAuthState,
    pub grok_cli: MediaCliAuthState,
}

impl Default for LiveRoutesSnapshot {
    fn default() -> Self {
        Self {
            codex_cli: MediaCliAuthState::NotInstalled,
            antigravity_cli: MediaCliAuthState::NotInstalled,
            grok_cli: MediaCliAuthState::NotInstalled,
        }
    }
}

impl LiveRoutesSnapshot {
    pub fn codex_cli_logged_in(&self) -> bool {
        self.codex_cli == MediaCliAuthState::SignedIn
    }

    pub fn antigravity_cli_logged_in(&self) -> bool {
        self.antigravity_cli == MediaCliAuthState::SignedIn
    }

    pub fn grok_cli_logged_in(&self) -> bool {
        self.grok_cli == MediaCliAuthState::SignedIn
    }

    /// Auth state for a built-in subscription CLI provider (`codex_cli`, `antigravity_cli`, `grok_cli`).
    pub fn auth_state(&self, provider: &str) -> MediaCliAuthState {
        if provider.eq_ignore_ascii_case(codex_cli::CODEX_CLI_PROVIDER) {
            self.codex_cli.clone()
        } else if provider.eq_ignore_ascii_case(antigravity_cli::ANTIGRAVITY_CLI_PROVIDER) {
            self.antigravity_cli.clone()
        } else if provider.eq_ignore_ascii_case(grok_cli::GROK_CLI_PROVIDER) {
            self.grok_cli.clone()
        } else {
            MediaCliAuthState::NotInstalled
        }
    }
}

#[derive(Debug, Clone)]
struct CacheEntry {
    captured_at: Instant,
    snapshot: LiveRoutesSnapshot,
}

#[derive(Debug, Clone)]
struct ExtraVideoCacheEntry {
    captured_at: Instant,
    providers: Vec<String>,
    states: BTreeMap<String, MediaCliAuthState>,
}

/// Hold the mutex across the bounded probe so all callers for a data directory share one run.
#[derive(Debug, Default)]
pub struct LiveProbeCache {
    inner: Mutex<Option<CacheEntry>>,
    extra_video: Mutex<Option<ExtraVideoCacheEntry>>,
}

impl LiveProbeCache {
    /// The cached snapshot, or a fresh probe; `data_dir` picks GOAT's Grok provider slot.
    pub async fn get_or_probe(&self, runtime: &ByosRuntime, data_dir: &Path) -> LiveRoutesSnapshot {
        if !runtime.enable_live_probes {
            return LiveRoutesSnapshot::default();
        }
        let mut guard = self.inner.lock().await;
        if let Some(entry) = guard.as_ref()
            && entry.captured_at.elapsed() < LIVE_PROBE_TTL
        {
            return entry.snapshot.clone();
        }
        let snapshot = probe_live_routes(runtime, data_dir).await;
        *guard = Some(CacheEntry {
            captured_at: Instant::now(),
            snapshot: snapshot.clone(),
        });
        snapshot
    }

    /// Cached auth snapshot for registered extra BYOS video backends beyond the built-in CLIs.
    pub async fn get_or_probe_extra_video(
        &self,
        runtime: &ByosRuntime,
        data_dir: &Path,
        registry: &ByosVideoRegistry,
    ) -> BTreeMap<String, MediaCliAuthState> {
        if !runtime.enable_live_probes {
            return BTreeMap::new();
        }
        let providers: Vec<String> = registry
            .backends()
            .iter()
            .filter(|b| !is_builtin_cli_provider(b.spec().provider))
            .map(|b| b.spec().provider.to_ascii_lowercase())
            .collect();
        if providers.is_empty() {
            return BTreeMap::new();
        }
        let mut guard = self.extra_video.lock().await;
        if let Some(entry) = guard.as_ref()
            && entry.captured_at.elapsed() < LIVE_PROBE_TTL
            && entry.providers == providers
        {
            return entry.states.clone();
        }
        let states = probe_extra_video_backends(runtime, data_dir, registry).await;
        *guard = Some(ExtraVideoCacheEntry {
            captured_at: Instant::now(),
            providers,
            states: states.clone(),
        });
        states
    }

    /// Immediately invalidate the cached live route snapshot (e.g. after auth/availability error).
    pub async fn invalidate(&self) {
        let mut guard = self.inner.lock().await;
        *guard = None;
        drop(guard);
        let mut extra = self.extra_video.lock().await;
        *extra = None;
    }
}

/// Probe all CLIs in parallel using the Grok slot for `data_dir`.
pub async fn probe_live_routes(runtime: &ByosRuntime, data_dir: &Path) -> LiveRoutesSnapshot {
    if !runtime.enable_live_probes {
        return LiveRoutesSnapshot::default();
    }
    let grok_launch = GrokCliLaunch::resolve(data_dir, runtime.grok_home.as_deref());
    let fut = async {
        let (codex_cli, antigravity_cli, grok_cli) = tokio::join!(
            codex_cli::probe(runtime.cli_runner.as_ref()),
            antigravity_cli::probe(runtime.cli_runner.as_ref()),
            grok_launch::probe(runtime.cli_runner.as_ref(), &grok_launch),
        );
        LiveRoutesSnapshot {
            codex_cli,
            antigravity_cli,
            grok_cli,
        }
    };
    tokio::time::timeout(TOTAL_PROBE_BUDGET, fut)
        .await
        .unwrap_or_default()
}

/// Probe any additional registered BYOS video backends beyond the three built-in CLIs.
pub async fn probe_extra_video_backends(
    runtime: &ByosRuntime,
    data_dir: &Path,
    registry: &ByosVideoRegistry,
) -> BTreeMap<String, MediaCliAuthState> {
    if !runtime.enable_live_probes {
        return BTreeMap::new();
    }
    let extra: Vec<_> = registry
        .backends()
        .iter()
        .filter(|backend| !is_builtin_cli_provider(backend.spec().provider))
        .collect();
    if extra.is_empty() {
        return BTreeMap::new();
    }
    let pairs = join_all(extra.into_iter().map(|backend| {
        let provider = backend.spec().provider.to_ascii_lowercase();
        async move {
            let state = tokio::time::timeout(
                TOTAL_PROBE_BUDGET,
                backend.probe(runtime.cli_runner.as_ref(), data_dir, runtime),
            )
            .await
            .unwrap_or_else(|_| MediaCliAuthState::Unknown("probe timed out".into()));
            (provider, state)
        }
    }))
    .await;
    pairs.into_iter().collect()
}

/// Combine vault readiness, provider preferences and CLI availability.
pub fn merge_capabilities(
    has_secret: impl Fn(&str) -> bool,
    has_vault_secret: impl Fn(&str) -> bool,
    live: &LiveRoutesSnapshot,
    prefs: &MediaProviderPrefs,
) -> MediaCapabilitiesResponse {
    merge_capabilities_with_circuits(has_secret, has_vault_secret, live, prefs, |_| None)
}

/// Include live BYOK circuit status in [MediaCapabilitiesResponse].
pub fn merge_capabilities_with_circuits(
    has_secret: impl Fn(&str) -> bool,
    has_vault_secret: impl Fn(&str) -> bool,
    live: &LiveRoutesSnapshot,
    prefs: &MediaProviderPrefs,
    circuit_status: impl Fn(&str) -> Option<MediaProviderCircuitStatus>,
) -> MediaCapabilitiesResponse {
    merge_capabilities_with_video_backends(
        has_secret,
        has_vault_secret,
        live,
        prefs,
        circuit_status,
        &ByosVideoRegistry::default(),
        &BTreeMap::new(),
    )
}

/// Combine BYOK capabilities, circuits, built-in CLIs, and all registered BYOS video backends.
pub fn merge_capabilities_with_video_backends(
    has_secret: impl Fn(&str) -> bool,
    has_vault_secret: impl Fn(&str) -> bool,
    live: &LiveRoutesSnapshot,
    prefs: &MediaProviderPrefs,
    circuit_status: impl Fn(&str) -> Option<MediaProviderCircuitStatus>,
    video_registry: &ByosVideoRegistry,
    extra_video_auth: &BTreeMap<String, MediaCliAuthState>,
) -> MediaCapabilitiesResponse {
    let mut models = build_capabilities(&has_secret).models;
    for model in &mut models {
        if !prefs.is_enabled(&model.provider) {
            model.configured = false;
        }
    }
    models.push(codex_cli::capability(
        live.codex_cli_logged_in() && prefs.is_enabled(codex_cli::CODEX_CLI_PROVIDER),
    ));
    models.push(antigravity_cli::capability(
        live.antigravity_cli_logged_in()
            && prefs.is_enabled(antigravity_cli::ANTIGRAVITY_CLI_PROVIDER),
    ));
    let grok_ready = live.grok_cli_logged_in() && prefs.is_enabled(grok_cli::GROK_CLI_PROVIDER);
    models.push(grok_cli::capability(grok_ready));

    let video_statuses = video_registry.advertise_capabilities(
        |provider| {
            extra_video_auth
                .get(&provider.to_ascii_lowercase())
                .cloned()
                .unwrap_or_else(|| live.auth_state(provider))
        },
        prefs,
    );
    for status in &video_statuses {
        models.push(status.capability.clone());
    }

    let mut providers = Vec::with_capacity(6 + video_statuses.len());
    let codex_enabled = prefs.is_enabled(codex_cli::CODEX_CLI_PROVIDER);
    providers.push(MediaProviderStatus {
        provider: codex_cli::CODEX_CLI_PROVIDER.to_owned(),
        display_name: "Codex (ChatGPT)".to_owned(),
        route_kind: MediaRouteKind::ByosCli,
        detected: live.codex_cli_logged_in(),
        enabled: codex_enabled,
        ready: live.codex_cli_logged_in() && codex_enabled,
        secret_name: None,
        has_stored_key: false,
        route_detail: Some("codex CLI".to_owned()),
        circuit: None,
        cli_auth: Some(live.codex_cli.clone()),
    });
    let agy_enabled = prefs.is_enabled(antigravity_cli::ANTIGRAVITY_CLI_PROVIDER);
    providers.push(MediaProviderStatus {
        provider: antigravity_cli::ANTIGRAVITY_CLI_PROVIDER.to_owned(),
        display_name: "Antigravity (Gemini)".to_owned(),
        route_kind: MediaRouteKind::ByosCli,
        detected: live.antigravity_cli_logged_in(),
        enabled: agy_enabled,
        ready: live.antigravity_cli_logged_in() && agy_enabled,
        secret_name: None,
        has_stored_key: false,
        route_detail: Some("agy CLI".to_owned()),
        circuit: None,
        cli_auth: Some(live.antigravity_cli.clone()),
    });
    let grok_enabled = prefs.is_enabled(grok_cli::GROK_CLI_PROVIDER);
    providers.push(MediaProviderStatus {
        provider: grok_cli::GROK_CLI_PROVIDER.to_owned(),
        display_name: "Grok".to_owned(),
        route_kind: MediaRouteKind::ByosCli,
        detected: live.grok_cli_logged_in(),
        enabled: grok_enabled,
        ready: live.grok_cli_logged_in() && grok_enabled,
        secret_name: None,
        has_stored_key: false,
        route_detail: Some("grok CLI".to_owned()),
        circuit: None,
        cli_auth: Some(live.grok_cli.clone()),
    });
    for status in &video_statuses {
        if is_builtin_cli_provider(status.provider) {
            continue;
        }
        let detected = status.auth_state == MediaCliAuthState::SignedIn;
        providers.push(MediaProviderStatus {
            provider: status.provider.to_owned(),
            display_name: status.display_name.to_owned(),
            route_kind: MediaRouteKind::ByosCli,
            detected,
            enabled: status.enabled,
            ready: status.readiness.is_ready(),
            secret_name: None,
            has_stored_key: false,
            route_detail: Some(status.route_detail.to_owned()),
            circuit: None,
            cli_auth: Some(status.auth_state.clone()),
        });
    }
    for (prov, display, secret) in [
        ("openai", "OpenAI", SECRET_OPENAI_API_KEY),
        ("google", "Google Gemini", SECRET_GEMINI_API_KEY),
        ("xai", "xAI", SECRET_XAI_API_KEY),
    ] {
        let detected = has_secret(secret);
        let enabled = prefs.is_enabled(prov);
        providers.push(MediaProviderStatus {
            provider: prov.to_owned(),
            display_name: display.to_owned(),
            route_kind: MediaRouteKind::Byok,
            detected,
            enabled,
            ready: detected && enabled,
            secret_name: Some(secret.to_owned()),
            has_stored_key: has_vault_secret(secret),
            route_detail: Some(secret.to_owned()),
            circuit: circuit_status(prov),
            cli_auth: None,
        });
    }

    MediaCapabilitiesResponse { models, providers }
}
