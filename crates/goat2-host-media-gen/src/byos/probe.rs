//! Single-flight live route probing & 15s TTL capability cache across BYOK Vault,
//! `codex` CLI, `agy` CLI, and `grok` CLI.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    MediaCapabilitiesResponse, MediaProviderCircuitStatus, MediaProviderStatus, MediaRouteKind,
};
use tokio::sync::Mutex;

use crate::byos::{
    ByosCliRunner, SystemByosCliRunner, antigravity_cli, codex_cli, grok_cli, grok_cli_video,
};
use crate::capabilities::{
    SECRET_GEMINI_API_KEY, SECRET_OPENAI_API_KEY, SECRET_XAI_API_KEY, build_capabilities,
};
use crate::provider_prefs::MediaProviderPrefs;

/// TTL for live CLI route readiness probes (shared per `data_dir`).
pub const LIVE_PROBE_TTL: Duration = Duration::from_secs(15);

/// Overall hard ceiling for parallel live capability probing (< 2.5s).
const TOTAL_PROBE_BUDGET: Duration = Duration::from_millis(2400);

/// Runtime hooks for live probing and BYOS execution (production defaults + test DI).
#[derive(Clone)]
pub struct ByosRuntime {
    pub cli_runner: Arc<dyn ByosCliRunner>,
    pub codex_home: Option<PathBuf>,
    pub agy_brain_dir: Option<PathBuf>,
    /// When false, skips probing host CLIs (used by pure BYOK tests).
    pub enable_live_probes: bool,
}

impl Default for ByosRuntime {
    fn default() -> Self {
        Self {
            cli_runner: Arc::new(SystemByosCliRunner),
            codex_home: None,
            agy_brain_dir: None,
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

/// Snapshot of live non-BYOK route availability.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LiveRoutesSnapshot {
    pub codex_cli_logged_in: bool,
    pub antigravity_cli_logged_in: bool,
    pub grok_cli_logged_in: bool,
}

#[derive(Debug, Clone)]
struct CacheEntry {
    captured_at: Instant,
    snapshot: LiveRoutesSnapshot,
}

/// Single-flight 15s TTL cache shared by all `MediaGenService` instances for one `data_dir`.
///
/// Holding the async `Mutex` across the bounded `<2.5s` probe guarantees concurrent callers
/// (MCP `describe`, `tools/list`, HTTP `/api/media-gen/capabilities`) coalesce into one probe.
#[derive(Debug, Default)]
pub struct LiveProbeCache {
    inner: Mutex<Option<CacheEntry>>,
}

impl LiveProbeCache {
    pub async fn get_or_probe(&self, runtime: &ByosRuntime) -> LiveRoutesSnapshot {
        if !runtime.enable_live_probes {
            return LiveRoutesSnapshot::default();
        }
        let mut guard = self.inner.lock().await;
        if let Some(entry) = guard.as_ref()
            && entry.captured_at.elapsed() < LIVE_PROBE_TTL
        {
            return entry.snapshot.clone();
        }
        let snapshot = probe_live_routes(runtime).await;
        *guard = Some(CacheEntry {
            captured_at: Instant::now(),
            snapshot: snapshot.clone(),
        });
        snapshot
    }

    /// Immediately invalidate the cached live route snapshot (e.g. after auth/availability error).
    pub async fn invalidate(&self) {
        let mut guard = self.inner.lock().await;
        *guard = None;
    }
}

/// Run parallel bounded probes across `codex` CLI, `agy` CLI, and `grok` CLI (<2.5s).
pub async fn probe_live_routes(runtime: &ByosRuntime) -> LiveRoutesSnapshot {
    if !runtime.enable_live_probes {
        return LiveRoutesSnapshot::default();
    }
    let fut = async {
        let (codex_ok, agy_ok, grok_ok) = tokio::join!(
            codex_cli::probe(runtime.cli_runner.as_ref()),
            antigravity_cli::probe(runtime.cli_runner.as_ref()),
            grok_cli::probe(runtime.cli_runner.as_ref()),
        );
        LiveRoutesSnapshot {
            codex_cli_logged_in: codex_ok,
            antigravity_cli_logged_in: agy_ok,
            grok_cli_logged_in: grok_ok,
        }
    };
    tokio::time::timeout(TOTAL_PROBE_BUDGET, fut)
        .await
        .unwrap_or_default()
}

/// Merge BYOK secret readiness, persisted ON/OFF preferences, and live BYOS CLI availability
/// into the wire [MediaCapabilitiesResponse].
pub fn merge_capabilities(
    has_secret: impl Fn(&str) -> bool,
    has_vault_secret: impl Fn(&str) -> bool,
    live: &LiveRoutesSnapshot,
    prefs: &MediaProviderPrefs,
) -> MediaCapabilitiesResponse {
    merge_capabilities_with_circuits(has_secret, has_vault_secret, live, prefs, |_| None)
}

/// Merge BYOK secret readiness, persisted ON/OFF preferences, live BYOS CLI availability, and
/// live BYOK circuit breaker operator status into the wire [MediaCapabilitiesResponse].
pub fn merge_capabilities_with_circuits(
    has_secret: impl Fn(&str) -> bool,
    has_vault_secret: impl Fn(&str) -> bool,
    live: &LiveRoutesSnapshot,
    prefs: &MediaProviderPrefs,
    circuit_status: impl Fn(&str) -> Option<MediaProviderCircuitStatus>,
) -> MediaCapabilitiesResponse {
    let mut models = build_capabilities(&has_secret).models;
    for model in &mut models {
        if !prefs.is_enabled(&model.provider) {
            model.configured = false;
        }
    }
    models.push(codex_cli::capability(
        live.codex_cli_logged_in && prefs.is_enabled(codex_cli::CODEX_CLI_PROVIDER),
    ));
    models.push(antigravity_cli::capability(
        live.antigravity_cli_logged_in
            && prefs.is_enabled(antigravity_cli::ANTIGRAVITY_CLI_PROVIDER),
    ));
    let grok_ready = live.grok_cli_logged_in && prefs.is_enabled(grok_cli::GROK_CLI_PROVIDER);
    models.push(grok_cli::capability(grok_ready));
    models.push(grok_cli_video::capability(grok_ready));

    let mut providers = Vec::with_capacity(6);
    let codex_enabled = prefs.is_enabled(codex_cli::CODEX_CLI_PROVIDER);
    providers.push(MediaProviderStatus {
        provider: codex_cli::CODEX_CLI_PROVIDER.to_owned(),
        display_name: "Codex (ChatGPT)".to_owned(),
        route_kind: MediaRouteKind::ByosCli,
        detected: live.codex_cli_logged_in,
        enabled: codex_enabled,
        ready: live.codex_cli_logged_in && codex_enabled,
        secret_name: None,
        has_stored_key: false,
        route_detail: Some("codex CLI".to_owned()),
        circuit: None,
    });
    let agy_enabled = prefs.is_enabled(antigravity_cli::ANTIGRAVITY_CLI_PROVIDER);
    providers.push(MediaProviderStatus {
        provider: antigravity_cli::ANTIGRAVITY_CLI_PROVIDER.to_owned(),
        display_name: "Antigravity (Gemini)".to_owned(),
        route_kind: MediaRouteKind::ByosCli,
        detected: live.antigravity_cli_logged_in,
        enabled: agy_enabled,
        ready: live.antigravity_cli_logged_in && agy_enabled,
        secret_name: None,
        has_stored_key: false,
        route_detail: Some("agy CLI".to_owned()),
        circuit: None,
    });
    let grok_enabled = prefs.is_enabled(grok_cli::GROK_CLI_PROVIDER);
    providers.push(MediaProviderStatus {
        provider: grok_cli::GROK_CLI_PROVIDER.to_owned(),
        display_name: "Grok".to_owned(),
        route_kind: MediaRouteKind::ByosCli,
        detected: live.grok_cli_logged_in,
        enabled: grok_enabled,
        ready: live.grok_cli_logged_in && grok_enabled,
        secret_name: None,
        has_stored_key: false,
        route_detail: Some("grok CLI".to_owned()),
        circuit: None,
    });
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
        });
    }

    MediaCapabilitiesResponse { models, providers }
}
