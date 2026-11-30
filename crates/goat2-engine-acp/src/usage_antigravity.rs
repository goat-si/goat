//! Antigravity quota usage probe, lifted from GOAT v1 (`goat-si/goat` `@916b5ccc1b2`):
//! - `apps/server/src/provider/antigravityUsageLimits.ts:17-409`
//! - `apps/server/src/provider/AntigravityProvider.ts:360-575`
//!
//! Security & secret hygiene:
//! - OAuth access/refresh tokens, client secrets, and Google account IDs are NEVER logged.
//! - `reqwest::redirect::Policy::none()` ensures Bearer tokens never follow cross-origin redirects.
//! - Strict timeouts: 10 s per HTTP request, 30 s total probe budget.
//! - `account_id` is stored hashed (`sha256("google-account\0" + id)`) for host-internal keying
//!   only and is stripped by `ProviderWireUsage` before leaving the host.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use futures::StreamExt;
use goat2_contracts::{
    ProviderInstanceId, ProviderProbeResult, ProviderUsageSnapshot, ProviderUsageStatus,
    ProviderUsageWindow, ServerProviderAuthStatus, ServerProviderState, UsageWindowKind,
};
use goat2_engine_api::ProbeUsageUpdate;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::engine::AcpEngineFactory;
use crate::flavor::AuthPolicy;
use crate::items::{normalize_rfc3339, now_ms, parse_rfc3339_ms, rfc3339_ms};

const DAILY_ENDPOINT: &str = "https://daily-cloudcode-pa.googleapis.com";
const PROD_ENDPOINT: &str = "https://cloudcode-pa.googleapis.com";
const OAUTH_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const GOOGLE_USERINFO_URL: &str = "https://www.googleapis.com/oauth2/v2/userinfo";

const MAX_REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const DEFAULT_TOTAL_BUDGET: Duration = Duration::from_secs(8);
const TOKEN_REFRESH_MARGIN_MS: i64 = 60_000;
const ROLLING_RESET_TOLERANCE_MS: i64 = 60_000;
const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

const SESSION_WINDOW_MINS: u64 = 5 * 60;
const WEEKLY_WINDOW_MINS: u64 = 7 * 24 * 60;

/// v1 `antigravityUserAgent` (`antigravityUsageLimits.ts:17-19`).
pub fn antigravity_user_agent() -> String {
    let platform = match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    };
    let architecture = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        other => other,
    };
    format!(
        "antigravity/hub/2.24.0 (aidev_client; os_type={platform}; arch={architecture}; cl=963137146)"
    )
}

/// Endpoints queried by the Antigravity quota probe (injectable in tests).
#[derive(Debug, Clone)]
pub struct AntigravityUsageEndpoints {
    pub token_url: String,
    pub userinfo_url: String,
    pub daily_endpoint: String,
    pub prod_endpoint: String,
}

impl Default for AntigravityUsageEndpoints {
    fn default() -> Self {
        Self {
            token_url: OAUTH_TOKEN_URL.to_owned(),
            userinfo_url: GOOGLE_USERINFO_URL.to_owned(),
            daily_endpoint: DAILY_ENDPOINT.to_owned(),
            prod_endpoint: PROD_ENDPOINT.to_owned(),
        }
    }
}

impl AntigravityUsageEndpoints {
    /// Endpoint priority order (`antigravityUsageLimits.ts:24-27`): consumer tiers meter on daily
    /// first, GCP-terms (`oauth-business`) on prod first.
    fn ordered_for_auth(&self, auth_method: &str) -> [&str; 2] {
        if auth_method == "oauth-business" {
            [&self.prod_endpoint, &self.daily_endpoint]
        } else {
            [&self.daily_endpoint, &self.prod_endpoint]
        }
    }
}

#[derive(Clone)]
struct CachedOauthToken {
    fingerprint: String,
    account: String,
    access_token: String,
    expires_at_ms: i64,
}

#[derive(Default)]
struct ProfileTokenState {
    generation: u64,
    cached: Option<CachedOauthToken>,
}

/// In-memory OAuth access-token cache keyed by profile directory + credential SHA-256 fingerprint
/// with a 60 s expiry margin and per-profile generation counter so an in-flight refresh
/// invalidated by sign-in/sign-out/delete cannot resurrect stale tokens
/// (`antigravityUsageLimits.ts:239-242,261,303-336,404-407`).
#[derive(Default)]
pub struct AntigravityTokenCache {
    entries: Mutex<HashMap<PathBuf, ProfileTokenState>>,
}

impl std::fmt::Debug for AntigravityTokenCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AntigravityTokenCache")
            .finish_non_exhaustive()
    }
}

impl AntigravityTokenCache {
    pub fn clear_profile(&self, profile: &Path) {
        if let Ok(mut entries) = self.entries.lock() {
            let state = entries.entry(profile.to_path_buf()).or_default();
            state.generation = state.generation.wrapping_add(1);
            state.cached = None;
        }
    }

    fn snapshot_generation(&self, profile: &Path) -> u64 {
        self.entries
            .lock()
            .ok()
            .and_then(|entries| entries.get(profile).map(|state| state.generation))
            .unwrap_or(0)
    }

    fn evict_stale_cached(&self, profile: &Path) {
        if let Ok(mut entries) = self.entries.lock()
            && let Some(state) = entries.get_mut(profile)
        {
            state.cached = None;
        }
    }

    fn get_valid(&self, profile: &Path, fingerprint: &str, now: i64) -> Option<(String, String)> {
        let entries = self.entries.lock().ok()?;
        let cached = entries.get(profile)?.cached.as_ref()?;
        if cached.fingerprint == fingerprint && cached.expires_at_ms > now + TOKEN_REFRESH_MARGIN_MS
        {
            Some((cached.access_token.clone(), cached.account.clone()))
        } else {
            None
        }
    }

    fn insert_if_generation(
        &self,
        profile: PathBuf,
        started_generation: u64,
        entry: CachedOauthToken,
    ) {
        if let Ok(mut entries) = self.entries.lock() {
            let state = entries.entry(profile).or_default();
            if state.generation == started_generation {
                state.cached = Some(entry);
            }
        }
    }
}

static DEFAULT_TOKEN_CACHE: LazyLock<AntigravityTokenCache> =
    LazyLock::new(AntigravityTokenCache::default);

/// Drop any cached OAuth access token for `profile` (e.g. on sign-out).
pub fn clear_cached_token(profile: &Path) {
    DEFAULT_TOKEN_CACHE.clear_profile(profile);
}

fn sha256_hex(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// v1 `antigravityAccountFingerprint` (`antigravityUsageLimits.ts:149-150`).
pub fn account_fingerprint(user_info: &Value) -> Option<String> {
    let id = user_info
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?;
    Some(sha256_hex(&format!("google-account\0{id}")))
}

#[derive(Deserialize)]
struct AcpTokenFile {
    client_id: String,
    client_secret: String,
    refresh_token: String,
    #[serde(default)]
    project_id: Option<String>,
}

#[derive(Deserialize)]
struct CliTokenFile {
    token: CliTokenInner,
}

#[derive(Deserialize)]
struct CliTokenInner {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expiry: Option<String>,
}

#[derive(Deserialize)]
struct OAuthTokenResponse {
    access_token: String,
    expires_in: f64,
}

fn quota_window(
    id: String,
    label: String,
    remaining_fraction: Option<f64>,
    reset_time: Option<&str>,
    kind: UsageWindowKind,
    window_duration_mins: Option<u64>,
) -> Option<ProviderUsageWindow> {
    let remaining = remaining_fraction.filter(|v| v.is_finite())?;
    let resets_at = reset_time.and_then(normalize_rfc3339);
    Some(ProviderUsageWindow {
        id,
        label,
        kind,
        model_ids: None,
        used_percent: (1.0 - remaining.clamp(0.0, 1.0)) * 100.0,
        resets_at,
        window_duration_mins,
        exhausted: None,
        observed_at: None,
    })
}

/// v1 `summaryResetTime` (`antigravityUsageLimits.ts:125-138`): suppress untouched rolling
/// full-window reset timestamps within ±60 s of `requested_at + window_duration`.
fn summary_reset_time<'a>(
    remaining_fraction: Option<f64>,
    description: Option<&str>,
    reset_time: Option<&'a str>,
    window_duration_mins: Option<u64>,
    requested_at_ms: i64,
) -> Option<&'a str> {
    let untouched = remaining_fraction == Some(1.0)
        && description.is_none()
        && window_duration_mins.is_some_and(|mins| {
            reset_time
                .and_then(parse_rfc3339_ms)
                .is_some_and(|reset_ms| {
                    (reset_ms - requested_at_ms - (mins as i64) * 60_000).abs()
                        <= ROLLING_RESET_TOLERANCE_MS
                })
        });
    if untouched { None } else { reset_time }
}

/// Parse `v1internal:retrieveUserQuotaSummary` response into usage windows
/// (v1 `antigravitySummaryWindows` / `summaryWindows`, `antigravityUsageLimits.ts:153-188`).
pub fn summary_windows(summary: &Value, requested_at_ms: i64) -> Vec<ProviderUsageWindow> {
    let Some(obj) = summary.as_object() else {
        return Vec::new();
    };
    let groups_with_buckets: Vec<(Option<&str>, &[Value])> = obj
        .get("groups")
        .and_then(Value::as_array)
        .filter(|groups| {
            groups.iter().any(|g| {
                g.get("buckets")
                    .and_then(Value::as_array)
                    .is_some_and(|b| !b.is_empty())
            })
        })
        .map(|groups| {
            groups
                .iter()
                .map(|g| {
                    let display_name = g
                        .get("displayName")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let buckets = g
                        .get("buckets")
                        .and_then(Value::as_array)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    (display_name, buckets)
                })
                .collect()
        })
        .unwrap_or_else(|| {
            let buckets = obj
                .get("buckets")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            vec![(None, buckets)]
        });

    let mut windows: Vec<ProviderUsageWindow> = Vec::new();
    for (group_display_name, buckets) in groups_with_buckets {
        for bucket in buckets {
            let Some(bucket) = bucket.as_object() else {
                continue;
            };
            if bucket.get("disabled").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            let Some(bucket_id) = bucket
                .get("bucketId")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let family = if bucket_id.starts_with("gemini-argon-") {
                group_display_name.unwrap_or("Gemini Argon")
            } else if bucket_id.starts_with("gemini-carbon-") {
                group_display_name.unwrap_or("Gemini Carbon")
            } else if bucket_id.starts_with("gemini-") {
                "Gemini"
            } else if bucket_id.starts_with("3p-") {
                "Claude & GPT (shared)"
            } else {
                group_display_name.unwrap_or(bucket_id)
            };
            let window_tag = bucket.get("window").and_then(Value::as_str);
            let (kind, window_duration_mins, window_label) = match window_tag {
                Some("weekly") => (UsageWindowKind::Weekly, Some(WEEKLY_WINDOW_MINS), "Weekly"),
                Some("5h") => (
                    UsageWindowKind::Session,
                    Some(SESSION_WINDOW_MINS),
                    "5-hour",
                ),
                _ => (
                    UsageWindowKind::Other,
                    None,
                    bucket
                        .get("displayName")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Quota"),
                ),
            };
            let remaining = bucket.get("remainingFraction").and_then(Value::as_f64);
            let description = bucket.get("description").and_then(Value::as_str);
            let raw_reset = bucket.get("resetTime").and_then(Value::as_str);
            let effective_reset = summary_reset_time(
                remaining,
                description,
                raw_reset,
                window_duration_mins,
                requested_at_ms,
            );
            let Some(window) = quota_window(
                bucket_id.to_owned(),
                format!("{family} · {window_label}"),
                remaining,
                effective_reset,
                kind,
                window_duration_mins,
            ) else {
                continue;
            };
            if let Some(existing) = windows.iter_mut().find(|w| w.id == window.id) {
                *existing = window;
            } else {
                windows.push(window);
            }
        }
    }
    windows
}

/// Fallback parser for `v1internal:fetchAvailableModels` when `retrieveUserQuotaSummary` returns no
/// usable windows (v1 `modelWindows`, `antigravityUsageLimits.ts:191-221`).
pub fn model_windows(models_response: &Value) -> Vec<ProviderUsageWindow> {
    let Some(models) = models_response.get("models").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut windows: Vec<ProviderUsageWindow> = Vec::new();
    for (model_id, model) in models {
        let Some(model) = model.as_object() else {
            continue;
        };
        let provider = model.get("modelProvider").and_then(Value::as_str);
        let family = if provider == Some("MODEL_PROVIDER_GOOGLE") || model_id.starts_with("gemini-")
        {
            "Gemini"
        } else if provider == Some("MODEL_PROVIDER_ANTHROPIC") || model_id.starts_with("claude-") {
            "Claude"
        } else if provider == Some("MODEL_PROVIDER_OPENAI") || model_id.starts_with("gpt-") {
            "GPT"
        } else {
            continue;
        };
        for (suffix, field_name) in [("quota", "quotaInfo"), ("weekly", "weeklyQuotaInfo")] {
            let Some(quota) = model.get(field_name).and_then(Value::as_object) else {
                continue;
            };
            let remaining = quota.get("remainingFraction").and_then(Value::as_f64);
            let reset_time = quota.get("resetTime").and_then(Value::as_str);
            let (kind, duration, label_suffix) = if suffix == "weekly" {
                (UsageWindowKind::Weekly, Some(WEEKLY_WINDOW_MINS), "Weekly")
            } else {
                (UsageWindowKind::Other, None, "Reported quota")
            };
            let Some(window) = quota_window(
                format!("{}-{suffix}", family.to_ascii_lowercase()),
                format!("{family} · {label_suffix}"),
                remaining,
                reset_time,
                kind,
                duration,
            ) else {
                continue;
            };
            if let Some(existing) = windows.iter_mut().find(|w| w.id == window.id) {
                if window.used_percent > existing.used_percent {
                    *existing = window;
                }
            } else {
                windows.push(window);
            }
        }
    }
    windows
}

fn build_http_client(request_timeout: Duration) -> Result<reqwest::Client, ()> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(request_timeout)
        .build()
        .map_err(|_| ())
}

async fn read_bounded_json(response: reqwest::Response) -> Option<Value> {
    if !response.status().is_success() {
        return None;
    }
    if response
        .content_length()
        .is_some_and(|len| len > MAX_RESPONSE_BYTES as u64)
    {
        return None;
    }
    let mut stream = response.bytes_stream();
    let mut body = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.ok()?;
        if body.len() + chunk.len() > MAX_RESPONSE_BYTES {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).ok()
}

async fn fetch_google_account_fingerprint(
    client: &reqwest::Client,
    userinfo_url: &str,
    access_token: &str,
) -> Option<String> {
    let response = client
        .get(userinfo_url)
        .header("Authorization", format!("Bearer {access_token}"))
        .send()
        .await
        .ok()?;
    let json = read_bounded_json(response).await?;
    account_fingerprint(&json)
}

async fn fetch_windows_across_endpoints<F>(
    client: &reqwest::Client,
    endpoints: [&str; 2],
    operation: &str,
    access_token: &str,
    user_agent: &str,
    project_id: Option<&str>,
    parse: F,
) -> Vec<ProviderUsageWindow>
where
    F: Fn(&Value, i64) -> Vec<ProviderUsageWindow> + Copy,
{
    let payload = match project_id.filter(|p| !p.is_empty()) {
        Some(project) => json!({ "project": project }),
        None => json!({}),
    };
    let body_bytes = serde_json::to_vec(&payload).unwrap_or_else(|_| b"{}".to_vec());

    let futs = endpoints.into_iter().map(|endpoint| {
        let url = format!("{endpoint}/v1internal:{operation}");
        let body = body_bytes.clone();
        async move {
            let requested_at = now_ms();
            let response = client
                .post(&url)
                .header("Authorization", format!("Bearer {access_token}"))
                .header("User-Agent", user_agent)
                .header("Content-Type", "application/json")
                .body(body)
                .send()
                .await
                .ok()?;
            let json = read_bounded_json(response).await?;
            Some(parse(&json, requested_at))
        }
    });

    let results = futures::future::join_all(futs).await;
    let mut merged: Vec<ProviderUsageWindow> = Vec::new();
    for windows in results.into_iter().flatten() {
        for window in windows {
            if !merged.iter().any(|existing| existing.id == window.id) {
                merged.push(window);
            }
        }
    }
    merged
}

fn unavailable(instance_id: &ProviderInstanceId, checked_at: String) -> ProbeUsageUpdate {
    ProbeUsageUpdate::Snapshot(ProviderUsageSnapshot {
        provider_instance_id: instance_id.clone(),
        account_id: None,
        checked_at,
        windows: Vec::new(),
        status: Some(ProviderUsageStatus::Unavailable),
    })
}

enum AuthResolution {
    Ready {
        access_token: String,
        account: String,
        project_id: Option<String>,
    },
    Unsupported,
    Failed,
}

async fn resolve_auth(
    client: &reqwest::Client,
    profile_dir: &Path,
    endpoints: &AntigravityUsageEndpoints,
    cache: &AntigravityTokenCache,
) -> AuthResolution {
    let started_generation = cache.snapshot_generation(profile_dir);
    let acp_dir = profile_dir.join("antigravity-acp");
    let token_path = acp_dir.join("acp_token.json");
    let cli_token_path = acp_dir.join("antigravity-oauth-token");
    let now = now_ms();

    if !token_path.exists() {
        cache.clear_profile(profile_dir);
        if !cli_token_path.exists() {
            return AuthResolution::Unsupported;
        }
        let Ok(raw) = tokio::fs::read_to_string(&cli_token_path).await else {
            return AuthResolution::Failed;
        };
        let Ok(parsed) = serde_json::from_str::<CliTokenFile>(&raw) else {
            return AuthResolution::Failed;
        };
        if parsed.token.access_token.is_empty() {
            return AuthResolution::Failed;
        }
        let valid_expiry = parsed
            .token
            .expiry
            .as_deref()
            .and_then(parse_rfc3339_ms)
            .is_some_and(|exp| exp > now + TOKEN_REFRESH_MARGIN_MS);
        if !valid_expiry {
            return AuthResolution::Failed;
        }
        let access_token = parsed.token.access_token;
        let fallback_secret = parsed
            .token
            .refresh_token
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&access_token);
        let account =
            fetch_google_account_fingerprint(client, &endpoints.userinfo_url, &access_token)
                .await
                .unwrap_or_else(|| sha256_hex(&format!("antigravity-cli\0{fallback_secret}")));
        return AuthResolution::Ready {
            access_token,
            account,
            project_id: None,
        };
    }

    let Ok(raw) = tokio::fs::read_to_string(&token_path).await else {
        return AuthResolution::Failed;
    };
    let Ok(token) = serde_json::from_str::<AcpTokenFile>(&raw) else {
        return AuthResolution::Failed;
    };
    if token.client_id.is_empty()
        || token.client_secret.is_empty()
        || token.refresh_token.is_empty()
    {
        return AuthResolution::Failed;
    }
    let project_id = token.project_id.filter(|p| !p.is_empty());
    let fingerprint = sha256_hex(&format!(
        "{}\0{}\0{}",
        token.client_id,
        token.refresh_token,
        project_id.as_deref().unwrap_or("")
    ));

    if let Some((access_token, account)) = cache.get_valid(profile_dir, &fingerprint, now) {
        return AuthResolution::Ready {
            access_token,
            account,
            project_id,
        };
    }

    cache.evict_stale_cached(profile_dir);
    let form_body = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("client_id", &token.client_id)
        .append_pair("client_secret", &token.client_secret)
        .append_pair("refresh_token", &token.refresh_token)
        .append_pair("grant_type", "refresh_token")
        .finish();
    let Ok(response) = client
        .post(&endpoints.token_url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(form_body)
        .send()
        .await
    else {
        return AuthResolution::Failed;
    };
    let Some(json) = read_bounded_json(response).await else {
        return AuthResolution::Failed;
    };
    let Ok(refreshed) = serde_json::from_value::<OAuthTokenResponse>(json) else {
        return AuthResolution::Failed;
    };
    if refreshed.access_token.is_empty()
        || !refreshed.expires_in.is_finite()
        || refreshed.expires_in <= 0.0
    {
        return AuthResolution::Failed;
    }

    let access_token = refreshed.access_token;
    let account = fetch_google_account_fingerprint(client, &endpoints.userinfo_url, &access_token)
        .await
        .unwrap_or_else(|| fingerprint.clone());
    let expires_at_ms = now.saturating_add((refreshed.expires_in * 1000.0) as i64);
    cache.insert_if_generation(
        profile_dir.to_path_buf(),
        started_generation,
        CachedOauthToken {
            fingerprint,
            account: account.clone(),
            access_token: access_token.clone(),
            expires_at_ms,
        },
    );
    AuthResolution::Ready {
        access_token,
        account,
        project_id,
    }
}

/// Core Antigravity usage probe with injectable endpoints and cache (default 8 s budget).
pub async fn probe_antigravity_usage_with(
    instance_id: &ProviderInstanceId,
    profile_dir: &Path,
    auth_method: &str,
    endpoints: &AntigravityUsageEndpoints,
    cache: &AntigravityTokenCache,
) -> ProbeUsageUpdate {
    probe_antigravity_usage_with_budget(
        instance_id,
        profile_dir,
        auth_method,
        endpoints,
        cache,
        DEFAULT_TOTAL_BUDGET,
    )
    .await
}

/// Core Antigravity usage probe bounded by `total_budget` (per-request timeout <= 5 s).
pub async fn probe_antigravity_usage_with_budget(
    instance_id: &ProviderInstanceId,
    profile_dir: &Path,
    auth_method: &str,
    endpoints: &AntigravityUsageEndpoints,
    cache: &AntigravityTokenCache,
    total_budget: Duration,
) -> ProbeUsageUpdate {
    if !matches!(auth_method, "oauth-personal" | "oauth-business")
        || profile_dir.as_os_str().is_empty()
    {
        cache.clear_profile(profile_dir);
        return ProbeUsageUpdate::Clear;
    }

    let request_timeout = total_budget.min(MAX_REQUEST_TIMEOUT);
    let run = async {
        let Ok(client) = build_http_client(request_timeout) else {
            return unavailable(instance_id, rfc3339_ms(now_ms()));
        };
        let (access_token, account, project_id) =
            match resolve_auth(&client, profile_dir, endpoints, cache).await {
                AuthResolution::Ready {
                    access_token,
                    account,
                    project_id,
                } => (access_token, account, project_id),
                AuthResolution::Unsupported => return ProbeUsageUpdate::Clear,
                AuthResolution::Failed => return unavailable(instance_id, rfc3339_ms(now_ms())),
            };

        let ordered = endpoints.ordered_for_auth(auth_method);
        let user_agent = antigravity_user_agent();
        let summary = fetch_windows_across_endpoints(
            &client,
            ordered,
            "retrieveUserQuotaSummary",
            &access_token,
            &user_agent,
            project_id.as_deref(),
            summary_windows,
        )
        .await;
        let windows = if !summary.is_empty() {
            summary
        } else {
            fetch_windows_across_endpoints(
                &client,
                ordered,
                "fetchAvailableModels",
                &access_token,
                &user_agent,
                project_id.as_deref(),
                |resp, _| model_windows(resp),
            )
            .await
        };
        let checked_at = rfc3339_ms(now_ms());
        if windows.is_empty() {
            return unavailable(instance_id, checked_at);
        }
        ProbeUsageUpdate::Snapshot(ProviderUsageSnapshot {
            provider_instance_id: instance_id.clone(),
            account_id: Some(account),
            checked_at,
            windows,
            status: None,
        })
    };

    match tokio::time::timeout(total_budget, run).await {
        Ok(update) => update,
        Err(_) => unavailable(instance_id, rfc3339_ms(now_ms())),
    }
}

/// Production entry point invoked by `probe::probe_instance_full` for the Antigravity flavor.
pub async fn probe_antigravity_usage(
    factory: &AcpEngineFactory,
    instance_id: &ProviderInstanceId,
    probe: &ProviderProbeResult,
    budget: Duration,
) -> ProbeUsageUpdate {
    let profile = factory.flavor().account_profile();
    if !probe.installed
        || probe.status == ServerProviderState::Disabled
        || probe.auth.status == ServerProviderAuthStatus::Unauthenticated
    {
        DEFAULT_TOKEN_CACHE.clear_profile(&profile);
        return ProbeUsageUpdate::Clear;
    }
    if probe.status == ServerProviderState::Error {
        return ProbeUsageUpdate::Unchanged;
    }
    let auth_method = match factory.flavor().auth_policy() {
        AuthPolicy::Eager { method_id } => method_id,
        AuthPolicy::OnRequired { method_id } => {
            method_id.unwrap_or_else(|| "oauth-personal".to_owned())
        }
    };
    probe_antigravity_usage_with_budget(
        instance_id,
        &profile,
        &auth_method,
        &AntigravityUsageEndpoints::default(),
        &DEFAULT_TOKEN_CACHE,
        budget,
    )
    .await
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    async fn spawn_mock_server<F>(handler: F) -> String
    where
        F: Fn(String, String) -> (u16, String) + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handler = Arc::new(handler);
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let handler = Arc::clone(&handler);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 16384];
                    let Ok(n) = socket.read(&mut buf).await else {
                        return;
                    };
                    let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                    let first_line = req.lines().next().unwrap_or("");
                    let path = first_line
                        .split_whitespace()
                        .nth(1)
                        .unwrap_or("/")
                        .to_owned();
                    let (status, body) = handler(path, req);
                    let reason = if status == 200 { "OK" } else { "ERR" };
                    let resp = format!(
                        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });
        format!("http://{addr}")
    }

    #[test]
    fn summary_windows_maps_families_suppresses_untouched_rolling_reset_and_skips_disabled() {
        let requested_at_ms = parse_rfc3339_ms("2026-11-30T10:00:00.000Z").unwrap();
        let summary = json!({
            "groups": [
                {
                    "displayName": "Gemini",
                    "buckets": [
                        {
                            "bucketId": "gemini-5h",
                            "window": "5h",
                            "remainingFraction": 1.0,
                            "resetTime": "2026-11-30T15:00:25Z"
                        },
                        {
                            "bucketId": "gemini-weekly",
                            "window": "weekly",
                            "remainingFraction": 0.75,
                            "resetTime": "2026-12-07T00:00:00+00:00"
                        },
                        {
                            "bucketId": "gemini-disabled",
                            "window": "5h",
                            "disabled": true,
                            "remainingFraction": 0.1
                        }
                    ]
                },
                {
                    "displayName": "Third Party",
                    "buckets": [
                        {
                            "bucketId": "3p-5h",
                            "window": "5h",
                            "remainingFraction": 0.2,
                            "resetTime": "2026-11-30T14:30:00Z"
                        }
                    ]
                }
            ]
        });

        let windows = summary_windows(&summary, requested_at_ms);
        assert_eq!(windows.len(), 3);

        assert_eq!(windows[0].id, "gemini-5h");
        assert_eq!(windows[0].label, "Gemini · 5-hour");
        assert_eq!(windows[0].kind, UsageWindowKind::Session);
        assert_eq!(windows[0].window_duration_mins, Some(300));
        assert_eq!(windows[0].used_percent, 0.0);
        assert_eq!(
            windows[0].resets_at, None,
            "untouched rolling reset within ±60s must be suppressed"
        );

        assert_eq!(windows[1].id, "gemini-weekly");
        assert_eq!(windows[1].label, "Gemini · Weekly");
        assert_eq!(windows[1].kind, UsageWindowKind::Weekly);
        assert_eq!(windows[1].window_duration_mins, Some(10080));
        assert_eq!(windows[1].used_percent, 25.0);
        assert_eq!(
            windows[1].resets_at.as_deref(),
            Some("2026-12-07T00:00:00.000Z")
        );

        assert_eq!(windows[2].id, "3p-5h");
        assert_eq!(windows[2].label, "Claude & GPT (shared) · 5-hour");
        assert_eq!(windows[2].used_percent, 80.0);
        assert_eq!(
            windows[2].resets_at.as_deref(),
            Some("2026-11-30T14:30:00.000Z")
        );
    }

    #[test]
    fn model_windows_groups_families_and_picks_max_used_percent() {
        let models = json!({
            "models": {
                "gemini-2.5-pro": {
                    "modelProvider": "MODEL_PROVIDER_GOOGLE",
                    "quotaInfo": { "remainingFraction": 0.8, "resetTime": "2026-11-30T14:00:00Z" },
                    "weeklyQuotaInfo": { "remainingFraction": 0.9 }
                },
                "gemini-2.5-flash": {
                    "modelProvider": "MODEL_PROVIDER_GOOGLE",
                    "quotaInfo": { "remainingFraction": 0.3, "resetTime": "2026-11-30T15:00:00Z" }
                },
                "claude-sonnet-4": {
                    "modelProvider": "MODEL_PROVIDER_ANTHROPIC",
                    "quotaInfo": { "remainingFraction": 0.5 }
                },
                "gpt-5": {
                    "modelProvider": "MODEL_PROVIDER_OPENAI",
                    "weeklyQuotaInfo": { "remainingFraction": 0.25 }
                },
                "unknown-model": {
                    "quotaInfo": { "remainingFraction": 0.1 }
                }
            }
        });
        let windows = model_windows(&models);
        let by_id: HashMap<&str, &ProviderUsageWindow> =
            windows.iter().map(|w| (w.id.as_str(), w)).collect();
        assert_eq!(by_id.len(), 4);
        assert!((by_id["gemini-quota"].used_percent - 70.0).abs() < 1e-9);
        assert_eq!(by_id["gemini-quota"].label, "Gemini · Reported quota");
        assert!((by_id["gemini-weekly"].used_percent - 10.0).abs() < 1e-9);
        assert_eq!(by_id["gemini-weekly"].window_duration_mins, Some(10080));
        assert!((by_id["claude-quota"].used_percent - 50.0).abs() < 1e-9);
        assert!((by_id["gpt-weekly"].used_percent - 75.0).abs() < 1e-9);
    }

    #[tokio::test]
    async fn probe_supports_primary_summary_fallback_models_token_cache_and_direct_cred_clear() {
        let dir = tempfile::tempdir().unwrap();
        let acp_dir = dir.path().join("antigravity-acp");
        std::fs::create_dir_all(&acp_dir).unwrap();
        std::fs::write(
            acp_dir.join("acp_token.json"),
            serde_json::to_string(&json!({
                "client_id": "cid-1",
                "client_secret": "csec-1",
                "refresh_token": "rtok-1",
                "project_id": "proj-1"
            }))
            .unwrap(),
        )
        .unwrap();

        let token_calls = Arc::new(AtomicUsize::new(0));
        let token_calls_clone = Arc::clone(&token_calls);
        let summary_mode = Arc::new(AtomicUsize::new(0)); // 0 = summary ok, 1 = summary empty -> fallback
        let summary_mode_clone = Arc::clone(&summary_mode);

        let base = spawn_mock_server(move |path, _req| match path.as_str() {
            "/token" => {
                token_calls_clone.fetch_add(1, Ordering::SeqCst);
                (
                    200,
                    json!({ "access_token": "ya29.test-access", "expires_in": 3600 }).to_string(),
                )
            }
            "/userinfo" => (200, json!({ "id": "google-user-42" }).to_string()),
            "/daily/v1internal:retrieveUserQuotaSummary" => {
                if summary_mode_clone.load(Ordering::SeqCst) == 0 {
                    (
                        200,
                        json!({
                            "buckets": [{
                                "bucketId": "gemini-5h",
                                "window": "5h",
                                "remainingFraction": 0.4,
                                "resetTime": "2026-11-30T16:00:00Z"
                            }]
                        })
                        .to_string(),
                    )
                } else {
                    (200, json!({ "buckets": [] }).to_string())
                }
            }
            "/prod/v1internal:retrieveUserQuotaSummary" => {
                (200, json!({ "buckets": [] }).to_string())
            }
            "/daily/v1internal:fetchAvailableModels" => (
                200,
                json!({
                    "models": {
                        "claude-opus-4": {
                            "modelProvider": "MODEL_PROVIDER_ANTHROPIC",
                            "quotaInfo": { "remainingFraction": 0.35 }
                        }
                    }
                })
                .to_string(),
            ),
            "/prod/v1internal:fetchAvailableModels" => (200, json!({ "models": {} }).to_string()),
            _ => (404, "{}".to_owned()),
        })
        .await;

        let endpoints = AntigravityUsageEndpoints {
            token_url: format!("{base}/token"),
            userinfo_url: format!("{base}/userinfo"),
            daily_endpoint: format!("{base}/daily"),
            prod_endpoint: format!("{base}/prod"),
        };
        let cache = AntigravityTokenCache::default();
        let instance_id = ProviderInstanceId::new("antigravity");

        // 1. Direct credentials -> Clear without touching network.
        assert_eq!(
            probe_antigravity_usage_with(
                &instance_id,
                dir.path(),
                "gemini-api-key",
                &endpoints,
                &cache,
            )
            .await,
            ProbeUsageUpdate::Clear
        );
        assert_eq!(token_calls.load(Ordering::SeqCst), 0);

        // 2. Primary retrieveUserQuotaSummary succeeds and hashes Google account id.
        let update1 = probe_antigravity_usage_with(
            &instance_id,
            dir.path(),
            "oauth-personal",
            &endpoints,
            &cache,
        )
        .await;
        match update1 {
            ProbeUsageUpdate::Snapshot(snap) => {
                assert_eq!(snap.status, None);
                assert_eq!(
                    snap.account_id,
                    Some(sha256_hex("google-account\0google-user-42"))
                );
                assert_eq!(snap.windows.len(), 1);
                assert_eq!(snap.windows[0].id, "gemini-5h");
                assert_eq!(snap.windows[0].used_percent, 60.0);
            }
            other => panic!("expected snapshot, got {other:?}"),
        }
        assert_eq!(token_calls.load(Ordering::SeqCst), 1);

        // 3. Second call reuses cached OAuth token AND falls back to fetchAvailableModels when
        //    retrieveUserQuotaSummary returns empty buckets.
        summary_mode.store(1, Ordering::SeqCst);
        let update2 = probe_antigravity_usage_with(
            &instance_id,
            dir.path(),
            "oauth-personal",
            &endpoints,
            &cache,
        )
        .await;
        match update2 {
            ProbeUsageUpdate::Snapshot(snap) => {
                assert_eq!(snap.status, None);
                assert_eq!(snap.windows.len(), 1);
                assert_eq!(snap.windows[0].id, "claude-quota");
                assert_eq!(snap.windows[0].used_percent, 65.0);
            }
            other => panic!("expected fallback snapshot, got {other:?}"),
        }
        assert_eq!(
            token_calls.load(Ordering::SeqCst),
            1,
            "second probe within expiry margin must reuse cached OAuth access token"
        );

        // 4. Fallback `antigravity-oauth-token` file: valid expiry works; expired -> Unavailable.
        std::fs::remove_file(acp_dir.join("acp_token.json")).unwrap();
        let future_expiry = rfc3339_ms(now_ms() + 600_000);
        std::fs::write(
            acp_dir.join("antigravity-oauth-token"),
            serde_json::to_string(&json!({
                "token": {
                    "access_token": "ya29.cli-token",
                    "refresh_token": "cli-refresh",
                    "expiry": future_expiry
                }
            }))
            .unwrap(),
        )
        .unwrap();
        summary_mode.store(0, Ordering::SeqCst);
        match probe_antigravity_usage_with(
            &instance_id,
            dir.path(),
            "oauth-personal",
            &endpoints,
            &cache,
        )
        .await
        {
            ProbeUsageUpdate::Snapshot(snap) => {
                assert_eq!(snap.status, None);
                assert_eq!(snap.windows.len(), 1);
                assert_eq!(snap.windows[0].id, "gemini-5h");
            }
            other => panic!("expected CLI token snapshot, got {other:?}"),
        }

        let past_expiry = rfc3339_ms(now_ms() - 10_000);
        std::fs::write(
            acp_dir.join("antigravity-oauth-token"),
            serde_json::to_string(&json!({
                "token": {
                    "access_token": "ya29.expired",
                    "expiry": past_expiry
                }
            }))
            .unwrap(),
        )
        .unwrap();
        match probe_antigravity_usage_with(
            &instance_id,
            dir.path(),
            "oauth-personal",
            &endpoints,
            &cache,
        )
        .await
        {
            ProbeUsageUpdate::Snapshot(snap) => {
                assert_eq!(snap.status, Some(ProviderUsageStatus::Unavailable));
                assert!(snap.windows.is_empty());
            }
            other => panic!("expected unavailable for expired CLI token, got {other:?}"),
        }

        // 5. Missing both token files -> Clear.
        std::fs::remove_file(acp_dir.join("antigravity-oauth-token")).unwrap();
        assert_eq!(
            probe_antigravity_usage_with(
                &instance_id,
                dir.path(),
                "oauth-personal",
                &endpoints,
                &cache,
            )
            .await,
            ProbeUsageUpdate::Clear
        );
    }

    #[tokio::test]
    async fn clear_profile_during_in_flight_refresh_prevents_stale_token_resurrection() {
        let dir = tempfile::tempdir().unwrap();
        let acp_dir = dir.path().join("antigravity-acp");
        std::fs::create_dir_all(&acp_dir).unwrap();
        std::fs::write(
            acp_dir.join("acp_token.json"),
            serde_json::to_string(&json!({
                "client_id": "cid-gen",
                "client_secret": "csec-gen",
                "refresh_token": "rtok-gen",
                "project_id": "proj-gen"
            }))
            .unwrap(),
        )
        .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let token_calls = Arc::new(AtomicUsize::new(0));
        let token_entered = Arc::new(tokio::sync::Notify::new());
        let token_release = Arc::new(tokio::sync::Notify::new());

        let token_calls_srv = Arc::clone(&token_calls);
        let token_entered_srv = Arc::clone(&token_entered);
        let token_release_srv = Arc::clone(&token_release);
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let token_calls_srv = Arc::clone(&token_calls_srv);
                let token_entered_srv = Arc::clone(&token_entered_srv);
                let token_release_srv = Arc::clone(&token_release_srv);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let Ok(n) = socket.read(&mut buf).await else {
                        return;
                    };
                    let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                    let path = req
                        .lines()
                        .next()
                        .unwrap_or("")
                        .split_whitespace()
                        .nth(1)
                        .unwrap_or("/");
                    let body = match path {
                        "/token" => {
                            let call = token_calls_srv.fetch_add(1, Ordering::SeqCst);
                            if call == 0 {
                                token_entered_srv.notify_one();
                                token_release_srv.notified().await;
                            }
                            json!({ "access_token": format!("ya29.tok-{call}"), "expires_in": 3600 })
                                .to_string()
                        }
                        "/userinfo" => json!({ "id": "google-user-gen" }).to_string(),
                        "/daily/v1internal:retrieveUserQuotaSummary" => json!({
                            "buckets": [{
                                "bucketId": "gemini-5h",
                                "window": "5h",
                                "remainingFraction": 0.5
                            }]
                        })
                        .to_string(),
                        _ => json!({ "buckets": [] }).to_string(),
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });

        let base = format!("http://{addr}");
        let endpoints = AntigravityUsageEndpoints {
            token_url: format!("{base}/token"),
            userinfo_url: format!("{base}/userinfo"),
            daily_endpoint: format!("{base}/daily"),
            prod_endpoint: format!("{base}/prod"),
        };
        let cache = Arc::new(AntigravityTokenCache::default());
        let instance_id = ProviderInstanceId::new("antigravity");

        let probe_cache = Arc::clone(&cache);
        let probe_dir = dir.path().to_path_buf();
        let probe_endpoints = endpoints.clone();
        let probe_id = instance_id.clone();
        let inflight = tokio::spawn(async move {
            probe_antigravity_usage_with(
                &probe_id,
                &probe_dir,
                "oauth-personal",
                &probe_endpoints,
                &probe_cache,
            )
            .await
        });

        // Wait until first /token refresh is in flight, then invalidate via clear_profile.
        token_entered.notified().await;
        cache.clear_profile(dir.path());
        token_release.notify_one();
        let _ = inflight.await.unwrap();

        // Because generation moved while the first refresh was in flight, the stale token was NOT
        // cached: a second probe must hit /token again instead of reusing the invalidated token.
        let _ = probe_antigravity_usage_with(
            &instance_id,
            dir.path(),
            "oauth-personal",
            &endpoints,
            &cache,
        )
        .await;
        assert_eq!(
            token_calls.load(Ordering::SeqCst),
            2,
            "invalidated in-flight refresh must not resurrect stale token into cache"
        );
    }
}
